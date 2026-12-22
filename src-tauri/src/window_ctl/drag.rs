use std::collections::{HashMap, HashSet};
use std::sync::atomic::Ordering;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize, WebviewWindow};

use super::geom::{
    closer_snap, closer_snap_x, fit_side_snap_height, memo_nears_strip, screen_edge_cue,
};
use super::{
    apply_pin_tab, contains, is_pin_strip, pin_label, place_at, resize_frame, save_pin_frame,
    slide_card_into_view, snap_enabled, snap_memo_edges, snap_screen_edges, ResizeEdge,
    CARD_HEIGHT, CARD_PAD_BOTTOM, CARD_PAD_TOP, CARD_PAD_X, EDGE_CATCH, PREVIEW, SETTINGS,
};
use crate::notes::{tab_at, PinTabHit};
use crate::state::AppState;
use crate::tray;

const MEMO_CATCH: i32 = 36;
const STACK_LIMIT: usize = 8;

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

pub(super) fn suppress_settle(label: &str, duration: Duration) {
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

pub(super) fn schedule_settle(app: &AppHandle, label: &str, note_id: Option<String>, resize: bool) {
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

fn settle_window(app: &AppHandle, label: &str, note_id: Option<&str>, resize: bool) {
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

fn snap_target_for_origin(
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

fn chain_contains(db: &crate::notes::Db, start: &str, target: &str) -> bool {
    let mut current = start.to_string();
    for _ in 0..STACK_LIMIT {
        if current == target {
            return true;
        }
        let Ok(Some(guest)) = db.guest_of(&current) else {
            return false;
        };
        current = guest.id;
    }
    false
}

const STACK_HOLD: Duration = Duration::from_millis(750);
const STACK_STILL_RADIUS: i32 = 10;

struct StackAim {
    host: String,
    anchor: (i32, i32),
    since: Instant,
    ready: bool,
}

fn stack_aims() -> &'static Mutex<HashMap<String, StackAim>> {
    static AIMS: LazyLock<Mutex<HashMap<String, StackAim>>> =
        LazyLock::new(|| Mutex::new(HashMap::new()));
    &AIMS
}

fn aim_pending(guest_id: &str) -> bool {
    stack_aims()
        .lock()
        .ok()
        .and_then(|aims| aims.get(guest_id).map(|_| ()))
        .is_some()
        || tab_aims()
            .lock()
            .ok()
            .and_then(|aims| aims.get(guest_id).map(|_| ()))
            .is_some()
}

pub(super) fn dragging() -> &'static Mutex<HashSet<String>> {
    static DRAGGING: LazyLock<Mutex<HashSet<String>>> =
        LazyLock::new(|| Mutex::new(HashSet::new()));
    &DRAGGING
}

pub(super) fn drag_active(label: &str) -> bool {
    dragging()
        .lock()
        .ok()
        .and_then(|labels| labels.get(label).map(|_| ()))
        .is_some()
}

fn corner_resizing() -> &'static Mutex<HashSet<String>> {
    static RESIZING: LazyLock<Mutex<HashSet<String>>> =
        LazyLock::new(|| Mutex::new(HashSet::new()));
    &RESIZING
}

fn resize_active(label: &str) -> bool {
    corner_resizing()
        .lock()
        .ok()
        .and_then(|labels| labels.get(label).map(|_| ()))
        .is_some()
}

#[cfg_attr(any(target_os = "macos", target_os = "windows"), allow(dead_code))]
fn start_native_resize(window: &WebviewWindow, edge: ResizeEdge) {
    use serde::de::{
        value::{Error, StrDeserializer},
        Deserialize,
    };
    let name = match edge {
        ResizeEdge::East => "East",
        ResizeEdge::North => "North",
        ResizeEdge::South => "South",
        ResizeEdge::West => "West",
        ResizeEdge::NorthEast => "NorthEast",
        ResizeEdge::NorthWest => "NorthWest",
        ResizeEdge::SouthEast => "SouthEast",
        ResizeEdge::SouthWest => "SouthWest",
    };
    if let Ok(direction) = Deserialize::deserialize(StrDeserializer::<Error>::new(name)) {
        let _ = window.as_ref().window().start_resize_dragging(direction);
    }
}

pub fn begin_corner_resize(
    app: AppHandle,
    label: String,
    edge: ResizeEdge,
    held: HeldButton,
    done: std::sync::mpsc::Sender<()>,
) {
    // As for a move: a memo that slid into view stays where the user puts it.
    if let Ok(mut parked) = parks().lock() {
        parked.remove(&label);
    }
    let finish = |done: std::sync::mpsc::Sender<()>| {
        let _ = done.send(());
    };
    let Some(window) = app.get_webview_window(&label) else {
        finish(done);
        return;
    };
    let (Ok(cursor), Ok(pos), Ok(size), Ok(scale)) = (
        app.cursor_position(),
        window.outer_position(),
        window.outer_size(),
        window.scale_factor(),
    ) else {
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        start_native_resize(&window, edge);
        finish(done);
        return;
    };
    if let Ok(mut labels) = corner_resizing().lock() {
        if !labels.insert(label.clone()) {
            finish(done);
            return;
        }
    }
    let start_x = cursor.x.round() as i32;
    let start_y = cursor.y.round() as i32;
    let start_win_x = pos.x;
    let start_win_y = pos.y;
    let start_w = size.width as i32;
    let start_h = size.height as i32;
    let min_w = (220.0 * scale).round().max(1.0) as i32;
    let min_h = (140.0 * scale).round().max(1.0) as i32;
    std::thread::spawn(move || {
        let started = Instant::now();
        let mut saw_down = false;
        let mut last_rect = (start_win_x, start_win_y, start_w, start_h);
        while started.elapsed() < Duration::from_secs(20) {
            let (tx, rx) = std::sync::mpsc::channel();
            let app2 = app.clone();
            let label2 = label.clone();
            let prev_rect = last_rect;
            let posted = app.run_on_main_thread(move || {
                let down = button_down(held);
                let mut next_rect = prev_rect;
                if let (Ok(cursor), Some(window)) =
                    (app2.cursor_position(), app2.get_webview_window(&label2))
                {
                    let dx = cursor.x.round() as i32 - start_x;
                    let dy = cursor.y.round() as i32 - start_y;
                    let (x, y, width, height) = resize_frame(
                        start_win_x,
                        start_win_y,
                        start_w,
                        start_h,
                        dx,
                        dy,
                        min_w,
                        min_h,
                        edge,
                    );
                    if (x, y) != (prev_rect.0, prev_rect.1) {
                        let _ = window.set_position(PhysicalPosition::new(x, y));
                    }
                    if (width, height) != (prev_rect.2, prev_rect.3) {
                        let _ = window
                            .set_size(PhysicalSize::new(width.max(1) as u32, height.max(1) as u32));
                    }
                    next_rect = (x, y, width, height);
                }
                let _ = tx.send((down, next_rect));
            });
            if posted.is_err() {
                break;
            }
            if let Ok((down, rect)) = rx.recv_timeout(Duration::from_millis(80)) {
                last_rect = rect;
                if down {
                    saw_down = true;
                } else if saw_down {
                    break;
                } else if started.elapsed() > Duration::from_millis(200) {
                    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
                    {
                        if let Ok(mut labels) = corner_resizing().lock() {
                            labels.remove(&label);
                        }
                        let app2 = app.clone();
                        let label2 = label.clone();
                        let _ = app.run_on_main_thread(move || {
                            if let Some(window) = app2.get_webview_window(&label2) {
                                start_native_resize(&window, edge);
                            }
                        });
                        finish(done);
                        return;
                    }
                    #[cfg(any(target_os = "macos", target_os = "windows"))]
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(12));
        }
        if let Ok(mut labels) = corner_resizing().lock() {
            labels.remove(&label);
        }
        let app2 = app.clone();
        let label2 = label.clone();
        let _ = app.run_on_main_thread(move || {
            schedule_settle(
                &app2,
                &label2,
                label2.strip_prefix("pin-").map(str::to_string),
                true,
            );
        });
        finish(done);
    });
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

pub fn begin_memo_drag(app: AppHandle, label: String) {
    if let Ok(mut parked) = parks().lock() {
        parked.remove(&label);
    }
    if let Ok(mut sent) = strip_cursors().lock() {
        sent.clear();
    }
    let Some(window) = app.get_webview_window(&label) else {
        return;
    };
    let (Ok(cursor), Ok(start_pos)) = (app.cursor_position(), window.outer_position()) else {
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        let _ = window.start_dragging();
        return;
    };
    let inserted = dragging()
        .lock()
        .map(|mut labels| labels.insert(label.clone()))
        .unwrap_or(false);
    if !inserted {
        return;
    }
    let grab_x = cursor.x.round() as i32 - start_pos.x;
    let grab_y = cursor.y.round() as i32 - start_pos.y;
    // The press put this memo in front of its level, which without always-on-top is the strip's.
    super::stacking::raise_strips(&app);
    std::thread::spawn(move || {
        let started = Instant::now();
        let mut saw_down = false;
        let mut last_pos = (start_pos.x, start_pos.y);
        while started.elapsed() < Duration::from_secs(20) {
            if !drag_active(&label) {
                return;
            }
            let (tx, rx) = std::sync::mpsc::channel();
            let app2 = app.clone();
            let label2 = label.clone();
            let prev_pos = last_pos;
            let posted = app.run_on_main_thread(move || {
                let down = left_button_down();
                let mut next_pos = prev_pos;
                if drag_active(&label2) {
                    if let (Ok(cursor), Some(window)) =
                        (app2.cursor_position(), app2.get_webview_window(&label2))
                    {
                        let raw_x = cursor.x.round() as i32 - grab_x;
                        let raw_y = cursor.y.round() as i32 - grab_y;
                        let (mut x, mut y) = (raw_x, raw_y);
                        let guest_id = label2.strip_prefix("pin-");
                        pulse_strip_cursor(&app2, &window);
                        if let Some(id) = guest_id {
                            if arm_tab_move(&app2, id) {
                                clear_aim(&app2, id);
                            } else {
                                arm_stack_attach(&app2, id, &window);
                            }
                        }
                        if snap_enabled(&app2) && !aim_pending(guest_id.unwrap_or("")) {
                            if let Some(snapped) =
                                snap_target_for_origin(&app2, &window, raw_x, raw_y)
                            {
                                x = snapped.0;
                                y = snapped.1;
                            }
                        }
                        #[cfg(target_os = "macos")]
                        if let Some(floor) = card_top_floor(
                            &app2,
                            &window,
                            cursor.x.round() as i32,
                            cursor.y.round() as i32,
                        ) {
                            y = y.max(floor);
                        }
                        if (x, y) != prev_pos {
                            let _ = window.set_position(PhysicalPosition::new(x, y));
                            // Send the cue with the move, not after the window reports it.
                            publish_screen_edges_at(&app2, &window, x, y);
                            next_pos = (x, y);
                        }
                    }
                }
                let _ = tx.send((down, next_pos));
            });
            if posted.is_err() {
                break;
            }
            if let Ok((down, pos)) = rx.recv_timeout(Duration::from_millis(80)) {
                last_pos = pos;
                if down {
                    saw_down = true;
                } else if saw_down {
                    break;
                } else if started.elapsed() > Duration::from_millis(200) {
                    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
                    if drag_active(&label) {
                        let app2 = app.clone();
                        let label2 = label.clone();
                        let _ = app.run_on_main_thread(move || {
                            finish_memo_drag(&app2, &label2);
                            if let Some(window) = app2.get_webview_window(&label2) {
                                let _ = window.start_dragging();
                            }
                        });
                        return;
                    }
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(12));
        }
        let app2 = app.clone();
        let label2 = label.clone();
        let _ = app.run_on_main_thread(move || {
            finish_memo_drag(&app2, &label2);
        });
    });
}

/// macOS: the card may meet the menu bar, but not slide under it where its
/// header could not be grabbed again.
#[cfg(target_os = "macos")]
fn card_top_floor(
    app: &AppHandle,
    window: &WebviewWindow,
    cursor_x: i32,
    cursor_y: i32,
) -> Option<i32> {
    let scale = window.scale_factor().ok()?;
    let monitor = monitor_containing(app, cursor_x, cursor_y)?;
    Some(monitor.work_area().position.y - (CARD_PAD_TOP * scale).round() as i32)
}

pub fn end_memo_drag(app: &AppHandle, label: &str) {
    finish_memo_drag(app, label);
}

fn finish_memo_drag(app: &AppHandle, label: &str) {
    let was_dragging = dragging()
        .lock()
        .map(|mut labels| labels.remove(label))
        .unwrap_or(false);
    let note_id = label.strip_prefix("pin-");
    if let Some(guest_id) = note_id {
        if let Ok(mut hosts) = drag_hosts().lock() {
            hosts.remove(guest_id);
        }
        clear_tab_aim(app, guest_id);
        if let Some(aim) = stack_aims()
            .lock()
            .ok()
            .and_then(|mut aims| aims.remove(guest_id))
        {
            show_aim(app, &aim.host, "off");
            if aim.ready {
                if let Some(window) = app.get_webview_window(label) {
                    if attach_if_covering(app, guest_id, &window, Some(&aim.host)) {
                        return;
                    }
                }
            }
        }
    }
    if was_dragging {
        settle_window(app, label, note_id, false);
    }
    for window in pin_strips(app) {
        emit_strip_cursor(&window, None);
    }
}

fn show_aim(app: &AppHandle, host_id: &str, mode: &str) {
    if let Some(window) = app.get_webview_window(&pin_label(host_id)) {
        let _ = window.emit("stack-aim", mode);
    }
}

fn clear_aim(app: &AppHandle, guest_id: &str) {
    if let Some(aim) = stack_aims()
        .lock()
        .ok()
        .and_then(|mut aims| aims.remove(guest_id))
    {
        show_aim(app, &aim.host, "off");
    }
}

/// Memos a dragged memo may stack onto. Looked up once per drag so the drag
/// loop does not query the database on every tick.
fn drag_hosts() -> &'static Mutex<HashMap<String, HashSet<String>>> {
    static HOSTS: LazyLock<Mutex<HashMap<String, HashSet<String>>>> =
        LazyLock::new(|| Mutex::new(HashMap::new()));
    &HOSTS
}

fn stack_hosts_for(app: &AppHandle, guest_id: &str) -> HashSet<String> {
    if let Some(hosts) = drag_hosts()
        .lock()
        .ok()
        .and_then(|hosts| hosts.get(guest_id).cloned())
    {
        return hosts;
    }
    let db = app.state::<AppState>().db.clone();
    let hosts: HashSet<String> = app
        .webview_windows()
        .into_keys()
        .filter_map(|label| label.strip_prefix("pin-").map(str::to_string))
        .filter(|id| id != guest_id && stack_host_allowed(&db, guest_id, id))
        .collect();
    if let Ok(mut cache) = drag_hosts().lock() {
        cache.insert(guest_id.to_string(), hosts.clone());
    }
    hosts
}

fn stack_host_allowed(db: &crate::notes::Db, guest_id: &str, id: &str) -> bool {
    // A window can outlive its memo for a moment, to offer Undo. Nothing may stack on that.
    let Ok(Some(host)) = db.get(id) else {
        return false;
    };
    host.stack_host.is_none() && !chain_contains(db, guest_id, id)
}

fn arm_stack_attach(app: &AppHandle, guest_id: &str, window: &WebviewWindow) {
    let hosts = stack_hosts_for(app, guest_id);
    let target = stack_target(app, guest_id, window, Some(&hosts));
    let cursor = app
        .cursor_position()
        .ok()
        .map(|point| (point.x.round() as i32, point.y.round() as i32))
        .unwrap_or((0, 0));
    let mut aims = stack_aims()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    match target {
        Some(host) => {
            if let Some(aim) = aims.get_mut(guest_id) {
                if aim.host == host {
                    let moved = (cursor.0 - aim.anchor.0).abs() > STACK_STILL_RADIUS
                        || (cursor.1 - aim.anchor.1).abs() > STACK_STILL_RADIUS;
                    if moved && !aim.ready {
                        aim.anchor = cursor;
                        aim.since = Instant::now();
                        return;
                    }
                    if !aim.ready && aim.since.elapsed() >= STACK_HOLD {
                        aim.ready = true;
                        show_aim(app, &host, "ready");
                    }
                    return;
                }
            }
            if let Some(previous) = aims.remove(guest_id) {
                show_aim(app, &previous.host, "off");
            }
            show_aim(app, &host, "hold");
            aims.insert(
                guest_id.to_string(),
                StackAim {
                    host,
                    anchor: cursor,
                    since: Instant::now(),
                    ready: false,
                },
            );
        }
        None => {
            if let Some(previous) = aims.remove(guest_id) {
                show_aim(app, &previous.host, "off");
            }
        }
    }
}

struct TabAim {
    tab: String,
    anchor: (i32, i32),
    since: Instant,
    ready: bool,
}

fn tab_hits() -> &'static Mutex<HashMap<String, Vec<PinTabHit>>> {
    static HITS: LazyLock<Mutex<HashMap<String, Vec<PinTabHit>>>> =
        LazyLock::new(|| Mutex::new(HashMap::new()));
    &HITS
}

fn tab_aims() -> &'static Mutex<HashMap<String, TabAim>> {
    static AIMS: LazyLock<Mutex<HashMap<String, TabAim>>> =
        LazyLock::new(|| Mutex::new(HashMap::new()));
    &AIMS
}

pub fn set_pin_tab_hits(label: String, hits: Vec<PinTabHit>) {
    if let Ok(mut stored) = tab_hits().lock() {
        stored.insert(label, hits);
    }
}

/// The strip's window moved under its tabs; keep the known tab positions right.
pub(super) fn shift_tab_hits(label: &str, dx: f64, dy: f64) {
    if let Ok(mut stored) = tab_hits().lock() {
        for hit in stored.get_mut(label).into_iter().flatten() {
            hit.x += dx;
            hit.y += dy;
        }
    }
}

fn pin_strips(app: &AppHandle) -> Vec<WebviewWindow> {
    app.webview_windows()
        .into_iter()
        .filter(|(label, _)| is_pin_strip(label))
        .map(|(_, window)| window)
        .collect()
}

type StripCursor = Option<(i32, i32)>;

fn strip_cursors() -> &'static Mutex<HashMap<String, StripCursor>> {
    static SENT: LazyLock<Mutex<HashMap<String, StripCursor>>> =
        LazyLock::new(|| Mutex::new(HashMap::new()));
    &SENT
}

