//! Where a memo comes to rest: snapping to screens and other memos, and its height.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use tauri::{AppHandle, Manager, PhysicalPosition, PhysicalSize, WebviewWindow};

use super::detach::follow_active;
use super::resize::resize_active;
use super::screen_edges::{monitor_containing, publish_screen_edges};
use super::slide::{park_quiet, parks};
use super::{aim_pending, drag_active};
use crate::state::AppState;
use crate::window_ctl::geom::{closer_snap, closer_snap_x, fit_side_snap_height};
use crate::window_ctl::{
    save_pin_frame, snap_enabled, snap_memo_edges, snap_screen_edges, CARD_PAD_BOTTOM,
    CARD_PAD_TOP, CARD_PAD_X, EDGE_CATCH,
};

const MEMO_CATCH: i32 = 36;

fn height_sizing() -> &'static Mutex<HashMap<String, Instant>> {
    static SIZING: LazyLock<Mutex<HashMap<String, Instant>>> =
        LazyLock::new(|| Mutex::new(HashMap::new()));
    &SIZING
}

fn side_snap_heights() -> &'static Mutex<HashMap<String, i32>> {
    static HEIGHTS: LazyLock<Mutex<HashMap<String, i32>>> =
        LazyLock::new(|| Mutex::new(HashMap::new()));
    &HEIGHTS
}

pub(in crate::window_ctl) fn suppress_settle(label: &str, duration: Duration) {
    if let Ok(mut map) = height_sizing().lock() {
        map.insert(label.to_string(), Instant::now() + duration);
    }
}

fn height_sizing_active(label: &str) -> bool {
    height_sizing()
        .lock()
        .ok()
        .and_then(|map| map.get(label).copied())
        .is_some_and(|until| Instant::now() < until)
}

pub(in crate::window_ctl) fn schedule_settle(
    app: &AppHandle,
    label: &str,
    note_id: Option<String>,
    resize: bool,
) {
    if height_sizing_active(label) || park_quiet(label) {
        return;
    }
    let ticket = {
        let state = app.state::<AppState>();
        let mut tickets = state
            .settle
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let previous = tickets
            .get(label)
            .copied()
            .unwrap_or((0, false, Instant::now()));
        let next = previous.0.wrapping_add(1);
        // A resize also emits a move. Keep the resize so an edge can still meet the screen.
        let resize = resize || (previous.1 && previous.2.elapsed() < Duration::from_millis(200));
        tickets.insert(label.to_string(), (next, resize, Instant::now()));
        next
    };
    let app = app.clone();
    let label = label.to_string();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_millis(120)).await;
        let current = {
            let state = app.state::<AppState>();
            let tickets = state
                .settle
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            tickets.get(&label).copied()
        };
        let Some((current_ticket, resize, _)) = current else {
            return;
        };
        if current_ticket != ticket {
            return;
        }
        let _ = app.clone().run_on_main_thread(move || {
            settle_window(&app, &label, note_id.as_deref(), resize);
        });
    });
}

pub(super) fn settle_window(app: &AppHandle, label: &str, note_id: Option<&str>, resize: bool) {
    let Some(window) = app.get_webview_window(label) else {
        return;
    };
    if !window.is_visible().unwrap_or(false) {
        return;
    }
    if resize_active(label)
        || drag_active(label)
        || height_sizing_active(label)
        || follow_active(note_id.unwrap_or(""))
    {
        return;
    }
    if snap_enabled(app) && !park_quiet(label) {
        if resize {
            suppress_settle(label, Duration::from_millis(350));
            snap_resized_edges(app, &window);
        } else if !aim_pending(note_id.unwrap_or("")) {
            suppress_settle(label, Duration::from_millis(350));
            snap_moved_corner(app, &window);
        }
    }
    if let Some(id) = note_id {
        if parks()
            .lock()
            .ok()
            .is_none_or(|parked| !parked.contains_key(label))
        {
            save_pin_frame(app, id, &window);
        }
    }
    publish_screen_edges(app, &window);
}

