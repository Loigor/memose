//! Files in the media folder, and the preview window.

use tauri::{AppHandle, State};

use crate::error::AppError;
use crate::state::AppState;
use crate::window_ctl;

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
