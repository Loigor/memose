use serde::Serialize;

pub const DRAFT: &str = "draft";
pub const PENDING: &str = "pending";
pub const SYNCED: &str = "synced";
pub const ERROR: &str = "error";
pub const LOCAL: &str = "local";
pub const REMOTE: &str = "remote";
pub const CONFLICT: &str = "conflict";

/// Audience of a memo that never leaves this computer.
pub const OFFLINE_PRIVATE: &str = "OFFLINE_PRIVATE";

/// Largest stored hue: 0–359 are colours on the sRGB hue wheel, 360–363 are greys.
/// No hue at all is the theme's default paper. Matches MAX_HUE in look/memo-chrome.ts.
pub const MAX_HUE: u16 = 363;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Note {
    pub id: String,
    pub content: String,
    pub created_at: i64,
    pub updated_at: i64,
    pub sync_state: String,
    pub remote_name: Option<String>,
    pub last_error: Option<String>,
    pub pinned: bool,
    pub win_x: Option<i32>,
    pub win_y: Option<i32>,
    pub win_w: Option<i32>,
    pub win_h: Option<i32>,
    pub opacity: u8,
    pub hue_light: Option<u16>,
    pub hue_dark: Option<u16>,
    pub swatches: Vec<u16>,
    /// useMemos audience. Empty until the note is placed.
    pub visibility: Option<String>,
    /// useMemos space resource name, such as `spaces/team`. Empty means unassigned.
    pub space: Option<String>,
    /// Title bar is locked collapsed until it is double-clicked open.
    pub collapsed: bool,
    /// When set, this note is drawn under that host note's window.
    pub stack_host: Option<String>,
    /// Light or dark paper for this memo. Empty follows the app theme.
    pub theme: Option<String>,
    /// Coder layout for this memo. Empty follows the settings default.
    pub coder: Option<bool>,
    /// Soft line wrap in the coder editor. Display only.
    pub line_wrap: bool,
    /// Folded opener lines per block. Not part of the markdown.
    pub folds: Vec<Vec<u32>>,
    /// Marked source lines per block. Not part of the markdown.
    pub marks: Vec<Vec<u32>>,
    /// Syntax language of the coder editor, such as `ts`. Empty means auto-detect.
    pub code_lang: Option<String>,
    /// Text size offset in px for this memo. Zero follows the default sizes.
    pub font_step: i8,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpaceView {
    pub name: String,
    pub title: String,
    pub synced: bool,
    pub hue: Option<u16>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoSpace {
    pub name: String,
    pub title: String,
}

pub fn is_offline_private(visibility: &str) -> bool {
    visibility.trim().eq_ignore_ascii_case(OFFLINE_PRIVATE)
}

pub fn commit_state(has_server: bool, visibility: &str) -> &'static str {
    if is_offline_private(visibility) {
        LOCAL
    } else if has_server {
        PENDING
    } else {
        LOCAL
    }
}
