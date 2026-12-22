//! An unseen line along the top of a monitor that tells when the pointer gets
//! there. Windows only speaks up when it does, so waiting costs nothing.

use super::instance;
use crate::layout::PhysicalRect;
use std::cell::Cell;
use std::sync::Once;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, Result, w};

/// Posted to the owner when the pointer reaches the line.
pub const WM_TOUCHED: u32 = WM_APP + 21;
/// In pixels. The pointer stops at the edge, so thicker would not help.
pub const THICKNESS: i32 = 2;

const CLASS: PCWSTR = w!("TinkerCanvasEngineSensor");

pub struct Sensor {
    hwnd: HWND,
    on: Cell<bool>,
}

impl Sensor {
    pub fn new(owner: HWND) -> Result<Self> {
        static ONCE: Once = Once::new();
        ONCE.call_once(|| unsafe {
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(proc),
                hInstance: instance(),
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                lpszClassName: CLASS,
                ..Default::default()
            });
        });
        let ex = WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST;
        unsafe {
            let hwnd =
                CreateWindowExW(ex, CLASS, PCWSTR::null(), WS_POPUP, 0, 0, 1, 1, None, None, Some(instance()), None)?;
            // Too faint to see. Fully clear, it would let the pointer through unnoticed.
            SetLayeredWindowAttributes(hwnd, COLORREF(0), 1, LWA_ALPHA)?;
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, owner.0 as isize);
            Ok(Self { hwnd, on: Cell::new(false) })
        }
    }

    /// Along the top of a monitor with these bounds.
    pub fn place(&self, monitor: PhysicalRect) {
        let flags = SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOOWNERZORDER;
        let (x, y, width) = (monitor.left, monitor.top, monitor.width());
        let _ = unsafe { SetWindowPos(self.hwnd, None, x, y, width, THICKNESS, flags) };
    }

    /// While off, clicks at the edge reach whatever is there.
    pub fn set_on(&self, on: bool) {
        if self.on.replace(on) == on {
            return;
        }
        let flags = SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_NOOWNERZORDER;
        let shown = if on { SWP_SHOWWINDOW } else { SWP_HIDEWINDOW };
        let _ = unsafe { SetWindowPos(self.hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, flags | shown) };
    }
}

impl Drop for Sensor {
    fn drop(&mut self) {
        let _ = unsafe { DestroyWindow(self.hwnd) };
    }
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEMOVE => unsafe {
            let owner = HWND(GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut _);
            let _ = PostMessageW(Some(owner), WM_TOUCHED, WPARAM(0), LPARAM(0));
            LRESULT(0)
        },
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        _ => unsafe { DefWindowProcW(hwnd, msg, w, l) },
    }
}
