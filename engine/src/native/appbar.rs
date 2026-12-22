//! Reserves a strip along a screen edge, through the documented "application
//! desktop toolbar" interface the taskbar itself uses. Maximized windows then
//! sit beside the strip. Windows frees it when the window is destroyed, so a
//! crash leaves nothing behind.

use crate::layout::PhysicalRect;
use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::WM_APP;

/// Sent to the window with one of the `ABN_` codes in `wparam`.
pub const WM_APPBAR: u32 = WM_APP + 20;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Edge {
    #[default]
    Top,
    Bottom,
}

impl Edge {
    pub fn from_setting(text: Option<&str>) -> Self {
        match text.map(str::trim) {
            Some(t) if t.eq_ignore_ascii_case("bottom") => Edge::Bottom,
            _ => Edge::Top,
        }
    }

    fn code(self) -> u32 {
        match self {
            Edge::Top => ABE_TOP,
            Edge::Bottom => ABE_BOTTOM,
        }
    }

    /// A strip of `bounds` along this edge.
    pub fn strip(self, bounds: PhysicalRect, thickness: i32) -> PhysicalRect {
        match self {
            Edge::Top => PhysicalRect { bottom: bounds.top + thickness, ..bounds },
            Edge::Bottom => PhysicalRect { top: bounds.bottom - thickness, ..bounds },
        }
    }
}

fn data(hwnd: HWND) -> APPBARDATA {
    APPBARDATA { cbSize: size_of::<APPBARDATA>() as u32, hWnd: hwnd, ..Default::default() }
}

/// False if Windows refuses, as while Explorer is not running.
pub fn register(hwnd: HWND) -> bool {
    let mut d = APPBARDATA { uCallbackMessage: WM_APPBAR, ..data(hwnd) };
    unsafe { SHAppBarMessage(ABM_NEW, &mut d) != 0 }
}

pub fn remove(hwnd: HWND) {
    unsafe { SHAppBarMessage(ABM_REMOVE, &mut data(hwnd)) };
}

/// Where a strip of this thickness can go: clear of the taskbar and others.
pub fn query(hwnd: HWND, edge: Edge, bounds: PhysicalRect, thickness: i32) -> PhysicalRect {
    let mut d = APPBARDATA { uEdge: edge.code(), rc: edge.strip(bounds, thickness).into(), ..data(hwnd) };
    unsafe { SHAppBarMessage(ABM_QUERYPOS, &mut d) };
    // Windows moves the outer side only; the thickness is ours to restore.
    edge.strip(d.rc.into(), thickness)
}

/// Claims `rect`. Other windows may be moved before this returns.
pub fn claim(hwnd: HWND, edge: Edge, rect: PhysicalRect) {
    let mut d = APPBARDATA { uEdge: edge.code(), rc: rect.into(), lParam: LPARAM(0), ..data(hwnd) };
    unsafe { SHAppBarMessage(ABM_SETPOS, &mut d) };
}

/// Windows asks to hear when the strip's window was moved or restacked.
pub fn moved(hwnd: HWND) {
    unsafe { SHAppBarMessage(ABM_WINDOWPOSCHANGED, &mut data(hwnd)) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_hug_their_edge() {
        let screen = PhysicalRect { left: -1920, top: 10, right: 0, bottom: 1090 };
        assert_eq!(Edge::Top.strip(screen, 28), PhysicalRect { bottom: 38, ..screen });
        assert_eq!(Edge::Bottom.strip(screen, 28), PhysicalRect { top: 1062, ..screen });
        assert_eq!(Edge::from_setting(Some(" Bottom ")), Edge::Bottom);
        assert_eq!(Edge::from_setting(Some("left")), Edge::Top);
    }
}
