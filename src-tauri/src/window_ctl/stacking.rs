//! The pinned tab strip stays above the memos. Memos and the strip are both
//! always on top, and within that band the window clicked last comes first,
//! so a memo picked under the strip would cover it.

use tauri::{AppHandle, Manager, WebviewWindow};

use super::{is_pin_strip, pinned_always_on_top};

/// Bring every tab strip in front of the memos, without taking focus.
pub(super) fn raise_strips(app: &AppHandle) {
    let on_top = pinned_always_on_top(app);
    for (label, window) in app.webview_windows() {
        if is_pin_strip(&label) && window.is_visible().unwrap_or(false) {
            raise_strip(&window, on_top);
        }
    }
}

/// Put one strip in front of the memos. `on_top`: memos float above other apps.
#[cfg(not(target_os = "macos"))]
pub(super) fn raise_strip(window: &WebviewWindow, on_top: bool) {
    let target = window.clone();
    let _ = window.run_on_main_thread(move || raise_now(&target, on_top));
}

/// Put one strip in front of the memos. `on_top`: memos float above other apps.
///
/// `set_always_on_top` does not set the level at once: tao queues that on the main dispatch
/// queue. Raising the strip directly came first, and the queued call then put it back at the
/// memos' level. The queue runs in order, so a raise queued after it is the last word.
#[cfg(target_os = "macos")]
pub(super) fn raise_strip(window: &WebviewWindow, on_top: bool) {
    use std::ffi::c_void;

    #[repr(C)]
    struct Queue([u8; 0]);

    extern "C" {
        static _dispatch_main_q: Queue;
        fn dispatch_async_f(
            queue: *const Queue,
            context: *mut c_void,
            work: extern "C" fn(*mut c_void),
        );
    }

    extern "C" fn work(context: *mut c_void) {
        // SAFETY: the box made below, handed to this one call.
        let (window, on_top) = *unsafe { Box::from_raw(context.cast::<(WebviewWindow, bool)>()) };
        raise_now(&window, on_top);
    }

    let context = Box::into_raw(Box::new((window.clone(), on_top)));
    // SAFETY: the main queue lives as long as the process, and `work` takes the box back once.
    unsafe { dispatch_async_f(&raw const _dispatch_main_q, context.cast(), work) };
}

/// Our app lost the focus: a strip held above memos that do not float must not cover other apps.
#[cfg(target_os = "macos")]
pub(super) fn settle_strips(app: &AppHandle) {
    if pinned_always_on_top(app) {
        return;
    }
    let app = app.clone();
    let _ = app.clone().run_on_main_thread(move || {
        if mac::app_active() {
            return;
        }
        let memos = memo_windows(&app);
        for (label, window) in app.webview_windows() {
            if let (true, Some(strip)) = (is_pin_strip(&label), mac::ns_window(&window)) {
                mac::lower(strip, &memos);
            }
        }
    });
}

#[cfg(not(target_os = "macos"))]
pub(super) fn settle_strips(_app: &AppHandle) {}

/// The composer and the pinned memos.
#[cfg(target_os = "macos")]
fn memo_windows(app: &AppHandle) -> Vec<mac::Id> {
    app.webview_windows()
        .iter()
        .filter(|(label, _)| {
            !is_pin_strip(label) && (label.as_str() == super::WINDOW || label.starts_with("pin-"))
        })
        .filter_map(|(_, window)| mac::ns_window(window))
        .collect()
}

#[cfg(target_os = "macos")]
fn raise_now(window: &WebviewWindow, on_top: bool) {
    let Some(strip) = mac::ns_window(window) else {
        return;
    };
    let level = if on_top {
        let memos = memo_windows(window.app_handle());
        strip_level(memos.into_iter().map(mac::level))
    } else if mac::app_active() {
        // A click brings a memo to the front of its level, so the strip needs the next one.
        // settle_strips takes it back.
        1
    } else {
        0
    };
    mac::raise(strip, level);
}

/// The level tao gives always-on-top windows. It is the number of CoreGraphics' *key* for floating
/// windows; AppKit's own NSFloatingWindowLevel is 3.
#[cfg(target_os = "macos")]
const TAO_FLOATING: isize = 5;

/// One above the highest memo, which is still under modal panels (8), the Dock (20), and menus.
/// A new memo may not have its level yet, so never below the one it will get.
#[cfg(target_os = "macos")]
fn strip_level(memos: impl Iterator<Item = isize>) -> isize {
    memos.fold(TAO_FLOATING, isize::max) + 1
}

/// The few AppKit calls this needs. All of them belong on the main thread.
#[cfg(target_os = "macos")]
mod mac {
    use std::ffi::{c_char, c_void, CStr};

