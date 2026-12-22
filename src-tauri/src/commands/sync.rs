//! The useMemos server: connection, spaces, who sees a memo, conflicts and retries.

use tauri::{AppHandle, Emitter, State};

use crate::error::AppError;
use crate::notes::{self, request_sync, Note, SpaceView};
use crate::state::AppState;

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
