//! The cue on a memo that crosses a screen edge, and which monitor a point is on.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, WebviewWindow};

use super::drag_active;
use super::slide::gliding;
use crate::window_ctl::geom::screen_edge_cue;
use crate::window_ctl::{contains, CARD_PAD_BOTTOM, CARD_PAD_TOP, CARD_PAD_X};

#[derive(Clone, Copy, PartialEq, serde::Serialize)]
struct ScreenEdgeEvent {
    left: Option<f64>,
    right: Option<f64>,
    top: Option<f64>,
    bottom: Option<f64>,
    /// Window origin when `left`/`top` were measured, in CSS pixels.
    origin_x: f64,
    origin_y: f64,
}

fn screen_edge_events() -> &'static Mutex<HashMap<String, ScreenEdgeEvent>> {
    static LAST: LazyLock<Mutex<HashMap<String, ScreenEdgeEvent>>> =
        LazyLock::new(|| Mutex::new(HashMap::new()));
    &LAST
}

pub fn sync_screen_edges(app: &AppHandle, label: &str) {
    if let Ok(mut last) = screen_edge_events().lock() {
        last.remove(label);
    }
    let Some(window) = app.get_webview_window(label) else {
        return;
    };
    publish_screen_edges(app, &window);
}

pub(in crate::window_ctl) fn publish_screen_edges(app: &AppHandle, window: &WebviewWindow) {
    // Updating the cue on each hover-slide step makes the gradient ride with the memo.
    // While dragging, the drag loop sends it with each step; a late move report
    // from the window would put it one step back.
    if drag_active(window.label())
        || gliding()
            .lock()
            .ok()
            .is_some_and(|gliding| gliding.contains_key(window.label()))
    {
        return;
    }
    let Ok(position) = window.outer_position() else {
        return;
    };
    publish_screen_edges_at(app, window, position.x, position.y);
}

/// Publish the cue for the window at `x, y`, which may be a position just set
/// and not yet reported back by the window.
pub(super) fn publish_screen_edges_at(app: &AppHandle, window: &WebviewWindow, x: i32, y: i32) {
    let position = PhysicalPosition::new(x, y);
    let (Ok(size), Ok(scale)) = (window.outer_size(), window.scale_factor()) else {
        return;
    };
    let cue = monitor_overlapping(
        app,
        position.x,
        position.y,
        size.width as i32,
        size.height as i32,
    )
    .map(|monitor| {
        let pad_x = (CARD_PAD_X * scale).round() as i32;
        let pad_top = (CARD_PAD_TOP * scale).round() as i32;
        let pad_bottom = (CARD_PAD_BOTTOM * scale).round() as i32;
        let bounds = monitor.position();
        let screen = monitor.size();
        let raw = screen_edge_cue(
            position.x,
            position.y,
            size.width as i32,
            size.height as i32,
            pad_x,
            pad_top,
            pad_bottom,
            bounds.x,
            bounds.y,
            screen.width as i32,
            screen.height as i32,
            scale,
        );
        ScreenEdgeEvent {
            left: raw.left,
            right: raw.right,
            top: raw.top,
            bottom: raw.bottom,
            origin_x: f64::from(position.x) / scale,
            origin_y: f64::from(position.y) / scale,
        }
    })
    .unwrap_or(ScreenEdgeEvent {
        left: None,
        right: None,
        top: None,
        bottom: None,
        origin_x: f64::from(position.x) / scale,
        origin_y: f64::from(position.y) / scale,
    });
    let label = window.label().to_string();
    if let Ok(mut last) = screen_edge_events().lock() {
        if last.get(&label) == Some(&cue) {
            return;
        }
        last.insert(label, cue);
    }
    let _ = window.emit_to(window.label(), "screen-edges", cue);
}

pub(super) fn hide_screen_edges(window: &WebviewWindow) {
    let cue = ScreenEdgeEvent {
        left: None,
        right: None,
        top: None,
        bottom: None,
        origin_x: 0.0,
        origin_y: 0.0,
    };
    if let Ok(mut last) = screen_edge_events().lock() {
        last.insert(window.label().to_string(), cue);
    }
    let _ = window.emit_to(window.label(), "screen-edges", cue);
}

fn monitor_overlapping(app: &AppHandle, x: i32, y: i32, w: i32, h: i32) -> Option<tauri::Monitor> {
    let monitors = app.available_monitors().ok()?;
    let mut best_area = 0i64;
    let mut best = None;
    for monitor in monitors {
        let origin = monitor.position();
        let size = monitor.size();
        let right = origin.x.saturating_add(size.width as i32);
        let bottom = origin.y.saturating_add(size.height as i32);
        let overlap_w = (x.saturating_add(w).min(right) - x.max(origin.x)).max(0);
        let overlap_h = (y.saturating_add(h).min(bottom) - y.max(origin.y)).max(0);
        let area = i64::from(overlap_w) * i64::from(overlap_h);
        if area > best_area {
            best_area = area;
            best = Some(monitor);
        }
    }
    best
}

pub(in crate::window_ctl) fn monitor_containing(
    app: &AppHandle,
    x: i32,
    y: i32,
) -> Option<tauri::Monitor> {
    let point = PhysicalPosition::new(f64::from(x), f64::from(y));
    let monitors = app.available_monitors().ok()?;
    monitors
        .into_iter()
        .find(|monitor| contains(monitor, point))
        .or_else(|| app.primary_monitor().ok().flatten())
}

/// macOS: the card may meet the menu bar, but not slide under it where its
/// header could not be grabbed again.
#[cfg(target_os = "macos")]
pub(super) fn card_top_floor(
    app: &AppHandle,
    window: &WebviewWindow,
    cursor_x: i32,
    cursor_y: i32,
) -> Option<i32> {
    let scale = window.scale_factor().ok()?;
    let monitor = monitor_containing(app, cursor_x, cursor_y)?;
    Some(monitor.work_area().position.y - (CARD_PAD_TOP * scale).round() as i32)
}
