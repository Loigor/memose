//! Moving, sizing, stacking and hiding memo windows.

use tauri::AppHandle;

use crate::error::AppError;
use crate::window_ctl;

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
pub fn hide_memos(app: AppHandle) {
    window_ctl::hide_memos(&app);
}

#[tauri::command]
pub fn hide_composer(app: AppHandle) {
    window_ctl::hide_composer(&app);
}
