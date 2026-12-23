//! Recording and speech to text.
//!
//! One recording runs at a time. A thread owns the microphone, cuts the sound into
//! slices at pauses, and hands them to a task that turns each slice into text. The
//! windows hear about it through events: `speech-state`, `speech-level`,
//! `speech-chunk`, and `speech-done`.
//!
//! This file holds the settings and the recording that runs. The steps around it have
//! their own modules.

pub mod audio;
mod capture;
pub mod engine;
pub mod permission;
mod polish;
mod remote;
mod saved;

pub use capture::input_devices;
pub use polish::{polish, stored_level, Level, PolishContext};
pub use saved::transcribe_file;
#[cfg(test)]
use saved::wav_samples;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager};

use crate::error::AppError;
use crate::llm;
use crate::notes::Db;
use crate::state::AppState;

use audio::ChunkPlan;
use capture::{capture, Work};
use engine::Engine;
use remote::transcribe_remote;

pub const SPEECH_ENABLED: &str = "speech_enabled";
/// `local` for the built-in recognizer, `server` for an OpenAI-compatible speech server, `off` for sound only.
pub const SPEECH_SOURCE: &str = "speech_source";
pub const SPEECH_BASE_URL: &str = "speech_base_url";
pub const SPEECH_MODEL: &str = "speech_model";
pub const SPEECH_LANGUAGE: &str = "speech_language";
/// The built-in model in use: `parakeet` or `canary`.
pub const SPEECH_LOCAL_MODEL: &str = "speech_local_model";
pub const SPEECH_DEVICE: &str = "speech_device";
pub const SPEECH_KEEP_AUDIO: &str = "speech_keep_audio";
pub const SPEECH_POLISH: &str = "speech_polish";
/// Improvement level for live dictation, 1 to 4.
pub const SPEECH_POLISH_LEVEL: &str = "speech_polish_level";
/// The model is dropped this long after the last recording, to give its memory back.
const ENGINE_IDLE: Duration = Duration::from_secs(90);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Purpose {
    /// Dictation into a memo. The sound can be kept as an attachment.
    Memo,
    /// A spoken prompt for the model. The sound is never kept.
    Prompt,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Local,
    Server,
    Off,
}

impl Source {
    pub fn parse(value: Option<&str>) -> Self {
        match value {
            Some("server") => Self::Server,
            Some("off") => Self::Off,
            _ => Self::Local,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Server => "server",
            Self::Off => "off",
        }
    }
}

/// Where a recording's text comes from, read from settings when it starts.
#[derive(Debug, Clone)]
pub struct Recognizer {
    pub source: Source,
    pub base: String,
    pub key: Option<String>,
    pub model: String,
    pub language: String,
    /// The built-in model, for the `local` source.
    pub local_model: engine::ModelId,
}

impl Recognizer {
    /// Whether the `server` source is set up well enough to send it sound.
    pub fn check_server(&self) -> Result<(), AppError> {
        if self.base.is_empty() {
            return Err(AppError::Message("speech server URL is not set".into()));
        }
        if self.model.is_empty() {
            return Err(AppError::Message("speech model is not set".into()));
        }
        llm::check_key_transport(&self.base, self.key.as_deref())
    }

    /// What a recording needs before the microphone opens. `local` tells whether the built-in
    /// recognizer can run here, and whether its model is installed.
    pub fn check_start(
        &self,
        db: &Db,
        purpose: Purpose,
        memo: Memo<'_>,
        keep_audio: bool,
        local: impl FnOnce() -> Result<(bool, bool), AppError>,
    ) -> Result<(), AppError> {
        let problem = match self.source {
            Source::Local => match local()? {
                (false, _) => {
                    "the built-in recognizer is not available on this computer; use a speech server"
                }
                (true, false) => "download the chosen speech model in Settings first",
                (true, true) => return Ok(()),
            },
            Source::Server => {
                self.check_server()?;
                // An offline-only memo is not spoken to another computer. A spoken prompt is not memo text.
                if purpose == Purpose::Memo {
                    llm::check_offline_private_speech(db, &self.base, memo.note_id, memo.shown)?;
                }
                return Ok(());
            }
            Source::Off if purpose == Purpose::Prompt => {
                "speech to text is turned off, so a prompt cannot be spoken"
            }
            Source::Off if !keep_audio => "turn on speech to text or keeping the recording first",
            Source::Off => return Ok(()),
        };
        Err(AppError::Message(problem.into()))
    }
}

