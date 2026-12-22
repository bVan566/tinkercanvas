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
pub mod palette;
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

/// Carries out a tray command (see [`native::tray`]) after the current event,
/// as if chosen from the tray menu: reload the configuration, turn a widget on
/// or off, start layout editing and so on.
pub fn command(id: u16) {
    host::post_command(id);
}

/// Whether the application starts when the user signs in.
pub fn starts_with_windows() -> bool {
    native::startup::enabled(app::app(), explicit_config().as_deref())
}

/// The file given with `--config <file>`, if any.
pub fn explicit_config() -> Option<PathBuf> {
    let mut args = std::env::args_os().skip(1);
    while let Some(a) = args.next() {
        if a == "--config" {
            return args.next().map(Into::into);
        }
    }
    None
}

/// Where the configuration is, in this order:
/// 1. `--config <file>`;
/// 2. `config.toml` beside the program, if one is there: a portable copy, or
///    a folder that an earlier version ran from;
/// 3. `config.toml` in the application's folder under `%APPDATA%`: an
///    installed copy, whose program folder holds only what the installer put there.
pub fn config_path() -> PathBuf {
    if let Some(p) = explicit_config() {
        return p;
    }
    let beside = std::env::current_exe().unwrap_or_default().with_file_name("config.toml");
    if beside.exists() {
        return beside;
    }
    match std::env::var_os("APPDATA") {
        Some(roaming) if !roaming.is_empty() => PathBuf::from(roaming).join(app::app().folder).join("config.toml"),
        _ => beside,
    }
}

/// Says which application this is, for a process that does something else than
/// [`launch`] it.
pub fn introduce(app: &'static App) {
    app::set(app);
}

/// Runs an application until it exits. A second launch of the same application
/// brings the running one forward, opening its window if it has one or showing
/// its widgets if not, and returns. With `--background` it just returns.
pub fn launch(app: &'static App) {
    app::set(app);
    let _instance = unsafe { CreateMutexW(None, false, &HSTRING::from(app.lock)) };
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        // A sign-in start finds it already running and leaves it as it is.
        let background = std::env::args_os().any(|a| a == "--background");
        if !background && let Ok(running) = unsafe { FindWindowW(&HSTRING::from(app.host_class), PCWSTR::null()) } {
            let ask = if app.module.is_some() { tray::OPEN } else { tray::SHOW_ALL };
            let _ = unsafe { PostMessageW(Some(running), WM_COMMAND, WPARAM(ask as usize), LPARAM(0)) };
        }
        return;
    }
    let path = config_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    log::open(&path.with_file_name(app.log_file));
    native::power::recover();
    if let Some(m) = app.module {
        m.prepare(&path);
    }
    // `--background`, as from a startup entry: widgets only, no window.
    let show = app.module.is_some_and(|m| m.open_at_launch()) && !std::env::args_os().any(|a| a == "--background");
    if let Err(e) = host::run(path, show) {
        log!("fatal: {e}");
        std::process::exit(1);
    }
}
