//! Voice note transcription, entirely on this computer: the audio never
//! leaves it. OpenAI's Whisper models, from whisper.cpp's repository and run
//! by whisper.cpp through the transcribe-rs crate.
//!
//! Models are downloaded once, after transcription is turned on, into a folder
//! that all apps with this UI share (see [`models_dir`]). Transcripts are kept in
//! `<data dir>/transcripts/` so a voice note is transcribed only once.

use std::cell::RefCell;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock, mpsc};
use std::time::Duration;

use adw::prelude::*;
use gst::prelude::*;
use gtk::glib;
use serde::{Deserialize, Serialize};

use crate::Ui;
use crate::i18n::fl;

/// A Whisper model the app offers: whisper.cpp's multilingual models, always the
/// latest version in its repository.
pub struct Model {
    pub id: &'static str,
    pub name: &'static str,
    /// File name in the repository.
    file: &'static str,
    /// About the download size, in MB (shown before downloading; the
    /// repository's own size is checked).
    pub size_mb: u32,
}

/// From fastest to most accurate, as whisper.cpp lists them.
pub const MODELS: [Model; 6] = [
    Model { id: "whisper-tiny", name: "Whisper Tiny", file: "ggml-tiny.bin", size_mb: 78 },
    Model { id: "whisper-base", name: "Whisper Base", file: "ggml-base.bin", size_mb: 148 },
    Model { id: "whisper-small", name: "Whisper Small", file: "ggml-small.bin", size_mb: 488 },
    Model { id: "whisper-medium", name: "Whisper Medium", file: "ggml-medium.bin", size_mb: 1534 },
    Model { id: "whisper-turbo", name: "Whisper Large v3 Turbo", file: "ggml-large-v3-turbo.bin", size_mb: 1625 },
    Model { id: "whisper-large", name: "Whisper Large v3", file: "ggml-large-v3.bin", size_mb: 3095 },
];

/// whisper.cpp's models on Hugging Face: what its main branch holds now, with
/// each file's SHA-256, and the files of one revision.
const REPO_API: &str = "https://huggingface.co/api/models/ggerganov/whisper.cpp/revision/main?blobs=true";
const REPO_FILES: &str = "https://huggingface.co/ggerganov/whisper.cpp/resolve";

/// A version of a model file: as the repository publishes it, and as kept
/// next to a downloaded model.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Version {
    pub sha256: String,
    pub size: u64,
    /// The repository revision it was downloaded from ("" if not known).
    pub revision: String,
}

/// The latest version of `file` in the repository (a request to Hugging
/// Face; no data about the user is sent).
fn latest(file: &str) -> Result<Version, DownloadError> {
    let response = ureq::get(REPO_API).call()?;
    let text = response.into_body().read_to_string()?;
    latest_in(&text, file).map_err(DownloadError::Server)
}

fn latest_in(json: &str, file: &str) -> Result<Version, String> {
    let repo: serde_json::Value = serde_json::from_str(json).map_err(|e| e.to_string())?;
    let revision = repo["sha"].as_str().ok_or("no revision in the repository's answer")?;
    let entry = repo["siblings"]
        .as_array()
        .and_then(|files| files.iter().find(|f| f["rfilename"] == file))
        .ok_or_else(|| format!("{file} is no longer in the repository"))?;
    let sha256 = entry["lfs"]["sha256"].as_str().ok_or("no checksum in the repository's answer")?;
    let size = entry["lfs"]["size"].as_u64().ok_or("no size in the repository's answer")?;
    Ok(Version { sha256: sha256.to_string(), size, revision: revision.to_string() })
}

fn model(id: &str) -> Option<&'static Model> {
    MODELS.iter().find(|m| m.id == id)
}

/// The model suggested for someone whose desktop speaks `language` (an ISO
/// 639-1 code). Whisper learned mostly from English: the small model does
/// well there. Other languages need a large model; Large v3 Turbo is about as
/// accurate as Large v3, at half the size and several times the speed.
pub fn default_model_for(language: &str) -> &'static str {
    match language {
        "en" => "whisper-small",
        _ => "whisper-turbo",
    }
}

/// The desktop's language (its first requested one), as a two-letter code.
fn desktop_language() -> String {
    i18n_embed::DesktopLanguageRequester::requested_languages()
        .first()
        .map(|l| l.language.as_str().to_string())
        .unwrap_or_else(|| "en".into())
}

/// A loaded model is freed after this long without a voice note to transcribe.
const IDLE_UNLOAD: Duration = Duration::from_secs(300);

/// What the user chose in the settings.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Settings {
    /// Off until turned on: nothing is downloaded before.
    pub enabled: bool,
    /// The model (a [`Model::id`]); `None`: the one suggested for the
    /// desktop's language.
    pub model: Option<String>,
    /// Language code ("de", "en", …); `None`: detected per voice note.
    pub language: Option<String>,
}

thread_local! {
    /// The settings as last loaded or saved (read for every voice note shown).
    static SETTINGS: RefCell<Option<Settings>> = const { RefCell::new(None) };
}

impl Settings {
    fn path(data_dir: &Path) -> PathBuf {
        data_dir.join("transcription.json")
    }

    pub fn load(data_dir: &Path) -> Self {
        if let Some(s) = SETTINGS.with_borrow(|s| s.clone()) {
            return s;
        }
        let s: Self = std::fs::read_to_string(Self::path(data_dir)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        SETTINGS.set(Some(s.clone()));
        note_use(&models_dir(data_dir), serpents_core::service::get().id(), s.enabled.then(|| s.model_id()));
        s
    }

    pub fn save(&self, data_dir: &Path) {
        let before = SETTINGS.with_borrow(|s| s.as_ref().map(|s| (s.enabled, s.model_id())));
        SETTINGS.set(Some(self.clone()));
        if before != Some((self.enabled, self.model_id())) {
            refresh_buttons(self);
            note_use(&models_dir(data_dir), serpents_core::service::get().id(), self.enabled.then(|| self.model_id()));
        }
        let text = serde_json::to_string_pretty(self).unwrap_or_default();
        if let Err(e) = std::fs::create_dir_all(data_dir).and_then(|_| std::fs::write(Self::path(data_dir), text)) {
            log::warn!("cannot save the transcription settings: {e}");
        }
    }

    /// The model to use: the chosen one, else the suggested one.
    pub fn model_id(&self) -> &'static str {
        self.model.as_deref().and_then(model).map_or_else(|| default_model_for(&desktop_language()), |m| m.id)
    }

