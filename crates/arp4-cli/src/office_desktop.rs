//! A Windows desktop apart from the user's. Word and PowerPoint open what the
//! user opens in the process of theirs that runs on the same desktop, so an
//! Office application driven on the user's desktop could not be ended without
//! the user's documents. Windows of another desktop are not shown.
#![cfg(windows)]

use anyhow::{Context, Result};
use windows::{
    Win32::{
        Foundation::{GENERIC_ALL, HWND, LPARAM},
        System::StationsAndDesktops::{
            CreateDesktopW, DESKTOP_CONTROL_FLAGS, EnumDesktopWindows, HDESK, SetThreadDesktop,
        },
        UI::WindowsAndMessaging::{
            GetWindowThreadProcessId, InternalGetWindowText, IsWindowVisible,
        },
    },
    core::{BOOL, PCWSTR},
};

/// A top-level window of the desktop.
pub(crate) struct Window {
    pub(crate) handle: isize,
    pub(crate) process: u32,
    pub(crate) visible: bool,
    /// Read without asking the application, which may not answer.
    pub(crate) title: String,
}

impl Window {
    /// Whether it may ask something. Windows keeps untitled windows shown on
    /// every desktop, in the process of the application itself, so only a
    /// titled one is taken for a question.
    pub(crate) fn asks(&self) -> bool {
        self.visible && !self.title.is_empty()
    }
}

/// The desktop of this process, which goes away with it and with what it
/// started there.
pub(crate) struct Desktop(HDESK);

// A desktop handle is the process's, not a thread's.
unsafe impl Send for Desktop {}
unsafe impl Sync for Desktop {}

impl Desktop {
    /// Makes a desktop and moves the calling thread to it, before the thread
    /// has a window. The COM servers it starts then run there.
    pub(crate) fn enter() -> Result<Self> {
        let name: Vec<u16> = format!("arp4-{}", std::process::id())
            .encode_utf16()
            .chain(Some(0))
            .collect();
        unsafe {
            let desktop = CreateDesktopW(
                PCWSTR(name.as_ptr()),
                PCWSTR::null(),
                None,
                DESKTOP_CONTROL_FLAGS(0),
                GENERIC_ALL.0,
                None,
            )
            .context("Windows made no desktop to run Office on apart from the user's")?;
            SetThreadDesktop(desktop)
                .context("the desktop to run Office on could not be entered")?;
            Ok(Self(desktop))
        }
    }

    pub(crate) fn windows(&self) -> Vec<Window> {
        unsafe extern "system" fn add(window: HWND, windows: LPARAM) -> BOOL {
            let windows = unsafe { &mut *(windows.0 as *mut Vec<Window>) };
            let mut process = 0;
            unsafe { GetWindowThreadProcessId(window, Some(&mut process)) };
            let mut title = [0; 256];
            let length = unsafe { InternalGetWindowText(window, &mut title) };
            windows.push(Window {
                handle: window.0 as isize,
                process,
                visible: unsafe { IsWindowVisible(window) }.as_bool(),
                title: String::from_utf16_lossy(&title[..length.max(0) as usize]),
            });
            true.into()
        }
        let mut windows: Vec<Window> = vec![];
        // It fails for a desktop without windows.
        let _ = unsafe {
            EnumDesktopWindows(Some(self.0), Some(add), LPARAM((&raw mut windows) as isize))
        };
        windows
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_titled_window_that_is_shown_asks_something() {
        let asks = |visible, title: &str| {
            let window = Window {
                handle: 1,
                process: 7,
                visible,
                title: title.into(),
            };
            window.asks()
        };
        assert!(asks(true, "Sign in"));
        assert!(!asks(true, ""));
        assert!(!asks(false, "Word"));
    }
}
