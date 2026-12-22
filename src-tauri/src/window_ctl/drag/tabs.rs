//! Dragging a memo over the pinned tab bar: opening the bar and moving the memo to a tab.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::Instant;

use tauri::{AppHandle, Emitter, Manager, WebviewWindow};

use super::stack::{STACK_HOLD, STACK_STILL_RADIUS};
use crate::notes::{tab_at, PinTabHit};
use crate::state::AppState;
use crate::tray;
use crate::window_ctl::geom::memo_nears_strip;
use crate::window_ctl::{apply_pin_tab, is_pin_strip, CARD_PAD_BOTTOM, CARD_PAD_TOP, CARD_PAD_X};

pub(super) struct TabAim {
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

pub(super) fn tab_aims() -> &'static Mutex<HashMap<String, TabAim>> {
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
pub(in crate::window_ctl) fn shift_tab_hits(label: &str, dx: f64, dy: f64) {
    if let Ok(mut stored) = tab_hits().lock() {
        for hit in stored.get_mut(label).into_iter().flatten() {
            hit.x += dx;
            hit.y += dy;
        }
    }
}

pub(super) fn pin_strips(app: &AppHandle) -> Vec<WebviewWindow> {
    app.webview_windows()
        .into_iter()
        .filter(|(label, _)| is_pin_strip(label))
        .map(|(_, window)| window)
        .collect()
}

type StripCursor = Option<(i32, i32)>;

pub(super) fn strip_cursors() -> &'static Mutex<HashMap<String, StripCursor>> {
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
pub(super) fn emit_strip_cursor(window: &WebviewWindow, local: Option<(i32, i32)>) {
    if let Ok(mut sent) = strip_cursors().lock() {
        if sent.get(window.label()) == Some(&local) {
            return;
        }
        sent.insert(window.label().to_string(), local);
    }
    let _ = window.emit_to(window.label(), "window-cursor", local);
}

/// Opens a strip that the dragged memo comes close to, so its tabs are there to aim at.
pub(super) fn pulse_strip_cursor(app: &AppHandle, memo: &WebviewWindow) {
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

pub(super) fn clear_tab_aim(app: &AppHandle, guest_id: &str) {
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

pub(super) fn arm_tab_move(app: &AppHandle, guest_id: &str) -> bool {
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
