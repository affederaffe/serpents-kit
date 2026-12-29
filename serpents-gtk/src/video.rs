//! Call video with GStreamer.
//!
//! * [`VideoOut`]: camera or screen (PipeWire, via the Camera and ScreenCast
//!   portals) → H.264 → Annex-B access units on a channel, plus a local
//!   preview paintable.
//! * [`VideoIn`]: H.264 access units from the call → decoder →
//!   `gtk4paintablesink` paintable shown in a `gtk::Picture`.

use std::os::fd::{AsRawFd, OwnedFd, RawFd};

use gst::prelude::*;
use gtk::gdk;
use serpents_core::{RemoteVideoFrame, VideoEndpoints};


/// H.264 encoders for real-time video, the preferred first: distributions have
/// OpenH264, the Flatpak runtime x264. About 800 kbit/s, a keyframe every 30
/// frames.
const ENCODERS: [(&str, &str); 2] = [
    ("openh264enc", "bitrate=800000 gop-size=30 complexity=low rate-control=bitrate"),
    ("x264enc", "bitrate=800 key-int-max=30 speed-preset=veryfast tune=zerolatency"),
];
const DECODERS: [(&str, &str); 2] = [("openh264dec", ""), ("avdec_h264", "")];

/// Why there is no video.
#[derive(Debug)]
pub enum Error {
    /// The user said no, or closed the desktop's dialog.
    Refused,
    NoCamera,
    /// GStreamer has no H.264 encoder or decoder.
    NoCodec,
    Failed(String),
}

impl From<String> for Error {
    fn from(e: String) -> Self {
        Self::Failed(e)
    }
}

impl From<&str> for Error {
    fn from(e: &str) -> Self {
        Self::Failed(e.into())
    }
}

/// The first installed element of `elements`, as launch syntax, named `codec`.
fn codec(elements: &[(&str, &str)]) -> Result<String, Error> {
    elements
        .iter()
        .find(|(name, _)| gst::ElementFactory::find(name).is_some())
        .map(|(name, options)| format!("{name} name=codec {options}"))
        .ok_or(Error::NoCodec)
}

/// From raw video to Annex-B access units in `appsink name=out`, in the profile
/// every WhatsApp client can decode.
fn encode() -> Result<String, Error> {
    Ok(format!(
        "videoconvert ! video/x-raw,format=I420 ! {} ! video/x-h264,profile=constrained-baseline,stream-format=byte-stream,alignment=au ! appsink name=out sync=false max-buffers=4 drop=true",
        codec(&ENCODERS)?
    ))
}

/// How the app reads from PipeWire. PipeWire lends a camera only a few buffers;
/// passed on as they are, the preview and the encoder queue held on to them
/// until PipeWire had none left ("buffer was not recycled") and the picture
/// stopped. Copies keep PipeWire's buffers free.
const PIPEWIRE_SOURCE: &str = "do-timestamp=true always-copy=true";

/// One way a camera can deliver pictures: the source caps the app asks for.
#[derive(Clone, Debug, PartialEq)]
struct CameraMode {
    jpeg: bool,
    format: Option<String>,
    width: i32,
    height: i32,
    fps: gst::Fraction,
}

impl CameraMode {
    fn caps(&self) -> gst::Caps {
        let mut s = gst::Structure::builder(if self.jpeg { "image/jpeg" } else { "video/x-raw" })
            .field("width", self.width)
            .field("height", self.height)
            .field("framerate", self.fps);
        if let Some(format) = &self.format {
            s = s.field("format", format.as_str());
        }
        gst::Caps::builder_full().structure(s.build()).build()
    }

    /// Lower is better: close to 640×480, at least 15 pictures a second, and
    /// raw pictures over JPEG (no decoding) when both do.
    fn cost(&self) -> i64 {
        let fps = self.fps.numer() as f64 / self.fps.denom().max(1) as f64;
        let area = (self.width as i64 * self.height as i64 - 640 * 480).abs();
        let slow = if fps < 15.0 { 10_000_000 } else { 0 };
        slow + area + if self.jpeg { 50_000 } else { 0 }
    }
}

/// Colour formats the app converts from; cameras offering only grey pictures are
/// infrared cameras (face login), never the one to show.
const COLOUR_FORMATS: [&str; 7] = ["YUY2", "NV12", "I420", "YV12", "UYVY", "RGB", "BGRx"];