/// The visible card of a memo window, without its shadow gutter.
fn memo_card(window: &WebviewWindow) -> Option<(i32, i32, i32, i32)> {
    let position = window.outer_position().ok()?;
    let size = window.outer_size().ok()?;
    let scale = window.scale_factor().ok()?;
    let px = |logical: f64| (logical * scale).round() as i32;
    Some((
        position.x + px(CARD_PAD_X),
        position.y + px(CARD_PAD_TOP),
        size.width as i32 - 2 * px(CARD_PAD_X),
        size.height as i32 - px(CARD_PAD_TOP) - px(CARD_PAD_BOTTOM),
    ))
}

/// The drag loop runs at ~80 Hz; only tell a strip when its cursor changed.
fn emit_strip_cursor(window: &WebviewWindow, local: Option<(i32, i32)>) {
    if let Ok(mut sent) = strip_cursors().lock() {
        if sent.get(window.label()) == Some(&local) {
            return;
        }
        sent.insert(window.label().to_string(), local);
    }
    let _ = window.emit_to(window.label(), "window-cursor", local);
}

/// Opens a strip that the dragged memo comes close to, so its tabs are there to aim at.
fn pulse_strip_cursor(app: &AppHandle, memo: &WebviewWindow) {
    let Ok(cursor) = app.cursor_position() else {
        return;
    };
    let pointer = (cursor.x.round() as i32, cursor.y.round() as i32);
    let card = memo_card(memo).unwrap_or((pointer.0, pointer.1, 0, 0));
    for window in pin_strips(app) {
        if !window.is_visible().unwrap_or(false) {
            emit_strip_cursor(&window, None);
            continue;
        }
        let (Ok(position), Ok(size)) = (window.outer_position(), window.outer_size()) else {
            continue;
        };
        let scale = window.scale_factor().unwrap_or(1.0).max(0.01);
        let strip = (
            position.x,
            position.y,
            size.width as i32,
            size.height as i32,
        );
        if memo_nears_strip(strip, pointer, card, scale) {
            emit_strip_cursor(
                &window,
                Some((
                    ((cursor.x - f64::from(position.x)) / scale).round() as i32,
                    ((cursor.y - f64::from(position.y)) / scale).round() as i32,
                )),
            );
        } else {
            emit_strip_cursor(&window, None);
        }
    }
}