/// The speech server falls back to the model server when it has no address of its own.
pub fn server_base(db: &Db) -> Result<String, AppError> {
    let own = db.get_meta(SPEECH_BASE_URL)?.unwrap_or_default();
    if !own.is_empty() {
        return Ok(own);
    }
    Ok(db.get_meta(llm::LLM_BASE_URL)?.unwrap_or_default())
}

fn server_key(db: &Db) -> Result<Option<String>, AppError> {
    let own_base = db.get_meta(SPEECH_BASE_URL)?.unwrap_or_default();
    if own_base.is_empty() {
        return db.secret(crate::secrets::Secret::LlmApiKey);
    }
    db.secret(crate::secrets::Secret::SpeechApiKey)
}

pub fn recognizer(db: &Db) -> Result<Recognizer, AppError> {
    Ok(Recognizer {
        source: Source::parse(db.get_meta(SPEECH_SOURCE)?.as_deref()),
        base: server_base(db)?,
        key: server_key(db)?,
        model: db.get_meta(SPEECH_MODEL)?.unwrap_or_default(),
        language: db.get_meta(SPEECH_LANGUAGE)?.unwrap_or_default(),
        local_model: engine::ModelId::parse(db.get_meta(SPEECH_LOCAL_MODEL)?.as_deref()),
    })
}

/// Folder of the built-in recognizer's files.
pub fn engine_dir(app: &AppHandle) -> Result<PathBuf, AppError> {
    app.path()
        .app_data_dir()
        .map(|dir| dir.join("speech"))
        .map_err(|err| AppError::Message(format!("app data folder is unavailable: {err}")))
}

/// The memo a recording or dictation belongs to: the stored one, and the audience the window shows.
#[derive(Debug, Default, Clone, Copy)]
pub struct Memo<'a> {
    pub note_id: Option<&'a str>,
    pub shown: Option<&'a str>,
}

/// The recording that is running now.
pub struct Active {
    pub id: String,
    pub note_id: Option<String>,
    pub purpose: Purpose,
    /// Label of the window the words go into. It stays on screen until the recording ends.
    pub window: String,
    stop: Arc<AtomicBool>,
}

/// Recording state kept on `AppState`.
#[derive(Default)]
pub struct SpeechState {
    pub active: Mutex<Option<Active>>,
    /// The loaded model, shared between recordings and dropped when idle.
    engine: Arc<Mutex<Option<Engine>>>,
    /// Counts recordings, so an idle timer knows whether a newer one started.
    uses: AtomicU64,
}