    pub fn model(&self) -> &'static Model {
        model(self.model_id()).unwrap_or(&MODELS[0])
    }
}

/// Where the models are: `$XDG_DATA_HOME/speech-models` for all
/// apps with this UI, as they are large. A profile of its own (`<APP>_DATA_DIR`)
/// keeps them to itself.
fn models_dir(data_dir: &Path) -> PathBuf {
    static SHARED: OnceLock<Option<PathBuf>> = OnceLock::new();
    let shared = SHARED.get_or_init(|| {
        let id = serpents_core::service::get().id().to_uppercase();
        if std::env::var_os(format!("{id}_DATA_DIR")).is_some() {
            return None;
        }
        // In a Flatpak, XDG_DATA_HOME is the app's own; this folder is let in
        // from outside (`--filesystem=xdg-data/speech-models:create`).
        // Without it, they would be gone when the app ends: then in its own folder.
        if ashpd::is_sandboxed() {
            let info = std::fs::read_to_string("/.flatpak-info").unwrap_or_default();
            let base = std::env::var_os("HOST_XDG_DATA_HOME").map(PathBuf::from).unwrap_or_else(|| glib::home_dir().join(".local/share"));
            return lets_models_in(&info).then(|| base.join("speech-models"));
        }
        Some(glib::user_data_dir().join("speech-models"))
    });
    shared.clone().unwrap_or_else(|| data_dir.join("speech-models"))
}

/// Whether a Flatpak with this `/.flatpak-info` may write to the shared folder.
fn lets_models_in(info: &str) -> bool {
    info.lines()
        .filter_map(|l| l.strip_prefix("filesystems="))
        .flat_map(|l| l.split(';'))
        .any(|f| matches!(f, "xdg-data/speech-models:create" | "xdg-data/speech-models" | "xdg-data/speech-models:rw"))
}

/// Notes which model this app (`id`) uses, if any: another one must not remove it.
fn note_use(models: &Path, id: &str, model: Option<&str>) {
    let note = models.join("used-by").join(id);
    let known = std::fs::read_to_string(&note).ok();
    if known.as_deref() == model {
        return;
    }
    let result = match model {
        Some(model) => std::fs::create_dir_all(models.join("used-by")).and_then(|()| std::fs::write(&note, model)),
        None => std::fs::remove_file(&note),
    };
    if let Err(e) = result {
        log::warn!("cannot note the model in use: {e}");
    }
}

/// The models that other apps than `id` use.
fn used_by_others(models: &Path, id: &str) -> Vec<String> {
    let Ok(notes) = std::fs::read_dir(models.join("used-by")) else { return vec![] };
    notes.flatten().filter(|n| n.file_name() != id).filter_map(|n| std::fs::read_to_string(n.path()).ok()).collect()
}

fn others_use(data_dir: &Path) -> Vec<String> {
    used_by_others(&models_dir(data_dir), serpents_core::service::get().id())
}

/// Where the app's first version kept Whisper models: removed with the others.
fn old_models_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("whisper")
}

pub fn model_path(data_dir: &Path, m: &Model) -> PathBuf {
    models_dir(data_dir).join(format!("{}.bin", m.id))
}

pub fn is_downloaded(data_dir: &Path, m: &Model) -> bool {
    model_path(data_dir, m).is_file()
}

/// Bytes in a file, or in all files under a directory.
fn size_on_disk(path: &Path) -> u64 {
    match std::fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => std::fs::read_dir(path).map_or(0, |entries| entries.flatten().map(|e| size_on_disk(&e.path())).sum()),
        Ok(m) => m.len(),
        Err(_) => 0,
    }
}

fn delete_path(path: &Path) {
    let result = if path.is_dir() { std::fs::remove_dir_all(path) } else { std::fs::remove_file(path) };
    if let Err(e) = result
        && e.kind() != std::io::ErrorKind::NotFound
    {
        log::warn!("cannot delete {}: {e}", path.display());
    }
}

/// The model to transcribe with: the chosen one, if transcription is on and
/// the model is downloaded.
fn usable_model(data_dir: &Path) -> Option<PathBuf> {
    let settings = Settings::load(data_dir);
    let m = settings.model();
    (settings.enabled && is_downloaded(data_dir, m)).then(|| model_path(data_dir, m))
}

pub fn has_model(data_dir: &Path) -> bool {
    usable_model(data_dir).is_some()
}

// ------------------------------------------------------------ transcripts

/// A voice note's transcript, and the model that made it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Transcript {
    pub text: String,
    /// A [`Model::id`]; `None` for transcripts kept before the app noted it.
    pub model: Option<String>,
}

/// A file name for a message's transcript (without extension): the chat and
/// message id, with anything but letters, digits, '.', '-' and '@' replaced.
fn transcript_file(data_dir: &Path, key: &serpents_core::MsgKey) -> PathBuf {
    let clean = |s: &str| s.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '@') { c } else { '_' }).collect::<String>();
    data_dir.join("transcripts").join(format!("{}_{}", clean(&key.chat), clean(&key.id)))
}

/// The transcript of a voice note, if it was transcribed before (`.json`;
/// `.txt` holds the text alone, from before the model was noted).
pub fn cached(data_dir: &Path, key: &serpents_core::MsgKey) -> Option<Transcript> {
    let file = transcript_file(data_dir, key);
    if let Ok(json) = std::fs::read_to_string(file.with_extension("json")) {
        return serde_json::from_str(&json).ok();
    }
    std::fs::read_to_string(file.with_extension("txt")).ok().map(|text| Transcript { text, model: None })
}

fn keep(data_dir: &Path, key: &serpents_core::MsgKey, transcript: &Transcript) {
    let file = transcript_file(data_dir, key);
    let json = serde_json::to_string(transcript).unwrap_or_default();
    match file.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|_| std::fs::write(file.with_extension("json"), json)) {
        Ok(()) => _ = std::fs::remove_file(file.with_extension("txt")),
        Err(e) => log::warn!("cannot keep the transcript: {e}"),
    }
}

#[derive(Debug)]
pub enum Error {
    /// No model downloaded (or the chosen one was deleted).
    NoModel,
    /// The model there is broken.
    Model(String),
    /// The voice note cannot be read.
    Audio(String),
    Failed(String),
}

