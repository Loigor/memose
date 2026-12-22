//! Resizing a memo from an edge or corner while the mouse button is held.

use std::collections::HashSet;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use tauri::{AppHandle, Manager, PhysicalPosition, PhysicalSize, WebviewWindow};

use super::button::{button_down, HeldButton};
use super::settle::schedule_settle;
use super::slide::parks;
use crate::window_ctl::{resize_frame, ResizeEdge};

pub(super) fn corner_resizing() -> &'static Mutex<HashSet<String>> {
    static RESIZING: LazyLock<Mutex<HashSet<String>>> =
        LazyLock::new(|| Mutex::new(HashSet::new()));
    &RESIZING
}

pub(super) fn resize_active(label: &str) -> bool {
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