fn tab_under_cursor(app: &AppHandle) -> Option<String> {
    let cursor = app.cursor_position().ok()?;
    let locals: Vec<(String, f64, f64)> = app
        .webview_windows()
        .into_iter()
        .filter(|(label, window)| is_pin_strip(label) && window.is_visible().unwrap_or(false))
        .filter_map(|(label, window)| {
            let position = window.outer_position().ok()?;
            let scale = window.scale_factor().unwrap_or(1.0).max(0.01);
            Some((
                label,
                (cursor.x - f64::from(position.x)) / scale,
                (cursor.y - f64::from(position.y)) / scale,
            ))
        })
        .collect();
    let hits = tab_hits().lock().ok()?;
    for (label, x, y) in locals {
        if let Some(id) = hits.get(&label).and_then(|list| tab_at(list, x, y)) {
            return Some(id.to_string());
        }
    }
    None
}

fn show_tab_aim(app: &AppHandle, tab_id: &str, mode: &str) {
    for window in pin_strips(app) {
        let _ = window.emit_to(window.label(), "pin-tab-aim", (tab_id, mode));
    }
}

fn clear_tab_aim(app: &AppHandle, guest_id: &str) {
    if let Some(aim) = tab_aims()
        .lock()
        .ok()
        .and_then(|mut aims| aims.remove(guest_id))
    {
        show_tab_aim(app, &aim.tab, "off");
    }
}