impl SpeechState {
    /// Enters a recording. Only one runs at a time.
    fn begin(&self, recording: Active) -> Result<(), AppError> {
        let mut active = self
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if active.is_some() {
            return Err(AppError::Message("a recording is already running".into()));
        }
        *active = Some(recording);
        self.uses.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    fn end(&self) {
        *self
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
    }

    /// True when nothing used the model since `uses` was `seen`, and nothing records now.
    fn idle_since(&self, seen: u64) -> bool {
        self.uses.load(Ordering::SeqCst) == seen
            && self
                .active
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .is_none()
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StateEvent {
    pub recording: bool,
    pub session_id: String,
    pub note_id: Option<String>,
    pub purpose: Purpose,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct ChunkEvent {
    session_id: String,
    seq: u32,
    text: String,
    /// Silence before this piece, in ms. A long one starts a new paragraph.
    pause_ms: u32,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct DoneEvent {
    session_id: String,
    note_id: Option<String>,
    purpose: Purpose,
    /// Markdown line of the saved recording, when sound was kept.
    audio: Option<String>,
    error: Option<String>,
}

/// What `start` needs to know.
pub struct StartOptions {
    pub purpose: Purpose,
    pub note_id: Option<String>,
    /// Label of the window that started the recording.
    pub window: String,
    pub keep_audio: bool,
    pub device: String,
    pub recognizer: Recognizer,
}

/// Label of the window a running recording writes into.
pub fn recording_window(state: &AppState) -> Option<String> {
    state
        .speech
        .active
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .as_ref()
        .map(|active| active.window.clone())
}

pub fn current(state: &AppState) -> Option<StateEvent> {
    let active = state
        .speech
        .active
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    active.as_ref().map(|active| StateEvent {
        recording: true,
        session_id: active.id.clone(),
        note_id: active.note_id.clone(),
        purpose: active.purpose,
    })
}

/// Asks the running recording to end. Its text and its `speech-done` event still arrive.
pub fn stop(state: &AppState) {
    let active = state
        .speech
        .active
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(active) = active.as_ref() {
        active.stop.store(true, Ordering::SeqCst);
    }
}

/// Starts a recording and returns its id once the microphone is open.
pub fn start(app: &AppHandle, options: StartOptions) -> Result<String, AppError> {
    let state = app.state::<AppState>();
    let id = uuid::Uuid::new_v4().to_string();
    let stop_flag = Arc::new(AtomicBool::new(false));
    // The recording is entered before the microphone opens, which can take seconds. The lock is
    // free meanwhile: the windows ask for the running recording on the main thread.
    state.speech.begin(Active {
        id: id.clone(),
        note_id: options.note_id.clone(),
        purpose: options.purpose,
        window: options.window.clone(),
        stop: stop_flag.clone(),
    })?;
    let event = StateEvent {
        recording: true,
        session_id: id.clone(),
        note_id: options.note_id.clone(),
        purpose: options.purpose,
    };
    let work_rx = match open_microphone(app, &id, &options, &stop_flag) {
        Ok(work_rx) => work_rx,
        Err(err) => {
            state.speech.end();
            // A window may have asked while the microphone was opening.
            let _ = app.emit(
                "speech-state",
                StateEvent {
                    recording: false,
                    ..event
                },
            );
            // The try counted as a use, so a timer that already runs leaves the model loaded.
            let app = app.clone();
            tauri::async_runtime::spawn(async move { release_later(&app).await });
            return Err(err);
        }
    };
    let _ = app.emit("speech-state", &event);

    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        work(app, event, options.recognizer, work_rx).await;
    });
    Ok(id)
}

/// Starts the microphone thread and waits until sound arrives or opening failed.
fn open_microphone(
    app: &AppHandle,
    id: &str,
    options: &StartOptions,
    stop_flag: &Arc<AtomicBool>,
) -> Result<tokio::sync::mpsc::UnboundedReceiver<Work>, AppError> {
    let (work_tx, work_rx) = tokio::sync::mpsc::unbounded_channel::<Work>();
    let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<(), String>>();
    let plan = match options.purpose {
        Purpose::Memo => ChunkPlan::DICTATION,
        Purpose::Prompt => ChunkPlan::PROMPT,
    };
    let keep = options.keep_audio && options.purpose == Purpose::Memo;
    let slices = options.recognizer.source != Source::Off;
    {
        let app = app.clone();
        let id = id.to_string();
        let stop_flag = stop_flag.clone();
        let device = options.device.clone();
        std::thread::Builder::new()
            .name("memose-mic".into())
            .spawn(move || {
                capture(
                    &app, &id, &device, plan, keep, slices, &stop_flag, &work_tx, &ready_tx,
                );
            })
            .map_err(|err| AppError::Message(format!("could not start recording: {err}")))?;
    }
    match ready_rx.recv_timeout(Duration::from_secs(8)) {
        Ok(Ok(())) => Ok(work_rx),
        Ok(Err(message)) => Err(AppError::Message(message)),
        Err(_) => {
            stop_flag.store(true, Ordering::SeqCst);
            Err(AppError::Message("the microphone did not start".into()))
        }
    }
}

/// Turns slices into text in order, then closes the recording.
async fn work(
    app: AppHandle,
    event: StateEvent,
    recognizer: Recognizer,
    mut rx: tokio::sync::mpsc::UnboundedReceiver<Work>,
) {
    let state = app.state::<AppState>();
    let engine = state.speech.engine.clone();
    let http = state.llm_http.clone();
    let mut heard = String::new();
    let mut failure: Option<String> = None;
    let mut audio_line = None;

    if recognizer.source == Source::Local {
        let dir = engine_dir(&app);
        let engine = engine.clone();
        let model = recognizer.local_model;
        let language = recognizer.language.clone();
        let loaded = tokio::task::spawn_blocking(move || {
            let mut slot = engine
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            // A model or language picked since the last recording replaces the loaded one.
            if !slot
                .as_ref()
                .is_some_and(|loaded| loaded.is(model, &language))
            {
                *slot = None;
                *slot = Some(Engine::load(&dir?, model, &language)?);
            }
            Ok::<(), AppError>(())
        })
        .await;
        if let Some(message) = match loaded {
            Ok(Ok(())) => None,
            Ok(Err(err)) => Some(err.to_string()),
            Err(err) => Some(format!("the speech model stopped: {err}")),
        } {
            failure = Some(message);
            stop(&state);
        }
    }

    while let Some(item) = rx.recv().await {
        match item {
            Work::Slice(seq, samples, pause_ms) => {
                if failure.is_some() {
                    continue;
                }
                let text = match recognizer.source {
                    Source::Off => continue,
                    Source::Local => {
                        let engine = engine.clone();
                        tokio::task::spawn_blocking(move || {
                            let mut slot = engine
                                .lock()
                                .unwrap_or_else(|poisoned| poisoned.into_inner());
                            match slot.as_mut() {
                                Some(engine) => engine.transcribe(&samples),
                                None => {
                                    Err(AppError::Message("the speech model is not loaded".into()))
                                }
                            }
                        })
                        .await
                        .unwrap_or_else(|err| {
                            Err(AppError::Message(format!(
                                "the speech model stopped: {err}"
                            )))
                        })
                    }
                    Source::Server => {
                        let wav = audio::wav_bytes(&audio::to_pcm(&samples));
                        transcribe_remote(&http, &recognizer, wav, &heard).await
                    }
                };
                match text {
                    Ok(text) if !text.is_empty() => {
                        if !heard.is_empty() {
                            heard.push(' ');
                        }
                        heard.push_str(&text);
                        let _ = app.emit(
                            "speech-chunk",
                            ChunkEvent {
                                session_id: event.session_id.clone(),
                                seq,
                                text,
                                pause_ms,
                            },
                        );
                    }
                    Ok(_) => {}
                    Err(err) => {
                        failure = Some(err.to_string());
                        stop(&state);
                    }
                }
            }
            Work::End(pcm, capture_error) => {
                if failure.is_none() {
                    failure = capture_error;
                }
                if !pcm.is_empty() {
                    let name = format!("voice-{}.wav", &event.session_id[..8]);
                    match crate::media::save_named(
                        &state.media_dir,
                        &audio::wav_bytes(&pcm),
                        Some(&name),
                        Some("audio/wav"),
                    ) {
                        Ok(line) => {
                            if let Some(media) = crate::media::parse_media_token(&line) {
                                let _ = state.db.save_recording(&media.name, &heard);
                            }
                            audio_line = Some(line);
                        }
                        Err(err) => {
                            failure.get_or_insert(format!("the recording was not saved: {err}"));
                        }
                    }
                }
                break;
            }
        }
    }

    state.speech.end();
    let _ = app.emit(
        "speech-state",
        StateEvent {
            recording: false,
            ..event.clone()
        },
    );
    let _ = app.emit(
        "speech-done",
        DoneEvent {
            session_id: event.session_id.clone(),
            note_id: event.note_id.clone(),
            purpose: event.purpose,
            audio: audio_line,
            error: failure,
        },
    );

    release_later(&app).await;
}

/// Gives the model's memory back unless it is used again soon.
async fn release_later(app: &AppHandle) {
    let seen = app.state::<AppState>().speech.uses.load(Ordering::SeqCst);
    tokio::time::sleep(ENGINE_IDLE).await;
    let app = app.clone();
    let _ = tokio::task::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let mut engine = state
            .speech
            .engine
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        // Checked with the engine locked. A recording that starts now finds it loaded and keeps
        // it, or finds it gone and loads it again. It cannot lose it in between.
        if state.speech.idle_since(seen) {
            engine.take();
        }
    })
    .await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speech_server_falls_back_to_the_model_server() {
        let db = Db::open_memory().unwrap();
        db.set_meta(llm::LLM_BASE_URL, "http://localhost:11434/v1")
            .unwrap();
        db.set_secret(crate::secrets::Secret::LlmApiKey, "model-key")
            .unwrap();
        let shared = recognizer(&db).unwrap();
        assert_eq!(shared.source, Source::Local);
        assert_eq!(shared.base, "http://localhost:11434/v1");
        assert_eq!(shared.key.as_deref(), Some("model-key"));
        db.set_meta(SPEECH_BASE_URL, "http://localhost:5092/v1")
            .unwrap();
        db.set_meta(SPEECH_SOURCE, "server").unwrap();
        let own = recognizer(&db).unwrap();
        assert_eq!(own.source, Source::Server);
        assert_eq!(own.base, "http://localhost:5092/v1");
        assert_eq!(
            own.key, None,
            "the model server's key is not sent to another host"
        );
        db.set_secret(crate::secrets::Secret::SpeechApiKey, "speech-key")
            .unwrap();
        assert_eq!(
            recognizer(&db).unwrap().key.as_deref(),
            Some("speech-key"),
            "the speech server has its own key"
        );
        assert!(
            db.get_meta("speech_api_key").unwrap().is_none(),
            "the key is not kept in the database"
        );
    }

    fn recording(id: &str) -> Active {
        Active {
            id: id.into(),
            note_id: None,
            purpose: Purpose::Memo,
            window: "main".into(),
            stop: Arc::default(),
        }
    }

    #[test]
    fn one_recording_runs_at_a_time_and_keeps_the_model_loaded() {
        let speech = SpeechState::default();
        let seen = speech.uses.load(Ordering::SeqCst);
        assert!(speech.idle_since(seen));
        speech.begin(recording("a")).unwrap();
        assert!(speech.begin(recording("b")).is_err());
        assert!(!speech.idle_since(seen));
        let during = speech.uses.load(Ordering::SeqCst);
        assert!(!speech.idle_since(during), "it still records");
        speech.end();
        assert!(!speech.idle_since(seen), "a newer recording used the model");
        assert!(speech.idle_since(during));
        speech.begin(recording("c")).unwrap();
    }

    #[test]
    fn a_speech_server_needs_an_address_and_a_model() {
        let db = Db::open_memory().unwrap();
        db.set_meta(SPEECH_SOURCE, "server").unwrap();
        let message = |db: &Db| {
            recognizer(db)
                .unwrap()
                .check_server()
                .unwrap_err()
                .to_string()
        };
        assert!(message(&db).contains("URL is not set"));
        db.set_meta(SPEECH_BASE_URL, "http://localhost:5092/v1")
            .unwrap();
        assert!(message(&db).contains("model is not set"));
        db.set_meta(SPEECH_MODEL, "whisper").unwrap();
        assert!(recognizer(&db).unwrap().check_server().is_ok());
    }

    #[test]
    fn a_recording_starts_only_when_its_sound_has_somewhere_to_go() {
        let db = Db::open_memory().unwrap();
        let start = |purpose, keep_audio, shown, local| {
            let memo = Memo {
                note_id: None,
                shown,
            };
            recognizer(&db)
                .unwrap()
                .check_start(&db, purpose, memo, keep_audio, || Ok(local))
                .map_err(|err| err.to_string())
        };
        let memo = Purpose::Memo;
        assert!(start(memo, false, None, (true, true)).is_ok());
        assert!(start(memo, false, None, (false, true))
            .unwrap_err()
            .contains("not available"));
        assert!(start(memo, false, None, (true, false))
            .unwrap_err()
            .contains("download"));

        db.set_meta(SPEECH_SOURCE, "off").unwrap();
        assert!(start(memo, true, None, (false, false)).is_ok());
        assert!(start(memo, false, None, (false, false)).is_err());
        assert!(start(Purpose::Prompt, true, None, (false, false)).is_err());

        db.set_meta(SPEECH_SOURCE, "server").unwrap();
        db.set_meta(SPEECH_BASE_URL, "https://speech.example.com/v1")
            .unwrap();
        assert!(start(memo, false, None, (false, false)).is_err());
        db.set_meta(SPEECH_MODEL, "whisper").unwrap();
        assert!(start(memo, false, None, (false, false)).is_ok());
        let offline = Some("OFFLINE_PRIVATE");
        assert!(start(memo, false, offline, (false, false)).is_err());
        assert!(start(Purpose::Prompt, false, offline, (false, false)).is_ok());
    }

    #[test]
    fn source_names_round_trip() {
        for source in [Source::Local, Source::Server, Source::Off] {
            assert_eq!(Source::parse(Some(source.as_str())), source);
        }
        assert_eq!(Source::parse(None), Source::Local);
    }
}
