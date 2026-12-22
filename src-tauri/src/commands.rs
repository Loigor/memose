use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_autostart::ManagerExt;

use crate::error::AppError;
use crate::llm;
use crate::notes::{self, request_sync, Note, PinTabHit, PinTabs, SpaceView};
use crate::secrets::Secret;
use crate::shortcuts::{self, ShortcutBinds};
use crate::speech;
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
pub fn upsert_draft(state: State<AppState>, content: String) -> Result<Option<Note>, AppError> {
    state.db.upsert_draft(&content)
}

#[tauri::command]
pub fn load_draft(state: State<AppState>) -> Result<Option<Note>, AppError> {
    state.db.load_draft()
}

#[tauri::command]
pub fn finalize_composer(
    app: AppHandle,
    generation: u64,
    content: String,
    note_id: Option<String>,
) -> Result<(), AppError> {
    window_ctl::submit_flush(&app, generation, content, note_id);
    Ok(())
}

#[tauri::command]
pub fn commit_note(
    app: AppHandle,
    state: State<'_, AppState>,
    content: String,
) -> Result<(), AppError> {
    if state.db.finalize_content(&content)? {
        request_sync(&app);
    }
    Ok(())
}

#[tauri::command]
pub fn save_media(
    state: State<'_, AppState>,
    bytes: Vec<u8>,
    filename: Option<String>,
    mime: Option<String>,
) -> Result<String, AppError> {
    crate::media::save_named(
        &state.media_dir,
        &bytes,
        filename.as_deref(),
        mime.as_deref(),
    )
}

#[tauri::command]
pub fn save_media_file(state: State<'_, AppState>, path: String) -> Result<String, AppError> {
    crate::media::save_file_path(&state.media_dir, std::path::Path::new(&path))
}

#[tauri::command]
pub fn paste_clipboard_media(state: State<'_, AppState>) -> Result<Vec<String>, AppError> {
    crate::media::paste_clipboard(&state.media_dir)
}

#[tauri::command]
pub fn reveal_media(state: State<'_, AppState>, name: String) -> Result<(), AppError> {
    crate::media::reveal_in_folder(&state.media_dir, &name)
}

#[tauri::command]
pub fn open_media_file(state: State<'_, AppState>, name: String) -> Result<(), AppError> {
    crate::media::open_file(&state.media_dir, &name)
}

#[tauri::command]
pub fn media_path(state: State<'_, AppState>, name: String) -> Result<String, AppError> {
    crate::media::resolve(&state.media_dir, &name).map(|path| path.to_string_lossy().to_string())
}

#[tauri::command]
pub fn current_media_preview(state: State<'_, AppState>) -> Option<String> {
    state
        .preview_name
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
}

#[tauri::command]
pub fn open_media_preview(app: AppHandle, name: String) -> Result<(), AppError> {
    window_ctl::open_media_preview(&app, &name)
}

#[tauri::command]
pub fn close_media_preview(app: AppHandle) {
    window_ctl::close_media_preview(&app);
}

#[tauri::command]
pub fn save_edit(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    content: String,
) -> Result<(), AppError> {
    let (changed, sync) = state.db.save_edit(&id, &content)?;
    if sync {
        request_sync(&app);
    }
    if changed {
        // Name the memo so pinned windows that do not show it can skip a reload.
        let _ = app.emit("notes-changed", &id);
    }
    Ok(())
}

