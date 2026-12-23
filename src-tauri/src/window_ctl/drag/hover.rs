//! Follows the cursor over memos that are not focused: reveals the ones off the screen
//! and tells each page where the cursor is.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::Ordering;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use tauri::{AppHandle, Emitter, Manager};

use super::button::left_button_down;
use super::dragging;
use super::resize::corner_resizing;
use super::slide::{parks, slide_back, slide_into_view};
use crate::state::AppState;
use crate::window_ctl::{is_pin_strip, PREVIEW, SETTINGS};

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