/// The modes of one camera's caps (DMA-BUF modes left out: the app converts in
/// memory).
fn camera_modes(caps: &gst::CapsRef) -> Vec<CameraMode> {
    let mut modes = Vec::new();
    for (s, features) in caps.iter_with_features() {
        if features.contains("memory:DMABuf") {
            continue;
        }
        let jpeg = s.name() == "image/jpeg";
        let format = s.get::<String>("format").ok();
        if !jpeg && !format.as_deref().is_some_and(|f| COLOUR_FORMATS.contains(&f)) {
            continue;
        }
        let (Ok(width), Ok(height)) = (s.get::<i32>("width"), s.get::<i32>("height")) else {
            continue;
        };
        let rates: Vec<gst::Fraction> = if let Ok(f) = s.get::<gst::Fraction>("framerate") {
            vec![f]
        } else if let Ok(list) = s.get::<gst::List>("framerate") {
            list.iter().filter_map(|v| v.get::<gst::Fraction>().ok()).collect()
        } else if let Ok(range) = s.get::<gst::FractionRange>("framerate") {
            vec![range.max()]
        } else {
            Vec::new()
        };
        // The fastest rate up to 30/s; faster only means more to convert.
        let thirty = gst::Fraction::new(30, 1);
        let fps = rates.iter().copied().filter(|r| *r <= thirty).max().or_else(|| rates.iter().copied().min());
        if let Some(fps) = fps.filter(|f| f.numer() > 0) {
            modes.push(CameraMode { jpeg, format: if jpeg { None } else { format }, width, height, fps });
        }
    }
    modes
}

fn best_mode(caps: &gst::CapsRef) -> Option<CameraMode> {
    camera_modes(caps).into_iter().min_by_key(CameraMode::cost)
}

/// The camera to use on a PipeWire remote (the portal's, or the session's):
/// its node serial and the mode to ask for. PipeWire's default camera may be
/// an infrared one, and leaving the mode to negotiation gave 1×1 pictures.
fn pick_camera(fd: Option<i32>) -> Option<(String, CameraMode)> {
    let provider = gst::DeviceProviderFactory::by_name("pipewiredeviceprovider")?;
    if let Some(fd) = fd {
        // The provider connects with its own copy of the fd.
        provider.set_property("fd", fd);
    }
    provider.start().ok()?;
    let mut best: Option<(String, CameraMode)> = None;
    for device in provider.devices() {
        if device.device_class() != "Video/Source" {
            continue;
        }
        let Some(caps) = device.caps() else { continue };
        let Some(mode) = best_mode(&caps) else {
            log::info!("camera {}: no colour mode, skipped", device.display_name());
            continue;
        };
        let Some(serial) = device.properties().and_then(|p| {
            p.get::<String>("object.serial").ok().or_else(|| p.get::<i64>("object.serial").ok().map(|n| n.to_string()))
        }) else {
            continue;
        };
        log::info!("camera {} ({serial}): {mode:?}", device.display_name());
        if best.as_ref().is_none_or(|(_, m)| mode.cost() < m.cost()) {
            best = Some((serial, mode));
        }
    }
    provider.stop();
    best
}

/// Tells xdg-desktop-portal which app the app is, once, before its first portal
/// request (on the portal connection the app's camera and screen requests use).
///
/// A Flatpak's app ID comes from its sandbox; a program started any other way
/// (from a terminal, or from a menu on desktops that do not track it) has none.
/// GNOME then refuses the camera dialog: "Only the focused app is allowed to
/// show", as it cannot tell the request comes from the app's focused window (the
/// Camera portal takes no parent window).
pub async fn register_with_portals() {
    use std::sync::atomic::{AtomicBool, Ordering};
    static DONE: AtomicBool = AtomicBool::new(false);
    if DONE.swap(true, Ordering::SeqCst) {
        return;
    }
    let Ok(app_id) = crate::app().id.parse::<ashpd::AppID>() else { return };
    if let Err(e) = ashpd::register_host_app(app_id).await {
        // An older portal, or registered already: requests go on as before.
        log::info!("portal registration as {}: {e}", crate::app().id);
    }
}

