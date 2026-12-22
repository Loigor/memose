//! Settings of the app, the editor, the tab bar and shortcuts. Model and speech settings are
//! with their own commands.

use std::sync::atomic::Ordering;

use serde::Serialize;
use tauri::{AppHandle, Emitter, State};
use tauri_plugin_autostart::ManagerExt;

use crate::error::AppError;
use crate::notes::{self, request_sync};
use crate::secrets::Secret;
use crate::shortcuts::{self, ShortcutBinds};
use crate::state::AppState;
use crate::tray;
use crate::window_ctl;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SettingsView {
    base_url: String,
    has_token: bool,
    /// The keychain did not take the token, so it is in `memose.db`.
    token_in_plaintext: bool,
    launch_at_login: bool,
    visibility: String,
    space: String,
    snap_memos: bool,
    confirm_delete: bool,
    pin_tab_bar_enabled: bool,
    pin_tab_screen: String,
    pin_tab_edge: String,
    coder_editor: bool,
    markdown_highlight: bool,
    markdown_scheme: String,
    indent_width: u8,
    memo_font_size: u8,
    code_font_size: u8,
    show_in_switcher: bool,
    pinned_always_on_top: bool,
    /// Largest memo body the server accepts, in UTF-8 bytes. Zero is unlimited.
    memo_content_limit: u64,
    /// Largest single upload the server accepts, in bytes. Zero is unlimited or unknown.
    upload_limit: u64,
}

#[tauri::command]
pub fn get_settings(app: AppHandle, state: State<AppState>) -> Result<SettingsView, AppError> {
    let limits = notes::limits::stored(&state.db)?;
    // Without a server there is nothing to be too long for.
    let syncing = state.db.access_token()?.is_some()
        && state
            .db
            .get_meta(notes::BASE_URL)?
            .is_some_and(|url| !url.is_empty());
    Ok(SettingsView {
        memo_content_limit: if syncing {
            limits.memo_content_bytes
        } else {
            0
        },
        upload_limit: if syncing { limits.upload_bytes } else { 0 },
        base_url: state.db.get_meta(notes::BASE_URL)?.unwrap_or_default(),
        has_token: state.db.access_token()?.is_some(),
        token_in_plaintext: state.db.secret_in_plaintext(Secret::MemosToken)?,
        launch_at_login: app.autolaunch().is_enabled().unwrap_or(false),
        visibility: notes::canonical_visibility(
            &state
                .db
                .get_meta(notes::MEMO_VISIBILITY)?
                .unwrap_or_else(|| "PRIVATE".into()),
        ),
        space: state.db.get_meta(notes::MEMO_SPACE)?.unwrap_or_default(),
        snap_memos: state.db.get_meta(notes::SNAP_MEMOS)?.as_deref() == Some("1"),
        confirm_delete: state.db.get_meta(notes::CONFIRM_DELETE)?.as_deref() != Some("0"),
        pin_tab_bar_enabled: state.db.get_meta(notes::PIN_TAB_BAR_ENABLED)?.as_deref() != Some("0"),
        pin_tab_screen: window_ctl::normalize_pin_screen(
            &state
                .db
                .get_meta(notes::PIN_TAB_SCREEN)?
                .unwrap_or_default(),
        ),
        pin_tab_edge: window_ctl::normalize_pin_edge(
            &state.db.get_meta(notes::PIN_TAB_EDGE)?.unwrap_or_default(),
        )
        .to_string(),
        coder_editor: state.db.get_meta(notes::CODER_EDITOR)?.as_deref() == Some("1"),
        markdown_highlight: state.db.get_meta(notes::MARKDOWN_HIGHLIGHT)?.as_deref() != Some("0"),
        markdown_scheme: markdown_scheme(state.db.get_meta(notes::MARKDOWN_SCHEME)?.as_deref()),
        indent_width: indent_width(state.db.get_meta(notes::INDENT_WIDTH)?),
        memo_font_size: font_size(state.db.get_meta(notes::MEMO_FONT_SIZE)?, MEMO_FONT),
        code_font_size: font_size(state.db.get_meta(notes::CODE_FONT_SIZE)?, CODE_FONT),
        show_in_switcher: window_ctl::show_in_switcher(&app),
        pinned_always_on_top: window_ctl::pinned_always_on_top(&app),
    })
}

fn indent_width(raw: Option<String>) -> u8 {
    match raw.as_deref().and_then(|value| value.parse::<u8>().ok()) {
        Some(width) if (1..=8).contains(&width) => width,
        _ => 2,
    }
}

/// (min, max, default) text size in px.
const MEMO_FONT: (u8, u8, u8) = (10, 32, 16);
const CODE_FONT: (u8, u8, u8) = (9, 28, 13);

fn font_size(raw: Option<String>, (min, max, fallback): (u8, u8, u8)) -> u8 {
    match raw.as_deref().and_then(|value| value.parse::<u8>().ok()) {
        Some(size) if (min..=max).contains(&size) => size,
        _ => fallback,
    }
}

