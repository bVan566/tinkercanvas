//! "Start with Windows": a per-user value under `HKCU\...\Run`, named after the
//! application, that starts this program file in the background at sign-in.
//! Settings > Apps > Startup and Task Manager can turn it off; that choice is
//! kept under `StartupApproved` and respected here.

use crate::app::App;
use std::ffi::c_void;
use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_BINARY, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW,
};
use windows::core::{HSTRING, PCWSTR, w};

const RUN: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
const APPROVED: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run");

/// The command line that the entry holds: this program file, in the
/// background, with its configuration file if one was named.
pub fn command(explicit_config: Option<&std::path::Path>) -> String {
    let exe = std::env::current_exe().unwrap_or_default();
    let mut line = format!("\"{}\" --background", exe.display());
    if let Some(c) = explicit_config {
        line.push_str(&format!(" --config \"{}\"", c.display()));
    }
    line
}

/// Whether this program file starts at sign-in: the entry is there, runs this
/// command, and has not been turned off in Windows' startup settings.
pub fn enabled(app: &App, explicit_config: Option<&std::path::Path>) -> bool {
    let name = HSTRING::from(app.name);
    let Some(current) = read_string(RUN, &name) else { return false };
    if !current.trim().eq_ignore_ascii_case(command(explicit_config).trim()) {
        return false;
    }
    // The first byte is even when allowed and odd when turned off.
    let mut flags = [0u8; 12];
    let mut len = flags.len() as u32;
    let found = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            APPROVED,
            &name,
            RRF_RT_REG_BINARY,
            None,
            Some(flags.as_mut_ptr() as *mut c_void),
            Some(&mut len),
        )
    };
    !(found.is_ok() && len > 0 && flags[0] & 1 == 1)
}

/// Adds or removes the entry. Adding also clears an earlier "turned off" choice,
/// since the person has just asked for it.
pub fn set(app: &App, on: bool, explicit_config: Option<&std::path::Path>) -> windows::core::Result<()> {
    let name = HSTRING::from(app.name);
    unsafe {
        let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, APPROVED, &name);
        if on {
            let data: Vec<u16> = command(explicit_config).encode_utf16().chain([0]).collect();
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                RUN,
                &name,
                REG_SZ.0,
                Some(data.as_ptr() as *const c_void),
                (data.len() * 2) as u32,
            )
            .ok()
        } else {
            let r = RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN, &name);
            if r == ERROR_FILE_NOT_FOUND { Ok(()) } else { r.ok() }
        }
    }
}

pub(super) fn read_string(key: PCWSTR, name: &HSTRING) -> Option<String> {
    let mut buf = vec![0u16; 2048];
    let mut len = (buf.len() * 2) as u32;
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key,
            name,
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut c_void),
            Some(&mut len),
        )
    };
    r.is_ok().then(|| String::from_utf16_lossy(&buf[..(len as usize / 2).saturating_sub(1)]))
}