fn neighbor_cards(app: &AppHandle, window: &WebviewWindow) -> Vec<(i32, i32, i32, i32)> {
    let self_label = window.label();
    let mut cards = Vec::new();
    for (label, other) in app.webview_windows() {
        if label == self_label || !label.starts_with("pin-") || !other.is_visible().unwrap_or(false)
        {
            continue;
        }
        let (Ok(position), Ok(size), Ok(other_scale)) = (
            other.outer_position(),
            other.outer_size(),
            other.scale_factor(),
        ) else {
            continue;
        };
        let pad_x = (CARD_PAD_X * other_scale).round() as i32;
        let pad_top = (CARD_PAD_TOP * other_scale).round() as i32;
        let pad_bottom = (CARD_PAD_BOTTOM * other_scale).round() as i32;
        cards.push((
            position.x + pad_x,
            position.y + pad_top,
            (size.width as i32 - pad_x.saturating_mul(2)).max(1),
            (size.height as i32 - pad_top - pad_bottom).max(1),
        ));
    }
    cards
}

pub(super) fn snap_target_for_origin(
    app: &AppHandle,
    window: &WebviewWindow,
    raw_x: i32,
    raw_y: i32,
) -> Option<(i32, i32)> {
    let Ok(scale) = window.scale_factor() else {
        return None;
    };
    let monitor = monitor_containing(app, raw_x, raw_y)?;
    let area = monitor.work_area();
    let pad_x = (CARD_PAD_X * scale).round() as i32;
    let pad_top = (CARD_PAD_TOP * scale).round() as i32;
    let Ok(size) = window.outer_size() else {
        return None;
    };
    let card_w = (size.width as i32 - pad_x.saturating_mul(2)).max(1);
    let card_h = (size.height as i32 - pad_top - (CARD_PAD_BOTTOM * scale).round() as i32).max(1);
    let catch = (f64::from(EDGE_CATCH) * scale).round() as i32;
    let (screen_x, screen_y) = snap_screen_edges(
        raw_x,
        raw_y,
        card_w,
        card_h,
        pad_x,
        pad_top,
        area.position.x,
        area.position.y,
        area.size.width as i32,
        area.size.height as i32,
        catch,
    );
    let memo_catch = (f64::from(MEMO_CATCH) * scale).round() as i32;
    let (memo_x, memo_y) = snap_memo_edges(
        raw_x,
        raw_y,
        card_w,
        card_h,
        pad_x,
        pad_top,
        &neighbor_cards(app, window),
        memo_catch,
    );
    Some((
        closer_snap_x(raw_x, screen_x, memo_x),
        closer_snap(raw_y, screen_y, memo_y),
    ))
}

fn snap_moved_corner(app: &AppHandle, window: &WebviewWindow) {
    let Ok(position) = window.outer_position() else {
        return;
    };
    let Ok(size) = window.outer_size() else {
        return;
    };
    let mut x = position.x;
    let mut y = position.y;
    if let Some((sx, sy)) = snap_target_for_origin(app, window, position.x, position.y) {
        if (sx - position.x).abs() > 2 || (sy - position.y).abs() > 2 {
            x = sx;
            y = sy;
        }
    }
    let height = side_snap_height(app, window, x, y, size.width as i32, size.height as i32);
    if x != position.x || y != position.y {
        let _ = window.set_position(PhysicalPosition::new(x, y));
    }
    if height != size.height as i32 {
        let _ = window.set_size(PhysicalSize::new(size.width.max(1), height.max(1) as u32));
    }
}