fn markdown_scheme(value: Option<&str>) -> String {
    match value {
        Some("cool") => "cool".into(),
        Some("mono") => "mono".into(),
        _ => "paper".into(),
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct EditorPrefsView {
    coder_editor: bool,
    markdown_highlight: bool,
    markdown_scheme: String,
    indent_width: u8,
    memo_font_size: u8,
    code_font_size: u8,
}

fn emit_editor_prefs(app: &AppHandle, state: &State<AppState>) -> Result<(), AppError> {
    let _ = app.emit(
        "editor-prefs-changed",
        EditorPrefsView {
            coder_editor: state.db.get_meta(notes::CODER_EDITOR)?.as_deref() == Some("1"),
            markdown_highlight: state.db.get_meta(notes::MARKDOWN_HIGHLIGHT)?.as_deref()
                != Some("0"),
            markdown_scheme: markdown_scheme(state.db.get_meta(notes::MARKDOWN_SCHEME)?.as_deref()),
            indent_width: indent_width(state.db.get_meta(notes::INDENT_WIDTH)?),
            memo_font_size: font_size(state.db.get_meta(notes::MEMO_FONT_SIZE)?, MEMO_FONT),
            code_font_size: font_size(state.db.get_meta(notes::CODE_FONT_SIZE)?, CODE_FONT),
        },
    );
    Ok(())
}

#[tauri::command]
pub fn set_snap_memos(
    app: AppHandle,
    state: State<AppState>,
    enabled: bool,
) -> Result<(), AppError> {
    state
        .db
        .set_meta(notes::SNAP_MEMOS, if enabled { "1" } else { "0" })?;
    let _ = app.emit("snap-changed", enabled);
    Ok(())
}

#[tauri::command]
pub fn set_confirm_delete(
    app: AppHandle,
    state: State<AppState>,
    enabled: bool,
) -> Result<(), AppError> {
    state
        .db
        .set_meta(notes::CONFIRM_DELETE, if enabled { "1" } else { "0" })?;
    let _ = app.emit("settings-changed", ());
    Ok(())
}

#[tauri::command]
pub fn list_displays(app: AppHandle) -> Vec<DisplayChoice> {
    window_ctl::display_choices(&app)
        .into_iter()
        .map(|(id, label)| DisplayChoice { id, label })
        .collect()
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DisplayChoice {
    id: String,
    label: String,
}

#[tauri::command]
pub fn set_pin_tab_place(
    app: AppHandle,
    state: State<AppState>,
    screen: String,
    edge: String,
) -> Result<(), AppError> {
    state.db.set_meta(
        notes::PIN_TAB_SCREEN,
        &window_ctl::normalize_pin_screen(&screen),
    )?;
    let edge = window_ctl::normalize_pin_edge(&edge);
    let before = state.db.get_meta(notes::PIN_TAB_EDGE)?.unwrap_or_default();
    if window_ctl::normalize_pin_edge(&before) != edge {
        // A spot along one edge means nothing on another; start in the middle.
        state.db.set_meta(notes::PIN_TAB_SPOT, "")?;
    }
    state.db.set_meta(notes::PIN_TAB_EDGE, edge)?;
    if state.pinned_mode.load(Ordering::SeqCst) {
        window_ctl::show_pin_tabs(&app);
    }
    Ok(())
}

#[tauri::command]
pub fn set_pin_tab_bar_enabled(
    app: AppHandle,
    state: State<AppState>,
    enabled: bool,
) -> Result<(), AppError> {
    state
        .db
        .set_meta(notes::PIN_TAB_BAR_ENABLED, if enabled { "1" } else { "0" })?;
    if enabled && state.pinned_mode.load(Ordering::SeqCst) {
        window_ctl::show_pin_tabs(&app);
    } else {
        window_ctl::hide_pin_tabs(&app);
    }
    tray::refresh(&app);
    Ok(())
}

#[tauri::command]
pub fn set_show_in_switcher(
    app: AppHandle,
    state: State<AppState>,
    enabled: bool,
) -> Result<(), AppError> {
    state
        .db
        .set_meta(notes::SHOW_IN_SWITCHER, if enabled { "1" } else { "0" })?;
    window_ctl::apply_desktop_prefs(&app);
    Ok(())
}

#[tauri::command]
pub fn set_pinned_always_on_top(
    app: AppHandle,
    state: State<AppState>,
    enabled: bool,
) -> Result<(), AppError> {
    state
        .db
        .set_meta(notes::PINNED_ALWAYS_ON_TOP, if enabled { "1" } else { "0" })?;
    window_ctl::apply_desktop_prefs(&app);
    Ok(())
}

#[tauri::command]
pub fn set_indent_width(app: AppHandle, state: State<AppState>, width: u8) -> Result<(), AppError> {
    let width = indent_width(Some(width.to_string()));
    state.db.set_meta(notes::INDENT_WIDTH, &width.to_string())?;
    emit_editor_prefs(&app, &state)
}

#[tauri::command]
pub fn set_font_sizes(
    app: AppHandle,
    state: State<AppState>,
    memo: u8,
    code: u8,
) -> Result<(), AppError> {
    let memo = font_size(Some(memo.to_string()), MEMO_FONT);
    let code = font_size(Some(code.to_string()), CODE_FONT);
    state
        .db
        .set_meta(notes::MEMO_FONT_SIZE, &memo.to_string())?;
    state
        .db
        .set_meta(notes::CODE_FONT_SIZE, &code.to_string())?;
    emit_editor_prefs(&app, &state)
}

#[tauri::command]
pub fn set_coder_editor(
    app: AppHandle,
    state: State<AppState>,
    enabled: bool,
) -> Result<(), AppError> {
    state
        .db
        .set_meta(notes::CODER_EDITOR, if enabled { "1" } else { "0" })?;
    emit_editor_prefs(&app, &state)
}

#[tauri::command]
pub fn set_markdown_highlight(
    app: AppHandle,
    state: State<AppState>,
    enabled: bool,
) -> Result<(), AppError> {
    state
        .db
        .set_meta(notes::MARKDOWN_HIGHLIGHT, if enabled { "1" } else { "0" })?;
    emit_editor_prefs(&app, &state)
}

#[tauri::command]
pub fn set_markdown_scheme(
    app: AppHandle,
    state: State<AppState>,
    scheme: String,
) -> Result<(), AppError> {
    state
        .db
        .set_meta(notes::MARKDOWN_SCHEME, &markdown_scheme(Some(&scheme)))?;
    emit_editor_prefs(&app, &state)
}

#[tauri::command]
pub fn save_settings(
    app: AppHandle,
    state: State<AppState>,
    base_url: Option<String>,
    token: Option<String>,
    visibility: Option<String>,
    space: Option<String>,
) -> Result<(), AppError> {
    if let Some(base_url) = base_url {
        state.db.set_base_url(&base_url)?;
    }
    match token.as_deref().map(str::trim) {
        Some("") => state.db.clear_access_token()?,
        Some(value) => state.db.set_access_token(value)?,
        None => {}
    }
    if let Some(visibility) = visibility {
        let visibility = notes::canonical_visibility(&visibility);
        let mut space = space.unwrap_or_default();
        if visibility == "SPACE" && space.trim().is_empty() {
            return Err(AppError::Message(
                "space members visibility needs a space".into(),
            ));
        }
        if notes::is_offline_private(&visibility) {
            space.clear();
        }
        state.db.set_meta(notes::MEMO_VISIBILITY, &visibility)?;
        state.db.set_meta(notes::MEMO_SPACE, space.trim())?;
    }
    let _ = app.emit("settings-changed", ());
    request_sync(&app);
    Ok(())
}

#[tauri::command]
pub fn mouse_chord(app: AppHandle, button: u8, alt: bool, ctrl: bool, shift: bool, meta: bool) {
    shortcuts::dispatch_mouse(&app, button, alt, ctrl, shift, meta);
}

#[tauri::command]
pub fn get_shortcuts(state: State<AppState>) -> ShortcutBinds {
    state
        .shortcuts
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
}

#[tauri::command]
pub fn save_shortcut(
    app: AppHandle,
    state: State<AppState>,
    id: String,
    binding: String,
) -> Result<ShortcutBinds, AppError> {
    let previous = state
        .shortcuts
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();
    let mut next = previous.clone();
    next.assign(&id, &binding)?;
    let next = shortcuts::normalize(&next)?;
    if let Err(err) = shortcuts::install(&app, &next) {
        let _ = shortcuts::install(&app, &previous);
        return Err(err);
    }
    let stored = serde_json::to_string(&next).map_err(|err| AppError::Message(err.to_string()))?;
    state.db.set_meta(shortcuts::KEY, &stored)?;
    *state
        .shortcuts
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = next.clone();
    shortcuts::publish(&app, &next);
    Ok(next)
}

#[tauri::command]
pub fn list_hue_swatches(state: State<AppState>) -> Result<Vec<u16>, AppError> {
    state.db.hue_swatches()
}

#[tauri::command]
pub fn save_hue_swatches(
    app: AppHandle,
    state: State<AppState>,
    swatches: Vec<u16>,
) -> Result<Vec<u16>, AppError> {
    let next = state.db.set_hue_swatches(&swatches)?;
    let _ = app.emit("hue-swatches-changed", &next);
    Ok(next)
}

#[tauri::command]
pub fn get_theme(state: State<AppState>) -> Result<String, AppError> {
    let theme = state
        .db
        .get_meta(notes::THEME)?
        .unwrap_or_else(|| "light".into());
    Ok(if theme == "dark" { "dark" } else { "light" }.into())
}

#[tauri::command]
pub fn set_autostart(app: AppHandle, enabled: bool) -> Result<bool, String> {
    tray::set_launch_at_login(&app, Some(enabled))
}
