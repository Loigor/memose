//! Pinned memos, their tabs, and the tab bar.

use std::sync::atomic::Ordering;

use tauri::{AppHandle, Emitter, State};

use crate::error::AppError;
use crate::notes::{PinTabHit, PinTabs};
use crate::state::AppState;
use crate::tray;
use crate::window_ctl;

#[tauri::command]
pub fn pin_strip_edge(window: tauri::WebviewWindow) -> String {
    window_ctl::pin_strip_edge(window.label())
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