    use tauri::WebviewWindow;

    pub type Id = *mut c_void;

    const ABOVE: isize = 1;

    #[link(name = "AppKit", kind = "framework")]
    extern "C" {}

    #[link(name = "objc", kind = "dylib")]
    extern "C" {
        fn sel_registerName(name: *const c_char) -> *mut c_void;
        fn objc_getClass(name: *const c_char) -> Id;
        fn objc_msgSend();
    }

    fn sel(name: &CStr) -> *mut c_void {
        unsafe { sel_registerName(name.as_ptr()) }
    }

    pub fn ns_window(window: &WebviewWindow) -> Option<Id> {
        window.ns_window().ok().filter(|id| !id.is_null())
    }

    pub fn app_active() -> bool {
        unsafe {
            let get: unsafe extern "C" fn(Id, *mut c_void) -> Id =
                std::mem::transmute(objc_msgSend as *const ());
            let is: unsafe extern "C" fn(Id, *mut c_void) -> bool =
                std::mem::transmute(objc_msgSend as *const ());
            let app = get(
                objc_getClass(c"NSApplication".as_ptr()),
                sel(c"sharedApplication"),
            );
            !app.is_null() && is(app, sel(c"isActive"))
        }
    }

    fn number(window: Id, name: &CStr) -> isize {
        unsafe {
            let get: unsafe extern "C" fn(Id, *mut c_void) -> isize =
                std::mem::transmute(objc_msgSend as *const ());
            get(window, sel(name))
        }
    }

    pub fn level(window: Id) -> isize {
        number(window, c"level")
    }

    fn set_level(window: Id, level: isize) {
        unsafe {
            let set: unsafe extern "C" fn(Id, *mut c_void, isize) =
                std::mem::transmute(objc_msgSend as *const ());
            set(window, sel(c"setLevel:"), level);
        }
    }

    pub fn raise(window: Id, to: isize) {
        if level(window) != to {
            set_level(window, to);
        }
        unsafe {
            let order: unsafe extern "C" fn(Id, *mut c_void) =
                std::mem::transmute(objc_msgSend as *const ());
            order(window, sel(c"orderFrontRegardless"));
        }
    }

    /// Back to the ordinary level, right above the memos rather than in front of every app.
    pub fn lower(strip: Id, memos: &[Id]) {
        if level(strip) == 0 {
            return;
        }
        set_level(strip, 0);
        unsafe {
            let visible: unsafe extern "C" fn(Id, *mut c_void) -> bool =
                std::mem::transmute(objc_msgSend as *const ());
            let order: unsafe extern "C" fn(Id, *mut c_void, isize, isize) =
                std::mem::transmute(objc_msgSend as *const ());
            // orderedIndex counts from the front.
            let front = memos
                .iter()
                .filter(|memo| level(**memo) == 0 && visible(**memo, sel(c"isVisible")))
                .min_by_key(|memo| number(**memo, c"orderedIndex"));
            if let Some(memo) = front {
                order(
                    strip,
                    sel(c"orderWindow:relativeTo:"),
                    ABOVE,
                    number(*memo, c"windowNumber"),
                );
            }
        }
    }
}

#[cfg(target_os = "windows")]
fn raise_now(window: &WebviewWindow, on_top: bool) {
    use std::ffi::c_void;

    #[link(name = "user32")]
    extern "system" {
        fn SetWindowPos(
            hwnd: *mut c_void,
            after: isize,
            x: i32,
            y: i32,
            cx: i32,
            cy: i32,
            flags: u32,
        ) -> i32;
    }

    const HWND_TOP: isize = 0;
    const HWND_TOPMOST: isize = -1;
    const SWP_NOSIZE: u32 = 0x0001;
    const SWP_NOMOVE: u32 = 0x0002;
    const SWP_NOACTIVATE: u32 = 0x0010;
    let Ok(hwnd) = window.hwnd() else {
        return;
    };
    unsafe {
        SetWindowPos(
            hwnd.0.cast(),
            if on_top { HWND_TOPMOST } else { HWND_TOP },
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn raise_now(window: &WebviewWindow, on_top: bool) {
    if on_top {
        let _ = window.set_always_on_top(true);
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::{strip_level, TAO_FLOATING};

    #[test]
    fn the_strip_is_one_level_above_every_memo() {
        assert_eq!(strip_level([5, 5].into_iter()), 6);
        assert_eq!(strip_level([5, 7].into_iter()), 8);
        // A memo that is just being made is still at the ordinary level.
        assert_eq!(strip_level([0].into_iter()), TAO_FLOATING + 1);
        assert_eq!(strip_level([].into_iter()), TAO_FLOATING + 1);
    }
}