fn note_on_tab(app: &AppHandle, note_id: &str, tab_id: &str) -> bool {
    app.state::<AppState>()
        .db
        .pin_tabs()
        .ok()
        .and_then(|state| {
            state
                .tabs
                .iter()
                .find(|tab| tab.id == tab_id)
                .map(|tab| tab.notes.iter().any(|note| note.id == note_id))
        })
        .unwrap_or(false)
}

fn commit_tab_move(app: &AppHandle, note_id: &str, tab_id: &str) {
    if app
        .state::<AppState>()
        .db
        .move_pinned_note_to_tab(note_id, tab_id)
        .is_err()
    {
        return;
    }
    apply_pin_tab(app);
    let _ = app.emit("pin-tabs-changed", ());
    tray::refresh(app);
    show_tab_aim(app, tab_id, "ready");
}

fn arm_tab_move(app: &AppHandle, guest_id: &str) -> bool {
    let Some(tab_id) = tab_under_cursor(app) else {
        clear_tab_aim(app, guest_id);
        return false;
    };
    if note_on_tab(app, guest_id, &tab_id) {
        let keep_ready = tab_aims().lock().ok().is_some_and(|aims| {
            aims.get(guest_id)
                .is_some_and(|aim| aim.ready && aim.tab == tab_id)
        });
        if !keep_ready {
            clear_tab_aim(app, guest_id);
        }
        return true;
    }
    let cursor = app
        .cursor_position()
        .ok()
        .map(|point| (point.x.round() as i32, point.y.round() as i32))
        .unwrap_or((0, 0));
    let mut aims = tab_aims()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(aim) = aims.get_mut(guest_id) {
        if aim.tab == tab_id {
            let moved = (cursor.0 - aim.anchor.0).abs() > STACK_STILL_RADIUS
                || (cursor.1 - aim.anchor.1).abs() > STACK_STILL_RADIUS;
            if moved && !aim.ready {
                aim.anchor = cursor;
                aim.since = Instant::now();
                return true;
            }
            if !aim.ready && aim.since.elapsed() >= STACK_HOLD {
                aim.ready = true;
                drop(aims);
                commit_tab_move(app, guest_id, &tab_id);
            }
            return true;
        }
    }
    if let Some(previous) = aims.remove(guest_id) {
        show_tab_aim(app, &previous.tab, "off");
    }
    show_tab_aim(app, &tab_id, "hold");
    aims.insert(
        guest_id.to_string(),
        TabAim {
            tab: tab_id,
            anchor: cursor,
            since: Instant::now(),
            ready: false,
        },
    );
    true
}

const STACK_NOTE_OPEN_H: f64 = 420.0;
const STACK_NOTE_BAR_H: f64 = 52.0;

pub(super) fn resize_stack_window(app: &AppHandle, root_id: &str) {
    resize_stack_window_with_open(app, root_id, None);
}

fn resize_stack_window_with_open(app: &AppHandle, root_id: &str, held_open: Option<&str>) {
    let label = pin_label(root_id);
    if app.get_webview_window(&label).is_none() {
        return;
    }
    let db = app.state::<AppState>().db.clone();
    let Ok(Some(root_note)) = db.get(root_id) else {
        return;
    };
    let chain = db.chain_after(root_id).unwrap_or_default();
    let root_bar = root_note.collapsed && held_open != Some(root_id);
    let mut opens = if root_bar { 0usize } else { 1usize };
    let mut bars = if root_bar { 1usize } else { 0usize };
    for note in &chain {
        if note.collapsed && held_open != Some(note.id.as_str()) {
            bars += 1;
        } else {
            opens += 1;
        }
    }
    let logical_height = (CARD_PAD_TOP
        + CARD_PAD_BOTTOM
        + (opens as f64) * STACK_NOTE_OPEN_H
        + (bars as f64) * STACK_NOTE_BAR_H)
        .round() as i32;
    set_window_height(app, &label, logical_height);
}

fn attach_if_covering(
    app: &AppHandle,
    guest_id: &str,
    window: &WebviewWindow,
    preferred_host: Option<&str>,
) -> bool {
    let Some(root_id) =
        stack_target(app, guest_id, window, None).or_else(|| preferred_host.map(str::to_string))
    else {
        return false;
    };
    let db = app.state::<AppState>().db.clone();
    if chain_contains(&db, guest_id, &root_id) {
        return false;
    }
    let Ok(tail) = db.stack_tail(&root_id) else {
        return false;
    };
    if tail == guest_id {
        return false;
    }
    let incoming = db
        .chain_after(guest_id)
        .map(|chain| chain.len())
        .unwrap_or(0);
    let already = db
        .chain_after(&root_id)
        .map(|chain| chain.len())
        .unwrap_or(0);
    if already + 1 + incoming > STACK_LIMIT {
        return false;
    }
    if db.set_stack_host(guest_id, Some(&tail)).is_err() {
        return false;
    }
    let total = already + 1 + incoming + 1;
    let held_open = if total >= 4 {
        let _ = db.set_collapsed(&root_id, true);
        if let Ok(chain) = db.chain_after(&root_id) {
            for note in chain {
                let _ = db.set_collapsed(&note.id, true);
            }
        }
        Some(guest_id)
    } else {
        None
    };
    let extra = card_logical_height(window);
    resize_stack_window_with_open(app, &root_id, held_open);
    let _ = app.emit("stack-changed", extra);
    super::pin::close_pinned(app, guest_id);
    if let Some(host_window) = app.get_webview_window(&pin_label(&root_id)) {
        let _ = host_window.set_focus();
    }
    true
}

