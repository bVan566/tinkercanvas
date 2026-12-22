//! Which screen saver Windows starts, and after how long. Windows itself then
//! notices that nobody is there, leaves films and calls alone, and asks for the
//! sign-in afterwards if it is set to; none of that is changed here.

use super::startup::read_string;
use serde::{Deserialize, Serialize};
use std::ffi::c_void;
use std::path::Path;
use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
use windows::Win32::Storage::FileSystem::GetShortPathNameW;
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, REG_SZ, RegDeleteKeyValueW, RegSetKeyValueW};
use windows::Win32::UI::WindowsAndMessaging::{
    SPI_GETSCREENSAVEACTIVE, SPI_GETSCREENSAVESECURE, SPI_GETSCREENSAVETIMEOUT, SPI_SETSCREENSAVEACTIVE,
    SPI_SETSCREENSAVETIMEOUT, SPIF_UPDATEINIFILE, SYSTEM_PARAMETERS_INFO_ACTION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    SystemParametersInfoW,
};
use windows::core::{HSTRING, PCWSTR, Result, w};

const DESKTOP: PCWSTR = w!(r"Control Panel\Desktop");
const FILE: PCWSTR = w!("SCRNSAVE.EXE");

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Saver {
    /// `None` for no screen saver.
    pub file: Option<String>,
    pub active: bool,
    pub seconds: u32,
}

fn read(what: SYSTEM_PARAMETERS_INFO_ACTION) -> u32 {
    let mut v = 0u32;
    let to = Some((&raw mut v) as *mut c_void);
    let _ = unsafe { SystemParametersInfoW(what, 0, to, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)) };
    v
}

pub fn current() -> Saver {
    let file = read_string(DESKTOP, &HSTRING::from("SCRNSAVE.EXE")).filter(|f| !f.trim().is_empty());
    Saver { file, active: read(SPI_GETSCREENSAVEACTIVE) != 0, seconds: read(SPI_GETSCREENSAVETIMEOUT) }
}

/// Whether Windows asks for the sign-in when the screen saver ends.
pub fn asks_for_sign_in() -> bool {
    read(SPI_GETSCREENSAVESECURE) != 0
}

pub fn set(saver: &Saver) -> Result<()> {
    unsafe {
        match &saver.file {
            Some(file) => {
                let data: Vec<u16> = file.encode_utf16().chain([0]).collect();
                let bytes = (data.len() * 2) as u32;
                RegSetKeyValueW(HKEY_CURRENT_USER, DESKTOP, FILE, REG_SZ.0, Some(data.as_ptr().cast()), bytes).ok()?;
            }
            None => {
                let r = RegDeleteKeyValueW(HKEY_CURRENT_USER, DESKTOP, FILE);
                if r != ERROR_FILE_NOT_FOUND {
                    r.ok()?;
                }
            }
        }
        SystemParametersInfoW(SPI_SETSCREENSAVETIMEOUT, saver.seconds, None, SPIF_UPDATEINIFILE)?;
        SystemParametersInfoW(SPI_SETSCREENSAVEACTIVE, saver.active as u32, None, SPIF_UPDATEINIFILE)
    }
}

/// The path as Windows' own dialog writes it: without spaces, where the drive
/// has short names.
pub fn registered_name(file: &Path) -> String {
    let long = file.display().to_string();
    let mut short = [0u16; 1024];
    let n = unsafe { GetShortPathNameW(&HSTRING::from(file), Some(&mut short)) } as usize;
    if long.contains(' ') && (1..short.len()).contains(&n) { String::from_utf16_lossy(&short[..n]) } else { long }
}
