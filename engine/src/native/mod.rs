//! Native Windows integration. Documented APIs only, and no knowledge of what
//! any widget displays.

pub mod app_window;
pub mod appbar;
mod clipboard;
pub mod curtain;
pub mod desktop;
pub mod dialog;
pub mod display;
pub mod glass;
pub mod menu;
pub mod power;
pub mod prompt;
pub mod renderer;
pub mod screens;
pub mod screensaver;
pub mod sensor;
pub mod startup;
pub mod tray;
pub mod wallpaper;
pub mod window;

use crate::layout::PhysicalRect;
use windows::UI::ViewManagement::UISettings;
use windows::Win32::Foundation::{FILETIME, HINSTANCE, RECT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::SystemInformation::GetSystemTimePreciseAsFileTime;
use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};

impl From<RECT> for PhysicalRect {
    fn from(r: RECT) -> Self {
        Self { left: r.left, top: r.top, right: r.right, bottom: r.bottom }
    }
}

impl From<PhysicalRect> for RECT {
    fn from(r: PhysicalRect) -> Self {
        Self { left: r.left, top: r.top, right: r.right, bottom: r.bottom }
    }
}

pub fn instance() -> HINSTANCE {
    unsafe { GetModuleHandleW(None) }.map(Into::into).unwrap_or_default()
}

/// Windows "Transparency effects" and "Animation effects", in that order.
pub fn visual_preferences() -> (bool, bool) {
    let Ok(s) = UISettings::new() else { return (true, true) };
    (s.AdvancedEffectsEnabled().unwrap_or(true), s.AnimationsEnabled().unwrap_or(true))
}

/// Segoe UI Variable ships with Windows 11; Segoe UI is always present. The
/// variable font registers as optical-size families (Small, Text, Display), and
/// its umbrella name does not resolve.
pub fn interface_font() -> &'static str {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
    if std::path::Path::new(&root).join("Fonts\\SegUIVar.ttf").exists() { "Segoe UI Variable Text" } else { "Segoe UI" }
}

/// Milliseconds since Windows created this process.
pub fn process_age_ms() -> f64 {
    let (mut created, mut x, mut y, mut z) = Default::default();
    let n = |f: FILETIME| (f.dwHighDateTime as u64) << 32 | f.dwLowDateTime as u64;
    unsafe {
        if GetProcessTimes(GetCurrentProcess(), &mut created, &mut x, &mut y, &mut z).is_err() {
            return 0.0;
        }
        n(GetSystemTimePreciseAsFileTime()).saturating_sub(n(created)) as f64 / 10_000.0
    }
}