fn card_logical_height(window: &WebviewWindow) -> i32 {
    let Ok(size) = window.outer_size() else {
        return 0;
    };
    let Ok(scale) = window.scale_factor() else {
        return 0;
    };
    let pad = ((CARD_PAD_TOP + CARD_PAD_BOTTOM) * scale).round() as i32;
    let card = size.height as i32 - pad;
    if scale <= f64::EPSILON {
        return card.max(1);
    }
    (card.max(1) as f64 / scale).round() as i32
}

fn stack_target(
    app: &AppHandle,
    guest_id: &str,
    _window: &WebviewWindow,
    hosts: Option<&HashSet<String>>,
) -> Option<String> {
    let db = app.state::<AppState>().db.clone();
    let cursor = app
        .cursor_position()
        .ok()
        .map(|point| (point.x.round() as i32, point.y.round() as i32))?;
    let mut best: Option<(i64, String)> = None;
    for (label, other) in app.webview_windows() {
        let Some(id) = label.strip_prefix("pin-") else {
            continue;
        };
        if id == guest_id || !other.is_visible().unwrap_or(false) {
            continue;
        }
        let allowed = match hosts {
            Some(hosts) => hosts.contains(id),
            None => stack_host_allowed(&db, guest_id, id),
        };
        if !allowed {
            continue;
        }
        let Ok(other_pos) = other.outer_position() else {
            continue;
        };
        let Ok(other_size) = other.outer_size() else {
            continue;
        };
        let Ok(scale) = other.scale_factor() else {
            continue;
        };
        let pad_x = (CARD_PAD_X * scale).round() as i32;
        let pad_top = (CARD_PAD_TOP * scale).round() as i32;
        let left = other_pos.x + pad_x;
        let top = other_pos.y + pad_top;
        let width = (other_size.width as i32 - pad_x.saturating_mul(2)).max(1);
        let height =
            (other_size.height as i32 - pad_top - (CARD_PAD_BOTTOM * scale).round() as i32).max(1);
        let inset_x = (24.0 * scale).round().min(f64::from(width) * 0.2) as i32;
        let inset_y = (16.0 * scale).round().min(f64::from(height) * 0.2) as i32;
        let point_inside = |(px, py): (i32, i32)| {
            px >= left + inset_x
                && px < left + width - inset_x
                && py >= top + inset_y
                && py < top + height - inset_y
        };
        if !point_inside(cursor) {
            continue;
        }
        let cx = left + width / 2;
        let cy = top + height / 2;
        let dx = i64::from(cursor.0) - i64::from(cx);
        let dy = i64::from(cursor.1) - i64::from(cy);
        let dist = dx * dx + dy * dy;
        if best.as_ref().is_none_or(|(best_dist, best_id)| {
            dist < *best_dist || (dist == *best_dist && id < best_id.as_str())
        }) {
            best = Some((dist, id.to_string()));
        }
    }
    best.map(|(_, id)| id)
}

pub fn detach_guest(
    app: &AppHandle,
    guest_id: &str,
    at: Option<(i32, i32, i32, i32)>,
    shown_theme: Option<&str>,
    follow: Option<(i32, i32, i32)>,
) {
    let db = app.state::<AppState>().db.clone();
    let parent = db
        .get(guest_id)
        .ok()
        .flatten()
        .and_then(|note| note.stack_host);
    let Some(parent) = parent else {
        return;
    };
    let root = db.stack_root_id(&parent).unwrap_or(parent.clone());
    let host_opacity = db
        .get(&root)
        .ok()
        .flatten()
        .map(|note| note.opacity)
        .unwrap_or(100);
    keep_stack_look(&db, guest_id, host_opacity, shown_theme);
    if let Ok(chain) = db.chain_after(guest_id) {
        for note in chain {
            keep_stack_look(&db, &note.id, host_opacity, shown_theme);
        }
    }
    if db.set_stack_host(guest_id, None).is_err() {
        return;
    }
    let _ = db.set_collapsed(guest_id, false);
    if let Some(place) = at {
        if let Ok(mut pending) = place_at().lock() {
            pending.insert(guest_id.to_string(), place);
        }
    }
    if follow.is_some() {
        if let Ok(mut active) = following().lock() {
            active.insert(guest_id.to_string());
        }
    }
    super::pin::open_pinned(app, guest_id);
    if app.get_webview_window(&pin_label(&root)).is_some() {
        resize_stack_window(app, &root);
        let _ = app.emit("stack-changed", 0_i32);
    }
    if let Some((grab_x, grab_y, pull)) = follow {
        let (origin_x, origin_y) = at.map(|(x, y, _, _)| (x, y)).unwrap_or((0, 0));
        follow_detached(
            app.clone(),
            guest_id.to_string(),
            parent,
            origin_x,
            origin_y,
            grab_x,
            grab_y,
            pull.max(1),
        );
    }
}

fn keep_stack_look(db: &crate::notes::Db, id: &str, opacity: u8, shown_theme: Option<&str>) {
    let Ok(Some(note)) = db.get(id) else {
        return;
    };
    let theme = note.theme.as_deref().or(shown_theme);
    let _ = db.save_look(
        id,
        opacity,
        note.hue_light,
        note.hue_dark,
        &note.swatches,
        theme,
        note.coder,
    );
}

fn following() -> &'static Mutex<HashSet<String>> {
    static FOLLOWING: LazyLock<Mutex<HashSet<String>>> =
        LazyLock::new(|| Mutex::new(HashSet::new()));
    &FOLLOWING
}

pub(super) fn follow_active(id: &str) -> bool {
    following()
        .lock()
        .ok()
        .and_then(|ids| ids.get(id).map(|_| ()))
        .is_some()
}

