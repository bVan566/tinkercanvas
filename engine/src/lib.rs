//! The shared desktop engine of TinkerCanvas and The Wayfarer's Folio: widget
//! windows on the desktop, the tray icon, configuration, rendering and the
//! host loop that drives them. An application describes itself with an
//! [`app::App`] and calls [`launch`].

pub mod app;
pub mod config;
mod host;
pub mod layout;
pub mod log;
pub mod monitor;
pub mod native;
pub mod theme;
pub mod widgets;

pub use slint;

use app::App;
use native::tray;
use std::path::PathBuf;
use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, PostMessageW, WM_COMMAND};
use windows::core::{HSTRING, PCWSTR};

/// `--config <file>`, or `config.toml` beside the executable.
pub fn config_path() -> PathBuf {
    let mut args = std::env::args_os().skip(1);
    while let Some(a) = args.next() {
        if a == "--config"
            && let Some(p) = args.next()
        {
            return p.into();
        }
    }
    let exe = std::env::current_exe().unwrap_or_default();
    exe.with_file_name("config.toml")
}

/// Runs an application until it exits. A second launch of the same application
/// asks the running one to open its window and returns.
pub fn launch(app: &'static App) {
    app::set(app);
    let _instance = unsafe { CreateMutexW(None, false, &HSTRING::from(app.lock)) };
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        if app.module.is_some()
            && let Ok(running) = unsafe { FindWindowW(&HSTRING::from(app.host_class), PCWSTR::null()) }
        {
            let _ = unsafe { PostMessageW(Some(running), WM_COMMAND, WPARAM(tray::OPEN as usize), LPARAM(0)) };
        }
        return;
    }
    let path = config_path();
    log::open(&path.with_file_name(app.log_file));
    if let Some(m) = app.module {
        m.prepare(&path);
    }
    // `--background`, as from a startup entry: widgets only, no window.
    let show = app.module.is_some() && !std::env::args_os().any(|a| a == "--background");
    if let Err(e) = host::run(path, show) {
        log!("fatal: {e}");
        std::process::exit(1);
    }
}