/// Transcribes `audio` (any format GStreamer reads) with the chosen model and
/// keeps the result for `key`, replacing an earlier transcript. One voice note
/// at a time; others wait.
pub async fn transcribe(data_dir: &Path, key: &serpents_core::MsgKey, audio: PathBuf) -> Result<Transcript, Error> {
    let path = usable_model(data_dir).ok_or(Error::NoModel)?;
    let settings = Settings::load(data_dir);
    let (language, model) = (settings.language.clone(), settings.model_id());
    let (reply, answer) = async_channel::bounded(1);
    worker().send(Job { audio, model: path, language, reply }).map_err(|_| Error::Failed("the transcription thread stopped".into()))?;
    let text = answer.recv().await.map_err(|_| Error::Failed("the transcription thread stopped".into()))??;
    let transcript = Transcript { text, model: Some(model.to_string()) };
    keep(data_dir, key, &transcript);
    Ok(transcript)
}

// ----------------------------------------------------------------- worker

struct Job {
    audio: PathBuf,
    model: PathBuf,
    language: Option<String>,
    reply: async_channel::Sender<Result<String, Error>>,
}

fn worker() -> &'static mpsc::Sender<Job> {
    static WORKER: OnceLock<mpsc::Sender<Job>> = OnceLock::new();
    WORKER.get_or_init(|| {
        let (tx, rx) = mpsc::channel();
        let spawned = std::thread::Builder::new().name("kit-transcribe".into()).spawn(move || run(rx));
        if let Err(e) = spawned {
            log::warn!("cannot start the transcription thread: {e}");
        }
        tx
    })
}

type SpeechModel = Box<dyn transcribe_rs::SpeechModel + Send>;

fn load(path: &Path) -> Result<SpeechModel, String> {
    Ok(Box::new(Whisper(transcribe_rs::whisper_cpp::WhisperEngine::load(path).map_err(|e| e.to_string())?)))
}

/// transcribe-rs's Whisper engine on as many threads as the processor has
/// cores (up to 8; its generic interface leaves whisper.cpp at 4).
struct Whisper(transcribe_rs::whisper_cpp::WhisperEngine);

impl transcribe_rs::SpeechModel for Whisper {
    fn capabilities(&self) -> transcribe_rs::ModelCapabilities {
        self.0.capabilities()
    }

    fn transcribe_raw(
        &mut self,
        samples: &[f32],
        options: &transcribe_rs::TranscribeOptions,
    ) -> Result<transcribe_rs::TranscriptionResult, transcribe_rs::TranscribeError> {
        let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).min(8);
        let params = transcribe_rs::whisper_cpp::WhisperInferenceParams {
            language: options.language.clone(),
            translate: options.translate,
            n_threads: threads as i32,
            ..Default::default()
        };
        self.0.transcribe_with(samples, &params)
    }
}

/// The transcription thread: keeps the model loaded between voice notes and
/// frees it when idle.
fn run(jobs: mpsc::Receiver<Job>) {
    let mut loaded: Option<(PathBuf, SpeechModel)> = None;
    loop {
        let job = match jobs.recv_timeout(IDLE_UNLOAD) {
            Ok(job) => job,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if loaded.take().is_some() {
                    log::info!("transcription: model unloaded after being idle");
                }
                continue;
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        };
        if loaded.as_ref().is_none_or(|(path, _)| *path != job.model) {
            loaded = None;
            let started = std::time::Instant::now();
            match load(&job.model) {
                Ok(m) => {
                    log::info!("transcription: loaded {} in {:?}", job.model.display(), started.elapsed());
                    loaded = Some((job.model.clone(), m));
                }
                Err(e) => {
                    let _ = job.reply.send_blocking(Err(Error::Model(e)));
                    continue;
                }
            }
        }
        let Some((_, model)) = &mut loaded else { continue };
        let started = std::time::Instant::now();
        let result = decode(&job.audio)
            .map_err(Error::Audio)
            .and_then(|samples| recognise(model.as_mut(), &samples, job.language.as_deref()).map_err(Error::Failed));
        log::info!("transcription: {} done in {:?}", job.audio.display(), started.elapsed());
        let _ = job.reply.send_blocking(result);
    }
}

/// Runs a model over 16 kHz mono samples, in pieces of about 30 s cut where
/// it is quiet (Whisper hears 30 s at a time).
fn recognise(model: &mut dyn transcribe_rs::SpeechModel, samples: &[f32], language: Option<&str>) -> Result<String, String> {
    use transcribe_rs::transcriber::{EnergyAdaptiveChunked, EnergyAdaptiveConfig, Transcriber};
    if samples.is_empty() {
        return Ok(String::new());
    }
    // `None`: Whisper detects the language.
    let options = transcribe_rs::TranscribeOptions { language: language.map(str::to_string), ..Default::default() };
    let mut chunked = EnergyAdaptiveChunked::new(EnergyAdaptiveConfig::default(), options);
    let result = chunked.transcribe(model, samples).map_err(|e| e.to_string())?;
    Ok(result.text.split_whitespace().collect::<Vec<_>>().join(" "))
}

/// Decodes an audio file to what Whisper takes: 16 kHz, mono, 32-bit float.
fn decode(path: &Path) -> Result<Vec<f32>, String> {
    let pipeline = gst::parse::launch(
        "filesrc name=src ! decodebin ! audioconvert ! audioresample ! audio/x-raw,format=F32LE,rate=16000,channels=1,layout=interleaved ! appsink name=out sync=false",
    )
    .map_err(|e| e.to_string())?
    .downcast::<gst::Pipeline>()
    .map_err(|_| "not a pipeline")?;
    let source = pipeline.by_name("src").ok_or("no source")?;
    source.set_property("location", path.to_string_lossy().as_ref());
    let sink = pipeline.by_name("out").and_then(|e| e.downcast::<gst_app::AppSink>().ok()).ok_or("no sink")?;
    let bus = pipeline.bus().ok_or("no bus")?;
    pipeline.set_state(gst::State::Playing).map_err(|e| e.to_string())?;
    let mut samples = Vec::new();
    let result = loop {
        if let Some(sample) = sink.try_pull_sample(gst::ClockTime::from_mseconds(200)) {
            if let Some(buffer) = sample.buffer()
                && let Ok(map) = buffer.map_readable()
            {
                samples.extend(map.as_slice().as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)));
            }
            continue;
        }
        if sink.is_eos() {
            break Ok(());
        }
        if let Some(msg) = bus.pop_filtered(&[gst::MessageType::Error])
            && let gst::MessageView::Error(e) = msg.view()
        {
            break Err(e.error().to_string());
        }
    };
    let _ = pipeline.set_state(gst::State::Null);
    result.map(|()| samples)
}

// -------------------------------------------------------------- downloads