#[allow(clippy::too_many_arguments)]
fn follow_detached(
    app: AppHandle,
    guest_id: String,
    parent: String,
    origin_x: i32,
    origin_y: i32,
    grab_x: i32,
    grab_y: i32,
    pull: i32,
) {
    let pull_sq = i64::from(pull) * i64::from(pull);
    std::thread::spawn(move || {
        let mut last = (origin_x, origin_y);
        let started = Instant::now();
        let mut saw_down = false;
        while started.elapsed() < Duration::from_secs(20) {
            let (tx, rx) = std::sync::mpsc::channel();
            let app2 = app.clone();
            let id = guest_id.clone();
            let posted = app.run_on_main_thread(move || {
                let down = left_button_down();
                let point = app2.cursor_position().ok().map(|cursor| {
                    let raw_x = cursor.x.round() as i32 - grab_x;
                    let raw_y = cursor.y.round() as i32 - grab_y;
                    let dx = i64::from(raw_x) - i64::from(origin_x);
                    let dy = i64::from(raw_y) - i64::from(origin_y);
                    let pulled_far = dx * dx + dy * dy >= pull_sq;
                    let (mut x, mut y) = (raw_x, raw_y);
                    if let Some(window) = app2.get_webview_window(&pin_label(&id)) {
                        if pulled_far {
                            arm_stack_attach(&app2, &id, &window);
                            if snap_enabled(&app2) && !aim_pending(&id) {
                                if let Some(snapped) =
                                    snap_target_for_origin(&app2, &window, raw_x, raw_y)
                                {
                                    x = snapped.0;
                                    y = snapped.1;
                                }
                            }
                        } else {
                            clear_aim(&app2, &id);
                        }
                        let _ = window.set_position(PhysicalPosition::new(x, y));
                    }
                    (raw_x, raw_y)
                });
                let _ = tx.send((down, point));
            });
            if posted.is_err() {
                break;
            }
            if let Ok((down, maybe_point)) = rx.recv_timeout(Duration::from_millis(80)) {
                if let Some(point) = maybe_point {
                    last = point;
                }
                if down {
                    saw_down = true;
                } else if saw_down || started.elapsed() > Duration::from_millis(200) {
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(12));
        }
        let dx = i64::from(last.0) - i64::from(origin_x);
        let dy = i64::from(last.1) - i64::from(origin_y);
        let pulled = dx * dx + dy * dy >= pull_sq;
        let app2 = app.clone();
        let id = guest_id.clone();
        let parent = parent.clone();
        let _ = app.run_on_main_thread(move || {
            if let Ok(mut active) = following().lock() {
                active.remove(&id);
            }
            let db = app2.state::<AppState>().db.clone();
            if !pulled {
                clear_aim(&app2, &id);
                let _ = db.set_stack_host(&id, Some(&parent));
                super::pin::close_pinned(&app2, &id);
                let root = db.stack_root_id(&parent).unwrap_or(parent);
                if app2.get_webview_window(&pin_label(&root)).is_some() {
                    resize_stack_window(&app2, &root);
                    let _ = app2.emit("stack-changed", 0_i32);
                }
                return;
            }
            let label = pin_label(&id);
            if let Some(aim) = stack_aims()
                .lock()
                .ok()
                .and_then(|mut aims| aims.remove(&id))
            {
                show_aim(&app2, &aim.host, "off");
                if aim.ready {
                    if let Some(window) = app2.get_webview_window(&label) {
                        if attach_if_covering(&app2, &id, &window, Some(&aim.host)) {
                            return;
                        }
                    }
                }
            }
            settle_window(&app2, &label, Some(&id), false);
        });
    });
}

/// The mouse button that a drag follows, as the user has set up the mouse.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeldButton {
    Left,
    Right,
}

pub(super) fn left_button_down() -> bool {
    button_down(HeldButton::Left)
}

#[cfg(target_os = "macos")]
fn button_down(button: HeldButton) -> bool {
    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGEventSourceButtonState(state_id: i32, button: u32) -> u8;
    }
    let number = match button {
        HeldButton::Left => 0,
        HeldButton::Right => 1,
    };
    unsafe { CGEventSourceButtonState(0, number) != 0 }
}

#[cfg(target_os = "windows")]
fn button_down(button: HeldButton) -> bool {
    const VK_LBUTTON: i32 = 0x01;
    const VK_RBUTTON: i32 = 0x02;
    const SM_SWAPBUTTON: i32 = 23;
    #[link(name = "user32")]
    extern "system" {
        fn GetAsyncKeyState(key: i32) -> i16;
        fn GetSystemMetrics(index: i32) -> i32;
    }
    unsafe {
        let swapped = GetSystemMetrics(SM_SWAPBUTTON) != 0;
        let vk = if (button == HeldButton::Right) != swapped {
            VK_RBUTTON
        } else {
            VK_LBUTTON
        };
        GetAsyncKeyState(vk) < 0
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn button_down(button: HeldButton) -> bool {
    use std::ffi::c_void;

    const GDK_BUTTON1_MASK: u32 = 1 << 8;
    const GDK_BUTTON3_MASK: u32 = 1 << 10;
    let wanted = match button {
        HeldButton::Left => GDK_BUTTON1_MASK,
        HeldButton::Right => GDK_BUTTON3_MASK,
    };

    #[link(name = "gdk-3")]
    unsafe extern "C" {
        fn gdk_display_get_default() -> *mut c_void;
        fn gdk_display_get_default_seat(display: *mut c_void) -> *mut c_void;
        fn gdk_seat_get_pointer(seat: *mut c_void) -> *mut c_void;
        fn gdk_get_default_root_window() -> *mut c_void;
        fn gdk_device_get_state(
            device: *mut c_void,
            window: *mut c_void,
            axes: *mut f64,
            mask: *mut u32,
        );
    }

    unsafe {
        let display = gdk_display_get_default();
        if display.is_null() {
            return false;
        }
        let seat = gdk_display_get_default_seat(display);
        if seat.is_null() {
            return false;
        }
        let pointer = gdk_seat_get_pointer(seat);
        if pointer.is_null() {
            return false;
        }
        let root = gdk_get_default_root_window();
        if root.is_null() {
            return false;
        }
        let mut mask: u32 = 0;
        gdk_device_get_state(pointer, root, std::ptr::null_mut(), &mut mask);
        mask & wanted != 0
    }
}

pub fn prepare_remove(app: &AppHandle, id: &str) {
    let db = app.state::<AppState>().db.clone();
    let host_note = db.get(id).ok().flatten();
    let parent = host_note.as_ref().and_then(|note| note.stack_host.clone());
    let child = db.guest_of(id).ok().flatten();
    if let Some(child) = &child {
        let _ = db.set_stack_host(&child.id, parent.as_deref());
    }
    if let Some(parent) = parent {
        let _ = db.set_stack_host(id, None);
        let root = db.stack_root_id(&parent).unwrap_or(parent);
        if app.get_webview_window(&pin_label(&root)).is_some() {
            resize_stack_window(app, &root);
            let _ = app.emit("stack-changed", 0_i32);
        }
    } else if let Some(child) = child {
        if let Some(host) = &host_note {
            keep_stack_look(&db, &child.id, host.opacity, host.theme.as_deref());
        }
        let child_collapsed = child.collapsed;
        let tail_len = db
            .chain_after(&child.id)
            .map(|chain| chain.len())
            .unwrap_or(0);
        let frame = app
            .get_webview_window(&pin_label(id))
            .and_then(|win| {
                let pos = win.outer_position().ok()?;
                let size = win.outer_size().ok()?;
                let scale = win.scale_factor().unwrap_or(1.0);
                let h = if tail_len == 0 && !child_collapsed {
                    (CARD_HEIGHT * scale).round() as i32
                } else {
                    size.height as i32
                };
                Some((pos.x, pos.y, size.width as i32, h))
            })
            .or_else(|| {
                let note = host_note?;
                let h = if tail_len == 0 && !child_collapsed {
                    CARD_HEIGHT as i32
                } else {
                    note.win_h?
                };
                Some((note.win_x?, note.win_y?, note.win_w?, h))
            });
        if let Some(frame) = frame {
            if let Ok(mut pending) = place_at().lock() {
                pending.insert(child.id.clone(), frame);
            }
        }
        super::pin::open_pin(app, &child.id);
    }
}

pub(super) struct Park {
    home_x: i32,
    home_y: i32,
    ticket: u64,
    quiet_until: Instant,
}

pub(super) fn parks() -> &'static Mutex<HashMap<String, Park>> {
    static PARKS: LazyLock<Mutex<HashMap<String, Park>>> =
        LazyLock::new(|| Mutex::new(HashMap::new()));
    &PARKS
}

fn park_quiet(label: &str) -> bool {
    parks()
        .lock()
        .ok()
        .and_then(|parked| {
            parked
                .get(label)
                .map(|park| park.quiet_until > Instant::now())
        })
        .unwrap_or(false)
}

fn gliding() -> &'static Mutex<HashMap<String, u64>> {
    static GLIDING: LazyLock<Mutex<HashMap<String, u64>>> =
        LazyLock::new(|| Mutex::new(HashMap::new()));
    &GLIDING
}

