//! Secrets kept in Windows Credential Manager for the signed-in user, never in
//! `config.toml` or the log. Windows protects them with the user's sign-in.

use windows::Win32::Security::Credentials::{
    CRED_FLAGS, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredFree, CredReadW,
    CredWriteW,
};
use windows::core::{HSTRING, PWSTR};

/// The WeatherAPI.com key the user entered in Settings.
const WEATHER: &str = "TinkerCanvas/WeatherAPI";

pub fn weather_key() -> Option<String> {
    read(WEATHER)
}

pub fn set_weather_key(key: &str) -> Result<(), String> {
    write(WEATHER, key)
}

pub fn remove_weather_key() {
    let _ = unsafe { CredDeleteW(&HSTRING::from(WEATHER), CRED_TYPE_GENERIC, None) };
}

fn read(target: &str) -> Option<String> {
    let mut found: *mut CREDENTIALW = std::ptr::null_mut();
    unsafe {
        CredReadW(&HSTRING::from(target), CRED_TYPE_GENERIC, None, &mut found).ok()?;
        let c = &*found;
        let bytes = std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize);
        let text = String::from_utf8(bytes.to_vec()).ok();
        CredFree(found.cast());
        text.map(|t| t.trim().to_owned()).filter(|t| !t.is_empty())
    }
}

fn write(target: &str, secret: &str) -> Result<(), String> {
    let mut name: Vec<u16> = target.encode_utf16().chain([0]).collect();
    let mut user: Vec<u16> = "TinkerCanvas".encode_utf16().chain([0]).collect();
    let mut blob = secret.as_bytes().to_vec();
    let credential = CREDENTIALW {
        Flags: CRED_FLAGS(0),
        Type: CRED_TYPE_GENERIC,
        TargetName: PWSTR(name.as_mut_ptr()),
        CredentialBlobSize: blob.len() as u32,
        CredentialBlob: blob.as_mut_ptr(),
        // "Local machine" keeps it to this user on this PC, without roaming.
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        UserName: PWSTR(user.as_mut_ptr()),
        ..Default::default()
    };
    unsafe { CredWriteW(&credential, 0) }.map_err(|e| format!("the key could not be saved ({})", e.message()))
}
