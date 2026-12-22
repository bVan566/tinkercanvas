//! An ordinary application window drawn by Slint: it has a frame and a taskbar
//! button, takes focus and receives text, unlike a widget. Used for views that
//! are opened, worked in and closed.

use super::glass::{Backdrop, Glass};
use super::instance;
use super::renderer::{Surface, physical};
use super::tray::app_icon;
use super::window::create_content;
use slint::platform::software_renderer::MinimalSoftwareWindow;
use slint::platform::{Key, PointerEventButton, WindowEvent};
use slint::{LogicalPosition, SharedString};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Once;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::{DWMWA_CAPTION_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, HSTRING, PCWSTR, Result, w};

const CLASS: PCWSTR = w!("TinkerCanvasEngineApp");
/// Pixels scrolled per wheel notch, in layout units.
const WHEEL: f32 = 64.0;

pub struct AppWindow {
    hwnd: HWND,
    adapter: Rc<MinimalSoftwareWindow>,
    surface: RefCell<Surface>,
    /// With glass: the blur, and the layered child that shows the surface over it.
    glass: RefCell<Option<(Backdrop, HWND)>>,
    /// Multiplies the monitor's DPI scale, as it does for widgets.
    interface_scale: Cell<f32>,
    scale: Cell<f32>,
    min_size: (f32, f32),
    icons: Vec<HICON>,
    tracking_leave: Cell<bool>,
    /// First half of a character outside the basic plane.
    high_surrogate: Cell<u16>,
    /// Asked to close. The owner drops the window later, outside its procedure.
    on_close: fn(),
}

pub struct Options {
    pub title: &'static str,
    pub size: (f32, f32),
    pub min_size: (f32, f32),
    pub interface_scale: f32,
    pub caption: (u8, u8, u8),
    pub on_close: fn(),
}

impl AppWindow {
    /// Centred on the monitor that holds the pointer.
    pub fn new(adapter: Rc<MinimalSoftwareWindow>, o: &Options) -> Result<Rc<Self>> {
        register_class();
        let style = WS_OVERLAPPEDWINDOW;
        let ex = WS_EX_APPWINDOW;
        unsafe {
            let mut at = POINT::default();
            let _ = GetCursorPos(&mut at);
            let monitor = MonitorFromPoint(at, MONITOR_DEFAULTTONEAREST);
            let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            let _ = GetMonitorInfoW(monitor, &mut info);
            let (mut dpi, mut dpi_y) = (96, 96);
            let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut dpi_y);
            let scale = dpi as f32 / 96.0 * o.interface_scale;
            let mut r =
                RECT { right: (o.size.0 * scale) as i32, bottom: (o.size.1 * scale) as i32, ..Default::default() };
            AdjustWindowRectExForDpi(&mut r, style, false, ex, dpi)?;
            let work = info.rcWork;
            let width = (r.right - r.left).min(work.right - work.left);
            let height = (r.bottom - r.top).min(work.bottom - work.top);
            let x = work.left + (work.right - work.left - width) / 2;
            let y = work.top + (work.bottom - work.top - height) / 2;

            let title = HSTRING::from(o.title);
            let hwnd =
                CreateWindowExW(ex, CLASS, &title, style, x, y, width, height, None, None, Some(instance()), None)?;
            let dark = BOOL::from(true);
            let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, (&raw const dark).cast(), 4);
            let (red, green, blue) = o.caption;
            let caption = COLORREF(u32::from_le_bytes([red, green, blue, 0]));
            let _ = DwmSetWindowAttribute(hwnd, DWMWA_CAPTION_COLOR, (&raw const caption).cast(), 4);
            let mut icons = Vec::new();
            for (kind, metric) in [(ICON_SMALL, SM_CXSMICON), (ICON_BIG, SM_CXICON)] {
                let Some(icon) = app_icon(GetSystemMetrics(metric)) else { continue };
                let icon = icon?;
                SendMessageW(hwnd, WM_SETICON, Some(WPARAM(kind as usize)), Some(LPARAM(icon.0 as isize)));
                icons.push(icon);
            }