fn begin_glide(app: &AppHandle, label: &str, ticket: u64) {
    if let Ok(mut gliding) = gliding().lock() {
        gliding.insert(label.to_string(), ticket);
    }
    if let Some(window) = app.get_webview_window(label) {
        hide_screen_edges(&window);
    }
}

fn end_glide(app: &AppHandle, label: &str, ticket: u64) {
    let ended = gliding().lock().ok().is_some_and(|mut gliding| {
        if gliding.get(label) != Some(&ticket) {
            return false;
        }
        gliding.remove(label);
        true
    });
    if !ended {
        return;
    }
    if let Some(window) = app.get_webview_window(label) {
        publish_screen_edges(app, &window);
    }
}

#[allow(clippy::too_many_arguments)]
fn glide_window(
    app: AppHandle,
    label: String,
    ticket: u64,
    from_x: i32,
    from_y: i32,
    to_x: i32,
    to_y: i32,
    clear: bool,
) {
    begin_glide(&app, &label, ticket);
    tauri::async_runtime::spawn(async move {
        let steps = 8;
        for step in 1..=steps {
            tokio::time::sleep(Duration::from_millis(20)).await;
            let t = step as f64 / steps as f64;
            let eased = 1.0 - (1.0 - t).powi(3);
            let x = from_x + ((to_x - from_x) as f64 * eased).round() as i32;
            let y = from_y + ((to_y - from_y) as f64 * eased).round() as i32;
            let done = step == steps;
            let app2 = app.clone();
            let label2 = label.clone();
            let _ = app.run_on_main_thread(move || {
                let current = parks().lock().ok().and_then(|parked| {
                    parked
                        .get(&label2)
                        .filter(|park| park.ticket == ticket)
                        .map(|_| ())
                });
                if current.is_none() || drag_active(&label2) {
                    end_glide(&app2, &label2, ticket);
                    return;
                }
                if let Some(window) = app2.get_webview_window(&label2) {
                    let _ = window.set_position(PhysicalPosition::new(x, y));
                }
                if done && clear {
                    if let Ok(mut parked) = parks().lock() {
                        if parked
                            .get(&label2)
                            .is_some_and(|park| park.ticket == ticket)
                        {
                            parked.remove(&label2);
                        }
                    }
                }
                if done {
                    end_glide(&app2, &label2, ticket);
                }
            });
        }
    });
}

pub fn slide_into_view(app: &AppHandle, label: &str) {
    let Some(window) = app.get_webview_window(label) else {
        return;
    };
    let Ok(size) = window.outer_size() else {
        return;
    };
    slide_into_view_sized(app, label, size.width as i32, size.height as i32);
}

pub(super) fn slide_into_view_sized(app: &AppHandle, label: &str, outer_w: i32, outer_h: i32) {
    if drag_active(label)
        || resize_active(label)
        || follow_active(label.strip_prefix("pin-").unwrap_or(""))
    {
        return;
    }
    let Some(window) = app.get_webview_window(label) else {
        return;
    };
    if !window.is_visible().unwrap_or(false) {
        return;
    }
    let Ok(position) = window.outer_position() else {
        return;
    };
    let Ok(scale) = window.scale_factor() else {
        return;
    };
    let Some(monitor) = monitor_containing(app, position.x, position.y) else {
        return;
    };
    let area = monitor.work_area();
    if outer_w >= area.size.width as i32 || outer_h >= area.size.height as i32 {
        return;
    }
    let pad_x = (CARD_PAD_X * scale).round() as i32;
    let pad_top = (CARD_PAD_TOP * scale).round() as i32;
    let pad_bottom = (CARD_PAD_BOTTOM * scale).round() as i32;
    let left = position.x + pad_x;
    let top = position.y + pad_top;
    let width = (outer_w - pad_x.saturating_mul(2)).max(1);
    let height = (outer_h - pad_top - pad_bottom).max(1);
    let Some((next_left, next_top)) = slide_card_into_view(
        left,
        top,
        width,
        height,
        area.position.x,
        area.position.y,
        area.size.width as i32,
        area.size.height as i32,
    ) else {
        return;
    };
    let target_x = next_left - pad_x;
    let target_y = next_top - pad_top;
    if (target_x - position.x).abs() <= 1 && (target_y - position.y).abs() <= 1 {
        return;
    }
    let ticket = {
        let Ok(mut parked) = parks().lock() else {
            return;
        };
        let home_x = parked
            .get(label)
            .map(|park| park.home_x)
            .unwrap_or(position.x);
        let home_y = parked
            .get(label)
            .map(|park| park.home_y)
            .unwrap_or(position.y);
        let ticket = parked
            .get(label)
            .map(|park| park.ticket)
            .unwrap_or(0)
            .wrapping_add(1);
        parked.insert(
            label.to_string(),
            Park {
                home_x,
                home_y,
                ticket,
                quiet_until: Instant::now() + Duration::from_millis(500),
            },
        );
        ticket
    };
    glide_window(
        app.clone(),
        label.to_string(),
        ticket,
        position.x,
        position.y,
        target_x,
        target_y,
        false,
    );
}

pub fn slide_back(app: &AppHandle, label: &str) {
    if drag_active(label) || resize_active(label) {
        if let Ok(mut parked) = parks().lock() {
            parked.remove(label);
        }
        return;
    }
    let Some(window) = app.get_webview_window(label) else {
        return;
    };
    let Ok(position) = window.outer_position() else {
        return;
    };
    let (home_x, home_y, ticket) = {
        let Ok(mut parked) = parks().lock() else {
            return;
        };
        let Some(park) = parked.get(label) else {
            return;
        };
        if (position.x - park.home_x).abs() <= 1 && (position.y - park.home_y).abs() <= 1 {
            parked.remove(label);
            return;
        }
        let ticket = park.ticket.wrapping_add(1);
        let home = (park.home_x, park.home_y, ticket);
        if let Some(park) = parked.get_mut(label) {
            park.ticket = ticket;
            park.quiet_until = Instant::now() + Duration::from_millis(500);
        }
        home
    };
    glide_window(
        app.clone(),
        label.to_string(),
        ticket,
        position.x,
        position.y,
        home_x,
        home_y,
        true,
    );
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HoverStep {
    Idle,
    Reveal,
    Restore,
}

/// What to do when the cursor enters or leaves a memo that is not the active window.
pub fn offscreen_hover_step(was_over: bool, is_over: bool, focused: bool) -> HoverStep {
    if focused || is_over == was_over {
        HoverStep::Idle
    } else if is_over {
        HoverStep::Reveal
    } else {
        HoverStep::Restore
    }
}

fn hover_over() -> &'static Mutex<HashSet<String>> {
    static OVER: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(|| Mutex::new(HashSet::new()));
    &OVER
}

