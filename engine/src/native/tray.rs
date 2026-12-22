//! The application's single notification-area icon and its menu.

use crate::app::App;
use crate::config::Mode;
use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{CreateBitmap, DeleteObject};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_SETVERSION, NOTIFYICON_VERSION_4,
    NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, Result};

pub const SHOW_ALL: u16 = 1;
pub const HIDE_ALL: u16 = 2;
pub const TOGGLE_EDIT: u16 = 3;
pub const RELOAD: u16 = 4;
pub const TOGGLE_PAUSE: u16 = 5;
pub const EXIT: u16 = 6;
pub const OPEN: u16 = 7;
pub const ABOUT: u16 = 8;
pub const TOGGLE_STARTUP: u16 = 9;
/// Starts layout editing (unlike [TOGGLE_EDIT], never ends it).
pub const START_EDIT: u16 = 10;
/// Switches between Canvas Mode and Stealth Mode.
pub const TOGGLE_MODE: u16 = 11;
/// Opening window n of the module's further windows is `WINDOW_FIRST + n`.
pub const WINDOW_FIRST: u16 = 50;
/// Showing or hiding widget n of the application's list is `WIDGET_FIRST + n`.
pub const WIDGET_FIRST: u16 = 100;

pub struct Tray {
    owner: HWND,
    message: u32,
    icon: HICON,
    app: &'static App,
}

impl Tray {
    pub fn new(owner: HWND, message: u32, accent: (u8, u8, u8), app: &'static App) -> Result<Self> {
        let size = unsafe { GetSystemMetrics(SM_CXSMICON) };
        let icon = match app_icon(size) {
            Some(icon) => icon?,
            None => draw_icon(accent, size)?,
        };
        let tray = Self { owner, message, icon, app };
        tray.add();
        Ok(tray)
    }

    /// Also called when Explorer restarts and the notification area is empty.
    pub fn add(&self) {
        let mut data = self.data();
        data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
        data.uCallbackMessage = self.message;
        data.hIcon = self.icon;
        for (d, s) in data.szTip.iter_mut().zip(self.app.name.encode_utf16()) {
            *d = s;
        }
        data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        unsafe {
            let _ = Shell_NotifyIconW(NIM_ADD, &data);
            let _ = Shell_NotifyIconW(NIM_SETVERSION, &data);
        }
    }

    fn data(&self) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: self.owner, uID: 1, ..Default::default() }
    }

    /// The choice arrives at the owner as `WM_COMMAND`.
    /// `enabled` says, for each of the application's widgets, whether it is on.
    pub fn show_menu(&self, mode: Mode, editing: bool, paused: bool, startup: bool, enabled: &[bool]) -> Result<()> {
        unsafe {
            let menu = CreatePopupMenu()?;
            let item = |id: u16, text: &str| AppendMenuW(menu, MF_STRING, id as usize, &HSTRING::from(text));
            let rule = || AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            if self.app.module.is_some() {
                let label = self.app.module.and_then(|m| m.menu_label());
                item(OPEN, &label.map_or_else(|| format!("Open {}", self.app.name), str::to_owned))?;
                for (i, label) in self.app.module.map_or(&[][..], |m| m.windows()).iter().enumerate() {
                    item(WINDOW_FIRST + i as u16, label)?;
                }
                rule()?;
            }
            if !self.app.stealth.is_empty() {
                let check = if mode == Mode::Stealth { MF_CHECKED } else { MF_UNCHECKED };
                AppendMenuW(menu, MF_STRING | check, TOGGLE_MODE as usize, &HSTRING::from("Stealth Mode"))?;
            }
            if mode == Mode::Stealth {
                item(SHOW_ALL, "Show")?;
                item(HIDE_ALL, "Hide")?;
            } else if self.app.widgets.len() == 1 {
                item(SHOW_ALL, "Show widget")?;
                item(HIDE_ALL, "Hide widget")?;
            } else {
                item(SHOW_ALL, "Show all widgets")?;
                item(HIDE_ALL, "Hide all widgets")?;
                let list = self.app.widgets.iter().zip(enabled).enumerate();
                let entries = list
                    .map(|(i, (spec, on))| {
                        crate::widgets::MenuItem::check(WIDGET_FIRST as u32 + i as u32, spec.name, *on)
                    })
                    .collect::<Vec<_>>();
                let sub = super::menu::build(&entries)?;
                AppendMenuW(menu, MF_STRING | MF_POPUP, sub.0 as usize, &HSTRING::from("Widgets"))?;
            }
            rule()?;
            if mode == Mode::Canvas {
                item(TOGGLE_EDIT, if editing { "Finish editing layout" } else { "Edit layout" })?;
            }
            item(RELOAD, "Reload configuration")?;
            item(TOGGLE_PAUSE, if paused { "Resume" } else { "Pause" })?;
            rule()?;
            let check = if startup { MF_CHECKED } else { MF_UNCHECKED };
            AppendMenuW(menu, MF_STRING | check, TOGGLE_STARTUP as usize, &HSTRING::from("Start with Windows"))?;
            if self.app.module.is_some() {
                item(ABOUT, "About")?;
            }
            rule()?;
            item(EXIT, &format!("Exit {}", self.app.name))?;
            let mut at = POINT::default();
            let _ = GetCursorPos(&mut at);
            // Documented requirement, so that clicking elsewhere closes the menu.
            let _ = SetForegroundWindow(self.owner);
            let _ = TrackPopupMenuEx(menu, (TPM_RIGHTBUTTON | TPM_BOTTOMALIGN).0, at.x, at.y, self.owner, None);
            let _ = PostMessageW(Some(self.owner), WM_NULL, WPARAM(0), LPARAM(0));
            DestroyMenu(menu)
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &self.data());
            let _ = DestroyIcon(self.icon);
        }
    }
}

/// The application's emblem, drawn at the size it is needed, if it has one.
pub fn app_icon(size: i32) -> Option<Result<HICON>> {
    let emblem = crate::app::app().emblem?;
    let n = size.max(16);
    Some(icon_from(n, &emblem(n as u32)))
}

/// Three stacked bars in the accent colour, drawn at the size it is needed.
pub fn draw_icon((r, g, b): (u8, u8, u8), size: i32) -> Result<HICON> {
    let n = size.max(16);
    let u = n as f32 / 16.0;
    let bars = [(3.0, 12.0), (7.0, 8.0), (11.0, 14.0)]; // top, right edge
    let pixels: Vec<u32> = (0..n * n)
        .map(|i| {
            let (x, y) = ((i % n) as f32 / u, (i / n) as f32 / u);
            let lit = bars.iter().any(|(top, right)| (*top..top + 2.5).contains(&y) && (2.0..*right).contains(&x));
            if lit { u32::from_be_bytes([255, r, g, b]) } else { 0 }
        })
        .collect();
    icon_from(n, &pixels)
}

fn icon_from(n: i32, pixels: &[u32]) -> Result<HICON> {
    let mask = vec![0u8; (n * n) as usize];
    unsafe {
        let color = CreateBitmap(n, n, 1, 32, Some(pixels.as_ptr().cast()));
        let mask = CreateBitmap(n, n, 1, 1, Some(mask.as_ptr().cast()));
        let icon =
            CreateIconIndirect(&ICONINFO { fIcon: true.into(), hbmMask: mask, hbmColor: color, ..Default::default() });
        let _ = DeleteObject(color.into());
        let _ = DeleteObject(mask.into());
        icon
    }
}
