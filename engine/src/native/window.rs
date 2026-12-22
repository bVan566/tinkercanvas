//! One native window per widget.
//!
//! The outer window receives all input and hosts the blurred backdrop. A layered
//! child on top presents what Slint rendered, with per-pixel alpha. The child
//! never handles input itself.

use super::app_window::special_key;
use super::appbar::{self, Edge, WM_APPBAR};
use super::glass::{Backdrop, Glass};
use super::instance;
use super::renderer::{Surface, physical};
use crate::layout::{Edges, PhysicalRect};
use slint::LogicalPosition;
use slint::platform::software_renderer::MinimalSoftwareWindow;
use slint::platform::{PointerEventButton, WindowEvent};
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::sync::Once;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::DwmExtendFrameIntoClientArea;
use windows::Win32::Graphics::Gdi::{ScreenToClient, ValidateRect};
use windows::Win32::UI::Controls::{MARGINS, WM_MOUSELEAVE};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetCapture, ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VIRTUAL_KEY, VK_ESCAPE,
    VK_SPACE,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, Result, w};

const OUTER: PCWSTR = w!("TinkerCanvasEngineWidget");
const CONTENT: PCWSTR = w!("TinkerCanvasEngineContent");
/// Width of the resize border in layout units.
const GRIP: f32 = 12.0;

/// How the widget sits among other windows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    /// Beneath every application window.
    Bottom,
    /// Above everything: while editing, or while Show Desktop would hide it.
    Raised,
    /// Docked to a screen edge, above everything but fullscreen applications.
    Docked,
    /// A panel that takes the focus, and is closed when it loses it.
    Popup,
}