/// Why a model was not downloaded; the texts are for the log.
#[derive(Clone, Debug, PartialEq)]
pub enum DownloadError {
    /// By the user.
    Cancelled,
    /// Hugging Face cannot be reached, or the connection broke off.
    Network(String),
    /// Hugging Face answered with something else than the model.
    Server(String),
    /// It could not be kept.
    Disk(String),
}

impl DownloadError {
    fn message(&self) -> String {
        match self {
            Self::Cancelled => String::new(),
            Self::Network(_) => fl!("transcription-no-connection"),
            Self::Server(_) => fl!("transcription-bad-download"),
            Self::Disk(_) => fl!("transcription-not-saved"),
        }
    }
}

impl From<ureq::Error> for DownloadError {
    fn from(e: ureq::Error) -> Self {
        match e {
            ureq::Error::StatusCode(_) => Self::Server(e.to_string()),
            e => Self::Network(e.to_string()),
        }
    }
}

/// Files on this computer.
impl From<std::io::Error> for DownloadError {
    fn from(e: std::io::Error) -> Self {
        Self::Disk(e.to_string())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum DownloadState {
    /// Share done, 0–1 (0 until the size is known).
    Running(f64),
    Done,
    Failed(DownloadError),
}

/// A model download in progress (or just ended), shared with the settings.
pub struct Download {
    pub state: RefCell<DownloadState>,
    cancel: Arc<AtomicBool>,
}

impl Download {
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

thread_local! {
    static DOWNLOADS: RefCell<HashMap<&'static str, Rc<Download>>> = RefCell::default();
}

/// The download of model `id`, if one ran since the app started.
pub fn download_of(id: &str) -> Option<Rc<Download>> {
    DOWNLOADS.with_borrow(|d| d.get(id).cloned())
}

/// Starts downloading model `id` (or returns the running download). When it
/// is done and no model is chosen yet, it becomes the chosen one.
pub fn download(data_dir: &Path, model: &'static Model) -> Rc<Download> {
    if let Some(d) = download_of(model.id)
        && matches!(*d.state.borrow(), DownloadState::Running(_))
    {
        return d;
    }
    let cancel = Arc::new(AtomicBool::new(false));
    let d = Rc::new(Download { state: RefCell::new(DownloadState::Running(0.0)), cancel: cancel.clone() });
    DOWNLOADS.with_borrow_mut(|all| all.insert(model.id, d.clone()));
    let (tx, rx) = async_channel::unbounded::<DownloadState>();
    let target = model_path(data_dir, model);
    std::thread::Builder::new()
        .name("kit-model-download".into())
        .spawn(move || {
            let result = fetch(model, &target, &cancel, |share| {
                let _ = tx.send_blocking(DownloadState::Running(share));
            });
            let _ = tx.send_blocking(match result {
                Ok(()) => DownloadState::Done,
                Err(e) => DownloadState::Failed(e),
            });
        })
        .ok();
    let (weak, data_dir, id) = (Rc::downgrade(&d), data_dir.to_path_buf(), model.id);
    glib::spawn_future_local(async move {
        while let Ok(state) = rx.recv().await {
            let done = state == DownloadState::Done;
            if let DownloadState::Failed(e) = &state {
                log::warn!("downloading the {id} model failed: {e:?}");
            }
            if let Some(d) = weak.upgrade() {
                d.state.replace(state);
            }
            if done {
                UPDATES.with_borrow_mut(|u| u.insert(id, UpdateCheck::UpToDate));
            }
            // The model in use now: others only take up space.
            if done && Settings::load(&data_dir).model_id() == id {
                remove_models_except(&data_dir, Some(id));
            }
        }
    });
    d
}

/// The version a downloaded model is, kept next to it.
fn version_path(data_dir: &Path, m: &Model) -> PathBuf {
    models_dir(data_dir).join(format!("{}.json", m.id))
}

pub fn installed_version(data_dir: &Path, m: &Model) -> Option<Version> {
    serde_json::from_str(&std::fs::read_to_string(version_path(data_dir, m)).ok()?).ok()
}

/// SHA-256 of a file, as lowercase hex.
fn sha256_of(path: &Path) -> std::io::Result<String> {
    use sha2::Digest;
    let mut file = std::fs::File::open(path)?;
    let (mut hash, mut buf) = (sha2::Sha256::new(), vec![0u8; 1 << 20]);
    loop {
        match file.read(&mut buf)? {
            0 => break,
            n => hash.update(&buf[..n]),
        }
    }
    Ok(hex(&hash.finalize()))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Whether a newer version of a downloaded model exists (checked once per
/// model while the app runs, when its settings are shown).
#[derive(Debug, Clone, PartialEq)]
enum UpdateCheck {
    Checking,
    UpToDate,
    Available,
    Failed(DownloadError),
}

thread_local! {
    static UPDATES: RefCell<HashMap<&'static str, UpdateCheck>> = RefCell::default();
}

fn update_check(id: &str) -> Option<UpdateCheck> {
    UPDATES.with_borrow(|u| u.get(id).cloned())
}

/// Looks for a newer version of the downloaded model `m`, unless that was
/// done since the app started. A model downloaded before the app noted versions is
/// identified by its checksum.
fn check_for_update(data_dir: &Path, m: &'static Model) {
    if update_check(m.id).is_some() || !is_downloaded(data_dir, m) {
        return;
    }
    UPDATES.with_borrow_mut(|u| u.insert(m.id, UpdateCheck::Checking));
    let (path, version_file, installed) = (model_path(data_dir, m), version_path(data_dir, m), installed_version(data_dir, m));
    let (tx, rx) = async_channel::bounded::<UpdateCheck>(1);
    std::thread::Builder::new()
        .name("kit-model-update".into())
        .spawn(move || {
            let result = (|| {
                let installed = match installed {
                    Some(v) => v,
                    None => {
                        let v = Version { sha256: sha256_of(&path)?, size: size_on_disk(&path), revision: String::new() };
                        let _ = std::fs::write(&version_file, serde_json::to_string(&v).unwrap_or_default());
                        v
                    }
                };
                let latest = latest(m.file)?;
                Ok::<_, DownloadError>(if latest.sha256 == installed.sha256 { UpdateCheck::UpToDate } else { UpdateCheck::Available })
            })();
            let _ = tx.send_blocking(result.unwrap_or_else(UpdateCheck::Failed));
        })
        .ok();
    let id = m.id;
    glib::spawn_future_local(async move {
        if let Ok(state) = rx.recv().await {
            if let UpdateCheck::Failed(e) = &state {
                log::info!("cannot check the {id} model for updates: {e:?}");
            }
            UPDATES.with_borrow_mut(|u| u.insert(id, state));
        }
    });
}

/// Deletes downloaded models (all, or all but `keep`) that no other app uses, and
/// cancels their downloads.
pub fn remove_models_except(data_dir: &Path, keep: Option<&str>) {
    let others = others_use(data_dir);
    for m in &MODELS {
        if Some(m.id) == keep {
            continue;
        }
        if let Some(d) = download_of(m.id) {
            d.cancel();
        }
        if others.iter().any(|o| o == m.id) {
            continue;
        }
        delete_path(&model_path(data_dir, m));
        delete_path(&version_path(data_dir, m));
    }
    delete_path(&old_models_dir(data_dir));
}

/// Bytes taken by downloaded models, but for `except` and those of other apps.
fn downloaded_bytes(data_dir: &Path, except: Option<&str>) -> u64 {
    let others = others_use(data_dir);
    let models: u64 = MODELS.iter().filter(|m| Some(m.id) != except && !others.iter().any(|o| o == m.id)).map(|m| size_on_disk(&model_path(data_dir, m))).sum();
    models + size_on_disk(&old_models_dir(data_dir))
}

/// Downloads the latest version of `model` to `target`: asks the repository
/// for it, downloads that revision's file under another name first, checks it
/// against the published SHA-256 and size, and notes the version next to it.
/// A model downloaded before stays usable until the new one replaces it.
fn fetch(model: &Model, target: &Path, cancel: &AtomicBool, progress: impl Fn(f64)) -> Result<(), DownloadError> {
    use sha2::Digest;
    let dir = target.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    let version = latest(model.file)?;
    // Another app may be downloading the same one.
    let part = dir.join(format!("{}.{}.part", model.file, serpents_core::service::get().id()));
    let response = ureq::get(&format!("{REPO_FILES}/{}/{}", version.revision, model.file)).call()?;
    let mut body = response.into_body().into_reader();
    let mut file = std::fs::File::create(&part)?;
    let mut hash = sha2::Sha256::new();
    // whisper.cpp models start with "ggml", little-endian.
    let magic: &[u8] = b"lmgg";
    let (mut done, mut buf, mut first) = (0u64, vec![0u8; 256 * 1024], true);
    let outcome = loop {
        if cancel.load(Ordering::Relaxed) {
            break Err(DownloadError::Cancelled);
        }
        let n = match body.read(&mut buf) {
            Ok(0) => break Ok(()),
            Ok(n) => n,
            Err(e) => break Err(DownloadError::Network(e.to_string())),
        };
        if first {
            first = false;
            if !buf[..n].starts_with(magic) {
                break Err(DownloadError::Server("this is not a speech model".into()));
            }
        }
        hash.update(&buf[..n]);
        if let Err(e) = file.write_all(&buf[..n]) {
            break Err(e.into());
        }
        done += n as u64;
        progress(done as f64 / version.size.max(1) as f64);
    };
    let outcome = outcome
        .and_then(|()| {
            if done == version.size {
                file.sync_all().map_err(DownloadError::from)
            } else {
                Err(DownloadError::Network(format!("the download stopped after {done} of {} bytes", version.size)))
            }
        })
        .and_then(|()| if hex(&hash.finalize()) == version.sha256 { Ok(()) } else { Err(DownloadError::Server("wrong checksum".into())) });
    drop(file);
    let outcome = outcome.and_then(|()| Ok(std::fs::rename(&part, target)?)).and_then(|()| {
        let note = target.with_extension("json");
        Ok(std::fs::write(note, serde_json::to_string(&version).unwrap_or_default())?)
    });
    let _ = std::fs::remove_file(&part);
    outcome
}

// --------------------------------------------------------------- settings

/// The settings page: transcription on or off (off at first), the model
/// (suggested by the desktop's language, downloaded with a button)
/// and the language voice notes are in.
pub fn settings_page(ui: &Rc<Ui>) -> adw::PreferencesPage {
    let data_dir = ui.backend.config().data_dir.clone();
    let page = adw::PreferencesPage::builder()
        .title(fl!("transcription"))
        .icon_name("microphone-sensitivity-high-symbolic")
        .name("transcription")
        .build();
    let group = adw::PreferencesGroup::builder().title(fl!("transcription-models")).description(fl!("transcription-models-description")).build();
    let settings = Settings::load(&data_dir);

    let switch = adw::SwitchRow::builder().title(fl!("transcription-enable")).subtitle(fl!("transcription-enable-subtitle")).active(settings.enabled).build();
    group.add(&switch);

    // The model, with the one suggested for the desktop's language marked.
    let suggested = default_model_for(&desktop_language());
    let names = gtk::StringList::new(&[]);
    for m in &MODELS {
        let mut name = fl!("transcription-model-size", name = m.name, size = size_label(m.size_mb), note = model_note(m.id));
        if m.id == suggested {
            name = fl!("transcription-model-suggested", model = name);
        }
        names.append(&name);
    }
    let model_row = adw::ComboRow::builder().title(fl!("transcription-model")).model(&names).build();
    model_row.set_selected(MODELS.iter().position(|m| m.id == settings.model_id()).unwrap_or(0) as u32);
    group.add(&model_row);

    // Whether the model is here, its download, or why that failed.
    let status = adw::ActionRow::builder().title(fl!("transcription-model-status")).build();
    let bar = gtk::ProgressBar::builder().valign(gtk::Align::Center).width_request(140).build();
    let stop = gtk::Button::builder().icon_name("process-stop-symbolic").tooltip_text(fl!("cancel")).valign(gtk::Align::Center).build();
    stop.add_css_class("flat");
    let retry = gtk::Button::builder().label(fl!("download")).valign(gtk::Align::Center).build();
    retry.add_css_class("suggested-action");
    let delete = gtk::Button::builder().icon_name("user-trash-symbolic").tooltip_text(fl!("transcription-delete-model")).valign(gtk::Align::Center).build();
    delete.add_css_class("flat");
    let update = gtk::Button::builder().label(fl!("transcription-update")).valign(gtk::Align::Center).build();
    update.add_css_class("suggested-action");
    for w in [bar.upcast_ref::<gtk::Widget>(), stop.upcast_ref(), retry.upcast_ref(), update.upcast_ref(), delete.upcast_ref()] {
        status.add_suffix(w);
    }
    group.add(&status);

    let options = gtk::StringList::new(&[]);
    let mut codes: Vec<Option<&'static str>> = vec![None];
    options.append(&fl!("transcription-language-automatic"));
    let mut languages: Vec<(&'static str, String)> = (0..=whisper_rs::get_lang_max_id())
        .filter_map(|id| Some((whisper_rs::get_lang_str(id)?, whisper_rs::get_lang_str_full(id)?)))
        .map(|(code, name)| (code, capitalise(name)))
        .collect();
    languages.sort_by(|a, b| a.1.cmp(&b.1));
    for (code, name) in &languages {
        options.append(name);
        codes.push(Some(code));
    }
    let language = adw::ComboRow::builder().title(fl!("transcription-language")).subtitle(fl!("transcription-language-subtitle")).model(&options).build();
    language.set_selected(codes.iter().position(|c| c.map(str::to_string) == settings.language).unwrap_or(0) as u32);
    group.add(&language);
    page.add(&group);

    // Models on disk that are not in use (all of them while transcription is
    // off), to remove.
    let leftovers = adw::PreferencesGroup::new();
    // Titled with the size by `refresh` below.
    let remove = adw::ButtonRow::builder().start_icon_name("user-trash-symbolic").build();
    remove.add_css_class("destructive-action");
    leftovers.add(&remove);
    page.add(&leftovers);

    let refresh = glib::clone!(
        #[strong] data_dir,
        #[weak] model_row,
        #[weak] status,
        #[weak] bar,
        #[weak] stop,
        #[weak] retry,
        #[weak] update,
        #[weak] delete,
        #[weak] language,
        #[weak] leftovers,
        #[weak] remove,
        move || {
            let settings = Settings::load(&data_dir);
            let m = settings.model();
            for w in [model_row.upcast_ref::<gtk::Widget>(), status.upcast_ref(), language.upcast_ref()] {
                w.set_visible(settings.enabled);
            }
            let id = m.id;
            let in_use = if settings.enabled { Some(id) } else { None };
            let unused = downloaded_bytes(&data_dir, in_use);
            leftovers.set_visible(unused > 0);
            let size = size_label(unused.div_ceil(1_000_000) as u32);
            remove.set_title(&if settings.enabled {
                fl!("transcription-remove-other-models", size = size)
            } else {
                fl!("transcription-remove-models", size = size)
            });
            let have = is_downloaded(&data_dir, m);
            if settings.enabled && have {
                check_for_update(&data_dir, m);
            }
            let state = download_of(id).map(|d| d.state.borrow().clone());
            let check = update_check(id);
            let (text, share, failed, newer) = match state {
                // A download (or an update over the model there).
                Some(DownloadState::Running(share)) => (fl!("transcription-model-downloading"), Some(share), false, false),
                Some(DownloadState::Failed(e)) if e != DownloadError::Cancelled && !have => (e.message(), None, true, false),
                Some(DownloadState::Failed(e)) if e != DownloadError::Cancelled => (e.message(), None, false, true),
                _ if !have => (fl!("transcription-model-missing"), None, true, false),
                _ => match check {
                    Some(UpdateCheck::Available) => (fl!("transcription-update-available"), None, false, true),
                    Some(UpdateCheck::Checking) => (fl!("transcription-update-checking"), None, false, false),
                    Some(UpdateCheck::UpToDate) => (fl!("transcription-model-latest"), None, false, false),
                    _ => (fl!("transcription-model-ready"), None, false, false),
                },
            };
            status.set_subtitle(&text);
            bar.set_visible(share.is_some());
            stop.set_visible(share.is_some());
            retry.set_visible(failed);
            update.set_visible(newer);
            delete.set_visible(have && share.is_none());
            if let Some(share) = share {
                if share > 0.0 {
                    bar.set_fraction(share);
                } else {
                    bar.pulse();
                }
            }
        }
    );
    refresh();

    // Turning transcription on downloads nothing by itself: a model is large,
    // and another one may be wanted. Off stops a download.
    switch.connect_active_notify(glib::clone!(
        #[strong] data_dir,
        move |row| {
            let mut settings = Settings::load(&data_dir);
            settings.enabled = row.is_active();
            settings.save(&data_dir);
            if !settings.enabled {
                for m in &MODELS {
                    if let Some(d) = download_of(m.id) {
                        d.cancel();
                    }
                }
            }
        }
    ));
    model_row.connect_selected_notify(glib::clone!(
        #[strong] data_dir,
        move |row| {
            let Some(m) = MODELS.get(row.selected() as usize) else { return };
            let mut settings = Settings::load(&data_dir);
            if settings.model_id() == m.id {
                return;
            }
            let had_one = has_model(&data_dir);
            settings.model = Some(m.id.to_string());
            settings.save(&data_dir);
            // The previous model stays usable until this one is here.
            for other in MODELS.iter().filter(|o| o.id != m.id) {
                if let Some(d) = download_of(other.id) {
                    d.cancel();
                }
            }
            // The first one waits for the button, so that the choice comes first.
            if had_one && !is_downloaded(&data_dir, m) {
                download(&data_dir, m);
            } else if is_downloaded(&data_dir, m) {
                remove_models_except(&data_dir, Some(m.id));
            }
        }
    ));
    update.connect_clicked(glib::clone!(
        #[strong] data_dir,
        move |_| {
            download(&data_dir, Settings::load(&data_dir).model());
        }
    ));
    retry.connect_clicked(glib::clone!(
        #[strong] data_dir,
        move |_| {
            download(&data_dir, Settings::load(&data_dir).model());
        }
    ));
    stop.connect_clicked(move |_| {
        for m in &MODELS {
            if let Some(d) = download_of(m.id) {
                d.cancel();
            }
        }
    });
    remove.connect_activated(glib::clone!(
        #[strong] data_dir,
        move |_| {
            let settings = Settings::load(&data_dir);
            remove_models_except(&data_dir, settings.enabled.then(|| settings.model_id()));
        }
    ));
    // The model in use: transcription stays on and offers to download it again.
    delete.connect_clicked(glib::clone!(
        #[strong] data_dir,
        #[strong] ui,
        move |_| {
            glib::spawn_future_local(glib::clone!(
                #[strong] data_dir,
                #[strong] ui,
                async move {
                    let m = Settings::load(&data_dir).model();
                    if others_use(&data_dir).iter().any(|o| o == m.id)
                        && !crate::dialogs::confirm(&ui, &fl!("transcription-delete-shared"), &fl!("transcription-delete-shared-body"), &fl!("delete")).await
                    {
                        return;
                    }
                    delete_path(&model_path(&data_dir, m));
                    delete_path(&version_path(&data_dir, m));
                    UPDATES.with_borrow_mut(|u| u.remove(m.id));
                }
            ));
        }
    ));
    language.connect_selected_notify(glib::clone!(
        #[strong] data_dir,
        move |row| {
            let mut settings = Settings::load(&data_dir);
            settings.language = codes.get(row.selected() as usize).copied().flatten().map(str::to_string);
            settings.save(&data_dir);
        }
    ));

    // Download progress and finished downloads, while the page is open.
    let weak = page.downgrade();
    glib::timeout_add_local(Duration::from_millis(250), move || {
        if weak.upgrade().is_none() {
            return glib::ControlFlow::Break;
        }
        refresh();
        glib::ControlFlow::Continue
    });
    page
}

/// "148 MB", "1.5 GB".
fn size_label(mb: u32) -> String {
    if mb >= 1000 { format!("{:.1} GB", f64::from(mb) / 1000.0) } else { format!("{mb} MB") }
}

fn model_note(id: &str) -> String {
    match id {
        "whisper-tiny" => fl!("transcription-note-whisper-tiny"),
        "whisper-base" => fl!("transcription-note-whisper-base"),
        "whisper-small" => fl!("transcription-note-whisper-small"),
        "whisper-medium" => fl!("transcription-note-whisper-medium"),
        "whisper-turbo" => fl!("transcription-note-whisper-turbo"),
        _ => fl!("transcription-note-whisper-large"),
    }
}

fn capitalise(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

// ------------------------------------------------------------------ chats

/// A voice note on screen: its Transcribe button and transcript label, and
/// which model made the transcript shown.
struct Note {
    button: glib::WeakRef<gtk::Button>,
    label: glib::WeakRef<gtk::Label>,
    /// `None`: not transcribed; `Some(None)`: by an unknown model.
    made_with: RefCell<Option<Option<String>>>,
}

thread_local! {
    /// The voice notes on screen: their buttons follow the settings.
    static NOTES: RefCell<Vec<Rc<Note>>> = RefCell::default();
}

/// What the button of a voice note offers: to transcribe it, to transcribe it
/// again because the model changed since, or nothing.
fn update_button(note: &Note, settings: &Settings) {
    let Some(button) = note.button.upgrade() else { return };
    let current = settings.model();
    match &*note.made_with.borrow() {
        None => {
            button.set_icon_name("text-x-generic-symbolic");
            button.set_tooltip_text(Some(&fl!("transcribe")));
            button.set_visible(settings.enabled);
        }
        Some(by) if by.as_deref() == Some(current.id) => button.set_visible(false),
        Some(_) => {
            button.set_icon_name("view-refresh-symbolic");
            button.set_tooltip_text(Some(&fl!("transcribe-again", model = current.name)));
            button.set_visible(settings.enabled);
        }
    }
}

/// Updates every voice note on screen after transcription was turned on or
/// off or the model changed.
fn refresh_buttons(settings: &Settings) {
    NOTES.with_borrow_mut(|all| {
        all.retain(|note| note.button.upgrade().is_some());
        for note in all.iter() {
            update_button(note, settings);
        }
    });
}

/// Under a voice note: its transcript, and a button (put in `buttons`) to
/// make one, or to make it again with a model chosen since.
pub fn attach(ui: &Rc<Ui>, m: &serpents_core::ChatMessage, buttons: &gtk::Box) -> gtk::Label {
    let data_dir = ui.backend.config().data_dir.clone();
    let text = gtk::Label::builder().wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).xalign(0.0).selectable(true).build();
    text.add_css_class("transcript");
    let known = cached(&data_dir, &m.key);
    show(&text, known.as_ref().map(|t| t.text.as_str()));
    let button = gtk::Button::new();
    button.add_css_class("flat");
    button.add_css_class("transcribe");
    buttons.append(&button);
    let note = Rc::new(Note { button: button.downgrade(), label: text.downgrade(), made_with: RefCell::new(known.map(|t| t.model)) });
    update_button(&note, &Settings::load(&data_dir));
    NOTES.with_borrow_mut(|all| all.push(note.clone()));
    button.connect_clicked(glib::clone!(
        #[strong] ui,
        #[strong(rename_to = key)] m.key,
        move |b| {
            if !has_model(&data_dir) {
                let toast = adw::Toast::builder().title(fl!("transcription-no-model")).button_label(fl!("settings")).build();
                toast.connect_button_clicked(glib::clone!(
                    #[strong] ui,
                    move |_| crate::prefs::show_page(&ui, "transcription")
                ));
                ui.toasts.add_toast(toast);
                return;
            }
            let face = b.child();
            b.set_sensitive(false);
            b.set_child(Some(&adw::Spinner::new()));
            glib::spawn_future_local(glib::clone!(
                #[strong] ui,
                #[strong] key,
                #[strong] note,
                #[strong] b,
                #[strong] data_dir,
                async move {
                    let audio = ui.backend.download_media(&key).await;
                    let result = match audio {
                        Ok(audio) => Ok(transcribe(&data_dir, &key, audio).await),
                        Err(e) => Err(e),
                    };
                    b.set_sensitive(true);
                    b.set_child(face.as_ref());
                    let result = match result {
                        Ok(result) => result,
                        Err(e) => return ui.error(&e),
                    };
                    match result {
                        Ok(t) => {
                            if let Some(label) = note.label.upgrade() {
                                show(&label, Some(&t.text));
                            }
                            note.made_with.replace(Some(t.model));
                            update_button(&note, &Settings::load(&data_dir));
                        }
                        Err(Error::NoModel) => ui.toast(fl!("transcription-no-model")),
                        Err(Error::Model(e)) => ui.fail(fl!("transcription-model-broken"), e),
                        Err(Error::Audio(e)) => ui.fail(fl!("transcription-unreadable"), format!("{}: {e}", key.id)),
                        Err(Error::Failed(e)) => ui.fail(fl!("transcription-failed", app = crate::app_name()), format!("{}: {e}", key.id)),
                    }
                }
            ));
        }
    ));
    text
}

fn show(label: &gtk::Label, text: Option<&str>) {
    match text {
        None => label.set_visible(false),
        Some(t) => {
            label.set_visible(true);
            if t.is_empty() {
                label.set_label(&fl!("transcription-empty"));
                label.add_css_class("dim-label");
            } else {
                label.set_label(t);
                label.remove_css_class("dim-label");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transcript_files_are_plain_names_per_message() {
        let key = serpents_core::MsgKey { chat: "100000000001@s.whatsapp.net".into(), id: "3EB0/AB..CD".into(), from_me: false, sender: None };
        let file = transcript_file(Path::new("/data"), &key);
        assert_eq!(file, Path::new("/data/transcripts/100000000001@s.whatsapp.net_3EB0_AB..CD"));
    }

    #[test]
    fn the_latest_version_is_read_from_the_repository() {
        // As Hugging Face answers (shortened).
        let answer = r#"{"sha": "5359861c", "siblings": [
            {"rfilename": "README.md", "size": 6000},
            {"rfilename": "ggml-small.bin", "size": 487601967,
             "lfs": {"sha256": "1be3a9b2", "size": 487601967, "pointerSize": 134}}]}"#;
        assert_eq!(
            latest_in(answer, "ggml-small.bin"),
            Ok(Version { sha256: "1be3a9b2".into(), size: 487601967, revision: "5359861c".into() })
        );
        assert!(latest_in(answer, "ggml-medium-q5_0.bin").unwrap_err().contains("no longer"));
        assert!(latest_in("{}", "ggml-small.bin").is_err());
        // Where each model is.
        for m in &MODELS {
            assert!(m.file.starts_with("ggml-") && m.file.ends_with(".bin"));
        }
    }

    #[test]
    fn transcripts_note_their_model_and_older_ones_still_load() {
        let dir = std::env::temp_dir().join(format!("kit-transcripts-{}", std::process::id()));
        let key = serpents_core::MsgKey { chat: "100000000001@s.whatsapp.net".into(), id: "3EB0AA".into(), from_me: false, sender: None };
        // Kept before the model was noted: text alone.
        let old = transcript_file(&dir, &key).with_extension("txt");
        std::fs::create_dir_all(old.parent().unwrap()).unwrap();
        std::fs::write(&old, "Hello").unwrap();
        assert_eq!(cached(&dir, &key), Some(Transcript { text: "Hello".into(), model: None }));
        // Made again: the model is noted and the old file goes.
        let new = Transcript { text: "Hello there".into(), model: Some("whisper-small".into()) };
        keep(&dir, &key, &new);
        assert_eq!(cached(&dir, &key), Some(new));
        assert!(!old.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_shared_folder_only_if_the_sandbox_lets_it_in() {
        assert!(lets_models_in("[Context]\nshared=network;\nfilesystems=xdg-data/speech-models:create;\n"));
        assert!(!lets_models_in("[Context]\nfilesystems=xdg-data/speech-models:ro;xdg-music;\n"));
        assert!(!lets_models_in("[Application]\nname=org.example.App\n"));
    }

    #[test]
    fn apps_know_which_models_others_use() {
        let dir = std::env::temp_dir().join(format!("kit-models-{}", std::process::id()));
        assert!(used_by_others(&dir, "one").is_empty());
        note_use(&dir, "one", Some("whisper-small"));
        note_use(&dir, "two", Some("whisper-large"));
        assert_eq!(used_by_others(&dir, "one"), ["whisper-large"]);
        note_use(&dir, "two", Some("whisper-tiny"));
        assert_eq!(used_by_others(&dir, "one"), ["whisper-tiny"]);
        // Turned off there.
        note_use(&dir, "two", None);
        note_use(&dir, "two", None);
        assert!(used_by_others(&dir, "one").is_empty());
        assert_eq!(used_by_others(&dir, "two"), ["whisper-small"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn settings_from_before_a_language_was_chosen_load() {
        let s: Settings = serde_json::from_str(r#"{ "model": "base" }"#).unwrap();
        assert_eq!(s, Settings { enabled: false, model: Some("base".into()), language: None });
        // Off unless turned on.
        assert!(!Settings::default().enabled);
    }

    #[test]
    fn the_suggested_model_follows_the_desktop_language() {
        assert_eq!(default_model_for("en"), "whisper-small");
        assert_eq!(default_model_for("de"), "whisper-turbo");
        assert_eq!(default_model_for("ja"), "whisper-turbo");
        for language in ["en", "de", "ja"] {
            assert!(model(default_model_for(language)).is_some());
        }
    }

    #[test]
    fn a_voice_note_decodes_to_16_khz_mono() {
        gst::init().unwrap();
        let dir = std::env::temp_dir().join(format!("kit-transcribe-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("note.ogg");
        // One second of a tone, as Opus in Ogg like WhatsApp's voice notes.
        let make = format!(
            "audiotestsrc num-buffers=50 samplesperbuffer=960 ! audio/x-raw,rate=48000,channels=1 ! opusenc ! oggmux ! filesink location={}",
            file.display()
        );
        let p = gst::parse::launch(&make).unwrap();
        p.set_state(gst::State::Playing).unwrap();
        let bus = p.bus().unwrap();
        bus.timed_pop_filtered(gst::ClockTime::from_seconds(10), &[gst::MessageType::Eos, gst::MessageType::Error]);
        p.set_state(gst::State::Null).unwrap();
        let samples = decode(&file).unwrap();
        std::fs::remove_dir_all(&dir).ok();
        // About a second at 16 kHz (Opus adds a little padding).
        assert!((15_000..17_500).contains(&samples.len()), "{} samples", samples.len());
        assert!(samples.iter().any(|s| s.abs() > 0.1));
        assert!(decode(Path::new("/nonexistent/note.ogg")).is_err());
    }

    /// With a real model and recordings (not run by default): set
    /// `KIT_SPEECH_MODEL` to a whisper.cpp model file and `KIT_SPEECH_AUDIO` to `file=expected words;...`; each file
    /// must be transcribed with them.
    #[test]
    #[ignore = "needs a downloaded model"]
    fn real_voice_notes_are_transcribed() {
        gst::init().unwrap();
        let path = PathBuf::from(std::env::var("KIT_SPEECH_MODEL").expect("KIT_SPEECH_MODEL"));
        let started = std::time::Instant::now();
        let mut model = load(&path).unwrap();
        println!("loaded in {:?}", started.elapsed());
        for case in std::env::var("KIT_SPEECH_AUDIO").expect("KIT_SPEECH_AUDIO").split(';') {
            let (file, words) = case.split_once('=').unwrap();
            let started = std::time::Instant::now();
            let text = recognise(model.as_mut(), &decode(Path::new(file)).unwrap(), None).unwrap();
            println!("{file} ({:?}): {text}", started.elapsed());
            let lower = text.to_lowercase();
            for word in words.split(',') {
                assert!(lower.contains(word), "{word:?} missing from {text:?}");
            }
        }
    }
}
