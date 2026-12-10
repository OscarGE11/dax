//! Native Windows 11 DWM rounded corners and dark border styling for opaque borderless windows.
//!
//! Using DWM (`DwmSetWindowAttribute`) keeps the OpenGL framebuffer 100% opaque on Windows
//! (avoiding AMD/DWM transparent-surface corruption and `swap_buffers` failures) while still
//! providing crisp hardware-composited rounded corners and matching border color on Windows 11.
//! On Windows 10 and non-Windows platforms, this is a safe no-op.

/// Apply native Windows 11 rounded corners, dark chrome, and daX subtle border color to the
/// root window. Safe no-op on Windows 10 and non-Windows platforms.
pub fn apply_native_window_chrome(cc: &eframe::CreationContext<'_>) {
    #[cfg(windows)]
    win_impl::apply_native_window_chrome(cc);
    #[cfg(not(windows))]
    let _ = cc;
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod win_impl {
    use std::ffi::c_void;

    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    use crate::types::theme;

    const DWMWA_USE_IMMERSIVE_DARK_MODE: u32 = 20;
    const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
    const DWMWA_BORDER_COLOR: u32 = 34;
    const DWMWCP_ROUND: u32 = 2;

    #[link(name = "dwmapi")]
    extern "system" {
        fn DwmSetWindowAttribute(
            hwnd: *mut c_void,
            dw_attribute: u32,
            pv_attribute: *const c_void,
            cb_attribute: u32,
        ) -> i32;
    }

    pub(super) fn apply_native_window_chrome(cc: &eframe::CreationContext<'_>) {
        let Ok(handle) = cc.window_handle() else {
            return;
        };
        let RawWindowHandle::Win32(win32) = handle.as_raw() else {
            return;
        };
        let hwnd = win32.hwnd.get() as *mut c_void;
        if hwnd.is_null() {
            return;
        }

        let dark_mode: u32 = 1;
        let corner_pref: u32 = DWMWCP_ROUND;
        // Win32 COLORREF is 0x00BBGGRR
        let border_color: u32 = (u32::from(theme::BORDER_SUBTLE.b) << 16)
            | (u32::from(theme::BORDER_SUBTLE.g) << 8)
            | u32::from(theme::BORDER_SUBTLE.r);

        // SAFETY: `hwnd` is a valid Win32 window handle borrowed for the duration of this call,
        // and each attribute pointer references a `u32` matching `size_of::<u32>()`.
        // Unsupported attributes on older Windows versions simply return a non-zero HRESULT.
        unsafe {
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                std::ptr::from_ref(&dark_mode).cast(),
                std::mem::size_of::<u32>() as u32,
            );
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                std::ptr::from_ref(&corner_pref).cast(),
                std::mem::size_of::<u32>() as u32,
            );
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_BORDER_COLOR,
                std::ptr::from_ref(&border_color).cast(),
                std::mem::size_of::<u32>() as u32,
            );
        }
    }
}
