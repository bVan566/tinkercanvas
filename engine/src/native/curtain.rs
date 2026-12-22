//! Pictures over every screen, one fading into the next, until somebody
//! touches the computer: what a screen saver shows. It has the process to
//! itself, and draws only while something changes.

use super::instance;
use crate::layout::PhysicalRect;
use std::cell::RefCell;
use std::ffi::c_void;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, Result, w};

const CLASS: PCWSTR = w!("TinkerCanvasScreenSaver");
const FADE: Duration = Duration::from_millis(1500);
/// Between two looks whether it is time for the next picture, and two steps of a fade.
const REST_MS: u32 = 200;
const STEP_MS: u32 = 30;
/// The pointer may still be settling when the pictures appear.
const SETTLE: Duration = Duration::from_millis(1000);
/// Pixels that a nudge of the desk may move the pointer.
const NUDGE: i32 = 10;

/// Rows from the top, four bytes a pixel: blue, green, red and one unused.
pub struct Picture {
    pub w: u32,
    pub h: u32,
    pub px: Vec<u8>,
}

pub struct Show {
    /// A picture for each screen, at its size. Closed when there are no more.
    pub next: Receiver<Vec<Picture>>,
    pub every: Duration,
    pub fades: bool,
    /// Said when not one picture came.
    pub nothing: &'static str,
}

struct Bitmap {
    dc: HDC,
    handle: HBITMAP,
    last: HGDIOBJ,
}

impl Bitmap {
    fn new(w: i32, h: i32, px: Option<&[u8]>) -> Result<Self> {
        let header = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        };
        let info = BITMAPINFO { bmiHeader: header, ..Default::default() };
        let mut bits: *mut c_void = std::ptr::null_mut();
        unsafe {
            let handle = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0)?;
            if let Some(px) = px {
                let bytes = px.len().min(w as usize * h as usize * 4);
                std::ptr::copy_nonoverlapping(px.as_ptr(), bits.cast(), bytes);
            }
            let dc = CreateCompatibleDC(None);
            let last = SelectObject(dc, handle.into());
            Ok(Self { dc, handle, last })
        }
    }
}

impl Drop for Bitmap {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.last);
            let _ = DeleteDC(self.dc);
            let _ = DeleteObject(self.handle.into());
        }
    }
}

struct Screen {
    hwnd: HWND,
    w: i32,
    h: i32,
    back: Bitmap,
    old: Option<Bitmap>,
    new: Option<Bitmap>,
}

impl Screen {
    /// `part` of the new picture, from 0 to 255, over the old one or black.
    fn mix(&self, part: u8) {
        unsafe {
            match &self.old {
                Some(old) if part < 255 => {
                    drop(BitBlt(self.back.dc, 0, 0, self.w, self.h, Some(old.dc), 0, 0, SRCCOPY))
                }
                _ if part < 255 => drop(PatBlt(self.back.dc, 0, 0, self.w, self.h, BLACKNESS)),
                _ => {}
            }
            if let Some(new) = &self.new {
                let how = BLENDFUNCTION { SourceConstantAlpha: part, ..Default::default() };
                let _ = AlphaBlend(self.back.dc, 0, 0, self.w, self.h, new.dc, 0, 0, self.w, self.h, how);
            }
            let dc = GetDC(Some(self.hwnd));
            self.paint(dc);
            ReleaseDC(Some(self.hwnd), dc);
        }
    }

    fn paint(&self, dc: HDC) {
        let _ = unsafe { BitBlt(dc, 0, 0, self.w, self.h, Some(self.back.dc), 0, 0, SRCCOPY) };
    }