            let window = Rc::new(Self {
                hwnd,
                adapter,
                surface: RefCell::new(Surface::new(1, 1)?),
                glass: RefCell::default(),
                interface_scale: Cell::new(o.interface_scale),
                scale: Cell::new(0.0),
                min_size: o.min_size,
                icons,
                tracking_leave: Cell::new(false),
                high_surrogate: Cell::new(0),
                on_close: o.on_close,
            });
            // Cleared in Drop, before the allocation goes away.
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, Rc::as_ptr(&window) as isize);
            window.rescale();
            Ok(window)
        }
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    /// Shows the window in front, restoring it if it was minimized.
    pub fn bring_forward(&self) {
        unsafe {
            let show = if IsIconic(self.hwnd).as_bool() { SW_RESTORE } else { SW_SHOW };
            let _ = ShowWindow(self.hwnd, show);
            let _ = SetForegroundWindow(self.hwnd);
        }
    }

    pub fn set_interface_scale(&self, scale: f32) {
        self.interface_scale.set(scale);
        self.rescale();
    }

    fn rescale(&self) {
        let scale = unsafe { GetDpiForWindow(self.hwnd) }.max(96) as f32 / 96.0 * self.interface_scale.get();
        if self.scale.replace(scale) != scale {
            self.adapter.dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor: scale });
            if let Ok(s) = Surface::new(1, 1) {
                self.surface.replace(s); // forces a relayout
            }
        }
        let mut r = RECT::default();
        let _ = unsafe { GetClientRect(self.hwnd, &mut r) };
        self.fit(r.right, r.bottom);
    }

    fn fit(&self, width: i32, height: i32) {
        if width <= 0 || height <= 0 || self.surface.borrow().size() == (width, height) {
            return; // minimized, or nothing to do
        }
        let Ok(next) = Surface::new(width, height) else { return };
        self.surface.replace(next);
        self.adapter.set_size(physical(width, height));
        self.adapter.request_redraw();
        self.draw();
        if let Some((backdrop, content)) = &*self.glass.borrow() {
            let flags = SWP_NOACTIVATE | SWP_NOZORDER;
            let _ = unsafe { SetWindowPos(*content, None, 0, 0, width, height, flags) };
            let _ = backdrop.resize(width, height, 0.0);
        }
    }

    /// Blurs what is behind the window, as widgets do, wherever its view is
    /// translucent. Without glass the view must be opaque.
    pub fn set_glass(&self, glass: Option<&Glass>) -> Result<()> {
        if glass.is_some() == self.glass.borrow().is_some() {
            return Ok(());
        }
        match glass {
            Some(g) => {
                let backdrop = g.attach(self.hwnd)?;
                self.glass.replace(Some((backdrop, create_content(self.hwnd)?)));
            }
            None => self.drop_glass(),
        }
        self.surface.replace(Surface::new(1, 1)?); // forces a full redraw
        let mut r = RECT::default();
        unsafe { GetClientRect(self.hwnd, &mut r)? };
        self.fit(r.right, r.bottom);
        Ok(())
    }

    fn drop_glass(&self) {
        if let Some((backdrop, content)) = self.glass.take() {
            drop(backdrop);
            let _ = unsafe { DestroyWindow(content) };
        }
    }

    /// Draws pending changes. Returns whether an animation wants another frame.
    pub fn draw(&self) -> bool {
        if unsafe { IsIconic(self.hwnd) }.as_bool() {
            return false;
        }
        let content = self.glass.borrow().as_ref().map(|(_, content)| *content);
        if let Some(content) = content {
            self.surface.borrow_mut().draw(&self.adapter, content);
            return self.adapter.has_active_animations();
        }
        let dirty = self.surface.borrow_mut().render(&self.adapter);
        if let Some(r) = dirty {
            unsafe {
                let dc = GetDC(Some(self.hwnd));
                self.surface.borrow().copy_to(dc, &r);
                ReleaseDC(Some(self.hwnd), dc);
            }
        }
        self.adapter.has_active_animations()
    }

    fn pointer(&self, l: LPARAM) -> LogicalPosition {
        let s = self.scale.get();
        LogicalPosition::new(l.0 as u16 as i16 as f32 / s, (l.0 >> 16) as u16 as i16 as f32 / s)
    }

    fn key(&self, text: SharedString, down: bool, repeat: bool) {
        self.adapter.dispatch_event(match (down, repeat) {
            (true, false) => WindowEvent::KeyPressed { text },
            (true, true) => WindowEvent::KeyPressRepeated { text },
            (false, _) => WindowEvent::KeyReleased { text },
        });
    }

    /// Text as the keyboard layout produced it.
    fn character(&self, unit: u16) {
        let text = match unit {
            0xd800..=0xdbff => return self.high_surrogate.set(unit),
            0xdc00..=0xdfff => String::from_utf16_lossy(&[self.high_surrogate.take(), unit]),
            u if u < 0x20 || u == 0x7f => return, // handled as keys
            u => String::from_utf16_lossy(&[u]),
        };
        // AltGr arrives as Ctrl+Alt; what it typed is text, not a shortcut.
        if pressed(VK_CONTROL) && pressed(VK_MENU) {
            self.key(Key::Control.into(), false, false);
            self.key(Key::Alt.into(), false, false);
        }
        self.key(text.as_str().into(), true, false);
        self.key(text.as_str().into(), false, false);
    }

    fn handle(&self, msg: u32, w: WPARAM, l: LPARAM) -> Option<LRESULT> {
        match msg {
            WM_SIZE => self.fit((l.0 & 0xffff) as i32, (l.0 >> 16 & 0xffff) as i32),
            WM_GETMINMAXINFO => {
                let scale = self.scale.get();
                let (mut r, dpi) = (RECT::default(), unsafe { GetDpiForWindow(self.hwnd) });
                let _ = unsafe { AdjustWindowRectExForDpi(&mut r, WS_OVERLAPPEDWINDOW, false, WS_EX_APPWINDOW, dpi) };
                let info = unsafe { &mut *(l.0 as *mut MINMAXINFO) };
                info.ptMinTrackSize = POINT {
                    x: (self.min_size.0 * scale) as i32 + r.right - r.left,
                    y: (self.min_size.1 * scale) as i32 + r.bottom - r.top,
                };
            }
            WM_DPICHANGED => {
                let r = unsafe { &*(l.0 as *const RECT) };
                let flags = SWP_NOZORDER | SWP_NOACTIVATE;
                unsafe {
                    let _ = SetWindowPos(self.hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, flags);
                }
                self.rescale();
            }
            WM_ERASEBKGND => return Some(LRESULT(1)),
            WM_PAINT => unsafe {
                let mut p = PAINTSTRUCT::default();
                let dc = BeginPaint(self.hwnd, &mut p);
                if self.glass.borrow().is_none() {
                    self.surface.borrow().copy_to(dc, &p.rcPaint);
                }
                let _ = EndPaint(self.hwnd, &p);
            },
            WM_CLOSE => (self.on_close)(),
            WM_SETFOCUS => self.adapter.dispatch_event(WindowEvent::WindowActiveChanged(true)),
            WM_KILLFOCUS => {
                // A key released elsewhere must not stay held here.
                for k in [Key::Control, Key::Shift, Key::Alt] {
                    self.key(k.into(), false, false);
                }
                self.adapter.dispatch_event(WindowEvent::WindowActiveChanged(false));
            }
            WM_KEYDOWN | WM_KEYUP | WM_SYSKEYDOWN | WM_SYSKEYUP => {
                if let Some(text) = special_key(VIRTUAL_KEY(w.0 as u16)) {
                    let down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
                    self.key(text, down, down && l.0 & (1 << 30) != 0);
                }
                return None; // the system still wants Alt+F4 and friends
            }
            WM_CHAR => self.character(w.0 as u16),
            WM_MOUSEMOVE => {
                if !self.tracking_leave.replace(true) {
                    let mut t = TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: self.hwnd,
                        dwHoverTime: 0,
                    };
                    let _ = unsafe { TrackMouseEvent(&mut t) };
                }
                self.adapter.dispatch_event(WindowEvent::PointerMoved { position: self.pointer(l) });
            }
            WM_MOUSELEAVE => {
                self.tracking_leave.set(false);
                self.adapter.dispatch_event(WindowEvent::PointerExited);
            }
            WM_LBUTTONDOWN | WM_LBUTTONUP => {
                let (position, button) = (self.pointer(l), PointerEventButton::Left);
                unsafe {
                    if msg == WM_LBUTTONDOWN {
                        SetCapture(self.hwnd); // selections may leave the window
                        self.adapter.dispatch_event(WindowEvent::PointerPressed { position, button });
                    } else {
                        let _ = ReleaseCapture();
                        self.adapter.dispatch_event(WindowEvent::PointerReleased { position, button });
                    }
                }
            }
            WM_MOUSEWHEEL => {
                let mut p = POINT { x: l.0 as u16 as i16 as i32, y: (l.0 >> 16) as u16 as i16 as i32 };
                let _ = unsafe { ScreenToClient(self.hwnd, &mut p) };
                let s = self.scale.get();
                let notches = (w.0 >> 16) as u16 as i16 as f32 / WHEEL_DELTA as f32;
                self.adapter.dispatch_event(WindowEvent::PointerScrolled {
                    position: LogicalPosition::new(p.x as f32 / s, p.y as f32 / s),
                    delta_x: 0.0,
                    delta_y: notches * WHEEL,
                });
            }
            _ => return None,
        }
        Some(LRESULT(0))
    }
}

