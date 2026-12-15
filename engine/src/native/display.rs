//! Connected monitors, identified in a way that survives reboots and replugging.

use crate::layout::PhysicalRect;
use windows::Win32::Foundation::{LPARAM, POINT, RECT};
use windows::Win32::Graphics::Gdi::{
    DISPLAY_DEVICEW, EnumDisplayDevicesW, EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR,
    MONITOR_DEFAULTTONEAREST, MONITORINFO, MONITORINFOEXW, MonitorFromPoint,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::{EDD_GET_DEVICE_INTERFACE_NAME, MONITORINFOF_PRIMARY};
use windows::core::{BOOL, PCWSTR};

#[derive(Clone, Debug, PartialEq)]
pub struct Display {
    handle: isize,
    pub id: String,
    pub primary: bool,
    pub bounds: PhysicalRect,
    pub work: PhysicalRect,
    pub scale: f32,
}

impl Display {
    pub fn origin(&self) -> (i32, i32) {
        (self.work.left, self.work.top)
    }
    /// Work area in layout units.
    pub fn area(&self) -> (f32, f32) {
        (self.work.width() as f32 / self.scale, self.work.height() as f32 / self.scale)
    }
}

/// Primary monitor first. Empty only while the desktop has no display at all.
pub fn enumerate() -> Vec<Display> {
    unsafe extern "system" fn add(m: HMONITOR, _: HDC, _: *mut RECT, out: LPARAM) -> BOOL {
        unsafe { (*(out.0 as *mut Vec<HMONITOR>)).push(m) };
        true.into()
    }
    let mut handles: Vec<HMONITOR> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(add), LPARAM(&raw mut handles as isize));
    }
    let mut all: Vec<_> = handles.into_iter().filter_map(describe).collect();
    all.sort_by_key(|d| !d.primary);
    all
}

pub fn index_at(displays: &[Display], x: i32, y: i32) -> usize {
    let m = unsafe { MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST) };
    displays.iter().position(|d| d.handle == m.0 as isize).unwrap_or(0)
}

fn describe(m: HMONITOR) -> Option<Display> {
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    unsafe { GetMonitorInfoW(m, (&raw mut info).cast::<MONITORINFO>()) }.ok().ok()?;
    let (mut dx, mut dy) = (96, 96);
    let _ = unsafe { GetDpiForMonitor(m, MDT_EFFECTIVE_DPI, &mut dx, &mut dy) };
    Some(Display {
        handle: m.0 as isize,
        id: stable_id(&info.szDevice),
        primary: info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
        bounds: info.monitorInfo.rcMonitor.into(),
        work: info.monitorInfo.rcWork.into(),
        scale: dx as f32 / 96.0,
    })
}

/// `\\?\DISPLAY#MODEL#INSTANCE#{class}` reduced to `MODEL#INSTANCE`.
/// `\\.\DISPLAY1` names are renumbered by Windows, so they are not used.
fn stable_id(adapter: &[u16; 32]) -> String {
    let mut dev = DISPLAY_DEVICEW { cb: size_of::<DISPLAY_DEVICEW>() as u32, ..Default::default() };
    let text = |s: &[u16]| String::from_utf16_lossy(s.split(|c| *c == 0).next().unwrap_or(&[]));
    let found = unsafe { EnumDisplayDevicesW(PCWSTR(adapter.as_ptr()), 0, &mut dev, EDD_GET_DEVICE_INTERFACE_NAME) };
    if !found.as_bool() {
        return text(adapter);
    }
    let path = text(&dev.DeviceID);
    let mut parts = path.split('#').skip(1);
    match (parts.next(), parts.next()) {
        (Some(model), Some(instance)) => format!("{model}#{instance}"),
        _ => path,
    }
}
