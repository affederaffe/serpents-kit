//! Voice-note recording with GStreamer: microphone → Opus → Ogg file; and what is seen
//! of it in the place of the text box: for how long, and how loud it is.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use adw::prelude::*;
use gst::prelude::*;
use gtk::glib;

use crate::media_view::{BAR, GAP};

/// Samples a second, and how many one bar stands for (1/20 s).
const RATE: usize = 48_000;
const CHUNK: usize = RATE / 20;

pub struct Recorder {
    pipeline: gst::Element,
    path: PathBuf,
    started: Instant,
    /// How loud each part was, from 0 to 1, since it was asked last.
    levels: Arc<Mutex<Vec<f32>>>,
}

pub enum Error {
    TooShort,
    Failed(String),
}

/// How loud it seems, from 0 to 1: what is 50 dB below the loudest is silence.
fn loudness(samples: impl Iterator<Item = i16>) -> f32 {
    let (mut sum, mut count) = (0.0f64, 0u32);
    for s in samples {
        sum += (f64::from(s) / 32768.0).powi(2);
        count += 1;
    }
    let level = 10.0 * (sum / f64::from(count.max(1))).max(1e-12).log10();
    // Speech is about 15 dB below full.
    ((level + 60.0) / 45.0).clamp(0.0, 1.0) as f32
}

impl Recorder {
    pub fn start(dir: &Path) -> Result<Self, String> {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let path = dir.join(format!("voice-{}.ogg", glib::real_time()));
        // Tests have no microphone.
        let source = std::env::var("SERPENTS_MICROPHONE").ok().filter(|_| cfg!(debug_assertions));
        let description = format!(
            "{} ! audioconvert ! audioresample ! audio/x-raw,format=S16LE,rate={RATE},channels=1 ! tee name=t \
             t. ! queue ! opusenc bitrate=32000 ! oggmux ! filesink location=\"{}\" \
             t. ! queue leaky=downstream ! appsink name=levels sync=false",
            source.as_deref().unwrap_or("autoaudiosrc"),
            path.display()
        );
        let pipeline = gst::parse::launch(&description).map_err(|e| e.to_string())?;
        let levels: Arc<Mutex<Vec<f32>>> = Arc::default();
        let sink = pipeline.downcast_ref::<gst::Bin>().and_then(|b| b.by_name("levels")).and_then(|e| e.downcast::<gst_app::AppSink>().ok()).ok_or("no appsink")?;
        let mut waiting: Vec<i16> = Vec::with_capacity(2 * CHUNK);
        sink.set_callbacks(
            gst_app::AppSinkCallbacks::builder()
                .new_sample(glib::clone!(
                    #[strong] levels,
                    move |sink| {
                        let sample = sink.pull_sample().map_err(|_| gst::FlowError::Eos)?;
                        if let Some(map) = sample.buffer().and_then(|b| b.map_readable().ok()) {
                            waiting.extend(map.as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b)));
                        }
                        while waiting.len() >= CHUNK {
                            let level = loudness(waiting.drain(..CHUNK));
                            if let Ok(mut levels) = levels.lock() {
                                levels.push(level);
                            }
                        }
                        Ok(gst::FlowSuccess::Ok)
                    }
                ))
                .build(),
        );
        if let Err(e) = pipeline.set_state(gst::State::Playing) {
            let _ = pipeline.set_state(gst::State::Null);
            let _ = std::fs::remove_file(&path);
            return Err(e.to_string());
        }
        Ok(Self { pipeline, path, started: Instant::now(), levels })
    }

    pub fn elapsed(&self) -> Duration {
        self.started.elapsed()
    }

    fn new_levels(&self) -> Vec<f32> {
        self.levels.lock().map(|mut l| std::mem::take(&mut *l)).unwrap_or_default()
    }

    /// Finishes the file and returns it with its duration in seconds.
    pub fn stop(self) -> Result<(PathBuf, u32), Error> {
        let time = self.elapsed();
        if time < Duration::from_secs(1) {
            self.discard();
            return Err(Error::TooShort);
        }
        self.pipeline.send_event(gst::event::Eos::new());
        if let Some(bus) = self.pipeline.bus() {
            let _ = bus.timed_pop_filtered(
                gst::ClockTime::from_seconds(3),
                &[gst::MessageType::Eos, gst::MessageType::Error],
            );
        }
        self.pipeline.set_state(gst::State::Null).map_err(|e| Error::Failed(e.to_string()))?;
        if !self.path.exists() {
            return Err(Error::Failed("no file".into()));
        }
        Ok((self.path, time.as_secs() as u32))
    }

    /// Nothing stays of it.
    pub fn discard(self) {
        let _ = self.pipeline.set_state(gst::State::Null);
        let _ = std::fs::remove_file(&self.path);
    }
}