pub enum Source {
    /// PipeWire remote from the Camera portal (kept open for the session,
    /// see [`camera`]); `None` opens the first V4L2 device directly, for
    /// desktops without that portal.
    Camera { fd: Option<RawFd> },
    /// PipeWire remote from the ScreenCast portal.
    Screen { fd: OwnedFd, node: u32 },
}

pub struct VideoOut {
    pipeline: gst::Element,
    encoder: Option<gst::Element>,
    pub preview: Option<gdk::Paintable>,
    _fd: Option<OwnedFd>,
}

impl Drop for VideoOut {
    fn drop(&mut self) {
        let _ = self.pipeline.set_state(gst::State::Null);
    }
}

impl VideoOut {
    pub fn start(source: Source) -> Result<(async_channel::Receiver<Vec<u8>>, VideoOut), Error> {
        let (input, fd) = match source {
            Source::Camera { fd: raw } => {
                // The colour camera, in the mode chosen from what it offers;
                // as chosen before if it cannot be listed now. Never PipeWire's
                // default without a mode: that negotiates a 1×1 picture and fails.
                let chosen = pick_camera(raw).or_else(|| CAMERA_CHOICE.lock().ok().and_then(|c| c.clone()));
                if let Some(c) = &chosen
                    && let Ok(mut remembered) = CAMERA_CHOICE.lock()
                {
                    *remembered = Some(c.clone());
                }
                let input = match (chosen, raw) {
                    (Some((serial, mode)), _) => {
                        let fd = raw.map(|fd| format!(" fd={fd}")).unwrap_or_default();
                        let decode = if mode.jpeg { " ! jpegdec" } else { "" };
                        format!("pipewiresrc{fd} target-object={serial} {PIPEWIRE_SOURCE} ! {}{decode}", mode.caps())
                    }
                    (None, Some(_)) => return Err(Error::NoCamera),
                    (None, None) => "v4l2src".to_string(),
                };
                (format!("{input} ! videoconvert ! videoscale ! videorate ! video/x-raw,width=640,height=480,framerate=15/1"), None)
            }
            Source::Screen { fd, node } => (
                format!(
                    "pipewiresrc fd={} path={node} {PIPEWIRE_SOURCE} keepalive-time=1000 ! videoconvert ! videoscale ! videorate ! video/x-raw,width=1280,height=720,framerate=10/1",
                    fd.as_raw_fd()
                ),
                Some(fd),
            ),
        };
        let description = format!(
            "{input} ! tee name=t t. ! queue leaky=downstream max-size-buffers=2 ! videoconvert ! gtk4paintablesink name=preview sync=false t. ! queue leaky=downstream max-size-buffers=4 max-size-bytes=0 max-size-time=0 ! {}",
            encode()?
        );
        let pipeline = gst::parse::launch(&description).map_err(|e| e.to_string())?;
        let bin = pipeline.clone().downcast::<gst::Bin>().map_err(|_| "pipeline is not a bin")?;
        let (tx, rx) = async_channel::bounded::<Vec<u8>>(8);
        let sink = bin
            .by_name("out")
            .and_then(|e| e.downcast::<gst_app::AppSink>().ok())
            .ok_or("no appsink")?;
        sink.set_callbacks(
            gst_app::AppSinkCallbacks::builder()
                .new_sample(move |sink| {
                    let sample = sink.pull_sample().map_err(|_| gst::FlowError::Eos)?;
                    if let Some(buffer) = sample.buffer()
                        && let Ok(map) = buffer.map_readable() {
                            let _ = tx.try_send(map.as_slice().to_vec());
                        }
                    Ok(gst::FlowSuccess::Ok)
                })
                .build(),
        );
        let preview = bin.by_name("preview").map(|p| p.property::<gdk::Paintable>("paintable"));
        let encoder = bin.by_name("codec");
        pipeline.set_state(gst::State::Playing).map_err(|e| format!("cannot start video capture: {e}"))?;
        Ok((rx, VideoOut { pipeline, encoder, preview, _fd: fd }))
    }

    /// Asks the encoder for an IDR frame (the peer lost the stream).
    pub fn force_keyframe(&self) {
        if let Some(enc) = &self.encoder {
            let event = gst_video::UpstreamForceKeyUnitEvent::builder().all_headers(true).build();
            if let Some(pad) = enc.static_pad("src") {
                let _ = pad.send_event(event);
            }
        }
    }
}

