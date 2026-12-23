//! Dragging a memo window. This file runs the drag itself; each thing a drag can
//! lead to has its own module.

mod button;
mod detach;
mod hold;
mod hover;
mod resize;
mod screen_edges;
mod settle;
mod slide;
mod stack;
mod tabs;

pub use button::HeldButton;
pub use detach::{detach_guest, prepare_remove};
pub use hover::watch_offscreen_hover;
pub use resize::begin_corner_resize;
pub use screen_edges::sync_screen_edges;
pub use settle::set_window_height;
pub use slide::{slide_back, slide_into_view};
pub use tabs::set_pin_tab_hits;

pub(super) use button::left_button_down;
pub(super) use detach::follow_active;
pub(super) use screen_edges::{monitor_containing, publish_screen_edges};
pub(super) use settle::{schedule_settle, suppress_settle};
pub(super) use slide::{parks, slide_into_view_sized};
pub(super) use stack::resize_stack_window;
pub(super) use tabs::shift_tab_hits;

use std::collections::HashSet;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use tauri::{AppHandle, Manager, PhysicalPosition};

use super::snap_enabled;
use screen_edges::publish_screen_edges_at;
use settle::{settle_window, snap_target_for_origin};
use stack::{arm_stack_attach, attach_if_covering, clear_aim, drag_hosts, show_aim, stack_aims};
use tabs::{
    arm_tab_move, clear_tab_aim, emit_strip_cursor, pin_strips, pulse_strip_cursor, strip_cursors,
    tab_aims,
};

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
                        if let Some(floor) = screen_edges::card_top_floor(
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
            show_aim(app, &aim.target, "off");
            if aim.ready {
                if let Some(window) = app.get_webview_window(label) {
                    if attach_if_covering(app, guest_id, &window, Some(&aim.target)) {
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