/// Decisions a widget window leaves to its owner.
pub trait WindowDelegate {
    fn editing(&self) -> bool;
    /// Adjusts a rectangle being dragged.
    fn constrain(&self, id: &'static str, rect: PhysicalRect, edges: Edges) -> PhysicalRect;
    fn drag_finished(&self, id: &'static str, rect: PhysicalRect);
    /// The widget was right-clicked outside layout editing.
    fn context_menu(&self, id: &'static str);
    /// Windows has news for a docked window: an `ABN_` code.
    fn dock_news(&self, code: u32);
    /// A popup lost the focus, or Escape was pressed in it.
    fn dismiss(&self, id: &'static str);
}

pub struct WidgetWindow {
    id: &'static str,
    hwnd: HWND,
    content: HWND,
    delegate: Weak<dyn WindowDelegate>,
    adapter: Rc<MinimalSoftwareWindow>,
    surface: RefCell<Surface>,
    backdrop: RefCell<Option<Backdrop>>,
    /// Device pixels per Slint logical pixel: DPI times interface scale.
    scale: Cell<f32>,
    radius: Cell<f32>,
    level: Cell<Level>,
    drag_origin: Cell<(POINT, PhysicalRect)>,
    tracking_leave: Cell<bool>,
    visible: Cell<bool>,
    /// The strip of the screen edge reserved for a docked window.
    reserved: Cell<Option<(Edge, PhysicalRect)>>,
    /// Only its lower part is shown; see [`WidgetWindow::slide`].
    cut: Cell<bool>,
}

impl WidgetWindow {
    pub fn new(
        id: &'static str,
        level: Level,
        adapter: Rc<MinimalSoftwareWindow>,
        delegate: Weak<dyn WindowDelegate>,
    ) -> Result<Rc<Self>> {
        register_classes();
        // No taskbar entry, and no focus.
        let ex = if level == Level::Popup { WS_EX_TOOLWINDOW } else { WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE };
        unsafe {
            let title = windows::core::HSTRING::from(format!("{}: {id}", crate::app::app().name));
            let style = WS_POPUP | WS_CLIPCHILDREN;
            let hwnd = CreateWindowExW(ex, OUTER, &title, style, 0, 0, 1, 1, None, None, Some(instance()), None)?;
            // Makes DWM honour the window's (empty) alpha channel.
            let all = MARGINS { cxLeftWidth: -1, cxRightWidth: -1, cyTopHeight: -1, cyBottomHeight: -1 };
            DwmExtendFrameIntoClientArea(hwnd, &all)?;
            let content = create_content(hwnd)?;
            let window = Rc::new(Self {
                id,
                hwnd,
                content,
                delegate,
                adapter,
                surface: RefCell::new(Surface::new(1, 1)?),
                backdrop: RefCell::default(),
                scale: Cell::new(1.0),
                radius: Cell::new(0.0),
                level: Cell::new(level),
                drag_origin: Cell::default(),
                tracking_leave: Cell::new(false),
                visible: Cell::new(false),
                reserved: Cell::default(),
                cut: Cell::default(),
            });
            // Cleared in Drop, before the allocation goes away.
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, Rc::as_ptr(&window) as isize);
            Ok(window)
        }
    }

    /// Reserves a strip along an edge of the monitor with these bounds, and
    /// returns where it is. Cheap when nothing changed. Windows may send this
    /// thread messages meanwhile, so the state is stored before each request.
    pub fn reserve(&self, edge: Edge, bounds: PhysicalRect, thickness: i32) -> PhysicalRect {
        if self.reserved.get().is_none() && !appbar::register(self.hwnd) {
            return edge.strip(bounds, thickness); // shown all the same, over other windows
        }
        let before = self.reserved.get();
        let rect = appbar::query(self.hwnd, edge, bounds, thickness);
        self.reserved.set(Some((edge, rect)));
        if before != Some((edge, rect)) {
            appbar::claim(self.hwnd, edge, rect);
        }
        rect
    }

    /// Gives the strip back.
    pub fn release(&self) {
        if self.reserved.take().is_some() {
            appbar::remove(self.hwnd);
        }
    }

    /// Explorer restarted and knows of no strip.
    pub fn forget_reservation(&self) {
        self.reserved.set(None);
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    pub fn bounds(&self) -> PhysicalRect {
        let mut r = RECT::default();
        let _ = unsafe { GetWindowRect(self.hwnd, &mut r) };
        r.into()
    }

    /// Moves, resizes and rescales together. `radius` is in Slint logical pixels.
    pub fn arrange(&self, rect: PhysicalRect, scale: f32, radius: f32) {
        if self.scale.replace(scale) != scale {
            self.adapter.dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor: scale });
            self.surface.replace(Surface::new(1, 1).expect("1x1 bitmap")); // force a relayout
        }
        self.radius.set(radius * scale);
        let flags = SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOOWNERZORDER;
        unsafe {
            if self.cut.replace(false) {
                let _ = SetWindowPos(self.content, None, 0, 0, 0, 0, flags | SWP_NOSIZE);
            }
            let _ = SetWindowPos(self.hwnd, None, rect.left, rect.top, rect.width(), rect.height(), flags);
        }
        self.fit(rect.width(), rect.height()); // WM_SIZE is not sent when the size is unchanged
    }

    /// Shows the lower `share` of the window, from 0 to 1, against its top edge:
    /// a strip on its way in or out. It never reaches beyond its own place, so
    /// nothing is seen of it on a monitor above.
    pub fn slide(&self, share: f32) {
        let (width, full) = self.surface.borrow().size();
        let part = ((full as f32 * share).round() as i32).clamp(1, full);
        self.cut.set(part < full);
        let flags = SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOOWNERZORDER;
        unsafe {
            let _ = SetWindowPos(self.content, None, 0, part - full, 0, 0, flags | SWP_NOSIZE);
            let _ = SetWindowPos(self.hwnd, None, 0, 0, width, part, flags | SWP_NOMOVE);
        }
    }

    /// The pointer is held down on something in it.
    pub fn held(&self) -> bool {
        unsafe { GetCapture() == self.hwnd }
    }

    /// Matches surface, child and backdrop to the outer window's size.
    fn fit(&self, width: i32, height: i32) {
        if self.cut.get() {
            return;
        }
        if self.surface.borrow().size() != (width, height) && width > 0 && height > 0 {
            let Ok(next) = Surface::new(width, height) else { return };
            self.surface.replace(next);
            self.adapter.set_size(physical(width, height));
            self.adapter.request_redraw();
            self.draw();
            unsafe {
                let flags = SWP_NOACTIVATE | SWP_NOZORDER;
                let _ = SetWindowPos(self.content, None, 0, 0, width, height, flags);
            }
        }
        if let Some(b) = &*self.backdrop.borrow() {
            let _ = b.resize(width, height, self.radius.get());
        }
    }

    pub fn set_glass(&self, glass: Option<&Glass>) -> Result<()> {
        match glass {
            Some(_) if self.backdrop.borrow().is_some() => {}
            Some(g) => {
                let b = g.attach(self.hwnd)?;
                let r = self.bounds();
                b.resize(r.width(), r.height(), self.radius.get())?;
                self.backdrop.replace(Some(b));
            }
            None => {
                self.backdrop.take();
            }
        }
        Ok(())
    }

    /// Presents pending changes, if any.
    pub fn draw(&self) -> bool {
        self.surface.borrow_mut().draw(&self.adapter, self.content)
    }

    pub fn animating(&self) -> bool {
        self.adapter.has_active_animations()
    }

    pub fn set_visible(&self, visible: bool) {
        // A docked window is asked again at every look around.
        if self.visible.replace(visible) == visible && self.level.get() == Level::Docked {
            return;
        }
        unsafe {
            let _ = ShowWindow(self.hwnd, if visible { SW_SHOWNOACTIVATE } else { SW_HIDE });
        }
        self.apply_level();
    }

    /// Takes the keyboard, for a popup the user just asked for.
    pub fn take_focus(&self) {
        let _ = unsafe { SetForegroundWindow(self.hwnd) };
    }

    fn dismiss(&self) {
        if let Some(d) = self.delegate.upgrade() {
            d.dismiss(self.id);
        }
    }

    /// The keyboard, the pointer held outside the window and the focus, which
    /// only a popup has.
    fn handle_popup(&self, msg: u32, w: WPARAM, l: LPARAM) -> Option<LRESULT> {
        match msg {
            WM_MOUSEACTIVATE => return Some(LRESULT(MA_ACTIVATE as isize)),
            WM_ACTIVATE if w.0 as u32 & 0xffff == WA_INACTIVE => self.dismiss(),
            WM_SETFOCUS => self.adapter.dispatch_event(WindowEvent::WindowActiveChanged(true)),
            WM_KILLFOCUS => self.adapter.dispatch_event(WindowEvent::WindowActiveChanged(false)),
            WM_CLOSE | WM_KEYDOWN if msg == WM_CLOSE || w.0 == VK_ESCAPE.0 as usize => {
                self.dismiss();
                return Some(LRESULT(0));
            }
            WM_KEYDOWN | WM_KEYUP => {
                let text =
                    if w.0 == VK_SPACE.0 as usize { Some(" ".into()) } else { special_key(VIRTUAL_KEY(w.0 as u16)) };
                if let Some(text) = text {
                    self.adapter.dispatch_event(match msg {
                        WM_KEYUP => WindowEvent::KeyReleased { text },
                        _ if l.0 & (1 << 30) != 0 => WindowEvent::KeyPressRepeated { text },
                        _ => WindowEvent::KeyPressed { text },
                    });
                }
                return Some(LRESULT(0));
            }
            WM_LBUTTONDOWN => drop(unsafe { SetCapture(self.hwnd) }), // a slider may be dragged past the edge
            WM_LBUTTONUP => drop(unsafe { ReleaseCapture() }),
            WM_RBUTTONUP => return Some(LRESULT(0)), // a menu would take the focus
            _ => {}
        }
        None
    }

    pub fn level(&self) -> Level {
        self.level.get()
    }

    pub fn set_level(&self, level: Level) {
        if self.level.replace(level) != level {
            self.apply_level();
        }
    }

    fn apply_level(&self) {
        let flags = SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_NOOWNERZORDER;
        unsafe {
            if self.level.get() != Level::Bottom {
                let _ = SetWindowPos(self.hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, flags);
            } else {
                // Leaves the topmost band first; HWND_BOTTOM alone may not.
                let _ = SetWindowPos(self.hwnd, Some(HWND_NOTOPMOST), 0, 0, 0, 0, flags);
                let _ = SetWindowPos(self.hwnd, Some(HWND_BOTTOM), 0, 0, 0, 0, flags);
            }
        }
    }

    fn editing(&self) -> bool {
        self.delegate.upgrade().is_some_and(|d| d.editing())
    }

    /// Which part of the window the pointer is over, while editing.
    fn hit_test(&self, l: LPARAM) -> u32 {
        let (x, y) = point(l);
        let r = self.bounds();
        let grip = (GRIP * self.scale.get()) as i32;
        let zone = |v: i32, lo: i32, hi: i32| {
            let grip = grip.min((hi - lo) / 3);
            if v < lo + grip {
                0
            } else if v >= hi - grip {
                2
            } else {
                1
            }
        };
        match (zone(x, r.left, r.right), zone(y, r.top, r.bottom)) {
            (0, 0) => HTTOPLEFT,
            (1, 0) => HTTOP,
            (2, 0) => HTTOPRIGHT,
            (0, 1) => HTLEFT,
            (2, 1) => HTRIGHT,
            (0, 2) => HTBOTTOMLEFT,
            (1, 2) => HTBOTTOM,
            (2, 2) => HTBOTTOMRIGHT,
            _ => HTCAPTION,
        }
    }

    /// Recomputes the dragged rectangle from where the drag began. Windows'
    /// proposal is relative to our previous answer, so snapping it would drift.
    fn drag(&self, edges: Edges, out: &mut RECT) {
        let Some(delegate) = self.delegate.upgrade() else { return };
        let (from, start) = self.drag_origin.get();
        let mut now = POINT::default();
        let _ = unsafe { GetCursorPos(&mut now) };
        let (dx, dy) = (now.x - from.x, now.y - from.y);
        let mut r = start;
        if edges.left {
            r.left += dx;
        }
        if edges.right {
            r.right += dx;
        }
        if edges.top {
            r.top += dy;
        }
        if edges.bottom {
            r.bottom += dy;
        }
        *out = delegate.constrain(self.id, r, edges).into();
    }

    fn pointer(&self, l: LPARAM) -> LogicalPosition {
        let (x, y) = point(l);
        LogicalPosition::new(x as f32 / self.scale.get(), y as f32 / self.scale.get())
    }

    fn handle(&self, msg: u32, w: WPARAM, l: LPARAM) -> Option<LRESULT> {
        const DONE: Option<LRESULT> = Some(LRESULT(0));
        const TRUE: Option<LRESULT> = Some(LRESULT(1));
        if self.level.get() == Level::Popup
            && let Some(done) = self.handle_popup(msg, w, l)
        {
            return Some(done);
        }
        match msg {
            WM_NCHITTEST => Some(LRESULT(if self.editing() { self.hit_test(l) } else { HTCLIENT } as isize)),
            WM_MOUSEACTIVATE => Some(LRESULT(MA_NOACTIVATE as isize)),
            WM_WINDOWPOSCHANGING if self.level.get() == Level::Bottom => {
                // Whatever asks for a new position in the stack, stay at the bottom.
                let pos = unsafe { &mut *(l.0 as *mut WINDOWPOS) };
                if !pos.flags.contains(SWP_NOZORDER) && pos.hwndInsertAfter != HWND_NOTOPMOST {
                    pos.hwndInsertAfter = HWND_BOTTOM;
                }
                None
            }
            WM_APPBAR => {
                if let Some(d) = self.delegate.upgrade() {
                    d.dock_news(w.0 as u32);
                }
                DONE
            }
            WM_WINDOWPOSCHANGED if self.reserved.get().is_some() => {
                appbar::moved(self.hwnd);
                None
            }
            WM_SIZE => {
                self.fit((l.0 & 0xffff) as i32, (l.0 >> 16 & 0xffff) as i32);
                DONE
            }
            WM_ENTERSIZEMOVE => {
                let mut at = POINT::default();
                let _ = unsafe { GetCursorPos(&mut at) };
                self.drag_origin.set((at, self.bounds()));
                DONE
            }
            WM_MOVING => {
                self.drag(Edges::MOVE, unsafe { &mut *(l.0 as *mut RECT) });
                TRUE
            }
            WM_SIZING => {
                let side = w.0 as u32;
                let edges = Edges {
                    left: [WMSZ_LEFT, WMSZ_TOPLEFT, WMSZ_BOTTOMLEFT].contains(&side),
                    right: [WMSZ_RIGHT, WMSZ_TOPRIGHT, WMSZ_BOTTOMRIGHT].contains(&side),
                    top: [WMSZ_TOP, WMSZ_TOPLEFT, WMSZ_TOPRIGHT].contains(&side),
                    bottom: [WMSZ_BOTTOM, WMSZ_BOTTOMLEFT, WMSZ_BOTTOMRIGHT].contains(&side),
                };
                self.drag(edges, unsafe { &mut *(l.0 as *mut RECT) });
                TRUE
            }
            WM_EXITSIZEMOVE => {
                if let Some(d) = self.delegate.upgrade() {
                    d.drag_finished(self.id, self.bounds());
                }
                DONE
            }
            // Sizes are always recomputed by the host from layout units.
            WM_GETMINMAXINFO => {
                let info = unsafe { &mut *(l.0 as *mut MINMAXINFO) };
                info.ptMinTrackSize = POINT { x: 1, y: 1 };
                DONE
            }
            WM_DPICHANGED | WM_CLOSE | WM_NCLBUTTONDBLCLK => DONE,
            WM_ERASEBKGND => TRUE,
            WM_PAINT => {
                let _ = unsafe { ValidateRect(Some(self.hwnd), None) };
                DONE
            }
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
                DONE
            }
            WM_MOUSELEAVE => {
                self.tracking_leave.set(false);
                self.adapter.dispatch_event(WindowEvent::PointerExited);
                DONE
            }
            WM_LBUTTONDOWN | WM_LBUTTONUP => {
                // A slider may be dragged past the edge of the strip.
                if self.level.get() == Level::Docked {
                    if msg == WM_LBUTTONDOWN {
                        unsafe { SetCapture(self.hwnd) };
                    } else {
                        let _ = unsafe { ReleaseCapture() };
                    }
                }
                let (position, button) = (self.pointer(l), PointerEventButton::Left);
                self.adapter.dispatch_event(if msg == WM_LBUTTONDOWN {
                    WindowEvent::PointerPressed { position, button }
                } else {
                    WindowEvent::PointerReleased { position, button }
                });
                DONE
            }
            WM_RBUTTONDOWN => DONE,
            WM_RBUTTONUP => {
                if let Some(d) = self.delegate.upgrade().filter(|d| !d.editing()) {
                    d.context_menu(self.id);
                }
                DONE
            }
            WM_MOUSEWHEEL => {
                let (x, y) = point(l);
                let mut p = POINT { x, y };
                let _ = unsafe { ScreenToClient(self.hwnd, &mut p) };
                let s = self.scale.get();
                let notches = (w.0 >> 16) as u16 as i16 as f32 / WHEEL_DELTA as f32;
                self.adapter.dispatch_event(WindowEvent::PointerScrolled {
                    position: LogicalPosition::new(p.x as f32 / s, p.y as f32 / s),
                    delta_x: 0.0,
                    delta_y: notches * 48.0,
                });
                DONE
            }
            _ => None,
        }
    }
}

impl Drop for WidgetWindow {
    fn drop(&mut self) {
        self.release();
        super::renderer::retire(&self.adapter);
        self.backdrop.take();
        unsafe {
            SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

fn point(l: LPARAM) -> (i32, i32) {
    (l.0 as u16 as i16 as i32, (l.0 >> 16) as u16 as i16 as i32)
}

fn register_classes() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| unsafe {
        let cursor = LoadCursorW(None, IDC_ARROW).unwrap_or_default();
        for (name, proc) in [(OUTER, outer_proc as WndProc), (CONTENT, content_proc as WndProc)] {
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(proc),
                hInstance: instance(),
                hCursor: cursor,
                lpszClassName: name,
                ..Default::default()
            });
        }
    });
}

/// A layered child that presents a [`Surface`] with per-pixel alpha over its
/// parent's backdrop, and leaves all input to the parent.
pub(super) fn create_content(parent: HWND) -> Result<HWND> {
    register_classes();
    let (ex, style) = (WS_EX_LAYERED, WS_CHILD | WS_VISIBLE);
    unsafe {
        CreateWindowExW(ex, CONTENT, PCWSTR::null(), style, 0, 0, 1, 1, Some(parent), None, Some(instance()), None)
    }
}

type WndProc = unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT;

unsafe extern "system" fn outer_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        let window = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const WidgetWindow;
        // Non-null only between construction and Drop.
        window.as_ref().and_then(|window| window.handle(msg, w, l)).unwrap_or_else(|| DefWindowProcW(hwnd, msg, w, l))
    }
}

unsafe extern "system" fn content_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match msg {
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        _ => unsafe { DefWindowProcW(hwnd, msg, w, l) },
    }
}