fn snap_resized_edges(app: &AppHandle, window: &WebviewWindow) {
    let Ok(position) = window.outer_position() else {
        return;
    };
    let Ok(size) = window.outer_size() else {
        return;
    };
    let Ok(scale) = window.scale_factor() else {
        return;
    };
    let Some(monitor) = monitor_containing(app, position.x, position.y) else {
        return;
    };
    let area = monitor.work_area();
    let pad_x = (CARD_PAD_X * scale).round() as i32;
    let pad_top = (CARD_PAD_TOP * scale).round() as i32;
    let pad_bottom = (CARD_PAD_BOTTOM * scale).round() as i32;
    let threshold = (f64::from(EDGE_CATCH) * scale).round() as i32;
    let min_w = (220.0 * scale).round() as i32;
    let min_h = (140.0 * scale).round() as i32;
    let left = position.x + pad_x;
    let right = position.x + size.width as i32 - pad_x;
    let top = position.y + pad_top;
    let bottom = position.y + size.height as i32 - pad_bottom;
    let area_left = area.position.x;
    let area_right = area.position.x + area.size.width as i32;
    let area_top = area.position.y;
    let area_bottom = area.position.y + area.size.height as i32;
    let mut x = position.x;
    let mut y = position.y;
    let mut width = size.width as i32;
    let mut height = size.height as i32;
    if (left - area_left).abs() <= threshold {
        let target_x = area_left - pad_x;
        if target_x != position.x {
            let next = width + (position.x - target_x);
            if next >= min_w {
                x = target_x;
                width = next;
            }
        }
    }
    if (right - area_right).abs() <= threshold {
        let next = area_right + pad_x - x;
        if next >= min_w {
            width = next;
        }
    }
    if (top - area_top).abs() <= threshold {
        let target_y = area_top - pad_top;
        if target_y != position.y {
            let next = height + (position.y - target_y);
            if next >= min_h {
                y = target_y;
                height = next;
            }
        }
    }
    if (bottom - area_bottom).abs() <= threshold {
        let next = area_bottom + pad_bottom - y;
        if next >= min_h {
            height = next;
        }
    }
    if let Ok(mut heights) = side_snap_heights().lock() {
        heights.insert(window.label().to_string(), height);
    }
    height = side_snap_height(app, window, x, y, width, height);
    if x == position.x
        && y == position.y
        && width == size.width as i32
        && height == size.height as i32
    {
        return;
    }
    if x != position.x || y != position.y {
        let _ = window.set_position(PhysicalPosition::new(x, y));
    }
    let _ = window.set_size(PhysicalSize::new(width.max(1) as u32, height.max(1) as u32));
}

fn side_snap_height(
    app: &AppHandle,
    window: &WebviewWindow,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
) -> i32 {
    let label = window.label();
    if !snap_enabled(app) {
        if let Ok(mut heights) = side_snap_heights().lock() {
            heights.remove(label);
        }
        return height;
    }
    let Ok(scale) = window.scale_factor() else {
        return height;
    };
    let Ok(monitors) = app.available_monitors() else {
        return height;
    };
    let pad_x = (CARD_PAD_X * scale).round() as i32;
    let pad_bottom = (CARD_PAD_BOTTOM * scale).round() as i32;
    let min_h = (140.0 * scale).round() as i32;
    let desired = side_snap_heights()
        .lock()
        .ok()
        .and_then(|heights| heights.get(label).copied())
        .unwrap_or(height)
        .max(height);
    let mut fitted = desired;
    for monitor in monitors {
        let area = monitor.work_area();
        let next = fit_side_snap_height(
            x,
            y,
            width,
            desired,
            pad_x,
            pad_bottom,
            area.position.x,
            area.size.width as i32,
            area.position.y.saturating_add(area.size.height as i32),
            min_h,
        );
        if next < fitted {
            fitted = next;
        }
    }
    if let Ok(mut heights) = side_snap_heights().lock() {
        if fitted < desired {
            heights.insert(label.to_string(), desired);
        } else {
            heights.remove(label);
        }
    }
    fitted
}

pub fn set_window_height(app: &AppHandle, label: &str, logical_height: i32) {
    let Some(window) = app.get_webview_window(label) else {
        return;
    };
    let Ok(size) = window.outer_size() else {
        return;
    };
    if let Ok(mut map) = height_sizing().lock() {
        map.insert(
            label.to_string(),
            Instant::now() + Duration::from_millis(300),
        );
    }
    let scale = window.scale_factor().unwrap_or(1.0).max(0.5);
    let mut height = ((f64::from(logical_height.max(96))) * scale)
        .round()
        .max(1.0) as i32;
    if let Ok(mut heights) = side_snap_heights().lock() {
        heights.insert(label.to_string(), height);
    }
    if let Ok(position) = window.outer_position() {
        height = side_snap_height(
            app,
            &window,
            position.x,
            position.y,
            size.width as i32,
            height,
        );
    }
    let width = size.width.max(1);
    let _ = window.set_size(PhysicalSize::new(width, height.max(1) as u32));
    if let Some(id) = label.strip_prefix("pin-") {
        if parks()
            .lock()
            .ok()
            .is_none_or(|parked| !parked.contains_key(label))
        {
            save_pin_frame(app, id, &window);
        }
    }
}