fn hover_cursors() -> &'static Mutex<HashMap<String, (i32, i32)>> {
    static CURSORS: LazyLock<Mutex<HashMap<String, (i32, i32)>>> =
        LazyLock::new(|| Mutex::new(HashMap::new()));
    &CURSORS
}

fn clear_hover_cursors(app: &AppHandle) {
    let Ok(mut cursors) = hover_cursors().lock() else {
        return;
    };
    for (label, _) in cursors.drain() {
        if let Some(window) = app.get_webview_window(&label) {
            let _ = window.emit_to(&label, "window-cursor", Option::<(i32, i32)>::None);
        }
    }
}

fn gesture_blocks_hover() -> bool {
    let dragging = dragging()
        .lock()
        .ok()
        .is_some_and(|labels| !labels.is_empty());
    let resizing = corner_resizing()
        .lock()
        .ok()
        .is_some_and(|labels| !labels.is_empty());
    dragging || resizing
}

fn tick_offscreen_hover(app: &AppHandle) {
    if gesture_blocks_hover() {
        if let Ok(mut over) = hover_over().lock() {
            over.clear();
        }
        clear_hover_cursors(app);
        return;
    }
    if left_button_down() {
        return;
    }
    let Ok(cursor) = app.cursor_position() else {
        return;
    };
    let cx = cursor.x.round() as i32;
    let cy = cursor.y.round() as i32;
    let mut hits = Vec::new();
    let mut cursor_hits: HashMap<String, Option<(i32, i32)>> = HashMap::new();
    for (label, window) in app.webview_windows() {
        if label == SETTINGS || label == PREVIEW || !window.is_visible().unwrap_or(false) {
            cursor_hits.insert(label, None);
            continue;
        }
        let (Ok(position), Ok(size)) = (window.outer_position(), window.outer_size()) else {
            continue;
        };
        let over_window = cx >= position.x
            && cy >= position.y
            && cx < position.x.saturating_add(size.width as i32)
            && cy < position.y.saturating_add(size.height as i32);
        let local = if over_window {
            let scale = window.scale_factor().unwrap_or(1.0).max(0.01);
            Some((
                ((cursor.x - f64::from(position.x)) / scale).round() as i32,
                ((cursor.y - f64::from(position.y)) / scale).round() as i32,
            ))
        } else {
            None
        };
        cursor_hits.insert(label.clone(), local);
        if !is_pin_strip(&label) {
            hits.push((label, over_window, window.is_focused().unwrap_or(false)));
        }
    }
    if let Ok(mut cursors) = hover_cursors().lock() {
        cursors.retain(|label, _| {
            if cursor_hits.contains_key(label) {
                true
            } else {
                if let Some(window) = app.get_webview_window(label) {
                    let _ = window.emit_to(label, "window-cursor", Option::<(i32, i32)>::None);
                }
                false
            }
        });
        for (label, next_pos) in cursor_hits {
            match next_pos {
                Some(pos) => {
                    if cursors.insert(label.clone(), pos) != Some(pos) {
                        if let Some(window) = app.get_webview_window(&label) {
                            let _ = window.emit_to(&label, "window-cursor", Some(pos));
                        }
                    }
                }
                None => {
                    if cursors.remove(&label).is_some() {
                        if let Some(window) = app.get_webview_window(&label) {
                            let _ =
                                window.emit_to(&label, "window-cursor", Option::<(i32, i32)>::None);
                        }
                    }
                }
            }
        }
    }
    let Ok(mut over) = hover_over().lock() else {
        return;
    };
    let parked_labels: HashSet<String> = parks()
        .lock()
        .ok()
        .map(|parked| {
            parked
                .iter()
                .filter(|(_, park)| park.quiet_until <= Instant::now())
                .map(|(label, _)| label.clone())
                .collect()
        })
        .unwrap_or_default();
    let mut next = HashSet::new();
    for (label, is_over, focused) in hits {
        let was_over =
            over.contains(&label) || (!is_over && !focused && parked_labels.contains(&label));
        match offscreen_hover_step(was_over, is_over, focused) {
            HoverStep::Reveal => slide_into_view(app, &label),
            HoverStep::Restore => slide_back(app, &label),
            HoverStep::Idle => {}
        }
        if is_over {
            next.insert(label);
        }
    }
    *over = next;
}

pub fn watch_offscreen_hover(app: AppHandle) {
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_millis(40));
        if gesture_blocks_hover() {
            continue;
        }
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        if left_button_down() {
            continue;
        }
        let state = app.state::<AppState>();
        let any_hover = hover_over()
            .lock()
            .ok()
            .is_some_and(|over| !over.is_empty());
        let any_cursor = hover_cursors()
            .lock()
            .ok()
            .is_some_and(|cursors| !cursors.is_empty());
        let has_pins = app
            .webview_windows()
            .keys()
            .any(|label| label.starts_with("pin-"));
        if !state.pinned_mode.load(Ordering::SeqCst)
            && !state.shown.load(Ordering::SeqCst)
            && !has_pins
            && !any_hover
            && !any_cursor
        {
            continue;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let app2 = app.clone();
        let posted = app.run_on_main_thread(move || {
            tick_offscreen_hover(&app2);
            let _ = tx.send(());
        });
        if posted.is_err() {
            break;
        }
        let _ = rx.recv_timeout(Duration::from_millis(120));
    });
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

pub(super) fn publish_screen_edges(app: &AppHandle, window: &WebviewWindow) {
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
fn publish_screen_edges_at(app: &AppHandle, window: &WebviewWindow, x: i32, y: i32) {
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

fn hide_screen_edges(window: &WebviewWindow) {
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

pub(super) fn monitor_containing(app: &AppHandle, x: i32, y: i32) -> Option<tauri::Monitor> {
    let point = PhysicalPosition::new(f64::from(x), f64::from(y));
    let monitors = app.available_monitors().ok()?;
    monitors
        .into_iter()
        .find(|monitor| contains(monitor, point))
        .or_else(|| app.primary_monitor().ok().flatten())
}

#[cfg(test)]
mod tests {
    use super::{offscreen_hover_step, HoverStep};

    #[test]
    fn hovering_an_unfocused_memo_reveals_it_and_leaving_restores_it() {
        assert_eq!(offscreen_hover_step(false, true, false), HoverStep::Reveal);
        assert_eq!(offscreen_hover_step(true, false, false), HoverStep::Restore);
        assert_eq!(offscreen_hover_step(true, true, false), HoverStep::Idle);
        assert_eq!(offscreen_hover_step(true, false, true), HoverStep::Idle);
    }
}
