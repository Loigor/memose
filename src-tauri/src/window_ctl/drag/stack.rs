//! Dropping a memo onto another one: the aim while it is held there, and the attach.

use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use tauri::{AppHandle, Emitter, Manager, WebviewWindow};

use super::settle::set_window_height;
use crate::state::AppState;
use crate::window_ctl::{pin, pin_label, CARD_PAD_BOTTOM, CARD_PAD_TOP, CARD_PAD_X};

const STACK_LIMIT: usize = 8;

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

pub(super) const STACK_HOLD: Duration = Duration::from_millis(750);
pub(super) const STACK_STILL_RADIUS: i32 = 10;

pub(super) struct StackAim {
    pub(super) host: String,
    anchor: (i32, i32),
    since: Instant,
    pub(super) ready: bool,
}

pub(super) fn stack_aims() -> &'static Mutex<HashMap<String, StackAim>> {
    static AIMS: LazyLock<Mutex<HashMap<String, StackAim>>> =
        LazyLock::new(|| Mutex::new(HashMap::new()));
    &AIMS
}

pub(super) fn show_aim(app: &AppHandle, host_id: &str, mode: &str) {
    if let Some(window) = app.get_webview_window(&pin_label(host_id)) {
        let _ = window.emit("stack-aim", mode);
    }
}

pub(super) fn clear_aim(app: &AppHandle, guest_id: &str) {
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
pub(super) fn drag_hosts() -> &'static Mutex<HashMap<String, HashSet<String>>> {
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

pub(super) fn arm_stack_attach(app: &AppHandle, guest_id: &str, window: &WebviewWindow) {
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

const STACK_NOTE_OPEN_H: f64 = 420.0;
const STACK_NOTE_BAR_H: f64 = 52.0;

pub(in crate::window_ctl) fn resize_stack_window(app: &AppHandle, root_id: &str) {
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

pub(super) fn attach_if_covering(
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
    pin::close_pinned(app, guest_id);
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