#[tauri::command]
pub fn list_recent(state: State<AppState>, limit: Option<u32>) -> Result<Vec<Note>, AppError> {
    state.db.list_recent(limit.unwrap_or(8))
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
pub fn pin_strip_edge(window: tauri::WebviewWindow) -> String {
    window_ctl::pin_strip_edge(window.label())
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
pub fn set_collapsed(state: State<AppState>, id: String, collapsed: bool) -> Result<(), AppError> {
    state.db.set_collapsed(&id, collapsed)
}

#[tauri::command]
pub fn stack_chain(state: State<AppState>, host_id: String) -> Result<Vec<Note>, AppError> {
    state.db.chain_after(&host_id)
}

#[tauri::command]
pub fn set_window_height(app: AppHandle, label: String, height: i32) {
    window_ctl::set_window_height(&app, &label, height);
}

#[tauri::command]
pub fn sync_screen_edges(app: AppHandle, label: String) {
    window_ctl::sync_screen_edges(&app, &label);
}

#[tauri::command]
pub fn apply_composer_size(app: AppHandle, width: Option<i32>, height: Option<i32>) {
    window_ctl::apply_composer_size(&app, width, height);
}

#[tauri::command]
pub fn save_note_size(
    state: State<AppState>,
    id: String,
    width: i32,
    height: i32,
) -> Result<(), AppError> {
    state.db.save_size(&id, width, height)
}

#[tauri::command]
pub fn save_editor_view(
    state: State<AppState>,
    id: String,
    line_wrap: bool,
    folds: Vec<Vec<u32>>,
    marks: Vec<Vec<u32>>,
    code_lang: Option<String>,
    font_step: Option<i8>,
) -> Result<(), AppError> {
    state.db.save_editor_view(
        &id,
        line_wrap,
        &folds,
        &marks,
        code_lang.as_deref(),
        font_step.unwrap_or(0),
    )
}

#[tauri::command]
pub fn begin_memo_drag(app: AppHandle, label: String) {
    window_ctl::begin_memo_drag(app, label);
}

#[tauri::command]
pub fn end_memo_drag(app: AppHandle, label: String) {
    window_ctl::end_memo_drag(&app, &label);
}

#[tauri::command]
pub fn slide_into_view(app: AppHandle, label: String) {
    window_ctl::slide_into_view(&app, &label);
}

#[tauri::command]
pub fn slide_back(app: AppHandle, label: String) {
    window_ctl::slide_back(&app, &label);
}

#[tauri::command]
pub async fn begin_corner_resize(
    app: AppHandle,
    label: String,
    edge: Option<String>,
    button: Option<String>,
) {
    let (tx, rx) = std::sync::mpsc::channel();
    let resize_edge = match edge.as_deref() {
        Some("w") => window_ctl::ResizeEdge::West,
        Some("e") => window_ctl::ResizeEdge::East,
        Some("n") => window_ctl::ResizeEdge::North,
        Some("s") => window_ctl::ResizeEdge::South,
        Some("nw") => window_ctl::ResizeEdge::NorthWest,
        Some("ne") => window_ctl::ResizeEdge::NorthEast,
        Some("sw") => window_ctl::ResizeEdge::SouthWest,
        _ => window_ctl::ResizeEdge::SouthEast,
    };
    let held = match button.as_deref() {
        Some("right") => window_ctl::HeldButton::Right,
        _ => window_ctl::HeldButton::Left,
    };
    window_ctl::begin_corner_resize(app, label, resize_edge, held, tx);
    let _ = tauri::async_runtime::spawn_blocking(move || rx.recv()).await;
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub fn detach_stack(
    app: AppHandle,
    guest_id: String,
    x: Option<i32>,
    y: Option<i32>,
    w: Option<i32>,
    h: Option<i32>,
    theme: Option<String>,
    grab_x: Option<i32>,
    grab_y: Option<i32>,
    pull: Option<i32>,
) -> Result<(), AppError> {
    let at = match (x, y, w, h) {
        (Some(x), Some(y), Some(w), Some(h)) => Some((x, y, w, h)),
        _ => None,
    };
    let follow = match (grab_x, grab_y, pull) {
        (Some(grab_x), Some(grab_y), Some(pull)) => Some((grab_x, grab_y, pull)),
        _ => None,
    };
    window_ctl::detach_guest(&app, &guest_id, at, theme.as_deref(), follow);
    Ok(())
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
pub async fn list_memo_spaces(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<Vec<SpaceView>, AppError> {
    if let Some((base, token, flavor)) = memos_context(&state)? {
        match notes::list_spaces(&state.http, &base, flavor, &token).await {
            Ok(remote) => {
                if state.db.store_space_catalog(&remote)? {
                    let _ = app.emit("spaces-changed", ());
                }
            }
            Err(err) => eprintln!("memose: space list failed: {err}"),
        }
    }
    state.db.list_known_spaces()
}

#[tauri::command]
pub async fn create_memo_space(
    app: AppHandle,
    state: State<'_, AppState>,
    title: String,
    name: Option<String>,
) -> Result<SpaceView, AppError> {
    let (base, token, flavor) = memos_context(&state)?
        .ok_or_else(|| AppError::Message("connect useMemos to create a space".into()))?;
    let space_id = name
        .as_deref()
        .and_then(notes::space_uid)
        .map(str::to_string);
    let created = notes::create_space(
        &state.http,
        &base,
        flavor,
        &token,
        &title,
        space_id.as_deref(),
    )
    .await?;
    state.db.remember_space(&created.name, &created.title)?;
    let _ = app.emit("spaces-changed", ());
    request_sync(&app);
    state
        .db
        .list_known_spaces()?
        .into_iter()
        .find(|space| space.name == created.name)
        .ok_or_else(|| AppError::Message("space disappeared".into()))
}

#[tauri::command]
pub fn forget_memo_space(
    app: AppHandle,
    state: State<AppState>,
    name: String,
) -> Result<(), AppError> {
    let queued = state.db.forget_space(&name)?;
    if queued {
        request_sync(&app);
    }
    let _ = app.emit("spaces-changed", ());
    let _ = app.emit("settings-changed", ());
    let _ = app.emit("notes-changed", ());
    Ok(())
}

#[tauri::command]
pub fn set_space_hue(
    app: AppHandle,
    state: State<AppState>,
    name: String,
    hue: Option<u16>,
) -> Result<(), AppError> {
    state.db.set_space_hue(&name, hue)?;
    let _ = app.emit("spaces-changed", ());
    Ok(())
}

fn memos_context(
    state: &State<'_, AppState>,
) -> Result<Option<(String, String, notes::ApiFlavor)>, AppError> {
    let base = state.db.get_meta(notes::BASE_URL)?.unwrap_or_default();
    let Some(token) = state.db.access_token()? else {
        return Ok(None);
    };
    if base.is_empty() {
        return Ok(None);
    }
    let flavor = state
        .db
        .get_meta(notes::API_FLAVOR)?
        .as_deref()
        .and_then(notes::ApiFlavor::parse)
        .unwrap_or(notes::ApiFlavor::Latest);
    Ok(Some((base, token, flavor)))
}

#[tauri::command]
pub async fn set_note_audience(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    visibility: String,
    space: String,
) -> Result<(), AppError> {
    let visibility = notes::canonical_visibility(&visibility);
    if notes::is_offline_private(&visibility) {
        if let Some(note) = state.db.get(&id)? {
            if let Some(name) = note.remote_name.as_deref() {
                if let Some((base, token, flavor)) = memos_context(&state)? {
                    notes::delete_remote_memo(&state.http, &base, flavor, &token, name).await?;
                }
            }
        }
    }
    if state.db.set_audience(&id, &visibility, &space)? {
        request_sync(&app);
    }
    let _ = app.emit("notes-changed", ());
    Ok(())
}

/// A deleted memo that can still come back.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DeletedNote {
    id: String,
    /// Until when Undo is offered, in milliseconds since the epoch.
    until: i64,
    /// The window the memo was deleted from is still open, only to offer Undo.
    window_stays: bool,
}

/// Takes a memo away at once. It is gone for good, also on the server, when the time for Undo is over.
#[tauri::command]
pub async fn delete_note(
    app: AppHandle,
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
    id: String,
) -> Result<Option<DeletedNote>, AppError> {
    let place = state.db.place_of(&id)?;
    // A memo below takes over the place of this window and offers Undo there.
    let window_stays = place.child.is_none() && window_ctl::is_pin_window(&window, &id);
    window_ctl::prepare_remove(&app, &id);
    let Some(deleted_at) = state.db.trash_note(&id, &place)? else {
        return Ok(None);
    };
    if !window_stays {
        window_ctl::close_pinned(&app, &id);
    }
    let _ = app.emit("notes-changed", ());
    finish_delete_later(app, id.clone(), deleted_at);
    Ok(Some(DeletedNote {
        id,
        until: deleted_at + notes::UNDO_MS,
        window_stays,
    }))
}

fn finish_delete_later(app: AppHandle, id: String, deleted_at: i64) {
    let wait = |ms: i64| tokio::time::sleep(Duration::from_millis(ms.unsigned_abs()));
    tauri::async_runtime::spawn(async move {
        wait(notes::UNDO_MS).await;
        let db = app.state::<AppState>().db.clone();
        // Undone, or undone and deleted again since.
        if db.deleted_at(&id).ok().flatten() != Some(deleted_at) {
            return;
        }
        window_ctl::close_pinned(&app, &id);
        wait(notes::PURGE_AFTER_MS - notes::UNDO_MS).await;
        request_sync(&app);
    });
}

/// Undo of a delete: the memo returns with its look, pin tab and place in a stack.
#[tauri::command]
pub async fn restore_note(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
) -> Result<Note, AppError> {
    let restored = state
        .db
        .restore_note(&id)?
        .ok_or_else(|| AppError::Message("it is too late to undo this delete".into()))?;
    window_ctl::reopen_pinned(&app, &restored.note, restored.guest.as_deref());
    let _ = app.emit("pin-tabs-changed", ());
    let _ = app.emit("notes-changed", ());
    request_sync(&app);
    Ok(restored.note)
}

/// The memo just deleted from above `id`, whose window `id` has taken over.
#[tauri::command]
pub fn deleted_above(
    state: State<'_, AppState>,
    id: String,
) -> Result<Option<DeletedNote>, AppError> {
    let found = state.db.deleted_above(&id)?;
    Ok(found.map(|(id, deleted_at)| DeletedNote {
        id,
        until: deleted_at + notes::UNDO_MS,
        window_stays: false,
    }))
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
pub fn clear_memos(app: AppHandle, state: State<AppState>) -> Result<(), AppError> {
    state.db.set_base_url("")?;
    state.db.clear_access_token()?;
    let _ = app.emit("settings-changed", ());
    Ok(())
}

#[tauri::command]
pub async fn test_memos(app: AppHandle, state: State<'_, AppState>) -> Result<String, AppError> {
    let db = state.db.clone();
    let http = state.http.clone();
    let base = db
        .get_meta(notes::BASE_URL)?
        .filter(|url| !url.is_empty())
        .ok_or_else(|| AppError::Message("server URL is not set".into()))?;
    let token = db
        .access_token()?
        .filter(|token| !token.is_empty())
        .ok_or_else(|| AppError::Message("access token is not set".into()))?;
    let flavor = notes::probe(&http, &base, &token).await?;
    db.set_meta(notes::API_FLAVOR, flavor.as_str())?;
    let _ = app.emit("settings-changed", ());
    Ok(flavor.as_str().to_string())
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
#[allow(clippy::too_many_arguments)]
pub fn save_look(
    state: State<AppState>,
    id: String,
    opacity: u8,
    hue_light: Option<u16>,
    hue_dark: Option<u16>,
    swatches: Vec<u16>,
    theme: Option<String>,
    coder: Option<bool>,
) -> Result<(), AppError> {
    state.db.save_look(
        &id,
        opacity,
        hue_light,
        hue_dark,
        &swatches,
        theme.as_deref(),
        coder,
    )
}

#[tauri::command]
pub fn set_pinned_opacity(
    app: AppHandle,
    state: State<AppState>,
    opacity: u8,
    persist: Option<bool>,
) -> Result<(), AppError> {
    let opacity = opacity.min(100);
    let _ = app.emit("pinned-opacity", opacity);
    if persist.unwrap_or(true) {
        state.db.set_pinned_opacity(opacity)?;
    }
    Ok(())
}

#[tauri::command]
pub fn publish_note(
    state: State<'_, AppState>,
    id: Option<String>,
    content: String,
) -> Result<Note, AppError> {
    state.db.publish_note(id.as_deref(), &content)
}

#[tauri::command]
pub async fn get_note(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    materialize: Option<bool>,
) -> Result<Note, AppError> {
    let db = state.db.clone();
    let note = db
        .get(&id)?
        .ok_or_else(|| AppError::Message("note not found".into()))?;
    if note.sync_state == notes::REMOTE && materialize.unwrap_or(true) {
        notes::request_materialize(&app, id).await
    } else {
        Ok(note)
    }
}

/// The server's text of a memo in conflict, so both versions can be compared before one is chosen.
#[tauri::command]
pub fn conflict_content(
    state: State<'_, AppState>,
    id: String,
) -> Result<Option<String>, AppError> {
    state.db.conflict_content(&id)
}

#[tauri::command]
pub async fn resolve_conflict(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    choice: String,
) -> Result<Note, AppError> {
    let db = state.db.clone();
    match choice.as_str() {
        "local" => notes::request_keep_local(&app, id).await,
        "remote" => {
            db.resolve_remote(&id)?;
            db.get(&id)?
                .ok_or_else(|| AppError::Message("note not found".into()))
        }
        _ => Err(AppError::Message("unknown conflict choice".into())),
    }
}

/// Pushes waiting and failed memos now, then returns this memo. A memo that still failed has its reason in `last_error`.
#[tauri::command]
pub async fn retry_sync(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
) -> Result<Note, AppError> {
    notes::request_retry(&app).await?;
    state
        .db
        .get(&id)?
        .ok_or_else(|| AppError::Message("note not found".into()))
}

#[tauri::command]
pub fn set_pinned(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    pinned: bool,
    from_composer: bool,
) -> Result<(), AppError> {
    if pinned {
        window_ctl::place_for_pin(&app, &id);
    } else {
        window_ctl::prepare_remove(&app, &id);
    }
    state.db.set_pinned(&id, pinned)?;
    if pinned {
        let new_tab = !state.pinned_mode.load(Ordering::SeqCst);
        state.db.assign_pinned_note(&id, new_tab)?;
        if new_tab {
            state.pinned_mode.store(true, Ordering::SeqCst);
            window_ctl::apply_pin_tab(&app);
        } else {
            window_ctl::open_pinned(&app, &id);
            window_ctl::show_pin_tabs(&app);
        }
        if !from_composer {
            window_ctl::dismiss_composer(&app);
        }
    } else {
        state.db.unassign_pinned_note(&id)?;
        window_ctl::close_pinned(&app, &id);
    }
    let _ = app.emit("pin-tabs-changed", ());
    let _ = app.emit("notes-changed", ());
    tray::refresh(&app);
    Ok(())
}

#[tauri::command]
pub fn list_pin_tabs(state: State<'_, AppState>) -> Result<PinTabs, AppError> {
    state.db.pin_tabs()
}

#[tauri::command]
pub fn add_pin_tab(app: AppHandle, state: State<'_, AppState>) -> Result<PinTabs, AppError> {
    let tabs = state.db.add_pin_tab()?;
    window_ctl::apply_pin_tab(&app);
    let _ = app.emit("pin-tabs-changed", ());
    tray::refresh(&app);
    Ok(tabs)
}

#[tauri::command]
pub fn select_pin_tab(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
) -> Result<PinTabs, AppError> {
    let tabs = state.db.select_pin_tab(&id)?;
    window_ctl::apply_pin_tab(&app);
    let _ = app.emit("pin-tabs-changed", ());
    tray::refresh(&app);
    Ok(tabs)
}

#[tauri::command]
pub fn remove_pin_tab(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
) -> Result<PinTabs, AppError> {
    let tabs = state.db.remove_pin_tab(&id)?;
    window_ctl::apply_pin_tab(&app);
    let _ = app.emit("pin-tabs-changed", ());
    tray::refresh(&app);
    Ok(tabs)
}

#[tauri::command]
pub fn move_pin_tab(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    index: usize,
) -> Result<PinTabs, AppError> {
    let tabs = state.db.move_pin_tab(&id, index)?;
    let _ = app.emit("pin-tabs-changed", ());
    tray::refresh(&app);
    Ok(tabs)
}

#[tauri::command]
pub fn set_pin_strip_size(
    window: tauri::WebviewWindow,
    long: f64,
    thick: f64,
    tabs: f64,
    base: f64,
) -> Option<(f64, f64)> {
    window_ctl::set_pin_strip_size(&window, [long, thick, tabs, base])
}

#[tauri::command]
pub fn begin_strip_drag(app: AppHandle, window: tauri::WebviewWindow) {
    window_ctl::begin_strip_drag(app, window.label().to_string());
}

#[tauri::command]
pub fn set_pin_tab_hits(window: tauri::WebviewWindow, hits: Vec<PinTabHit>) {
    window_ctl::set_pin_tab_hits(window.label().to_string(), hits);
}

#[tauri::command]
pub fn update_pin_tab(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    name: Option<String>,
    hue: Option<u16>,
    swatches: Option<Vec<u16>>,
) -> Result<PinTabs, AppError> {
    let tabs = state.db.update_pin_tab(&id, name, hue, swatches)?;
    let _ = app.emit("pin-tabs-changed", ());
    tray::refresh(&app);
    Ok(tabs)
}

#[tauri::command]
pub fn hide_memos(app: AppHandle) {
    window_ctl::hide_memos(&app);
}

#[tauri::command]
pub fn hide_composer(app: AppHandle) {
    window_ctl::hide_composer(&app);
}

#[tauri::command]
pub fn set_autostart(app: AppHandle, enabled: bool) -> Result<bool, String> {
    tray::set_launch_at_login(&app, Some(enabled))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AiSettingsView {
    llm_enabled: bool,
    llm_base_url: String,
    has_llm_key: bool,
    /// The keychain did not take the key, so it is in `memose.db`.
    llm_key_in_plaintext: bool,
    llm_model: String,
    /// Host of the model server, shown before text is sent to it.
    llm_host: String,
    /// The model server runs on this computer.
    llm_local: bool,
    /// Scheme, host, and port of the model server. Allowing offline-only memos is tied to it.
    llm_origin: String,
    /// Text to the model server is encrypted on the way, or does not leave this computer.
    llm_encrypted: bool,
    /// Host already allowed to receive offline-only memos.
    private_ok_host: String,
    presets: Vec<llm::Preset>,
    /// What "Restore defaults" puts back.
    default_presets: Vec<llm::Preset>,
}

#[tauri::command]
pub fn get_ai_settings(state: State<AppState>) -> Result<AiSettingsView, AppError> {
    let base = state.db.get_meta(llm::LLM_BASE_URL)?.unwrap_or_default();
    Ok(AiSettingsView {
        llm_enabled: state.db.get_meta(llm::LLM_ENABLED)?.as_deref() == Some("1"),
        has_llm_key: state.db.secret(Secret::LlmApiKey)?.is_some(),
        llm_key_in_plaintext: state.db.secret_in_plaintext(Secret::LlmApiKey)?,
        llm_model: state.db.get_meta(llm::LLM_MODEL)?.unwrap_or_default(),
        llm_host: llm::host_of(&base),
        llm_local: llm::is_local(&base),
        llm_origin: llm::origin_of(&base),
        llm_encrypted: llm::is_encrypted(&base),
        private_ok_host: state
            .db
            .get_meta(llm::LLM_PRIVATE_OK_HOST)?
            .unwrap_or_default(),
        presets: llm::presets(&state.db)?,
        default_presets: llm::default_presets(),
        llm_base_url: base,
    })
}

/// Saves the given fields and leaves the rest. An empty key removes the saved key.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub fn save_ai_settings(
    app: AppHandle,
    state: State<AppState>,
    llm_enabled: Option<bool>,
    llm_base_url: Option<String>,
    llm_key: Option<String>,
    llm_model: Option<String>,
    presets: Option<Vec<llm::Preset>>,
    private_ok_host: Option<String>,
) -> Result<(), AppError> {
    if let Some(base) = llm_base_url {
        let next = llm::clean_base(&base)?;
        let previous = state.db.get_meta(llm::LLM_BASE_URL)?.unwrap_or_default();
        // A key belongs to one server. It must not follow the URL to another host.
        if llm::host_of(&previous) != llm::host_of(&next) && llm_key.is_none() {
            state.db.clear_secret(Secret::LlmApiKey)?;
        }
        state.db.set_meta(llm::LLM_BASE_URL, &next)?;
    }
    if let Some(enabled) = llm_enabled {
        state
            .db
            .set_meta(llm::LLM_ENABLED, if enabled { "1" } else { "0" })?;
    }
    if let Some(key) = llm_key {
        state.db.set_secret(Secret::LlmApiKey, &key)?;
    }
    if let Some(model) = llm_model {
        state.db.set_meta(llm::LLM_MODEL, model.trim())?;
    }
    if let Some(presets) = presets {
        llm::store_presets(&state.db, &presets)?;
    }
    if let Some(host) = private_ok_host {
        state.db.set_meta(llm::LLM_PRIVATE_OK_HOST, host.trim())?;
    }
    let _ = app.emit("ai-settings-changed", ());
    Ok(())
}

fn llm_server(state: &AppState) -> Result<(String, Option<String>), AppError> {
    let base = state
        .db
        .get_meta(llm::LLM_BASE_URL)?
        .filter(|url| !url.is_empty())
        .ok_or_else(|| AppError::Message("model server URL is not set".into()))?;
    Ok((base, state.db.secret(Secret::LlmApiKey)?))
}

#[tauri::command]
pub async fn llm_models(state: State<'_, AppState>) -> Result<llm::ModelList, AppError> {
    let (base, key) = llm_server(&state)?;
    llm::list_models(&state.llm_http, &base, key.as_deref()).await
}

fn chats(state: &AppState) -> std::sync::MutexGuard<'_, HashMap<String, Vec<llm::ChatEntry>>> {
    state
        .llm_chats
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Sends one prompt about a memo and records it in that memo's chat.
/// The result is an answer or a proposed edit. `llm_cancel` with the same id stops it.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn llm_ask(
    app: AppHandle,
    state: State<'_, AppState>,
    request_id: String,
    note_id: String,
    title: String,
    instruction: String,
    mode: llm::Mode,
    text: String,
    context: Option<String>,
    line_start: Option<u32>,
    line_end: Option<u32>,
    visibility: Option<String>,
) -> Result<llm::ChatEntry, AppError> {
    if state.db.get_meta(llm::LLM_ENABLED)?.as_deref() != Some("1") {
        return Err(AppError::Message("model prompts are turned off".into()));
    }
    if instruction.trim().is_empty() {
        return Err(AppError::Message("write an instruction first".into()));
    }
    // An empty memo is fine: the prompt then asks for new text. An empty selection is not.
    if context.is_some() && text.trim().is_empty() {
        return Err(AppError::Message(
            "the selected lines have no text to send".into(),
        ));
    }
    let (base, key) = llm_server(&state)?;
    llm::check_offline_private(&state.db, &base, &note_id, visibility.as_deref())?;
    let model = state
        .db
        .get_meta(llm::LLM_MODEL)?
        .filter(|model| !model.is_empty())
        .ok_or_else(|| AppError::Message("model is not set".into()))?;
    let history = llm::history(chats(&state).get(&note_id).map_or(&[][..], Vec::as_slice));
    let (cancel_tx, cancel_rx) = tokio::sync::oneshot::channel();
    state
        .llm_requests
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .insert(request_id.clone(), cancel_tx);
    let entry = llm::ChatEntry {
        id: request_id.clone(),
        note_id: note_id.clone(),
        title: title.trim().chars().take(80).collect(),
        instruction: instruction.trim().to_string(),
        mode,
        status: llm::RUNNING.into(),
        text: String::new(),
        source: text.clone(),
        line_start,
        line_end,
        selection: context.is_some(),
        started_at: notes::now_ms(),
        finished_at: None,
        accepted: Vec::new(),
    };
    {
        let mut all = chats(&state);
        let log = all.entry(note_id.clone()).or_default();
        log.push(entry);
        let extra = log.len().saturating_sub(llm::CHAT_KEEP);
        let mut dropped = 0;
        log.retain(|item| {
            if dropped < extra && item.status != llm::RUNNING {
                dropped += 1;
                return false;
            }
            true
        });
    }
    let _ = app.emit("llm-changed", &note_id);
    let http = state.llm_http.clone();
    let result = tokio::select! {
        reply = llm::ask(&http, &base, key.as_deref(), &model, mode, &instruction, &text, context.as_deref(), &history) => reply.map(Some),
        _ = cancel_rx => Ok(None),
    };
    state
        .llm_requests
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .remove(&request_id);
    let (status, body) = match result {
        Ok(Some(reply)) => match reply.kind {
            llm::ReplyKind::Answer => ("answer", reply.text),
            llm::ReplyKind::Edit => ("edit", reply.text),
        },
        Ok(None) => ("cancelled", String::new()),
        Err(err) => ("error", err.to_string()),
    };
    let finished = {
        let mut all = chats(&state);
        let found = all
            .get_mut(&note_id)
            .and_then(|log| log.iter_mut().find(|item| item.id == request_id));
        found.map(|item| {
            item.status = status.into();
            item.text = body;
            item.finished_at = Some(notes::now_ms());
            item.clone()
        })
    };
    let _ = app.emit("llm-changed", &note_id);
    finished.ok_or_else(|| AppError::Message("the prompt was cleared".into()))
}

#[tauri::command]
pub fn llm_cancel(state: State<AppState>, request_id: String) {
    let cancel = state
        .llm_requests
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .remove(&request_id);
    if let Some(cancel) = cancel {
        let _ = cancel.send(());
    }
}

/// Prompts and results of one memo, oldest first.
#[tauri::command]
pub fn llm_chat(state: State<AppState>, note_id: String) -> Vec<llm::ChatEntry> {
    chats(&state).get(&note_id).cloned().unwrap_or_default()
}

/// Prompts still running, across all memos. Memo text is left out.
#[tauri::command]
pub fn llm_jobs(state: State<AppState>) -> Vec<llm::ChatEntry> {
    let mut jobs: Vec<llm::ChatEntry> = chats(&state)
        .values()
        .flatten()
        .filter(|item| item.status == llm::RUNNING)
        .map(|item| llm::ChatEntry {
            source: String::new(),
            ..item.clone()
        })
        .collect();
    jobs.sort_by_key(|item| item.started_at);
    jobs
}

/// Records what happened to a proposed edit: `applied` or `dismissed`, and which changes were taken.
#[tauri::command]
pub fn llm_mark(
    app: AppHandle,
    state: State<AppState>,
    note_id: String,
    request_id: String,
    status: String,
    accepted: Option<Vec<u32>>,
) -> Result<(), AppError> {
    if status != "applied" && status != "dismissed" {
        return Err(AppError::Message("unknown prompt state".into()));
    }
    {
        let mut all = chats(&state);
        let found = all
            .get_mut(&note_id)
            .and_then(|log| log.iter_mut().find(|item| item.id == request_id));
        if let Some(item) = found {
            if item.status == "edit" {
                item.status = status;
                item.accepted = accepted.unwrap_or_default();
            }
        }
    }
    let _ = app.emit("llm-changed", &note_id);
    Ok(())
}

/// Drops the finished prompts of one memo. Running ones stay.
#[tauri::command]
pub fn llm_clear_chat(app: AppHandle, state: State<AppState>, note_id: String) {
    if let Some(log) = chats(&state).get_mut(&note_id) {
        log.retain(|item| item.status == llm::RUNNING);
    }
    let _ = app.emit("llm-changed", &note_id);
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SpeechSettingsView {
    enabled: bool,
    /// `local`, `server`, or `off`.
    source: String,
    /// The speech server's own address. Empty uses the model server.
    base_url: String,
    /// Address in use for the `server` source, after the fallback.
    server_url: String,
    server_host: String,
    server_local: bool,
    has_key: bool,
    /// The keychain did not take the key, so it is in `memose.db`.
    key_in_plaintext: bool,
    model: String,
    language: String,
    device: String,
    keep_audio: bool,
    /// How much the chat model improves dictated text while it arrives, 1 to 4.
    polish_level: u8,
    /// The chat model is set up, so `polish` can work.
    polish_ready: bool,
    /// Host of the chat model that improves dictated text, and whether it runs on this computer.
    polish_host: String,
    polish_local: bool,
    engine: speech::engine::Status,
    /// Whether the system lets the app use the microphone.
    microphone: speech::permission::Permission,
    /// A recording that is running now, in any window.
    recording: Option<speech::StateEvent>,
}

fn flag(state: &AppState, key: &str, fallback: bool) -> Result<bool, AppError> {
    Ok(match state.db.get_meta(key)?.as_deref() {
        Some("1") => true,
        Some("0") => false,
        _ => fallback,
    })
}

#[tauri::command]
pub fn get_speech_settings(
    app: AppHandle,
    state: State<AppState>,
) -> Result<SpeechSettingsView, AppError> {
    let base_url = state
        .db
        .get_meta(speech::SPEECH_BASE_URL)?
        .unwrap_or_default();
    let server_url = speech::server_base(&state.db)?;
    let llm_base = state.db.get_meta(llm::LLM_BASE_URL)?.unwrap_or_default();
    let llm_ready = flag(&state, llm::LLM_ENABLED, false)?
        && state
            .db
            .get_meta(llm::LLM_MODEL)?
            .is_some_and(|model| !model.is_empty())
        && !llm_base.is_empty();
    Ok(SpeechSettingsView {
        enabled: flag(&state, speech::SPEECH_ENABLED, false)?,
        source: speech::Source::parse(state.db.get_meta(speech::SPEECH_SOURCE)?.as_deref())
            .as_str()
            .to_string(),
        server_host: llm::host_of(&server_url),
        server_local: llm::is_local(&server_url),
        has_key: state.db.secret(Secret::SpeechApiKey)?.is_some(),
        key_in_plaintext: state.db.secret_in_plaintext(Secret::SpeechApiKey)?,
        model: state.db.get_meta(speech::SPEECH_MODEL)?.unwrap_or_default(),
        language: state
            .db
            .get_meta(speech::SPEECH_LANGUAGE)?
            .unwrap_or_default(),
        device: state
            .db
            .get_meta(speech::SPEECH_DEVICE)?
            .unwrap_or_default(),
        keep_audio: flag(&state, speech::SPEECH_KEEP_AUDIO, false)?,
        polish_level: speech::stored_level(&state.db)? as u8,
        polish_ready: llm_ready,
        polish_host: llm::host_of(&llm_base),
        polish_local: llm::is_local(&llm_base),
        engine: speech::engine::status(
            &speech::engine_dir(&app)?,
            speech::engine::ModelId::parse(
                state.db.get_meta(speech::SPEECH_LOCAL_MODEL)?.as_deref(),
            ),
        ),
        microphone: speech::permission::status(),
        recording: speech::current(&state),
        base_url,
        server_url,
    })
}

/// Saves the given fields and leaves the rest. An empty key removes the saved key.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub fn save_speech_settings(
    app: AppHandle,
    state: State<AppState>,
    enabled: Option<bool>,
    source: Option<String>,
    base_url: Option<String>,
    key: Option<String>,
    model: Option<String>,
    language: Option<String>,
    device: Option<String>,
    keep_audio: Option<bool>,
    polish_level: Option<u8>,
    local_model: Option<String>,
) -> Result<(), AppError> {
    let set_flag = |name: &str, value: Option<bool>| -> Result<(), AppError> {
        match value {
            Some(on) => state.db.set_meta(name, if on { "1" } else { "0" }),
            None => Ok(()),
        }
    };
    if let Some(base) = base_url {
        let next = llm::clean_base(&base)?;
        let previous = state
            .db
            .get_meta(speech::SPEECH_BASE_URL)?
            .unwrap_or_default();
        // A key belongs to one server. It must not follow the URL to another host.
        if llm::host_of(&previous) != llm::host_of(&next) && key.is_none() {
            state.db.clear_secret(Secret::SpeechApiKey)?;
        }
        state.db.set_meta(speech::SPEECH_BASE_URL, &next)?;
    }
    match key.as_deref().map(str::trim) {
        Some("") => state.db.clear_secret(Secret::SpeechApiKey)?,
        Some(value) => state.db.set_secret(Secret::SpeechApiKey, value)?,
        None => {}
    }
    if let Some(source) = source {
        let source = speech::Source::parse(Some(source.trim()));
        state.db.set_meta(speech::SPEECH_SOURCE, source.as_str())?;
    }
    if let Some(model) = model {
        state.db.set_meta(speech::SPEECH_MODEL, model.trim())?;
    }
    if let Some(language) = language {
        let code: String = language
            .trim()
            .chars()
            .filter(char::is_ascii_alphabetic)
            .take(3)
            .collect();
        state
            .db
            .set_meta(speech::SPEECH_LANGUAGE, &code.to_ascii_lowercase())?;
    }
    if let Some(device) = device {
        state.db.set_meta(speech::SPEECH_DEVICE, device.trim())?;
    }
    set_flag(speech::SPEECH_ENABLED, enabled)?;
    set_flag(speech::SPEECH_KEEP_AUDIO, keep_audio)?;
    if let Some(model) = local_model {
        let model = speech::engine::ModelId::parse(Some(model.trim()));
        state
            .db
            .set_meta(speech::SPEECH_LOCAL_MODEL, model.as_str())?;
    }
    if let Some(level) = polish_level {
        let level = speech::Level::from_number(level) as u8;
        state
            .db
            .set_meta(speech::SPEECH_POLISH_LEVEL, &level.to_string())?;
    }
    let _ = app.emit("speech-settings-changed", ());
    Ok(())
}

/// Names of the microphones the system offers.
#[tauri::command]
pub async fn speech_devices() -> Vec<String> {
    tokio::task::spawn_blocking(speech::input_devices)
        .await
        .unwrap_or_default()
}

/// Downloads the built-in recognizer. Progress arrives as `speech-download` events.
#[tauri::command]
pub async fn speech_download(
    app: AppHandle,
    state: State<'_, AppState>,
    model: Option<String>,
) -> Result<(), AppError> {
    let dir = speech::engine_dir(&app)?;
    let id = match model.as_deref() {
        Some(name) => speech::engine::ModelId::parse(Some(name)),
        None => speech::engine::ModelId::parse(
            state.db.get_meta(speech::SPEECH_LOCAL_MODEL)?.as_deref(),
        ),
    };
    let http = state.http.clone();
    let report = {
        let app = app.clone();
        move |progress: speech::engine::Progress| {
            let _ = app.emit("speech-download", progress);
        }
    };
    let result = speech::engine::install(&http, &dir, id, &report).await;
    let status = speech::engine::status(&dir, id);
    report(speech::engine::Progress {
        received: 0,
        total: status.download_bytes,
        stage: if result.is_ok() { "done" } else { "error" }.into(),
        error: result.as_ref().err().map(ToString::to_string),
    });
    let _ = app.emit("speech-settings-changed", ());
    result
}

/// Deletes the built-in recognizer's files.
#[tauri::command]
pub fn speech_remove_model(
    app: AppHandle,
    state: State<AppState>,
    model: Option<String>,
) -> Result<(), AppError> {
    if speech::current(&state).is_some() {
        return Err(AppError::Message("stop the recording first".into()));
    }
    let id = speech::engine::ModelId::parse(
        model
            .or(state.db.get_meta(speech::SPEECH_LOCAL_MODEL)?)
            .as_deref(),
    );
    speech::engine::remove(&speech::engine_dir(&app)?, id)?;
    let _ = app.emit("speech-settings-changed", ());
    Ok(())
}

/// Starts recording. `purpose` is `memo` for dictation or `prompt` for a spoken model prompt.
#[tauri::command]
pub async fn speech_start(
    app: AppHandle,
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
    purpose: speech::Purpose,
    note_id: Option<String>,
    visibility: Option<String>,
) -> Result<String, AppError> {
    if !flag(&state, speech::SPEECH_ENABLED, false)? {
        return Err(AppError::Message("recording is turned off".into()));
    }
    let recognizer = speech::recognizer(&state.db)?;
    let keep_audio = flag(&state, speech::SPEECH_KEEP_AUDIO, false)?;
    match recognizer.source {
        speech::Source::Local => {
            let status = speech::engine::status(&speech::engine_dir(&app)?, recognizer.local_model);
            if !status.supported {
                return Err(AppError::Message(
                    "the built-in recognizer is not available on this computer; use a speech server".into(),
                ));
            }
            if !status.installed {
                return Err(AppError::Message(
                    "download the chosen speech model in Settings first".into(),
                ));
            }
        }
        speech::Source::Server => {
            if recognizer.base.is_empty() {
                return Err(AppError::Message("speech server URL is not set".into()));
            }
            if recognizer.model.is_empty() {
                return Err(AppError::Message("speech model is not set".into()));
            }
            llm::check_key_transport(&recognizer.base, recognizer.key.as_deref())?;
            // An offline-only memo is not spoken to another computer. A spoken prompt is not memo text.
            if purpose == speech::Purpose::Memo {
                llm::check_offline_private_speech(
                    &state.db,
                    &recognizer.base,
                    note_id.as_deref(),
                    visibility.as_deref(),
                )?;
            }
        }
        speech::Source::Off => {
            if purpose == speech::Purpose::Prompt {
                return Err(AppError::Message(
                    "speech to text is turned off, so a prompt cannot be spoken".into(),
                ));
            }
            if !keep_audio {
                return Err(AppError::Message(
                    "turn on speech to text or keeping the recording first".into(),
                ));
            }
        }
    }
    // Asks the system first, so a missing permission is an error instead of silent sound.
    let permission = tokio::task::spawn_blocking(speech::permission::request)
        .await
        .map_err(|err| AppError::Message(format!("recording did not start: {err}")))?;
    let _ = app.emit("speech-settings-changed", ());
    if permission.access == speech::permission::Access::Denied {
        return Err(AppError::Message(speech::permission::denied_message(
            permission.borrowed,
        )));
    }
    let options = speech::StartOptions {
        purpose,
        note_id,
        window: window.label().to_string(),
        keep_audio,
        device: state
            .db
            .get_meta(speech::SPEECH_DEVICE)?
            .unwrap_or_default(),
        recognizer,
    };
    let handle = app.clone();
    tokio::task::spawn_blocking(move || speech::start(&handle, options))
        .await
        .map_err(|err| AppError::Message(format!("recording did not start: {err}")))?
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RecordingInfo {
    name: String,
    /// What the recognizer gave while recording.
    heard: String,
    /// The recording's text as it was put into the memo.
    text: String,
}

/// Recordings made in this app among the given media names.
#[tauri::command]
pub fn recordings_info(
    state: State<AppState>,
    names: Vec<String>,
) -> Result<Vec<RecordingInfo>, AppError> {
    let names: Vec<String> = names.into_iter().take(200).collect();
    Ok(state
        .db
        .recordings(&names)?
        .into_iter()
        .map(|(name, heard, text)| RecordingInfo { name, heard, text })
        .collect())
}

/// Remembers the text a recording put into the memo.
#[tauri::command]
pub fn recording_set_text(
    state: State<AppState>,
    name: String,
    text: String,
) -> Result<(), AppError> {
    state.db.set_recording_text(&name, &text)?;
    Ok(())
}

/// Turns a whole saved recording into text again.
#[tauri::command]
pub async fn recording_transcribe(
    app: AppHandle,
    state: State<'_, AppState>,
    name: String,
    note_id: Option<String>,
    visibility: Option<String>,
) -> Result<String, AppError> {
    let path = crate::media::resolve(&state.media_dir, &name)?;
    if speech::current(&state).is_some() {
        return Err(AppError::Message("stop the recording first".into()));
    }
    let memo = speech::Memo {
        note_id: note_id.as_deref(),
        shown: visibility.as_deref(),
    };
    speech::transcribe_file(&app, &path, memo).await
}

/// Asks the system for the microphone now, from settings, instead of at the first recording.
#[tauri::command]
pub async fn speech_request_microphone(
    app: AppHandle,
) -> Result<speech::permission::Permission, AppError> {
    let permission = tokio::task::spawn_blocking(speech::permission::request)
        .await
        .map_err(|err| AppError::Message(format!("the request stopped: {err}")))?;
    let _ = app.emit("speech-settings-changed", ());
    Ok(permission)
}

/// Opens the microphone page of the system privacy settings.
#[tauri::command]
pub fn speech_open_privacy() -> Result<(), AppError> {
    speech::permission::open_settings()
}

/// Ends the running recording. Its last text and `speech-done` follow as events.
#[tauri::command]
pub fn speech_stop(state: State<AppState>) {
    speech::stop(&state);
}

/// Improves dictated text with the chat model at `level` (1 to 4). Only level 4 uses `before` and `after`.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn speech_polish(
    state: State<'_, AppState>,
    before: String,
    after: String,
    dictated: String,
    level: u8,
    corrections: Option<bool>,
    later: Option<String>,
    note_id: Option<String>,
    visibility: Option<String>,
) -> Result<String, AppError> {
    if dictated.trim().is_empty() {
        return Ok(String::new());
    }
    speech::polish(
        &state.llm_http,
        &state.db,
        speech::Level::from_number(level),
        &dictated,
        speech::PolishContext {
            before: &before,
            after: &after,
            corrections: corrections.unwrap_or(false),
            later: later.as_deref().unwrap_or(""),
            memo: speech::Memo {
                note_id: note_id.as_deref(),
                shown: visibility.as_deref(),
            },
        },
    )
    .await
}
