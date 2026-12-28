//! Voice-note recording with GStreamer: microphone → Opus → Ogg file.

use std::path::{Path, PathBuf};
use std::time::Instant;

use gst::prelude::*;

pub struct Recorder {
    pipeline: gst::Element,
    path: PathBuf,
    started: Instant,
}

pub enum Error {
    TooShort,
    Failed(String),
}

impl Recorder {
    pub fn start(dir: &Path) -> Result<Self, String> {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let path = dir.join(format!("voice-{}.ogg", gtk::glib::real_time()));
        let description = format!(
            "autoaudiosrc ! audioconvert ! audioresample ! audio/x-raw,rate=48000,channels=1 ! opusenc bitrate=32000 ! oggmux ! filesink location=\"{}\"",
            path.display()
        );
        let pipeline = gst::parse::launch(&description).map_err(|e| e.to_string())?;
        pipeline.set_state(gst::State::Playing).map_err(|e| e.to_string())?;
        Ok(Self { pipeline, path, started: Instant::now() })
    }

    /// Finishes the file and returns it with its duration in seconds.
    pub fn stop(self) -> Result<(PathBuf, u32), Error> {
        let seconds = self.started.elapsed().as_secs().max(1) as u32;
        self.pipeline.send_event(gst::event::Eos::new());
        if let Some(bus) = self.pipeline.bus() {
            let _ = bus.timed_pop_filtered(
                gst::ClockTime::from_seconds(3),
                &[gst::MessageType::Eos, gst::MessageType::Error],
            );
        }
        self.pipeline.set_state(gst::State::Null).map_err(|e| Error::Failed(e.to_string()))?;
        if seconds < 1 || !self.path.exists() {
            return Err(Error::TooShort);
        }
        Ok((self.path, seconds))
    }
}
