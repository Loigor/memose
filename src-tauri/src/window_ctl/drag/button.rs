//! Whether a mouse button is held, asked from the OS while a drag runs.

/// The mouse button that a drag follows, as the user has set up the mouse.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeldButton {
    Left,
    Right,
}

pub(in crate::window_ctl) fn left_button_down() -> bool {
    button_down(HeldButton::Left)
}

#[cfg(target_os = "macos")]
pub(super) fn button_down(button: HeldButton) -> bool {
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
pub(super) fn button_down(button: HeldButton) -> bool {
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
pub(super) fn button_down(button: HeldButton) -> bool {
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
