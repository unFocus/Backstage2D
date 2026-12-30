//! Dark title bars on Windows, for the editor. It's in this crate because the
//! editor's own can't use `unsafe`, which calling Windows takes.

use std::ffi::c_void;
use windows_sys::Win32::Foundation::{HWND, LPARAM};
use windows_sys::Win32::Graphics::Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute};
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::WindowsAndMessaging::EnumThreadWindows;
use windows_sys::core::BOOL;

/// Gives this thread's windows the dark title bar Windows draws, or the light
/// one. Those opened later start light. Does nothing before Windows 10 20H1.
pub fn set_dark_title_bars(dark: bool) {
    // SAFETY: `set_dark` is only called during this call, with windows of
    // this thread, and doesn't use the pointer-sized value as a pointer.
    unsafe { EnumThreadWindows(GetCurrentThreadId(), Some(set_dark), dark as LPARAM) };
}

extern "system" fn set_dark(window: HWND, dark: LPARAM) -> BOOL {
    let dark: BOOL = (dark != 0).into();
    // SAFETY: the attribute is a `BOOL`, read before the call returns. A
    // window that's gone or an attribute Windows doesn't know is an error,
    // which changes nothing.
    unsafe {
        DwmSetWindowAttribute(
            window,
            DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
            (&raw const dark).cast::<c_void>(),
            size_of::<BOOL>() as u32,
        );
    }
    1 // Go on to the next one.
}
