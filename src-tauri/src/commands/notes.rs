//! Memo text, size, look and folds, and deleting a memo with Undo.

use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};

use crate::error::AppError;
use crate::notes::{self, request_sync, Note};
use crate::state::AppState;
use crate::window_ctl;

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
pub fn set_collapsed(state: State<AppState>, id: String, collapsed: bool) -> Result<(), AppError> {
    state.db.set_collapsed(&id, collapsed)
}

#[tauri::command]
pub fn stack_chain(state: State<AppState>, host_id: String) -> Result<Vec<Note>, AppError> {
    state.db.chain_after(&host_id)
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
