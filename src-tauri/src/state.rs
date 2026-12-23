use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::Mutex;
use std::time::Instant;

use tauri::menu::Menu;
use tauri::Wry;

use crate::notes::Db;
use crate::notes::Job;
use crate::shortcuts::ShortcutBinds;

pub struct AppState {
    pub db: Db,
    pub media_dir: PathBuf,
    pub http: reqwest::Client,
    /// Client for model servers. It does not follow redirects.
    pub llm_http: reqwest::Client,
    pub flush_tx: Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
    pub flush_content: Mutex<Option<String>>,
    pub flush_note_id: Mutex<Option<String>>,
    pub shown: AtomicBool,
    /// Pins stay up across app switches. Tray-shown pins do not set this.
    pub pinned_mode: AtomicBool,
    /// The composer was opened from the tray with the pinned memos shown beside it.
    /// Clicking one of those memos turns pinned mode on.
    pub tray_peek: AtomicBool,
    pub suppress_blur: AtomicBool,
    pub hiding: AtomicBool,
    pub generation: AtomicU64,
    pub handled_flush: AtomicU64,
    pub sync_tx: Mutex<Option<tokio::sync::mpsc::UnboundedSender<Job>>>,
    pub last_index: Mutex<Option<Instant>>,
    pub blur_hidden_at: Mutex<Option<Instant>>,
    pub tray_menu: Mutex<Option<Menu<Wry>>>,
    pub preview_open: AtomicBool,
    pub preview_name: Mutex<Option<String>>,
    pub preview_opened_at: Mutex<Option<Instant>>,
    pub shortcuts: Mutex<ShortcutBinds>,
    /// Per-window drag settle tickets: ticket, resize gesture, last event time.
    pub settle: Mutex<HashMap<String, (u64, bool, Instant)>>,
    /// Running model edits by request id. Sending on the channel cancels the call.
    pub llm_requests: Mutex<HashMap<String, tokio::sync::oneshot::Sender<()>>>,
    /// Prompts and results per memo id. Kept until the app quits.
    pub llm_chats: Mutex<HashMap<String, Vec<crate::llm::ChatEntry>>>,
    /// The running recording and the loaded speech model, if any.
    pub speech: crate::speech::SpeechState,
}

impl AppState {
    pub fn new(db: Db, media_dir: PathBuf) -> Result<Self, reqwest::Error> {
        let http = reqwest::Client::builder()
            .connect_timeout(std::time::Duration::from_secs(10))
            // File transfers set a longer one of their own.
            .timeout(std::time::Duration::from_secs(10))
            .user_agent(concat!("memose/", env!("CARGO_PKG_VERSION")))
            .build()?;
        Ok(Self {
            db,
            media_dir,
            http,
            llm_http: crate::llm::client()?,
            flush_tx: Mutex::new(None),
            flush_content: Mutex::new(None),
            flush_note_id: Mutex::new(None),
            shown: AtomicBool::new(false),
            pinned_mode: AtomicBool::new(false),
            tray_peek: AtomicBool::new(false),
            suppress_blur: AtomicBool::new(true),
            hiding: AtomicBool::new(false),
            generation: AtomicU64::new(0),
            handled_flush: AtomicU64::new(0),
            sync_tx: Mutex::new(None),
            last_index: Mutex::new(None),
            blur_hidden_at: Mutex::new(None),
            tray_menu: Mutex::new(None),
            preview_open: AtomicBool::new(false),
            preview_name: Mutex::new(None),
            preview_opened_at: Mutex::new(None),
            shortcuts: Mutex::new(ShortcutBinds::defaults()),
            settle: Mutex::new(HashMap::new()),
            llm_requests: Mutex::new(HashMap::new()),
            llm_chats: Mutex::new(HashMap::new()),
            speech: crate::speech::SpeechState::default(),
        })
    }
}
