//! Reads the state of the desktop around the widgets: what covers them, whether
//! something is fullscreen, and whether Show Desktop is in effect. Read-only:
//! no other process's windows are ever changed.

use crate::layout::PhysicalRect;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::BOOL;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// One of our widgets.
    Widget,
    /// The shell's desktop (wallpaper and icons).
    Desktop,
    /// An ordinary application window.
    App,
    /// Taskbar, overlays, tool windows.
    Other,
}

#[derive(Clone, Debug)]
pub struct TopLevel {
    pub hwnd: HWND,
    pub rect: PhysicalRect,
    pub kind: Kind,
    pub opaque: bool,
}

/// Visible top-level windows, front to back.
pub fn survey(widgets: &[HWND]) -> Vec<TopLevel> {
    unsafe extern "system" fn add(h: HWND, out: LPARAM) -> BOOL {
        unsafe {
            if IsWindowVisible(h).as_bool() && !IsIconic(h).as_bool() {
                (*(out.0 as *mut Vec<HWND>)).push(h);
            }
        }
        true.into()
    }
    let mut handles: Vec<HWND> = Vec::with_capacity(64);
    unsafe {
        let _ = EnumWindows(Some(add), LPARAM(&raw mut handles as isize));
    }
    handles.into_iter().filter_map(|h| describe(h, widgets)).collect()
}

fn describe(hwnd: HWND, widgets: &[HWND]) -> Option<TopLevel> {
    let mut raw = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut raw) }.ok()?;
    if raw.right <= raw.left || raw.bottom <= raw.top {
        return None;
    }
    if widgets.contains(&hwnd) {
        return Some(TopLevel { hwnd, rect: raw.into(), kind: Kind::Widget, opaque: false });
    }
    let mut cloaked = 0u32; // other virtual desktops, suspended Store apps
    unsafe {
        let _ = DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, (&raw mut cloaked).cast(), 4);
    }
    if cloaked != 0 {
        return None;
    }
    let ex = WINDOW_EX_STYLE(unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32);
    let kind = match class_name(hwnd).as_str() {
        "Progman" | "WorkerW" => Kind::Desktop,
        "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" => Kind::Other,
        _ if ex.contains(WS_EX_TOOLWINDOW) || ex.contains(WS_EX_NOACTIVATE) => Kind::Other,
        _ => Kind::App,
    };
    // The visible frame excludes the invisible resize border.
    let mut frame = raw;
    unsafe {
        let size = size_of::<RECT>() as u32;
        let _ = DwmGetWindowAttribute(hwnd, DWMWA_EXTENDED_FRAME_BOUNDS, (&raw mut frame).cast(), size);
    }
    Some(TopLevel { hwnd, rect: frame.into(), kind, opaque: is_opaque(hwnd, ex) })
}

fn is_opaque(hwnd: HWND, ex: WINDOW_EX_STYLE) -> bool {
    if ex.contains(WS_EX_TRANSPARENT) {
        return false;
    }
    if !ex.contains(WS_EX_LAYERED) {
        return true;
    }
    // Fails for per-pixel-alpha windows, whose content we cannot judge.
    let (mut key, mut alpha, mut flags) = (COLORREF(0), 0, LAYERED_WINDOW_ATTRIBUTES_FLAGS(0));
    unsafe { GetLayeredWindowAttributes(hwnd, Some(&mut key), Some(&mut alpha), Some(&mut flags)) }.is_ok()
        && !flags.contains(LWA_COLORKEY)
        && (alpha == 255 || !flags.contains(LWA_ALPHA))
}

pub fn class_name(hwnd: HWND) -> String {
    let mut buf = [0u16; 64];
    let n = unsafe { GetClassNameW(hwnd, &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

/// Bounds of the foreground window if it looks like a game or video: it covers
/// `monitor` completely and is not merely maximized.
pub fn fullscreen_on(survey: &[TopLevel], monitor: PhysicalRect) -> bool {
    let fg = unsafe { GetForegroundWindow() };
    survey.iter().any(|w| w.hwnd == fg && fills(w, monitor))
}

/// The same for a window in front of all others on `monitor`, in use or not:
/// a video on one monitor while working on another.
pub fn fullscreen_in_front(survey: &[TopLevel], monitor: PhysicalRect) -> bool {
    let front = survey.iter().find(|w| w.kind == Kind::App && w.rect.overlaps(&monitor));
    front.is_some_and(|w| fills(w, monitor))
}

fn fills(w: &TopLevel, monitor: PhysicalRect) -> bool {
    w.kind == Kind::App && w.rect.contains_rect(&monitor) && {
        let style = WINDOW_STYLE(unsafe { GetWindowLongPtrW(w.hwnd, GWL_STYLE) } as u32);
        !(style.contains(WS_MAXIMIZE) && style.contains(WS_CAPTION))
    }
}

/// True while the shell has raised the desktop above every application.
pub fn desktop_raised(survey: &[TopLevel]) -> bool {
    let desktop = survey.iter().position(|w| w.kind == Kind::Desktop);
    desktop.is_some_and(|d| !survey[..d].iter().any(|w| w.kind == Kind::App))
}