/// The time and the moving picture of the sound.
pub struct Meter {
    pub root: gtk::Box,
    time: gtk::Label,
    wave: gtk::DrawingArea,
    /// The latest last.
    levels: Rc<RefCell<VecDeque<f32>>>,
    /// When the last one came: in between, the picture moves on.
    last: Rc<Cell<Instant>>,
}

impl Meter {
    pub fn new() -> Self {
        let time = gtk::Label::builder().valign(gtk::Align::Center).build();
        time.add_css_class("numeric");
        let wave = gtk::DrawingArea::builder().hexpand(true).build();
        wave.add_css_class("waveform");
        let levels: Rc<RefCell<VecDeque<f32>>> = Rc::default();
        let last = Rc::new(Cell::new(Instant::now()));
        wave.set_draw_func(glib::clone!(
            #[strong] levels,
            #[strong] last,
            move |area, cr, w, h| {
                let since = last.get().elapsed().as_secs_f64() * RATE as f64 / CHUNK as f64;
                draw(area, cr, f64::from(w), f64::from(h), &levels.borrow(), since.min(1.0));
            }
        ));
        let frame = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        frame.add_css_class("composer-box");
        frame.add_css_class("recording-box");
        frame.set_overflow(gtk::Overflow::Hidden);
        frame.append(&wave);
        let root = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        root.set_hexpand(true);
        root.append(&time);
        root.append(&frame);
        root.set_visible(false);
        Self { root, time, wave, levels, last }
    }

    /// Shows what `recorder` hears, until it returns none.
    pub fn follow(&self, recorder: impl Fn(&mut dyn FnMut(&Recorder)) + 'static) {
        self.levels.borrow_mut().clear();
        self.last.set(Instant::now());
        self.time.set_label(&crate::player::clock(Duration::ZERO));
        let (time, levels, last) = (self.time.downgrade(), self.levels.clone(), self.last.clone());
        self.wave.add_tick_callback(move |wave, _| {
            let mut there = false;
            recorder(&mut |r| {
                there = true;
                let new = r.new_levels();
                if !new.is_empty() {
                    let mut levels = levels.borrow_mut();
                    levels.extend(new);
                    // As many as fit on a wide screen.
                    let over = levels.len().saturating_sub(2_000);
                    levels.drain(..over);
                    last.set(Instant::now());
                }
                if let Some(time) = time.upgrade() {
                    let now = crate::player::clock(r.elapsed());
                    if time.label() != now {
                        time.set_label(&now);
                    }
                }
            });
            wave.queue_draw();
            if there { glib::ControlFlow::Continue } else { glib::ControlFlow::Break }
        });
    }
}

/// Bars as a voice note has them, the newest at the end; they move on by `since` of a
/// bar.
fn draw(area: &gtk::DrawingArea, cr: &gtk::cairo::Context, w: f64, h: f64, levels: &VecDeque<f32>, since: f64) {
    let c = area.color();
    let step = BAR + GAP;
    cr.set_line_width(BAR);
    cr.set_line_cap(gtk::cairo::LineCap::Round);
    let rtl = area.direction() == gtk::TextDirection::Rtl;
    let count = (w / step).ceil() as usize + 2;
    for i in 0..count {
        let x = w - (i as f64 - 1.0 + since) * step - BAR;
        let level = levels.len().checked_sub(i + 1).and_then(|at| levels.get(at)).copied();
        // Nothing was recorded there yet: small and pale.
        let alpha = if level.is_some() { 1.0 } else { 0.35 };
        let bar = (f64::from(level.unwrap_or(0.0)).max(0.12) * h).max(BAR);
        cr.set_source_rgba(c.red().into(), c.green().into(), c.blue().into(), f64::from(c.alpha()) * alpha);
        let x = if rtl { w - x } else { x };
        cr.move_to(x, (h - bar) / 2.0 + BAR / 2.0);
        cr.line_to(x, (h + bar) / 2.0 - BAR / 2.0);
        let _ = cr.stroke();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loud_and_quiet() {
        let tone = |loud: f64| loudness((0..CHUNK).map(move |i| ((i as f64 / 20.0).sin() * loud * 32767.0) as i16));
        assert_eq!(tone(0.0), 0.0);
        assert!(tone(0.001) < 0.1 && tone(0.03) > 0.4 && tone(0.03) < 0.7);
        assert!(tone(0.3) > 0.9 && tone(1.0) == 1.0);
        assert_eq!(loudness(std::iter::empty()), 0.0);
    }
}