    fn say(&self, text: &str) {
        let mut text: Vec<u16> = text.encode_utf16().collect();
        let mut all = RECT { right: self.w, bottom: self.h, ..Default::default() };
        unsafe {
            let font = CreateFontIndirectW(&LOGFONTW { lfHeight: -self.h / 45, ..Default::default() });
            let last = SelectObject(self.back.dc, font.into());
            SetBkMode(self.back.dc, TRANSPARENT);
            SetTextColor(self.back.dc, COLORREF(0x00a0a0a0));
            DrawTextW(self.back.dc, &mut text, &mut all, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            SelectObject(self.back.dc, last);
            let _ = DeleteObject(font.into());
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }
}

struct Curtain {
    screens: Vec<Screen>,
    show: Show,
    began: Instant,
    pointer: Option<(i32, i32)>,
    /// When the picture shown began to appear.
    since: Option<Instant>,
    fading: bool,
    over: bool,
}

thread_local! {
    static CURTAIN: RefCell<Option<Curtain>> = const { RefCell::new(None) };
}

impl Curtain {
    fn pace(&self, ms: u32) {
        unsafe { SetTimer(Some(self.screens[0].hwnd), 1, ms, None) };
    }

    fn tick(&mut self) {
        if let (true, Some(since)) = (self.fading, self.since) {
            let t = (since.elapsed().as_secs_f32() / FADE.as_secs_f32()).min(1.0);
            let eased = t * t * (3.0 - 2.0 * t);
            self.screens.iter().for_each(|s| s.mix((eased * 255.0).round() as u8));
            if t >= 1.0 {
                self.fading = false;
                self.screens.iter_mut().for_each(|s| s.old = None);
                self.pace(REST_MS);
            }
            return;
        }
        if self.over || self.since.is_some_and(|s| s.elapsed() < self.show.every) {
            return;
        }
        match self.show.next.try_recv() {
            Ok(pictures) => {
                for (s, p) in self.screens.iter_mut().zip(pictures) {
                    s.old = s.new.take();
                    let fits = (p.w as i32, p.h as i32) == (s.w, s.h);
                    s.new = fits.then(|| Bitmap::new(s.w, s.h, Some(&p.px)).ok()).flatten();
                }
                self.since = Some(Instant::now());
                self.fading = self.show.fades;
                if self.fading {
                    self.pace(STEP_MS);
                } else {
                    self.screens.iter().for_each(|s| s.mix(255));
                }
            }
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => {
                self.over = true;
                if self.since.is_none() {
                    self.screens[0].say(self.show.nothing);
                }
            }
        }
    }

    /// Whether the pointer was really moved by somebody.
    fn moved(&mut self) -> bool {
        let mut at = POINT::default();
        let _ = unsafe { GetCursorPos(&mut at) };
        if self.began.elapsed() < SETTLE {
            self.pointer = Some((at.x, at.y));
        }
        let (x, y) = *self.pointer.get_or_insert((at.x, at.y));
        (at.x - x).abs() > NUDGE || (at.y - y).abs() > NUDGE
    }
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // `None` while the windows are being made, and for what a call from here sends back.
    let with = |f: &mut dyn FnMut(&mut Curtain)| {
        CURTAIN.with(|c| c.try_borrow_mut().ok().and_then(|mut c| c.as_mut().map(&mut *f)));
    };
    let mut leave = false;
    match msg {
        WM_TIMER => with(&mut |c| c.tick()),
        WM_PAINT => unsafe {
            let mut p = PAINTSTRUCT::default();
            let dc = BeginPaint(hwnd, &mut p);
            with(&mut |c| c.screens.iter().filter(|s| s.hwnd == hwnd).for_each(|s| s.paint(dc)));
            let _ = EndPaint(hwnd, &p);
        },
        WM_ERASEBKGND => return LRESULT(1),
        WM_SETCURSOR => {
            unsafe { SetCursor(None) };
            return LRESULT(1);
        }
        WM_MOUSEMOVE => with(&mut |c| leave = c.moved()),
        WM_KEYDOWN | WM_SYSKEYDOWN | WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_XBUTTONDOWN
        | WM_MOUSEWHEEL | WM_MOUSEHWHEEL | WM_CLOSE | WM_DISPLAYCHANGE => leave = true,
        WM_ACTIVATEAPP if w.0 == 0 => with(&mut |_| leave = true),
        // It is running already.
        WM_SYSCOMMAND if w.0 as u32 & 0xfff0 == SC_SCREENSAVE => {}
        _ => return unsafe { DefWindowProcW(hwnd, msg, w, l) },
    }
    if leave {
        unsafe { PostQuitMessage(0) };
    }
    LRESULT(0)
}

/// Shows it until somebody is there. Returns at once if it is shown already.
pub fn run(screens: &[PhysicalRect], show: Show) -> Result<()> {
    unsafe {
        if screens.is_empty() || FindWindowW(CLASS, PCWSTR::null()).is_ok() {
            return Ok(());
        }
        let class = WNDCLASSW {
            lpfnWndProc: Some(proc),
            hInstance: instance(),
            lpszClassName: CLASS,
            hbrBackground: HBRUSH(GetStockObject(BLACK_BRUSH).0),
            ..Default::default()
        };
        RegisterClassW(&class);
        let mut all = Vec::new();
        for r in screens {
            let (w, h) = (r.right - r.left, r.bottom - r.top);
            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                CLASS,
                &HSTRING::from("Screen saver"),
                WS_POPUP,
                r.left,
                r.top,
                w,
                h,
                None,
                None,
                Some(instance()),
                None,
            )?;
            all.push(Screen { hwnd, w, h, back: Bitmap::new(w, h, None)?, old: None, new: None });
        }
        let windows: Vec<HWND> = all.iter().map(|s| s.hwnd).collect();
        for w in &windows {
            let _ = ShowWindow(*w, SW_SHOW);
        }
        let _ = SetForegroundWindow(windows[0]);
        let began = Instant::now();
        CURTAIN.set(Some(Curtain {
            screens: all,
            show,
            began,
            pointer: None,
            since: None,
            fading: false,
            over: false,
        }));
        SetTimer(Some(windows[0]), 1, STEP_MS, None);
        let mut m = MSG::default();
        while GetMessageW(&mut m, None, 0, 0).0 > 0 {
            DispatchMessageW(&m);
        }
        CURTAIN.take();
        windows.into_iter().for_each(|w| drop(DestroyWindow(w)));
    }
    Ok(())
}