impl Drop for AppWindow {
    fn drop(&mut self) {
        super::renderer::retire(&self.adapter);
        unsafe {
            SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
            self.drop_glass();
            let _ = DestroyWindow(self.hwnd);
            self.icons.iter().for_each(|i| drop(DestroyIcon(*i)));
        }
    }
}

fn pressed(key: VIRTUAL_KEY) -> bool {
    unsafe { GetKeyState(key.0.into()) < 0 }
}

/// Keys that are not text, and letters used with Ctrl.
pub(super) fn special_key(key: VIRTUAL_KEY) -> Option<SharedString> {
    let k = match key {
        VK_BACK => Key::Backspace,
        VK_TAB => Key::Tab,
        VK_RETURN => Key::Return,
        VK_ESCAPE => Key::Escape,
        VK_DELETE => Key::Delete,
        VK_SHIFT => Key::Shift,
        VK_CONTROL => Key::Control,
        VK_MENU => Key::Alt,
        VK_UP => Key::UpArrow,
        VK_DOWN => Key::DownArrow,
        VK_LEFT => Key::LeftArrow,
        VK_RIGHT => Key::RightArrow,
        VK_HOME => Key::Home,
        VK_END => Key::End,
        VK_PRIOR => Key::PageUp,
        VK_NEXT => Key::PageDown,
        VIRTUAL_KEY(c @ 0x41..=0x5a) if pressed(VK_CONTROL) && !pressed(VK_MENU) => {
            return Some((c as u8 as char).to_ascii_lowercase().into());
        }
        _ => return None,
    };
    Some(k.into())
}

fn register_class() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| unsafe {
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: CLASS,
            ..Default::default()
        });
    });
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        let window = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const AppWindow;
        // Non-null only between construction and Drop.
        window.as_ref().and_then(|window| window.handle(msg, w, l)).unwrap_or_else(|| DefWindowProcW(hwnd, msg, w, l))
    }
}