/// How to turn a received picture upright (`videoflip`'s `video-direction`).
/// Phones send what their camera sees, turned as the phone is held, and with
/// each frame how many quarter turns counter-clockwise put it right.
fn upright(orientation: u8) -> &'static str {
    match orientation & 3 {
        0 => "identity",
        1 => "90l",
        2 => "180",
        _ => "90r",
    }
}

pub struct VideoIn {
    pipeline: gst::Element,
    pub paintable: Option<gdk::Paintable>,
}

impl Drop for VideoIn {
    fn drop(&mut self) {
        let _ = self.pipeline.set_state(gst::State::Null);
    }
}

impl VideoIn {
    pub fn start() -> Result<(async_channel::Sender<RemoteVideoFrame>, VideoIn), Error> {
        let pipeline = gst::parse::launch(&format!(
            "appsrc name=src is-live=true format=time do-timestamp=true caps=video/x-h264,stream-format=byte-stream,alignment=au ! h264parse ! {} ! videoconvert ! videoflip name=turn ! videoconvert ! gtk4paintablesink name=sink sync=false",
            codec(&DECODERS)?
        ))
        .map_err(|e| e.to_string())?;
        let bin = pipeline.clone().downcast::<gst::Bin>().map_err(|_| "pipeline is not a bin")?;
        let src = bin
            .by_name("src")
            .and_then(|e| e.downcast::<gst_app::AppSrc>().ok())
            .ok_or("no appsrc")?;
        let turn = bin.by_name("turn").ok_or("no videoflip")?;
        let paintable = bin.by_name("sink").map(|p| p.property::<gdk::Paintable>("paintable"));
        let (tx, rx) = async_channel::bounded::<RemoteVideoFrame>(16);
        std::thread::Builder::new()
            .name("kit-video-in".into())
            .spawn(move || {
                // Group calls deliver several senders; one decoder follows the
                // first sender it sees (the active speaker view of the call).
                let mut followed: Option<String> = None;
                let mut started = false;
                // As the phone is held now; changes when it is turned.
                let mut turned = 0;
                while let Ok(frame) = rx.recv_blocking() {
                    let sender = frame.sender.as_ref().map(|s| s.to_string());
                    if followed.is_none() {
                        followed = sender.clone();
                    }
                    if sender.is_some() && sender != followed {
                        continue;
                    }
                    if !started && !frame.keyframe {
                        continue;
                    }
                    started = true;
                    if frame.orientation != turned {
                        turned = frame.orientation;
                        log::info!("received video: orientation {turned}, shown turned {}", upright(turned));
                        turn.set_property_from_str("video-direction", upright(turned));
                    }
                    if src.push_buffer(gst::Buffer::from_slice(frame.data)).is_err() {
                        break;
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        pipeline.set_state(gst::State::Playing).map_err(|e| e.to_string())?;
        Ok((tx, VideoIn { pipeline, paintable }))
    }
}

/// Opens camera capture and the decoder and returns the call endpoints.
pub fn open(source: Source) -> Result<(VideoEndpoints, VideoOut, VideoIn), Error> {
    let (outgoing, out) = VideoOut::start(source)?;
    let (incoming, inp) = VideoIn::start()?;
    Ok((VideoEndpoints { outgoing, incoming }, out, inp))
}

/// The Camera portal's PipeWire remote, kept open while the app runs: GStreamer's
/// PipeWire elements keep connections by the remote's file number, and a new
/// remote under the number of a closed one met a stale connection (turning
/// the camera on again found no camera).
static CAMERA_REMOTE: std::sync::Mutex<Option<OwnedFd>> = std::sync::Mutex::new(None);

/// The camera and mode chosen when it was last turned on.
static CAMERA_CHOICE: std::sync::Mutex<Option<(String, CameraMode)>> = std::sync::Mutex::new(None);

/// Forgets the portal's remote (it no longer works, e.g. access was taken
/// back): the next [`camera`] asks the portal again.
pub fn forget_camera_remote() {
    if let Ok(mut remote) = CAMERA_REMOTE.lock() {
        *remote = None;
    }
    if let Ok(mut choice) = CAMERA_CHOICE.lock() {
        *choice = None;
    }
}

/// Asks the desktop (xdg-desktop-portal) for the camera. Outside a sandbox the app
/// opens the device itself if there is no Camera portal, but never after the
/// user said no.
pub async fn camera() -> Result<Source, Error> {
    use ashpd::desktop::ResponseError;
    use ashpd::desktop::camera::Camera;
    if let Some(fd) = CAMERA_REMOTE.lock().ok().and_then(|r| r.as_ref().map(AsRawFd::as_raw_fd)) {
        return Ok(Source::Camera { fd: Some(fd) });
    }
    register_with_portals().await;
    let access = async {
        let portal = Camera::new().await?;
        portal.request_access(Default::default()).await?.response()?;
        portal.open_pipe_wire_remote(Default::default()).await
    };
    match access.await {
        Ok(fd) => {
            let raw = fd.as_raw_fd();
            if let Ok(mut remote) = CAMERA_REMOTE.lock() {
                *remote = Some(fd);
            }
            Ok(Source::Camera { fd: Some(raw) })
        }
        Err(ashpd::Error::Response(ResponseError::Cancelled)) => Err(Error::Refused),
        Err(e) if ashpd::is_sandboxed() => Err(Error::Failed(e.to_string())),
        Err(e) => {
            log::info!("no Camera portal, opening the camera directly: {e}");
            Ok(Source::Camera { fd: None })
        }
    }
}

/// Asks the desktop (xdg-desktop-portal) which screen or window to share.
pub async fn pick_screen(window: &gtk::Window) -> Result<(OwnedFd, u32, Box<dyn std::any::Any>), Error> {
    use ashpd::desktop::PersistMode;
    use ashpd::desktop::screencast::{CursorMode, Screencast, SelectSourcesOptions, SourceType};
    register_with_portals().await;
    let identifier = ashpd::WindowIdentifier::from_native(window).await;
    let proxy = Screencast::new().await.map_err(|e| e.to_string())?;
    let session = proxy.create_session(Default::default()).await.map_err(|e| e.to_string())?;
    proxy
        .select_sources(
            &session,
            SelectSourcesOptions::default()
                .set_cursor_mode(CursorMode::EMBEDDED)
                .set_sources(SourceType::MONITOR | SourceType::WINDOW)
                .set_multiple(false)
                .set_persist_mode(PersistMode::DoNot),
        )
        .await
        .map_err(|e| e.to_string())?;
    let response = proxy
        .start(&session, identifier.as_ref(), Default::default())
        .await
        .map_err(|e| e.to_string())?
        .response()
        .map_err(|e| match e {
            ashpd::Error::Response(ashpd::desktop::ResponseError::Cancelled) => Error::Refused,
            e => Error::Failed(e.to_string()),
        })?;
    let node = response.streams().first().map(|s| s.pipe_wire_node_id()).ok_or("nothing selected")?;
    let fd = proxy.open_pipe_wire_remote(&session, Default::default()).await.map_err(|e| e.to_string())?;
    Ok((fd, node, Box::new((proxy, session))))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A picture whose left quarter is white, turned as `orientation` says;
    /// its size, and the brightness in the middle of the left, top, right and
    /// bottom edges.
    fn turned(orientation: u8) -> ((i32, i32), [bool; 4]) {
        let (w, h) = (64usize, 32usize);
        let grey: Vec<u8> = (0..w * h).map(|i| if i % w < w / 4 { 255 } else { 0 }).collect();
        let p = gst::parse::launch(&format!(
            "appsrc name=src format=time caps=video/x-raw,format=GRAY8,width={w},height={h},framerate=1/1 ! videoconvert ! videoflip video-direction={} ! videoconvert ! video/x-raw,format=GRAY8 ! appsink name=out sync=false",
            upright(orientation)
        ))
        .unwrap()
        .downcast::<gst::Bin>()
        .unwrap();
        let src = p.by_name("src").unwrap().downcast::<gst_app::AppSrc>().unwrap();
        let out = p.by_name("out").unwrap().downcast::<gst_app::AppSink>().unwrap();
        p.set_state(gst::State::Playing).unwrap();
        src.push_buffer(gst::Buffer::from_slice(grey)).unwrap();
        src.end_of_stream().unwrap();
        let sample = out.try_pull_sample(gst::ClockTime::from_seconds(10)).unwrap();
        let info = gst_video::VideoInfo::from_caps(sample.caps().unwrap()).unwrap();
        let (w, h, stride) = (info.width() as usize, info.height() as usize, info.stride()[0] as usize);
        let map = sample.buffer().unwrap().map_readable().unwrap();
        let bright = |x: usize, y: usize| map[y * stride + x] > 128;
        let edges = [bright(1, h / 2), bright(w / 2, 1), bright(w - 2, h / 2), bright(w / 2, h - 2)];
        drop(map);
        p.set_state(gst::State::Null).unwrap();
        ((w as i32, h as i32), edges)
    }

    #[test]
    fn received_pictures_are_turned_counter_clockwise_until_upright() {
        gst::init().unwrap();
        // Where the white left edge goes: [left, top, right, bottom].
        assert_eq!(turned(0), ((64, 32), [true, false, false, false]));
        assert_eq!(turned(1), ((32, 64), [false, false, false, true]), "a quarter turn counter-clockwise");
        assert_eq!(turned(2), ((64, 32), [false, false, true, false]));
        assert_eq!(turned(3), ((32, 64), [false, true, false, false]), "a quarter turn clockwise");
    }

    /// Turning the phone during the call: the same pipeline follows.
    #[test]
    fn the_turn_can_change_while_playing() {
        gst::init().unwrap();
        let p = gst::parse::launch(
            "videotestsrc num-buffers=60 ! video/x-raw,format=I420,width=64,height=32 ! videoflip name=turn ! videoconvert ! appsink name=out sync=false max-buffers=1",
        )
        .unwrap()
        .downcast::<gst::Bin>()
        .unwrap();
        let out = p.by_name("out").unwrap().downcast::<gst_app::AppSink>().unwrap();
        p.set_state(gst::State::Playing).unwrap();
        let width = || {
            let sample = out.try_pull_sample(gst::ClockTime::from_seconds(10)).unwrap();
            gst_video::VideoInfo::from_caps(sample.caps().unwrap()).unwrap().width()
        };
        assert_eq!(width(), 64);
        p.by_name("turn").unwrap().set_property_from_str("video-direction", upright(1));
        assert!((0..20).any(|_| width() == 32), "portrait after the turn");
        p.by_name("turn").unwrap().set_property_from_str("video-direction", upright(0));
        assert!((0..20).any(|_| width() == 64), "and back");
        p.set_state(gst::State::Null).unwrap();
    }

    #[test]
    fn the_colour_camera_is_taken_in_a_usual_mode() {
        gst::init().unwrap();
        let mode = |name: &str, format: Option<&str>, w: i32, h: i32, n: i32| {
            let mut s = gst::Structure::builder(name).field("width", w).field("height", h).field("framerate", gst::Fraction::new(n, 1));
            if let Some(f) = format {
                s = s.field("format", f);
            }
            s.build()
        };
        let caps = |structures: Vec<gst::Structure>| {
            let mut caps = gst::Caps::new_empty();
            for s in structures {
                caps.get_mut().unwrap().append_structure(s);
            }
            caps
        };
        // A laptop camera: JPEG at 30/s for every size, raw slower when larger.
        let colour = caps(vec![
            mode("image/jpeg", None, 1280, 720, 30),
            mode("image/jpeg", None, 640, 480, 30),
            mode("video/x-raw", Some("YUY2"), 1280, 720, 10),
            mode("video/x-raw", Some("YUY2"), 640, 480, 30),
            mode("video/x-raw", Some("YUY2"), 320, 240, 30),
        ]);
        let best = best_mode(&colour).unwrap();
        assert_eq!((best.jpeg, best.format.as_deref(), best.width, best.height), (false, Some("YUY2"), 640, 480));
        assert_eq!(best.fps, gst::Fraction::new(30, 1));
        // Raw 640×480 only at 5/s: JPEG at 30/s instead.
        let slow = caps(vec![mode("video/x-raw", Some("YUY2"), 640, 480, 5), mode("image/jpeg", None, 640, 480, 30)]);
        assert!(best_mode(&slow).unwrap().jpeg);
        // The infrared camera next to it offers grey pictures only.
        assert_eq!(best_mode(&caps(vec![mode("video/x-raw", Some("GRAY8"), 640, 360, 15)])), None);
        // A fixed mode: one small structure for PipeWire.
        assert_eq!(best.caps().to_string(), "video/x-raw, width=(int)640, height=(int)480, framerate=(fraction)30/1, format=(string)YUY2");
    }
}
