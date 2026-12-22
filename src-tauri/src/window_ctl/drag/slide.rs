//! Sliding a memo that hangs off the screen into view, and back to where it was.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use tauri::{AppHandle, Manager, PhysicalPosition};

use super::detach::follow_active;
use super::drag_active;
use super::resize::resize_active;
use super::screen_edges::{hide_screen_edges, monitor_containing, publish_screen_edges};
use crate::window_ctl::{slide_card_into_view, CARD_PAD_BOTTOM, CARD_PAD_TOP, CARD_PAD_X};

pub(in crate::window_ctl) struct Park {
    home_x: i32,
    home_y: i32,
    ticket: u64,
    pub(super) quiet_until: Instant,
}

pub(in crate::window_ctl) fn parks() -> &'static Mutex<HashMap<String, Park>> {
    static PARKS: LazyLock<Mutex<HashMap<String, Park>>> =
        LazyLock::new(|| Mutex::new(HashMap::new()));
    &PARKS
}

pub(super) fn park_quiet(label: &str) -> bool {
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

pub(super) fn gliding() -> &'static Mutex<HashMap<String, u64>> {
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

pub(in crate::window_ctl) fn slide_into_view_sized(
    app: &AppHandle,
    label: &str,
    outer_w: i32,
    outer_h: i32,
) {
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
