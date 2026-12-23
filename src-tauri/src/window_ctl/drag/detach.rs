//! Taking a memo out of a stack: it follows the cursor until released, or is removed.

use std::collections::HashSet;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use tauri::{AppHandle, Emitter, Manager, PhysicalPosition};

use super::aim_pending;
use super::button::left_button_down;
use super::settle::{settle_window, snap_target_for_origin};
use super::stack::{
    arm_stack_attach, attach_if_covering, clear_aim, resize_stack_window, show_aim, stack_aims,
};
use crate::state::AppState;
use crate::window_ctl::{pin, pin_label, place_at, snap_enabled, CARD_HEIGHT};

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
    pin::open_pinned(app, guest_id);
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

pub(in crate::window_ctl) fn follow_active(id: &str) -> bool {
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
                pin::close_pinned(&app2, &id);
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
                show_aim(&app2, &aim.target, "off");
                if aim.ready {
                    if let Some(window) = app2.get_webview_window(&label) {
                        if attach_if_covering(&app2, &id, &window, Some(&aim.target)) {
                            return;
                        }
                    }
                }
            }
            settle_window(&app2, &label, Some(&id), false);
        });
    });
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
        pin::open_pin(app, &child.id);
    }
}
