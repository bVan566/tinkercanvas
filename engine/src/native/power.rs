//! Turning the screen off while the computer goes on working.
//!
//! The usual way, `SC_MONITORPOWER`, stops a PC with Modern Standby, which is
//! most laptops; a power request does not prevent that. What Windows does when
//! nobody is there leaves it working if a request asks for it: after a time the
//! screen goes dark. So that time is made a second, until the screen is dark,
//! and then put back. Windows may lock the PC then, as it does whenever the
//! screen goes dark by itself; that is the user's own setting and stays.
//!
//! While plugged in, a power request then keeps the computer from sleeping until
//! the screen is lit again. On battery there is none: a laptop that was put
//! aside may sleep as usual.

use crate::log;
use serde::{Deserialize, Serialize};
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HLOCAL, LocalFree, WIN32_ERROR};
use windows::Win32::System::Power::*;
use windows::Win32::System::SystemServices::{
    GUID_CONSOLE_DISPLAY_STATE, GUID_VIDEO_POWERDOWN_TIMEOUT, GUID_VIDEO_SUBGROUP,
};
use windows::Win32::System::Threading::{POWER_REQUEST_CONTEXT_SIMPLE_STRING, REASON_CONTEXT, REASON_CONTEXT_0};
use windows::Win32::UI::WindowsAndMessaging::DEVICE_NOTIFY_CALLBACK;
use windows::core::{GUID, PWSTR, Result, w};

/// Between a click and the dark: the hand on the mouse would light it up again.
const LET_GO: Duration = Duration::from_millis(900);
/// If the screen is not dark by then, something keeps it lit, such as a film.
const PATIENCE: Duration = Duration::from_secs(12);

static SCREEN: GUID = GUID_VIDEO_SUBGROUP;
static DARK_AFTER: GUID = GUID_VIDEO_POWERDOWN_TIMEOUT;

/// Only one at a time: a second one would take the short time for the user's.
static BUSY: Mutex<()> = Mutex::new(());

/// The user's own time until the screen goes dark, kept in a file while it is
/// another one, so that it comes back even if the program is ended meanwhile.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct Time {
    scheme: u128,
    plugged_in: bool,
    seconds: u32,
}

impl Time {
    fn now(plugged_in: bool) -> Result<Self> {
        let (sub, what) = (Some(&raw const SCREEN), Some(&raw const DARK_AFTER));
        unsafe {
            let mut active = std::ptr::null_mut();
            PowerGetActiveScheme(None, &mut active).ok()?;
            let scheme = *active;
            let _ = LocalFree(Some(HLOCAL(active as *mut c_void)));
            let mut seconds = 0;
            if plugged_in {
                PowerReadACValueIndex(None, Some(&scheme), sub, what, &mut seconds).ok()?;
            } else {
                WIN32_ERROR(PowerReadDCValueIndex(None, Some(&scheme), sub, what, &mut seconds)).ok()?;
            }
            Ok(Self { scheme: scheme.to_u128(), plugged_in, seconds })
        }
    }

    fn set(&self, seconds: u32) -> Result<()> {
        let scheme = GUID::from_u128(self.scheme);
        let (sub, what) = (Some(&raw const SCREEN), Some(&raw const DARK_AFTER));
        unsafe {
            if self.plugged_in {
                PowerWriteACValueIndex(None, &scheme, sub, what, seconds).ok()?;
            } else {
                WIN32_ERROR(PowerWriteDCValueIndex(None, &scheme, sub, what, seconds)).ok()?;
            }
            // Takes effect with this, unless the user changed to another one meanwhile.
            let mut active = std::ptr::null_mut();
            PowerGetActiveScheme(None, &mut active).ok()?;
            let same = *active == scheme;
            let _ = LocalFree(Some(HLOCAL(active as *mut c_void)));
            if same { PowerSetActiveScheme(None, Some(&scheme)).ok() } else { Ok(()) }
        }
    }
}

fn file() -> PathBuf {
    crate::config_path().with_file_name("screen-time.json")
}

/// Puts back what a program that was ended in between left behind.
pub fn recover() {
    if let Err(e) = put_back(&file()) {
        log!("the time until the screen turns off was not put back: {e}");
    }
}

fn put_back(file: &Path) -> std::result::Result<(), String> {
    let Ok(text) = std::fs::read(file) else { return Ok(()) };
    let time: Time = serde_json::from_slice(&text).map_err(|e| e.to_string())?;
    time.set(time.seconds).map_err(|e| e.message())?;
    std::fs::remove_file(file).map_err(|e| e.to_string())
}

/// Turns every screen off until a key is pressed or the pointer is moved.
pub fn screen_off() {
    std::thread::spawn(|| match off(&file()) {
        Ok(true) => {}
        Ok(false) => log!("something keeps the screen on"),
        Err(e) => log!("the screen could not be turned off: {e}"),
    });
}

fn plugged_in() -> bool {
    let mut s = SYSTEM_POWER_STATUS::default();
    unsafe { GetSystemPowerStatus(&mut s) }.is_ok() && s.ACLineStatus == 1
}

/// Tells whenever the screen goes dark or is lit.
struct Lit {
    news: Receiver<bool>,
    handle: HPOWERNOTIFY,
    /// Where the calls go, for as long as there may be any.
    _to: Box<Sender<bool>>,
}

/// Called by Windows on a thread of its own: at once, and with every change.
unsafe extern "system" fn told(to: *const c_void, _: u32, setting: *const c_void) -> u32 {
    unsafe {
        let setting = &*(setting as *const POWERBROADCAST_SETTING);
        let _ = (*(to as *const Sender<bool>)).send(setting.Data[0] != 0);
    }
    0
}

impl Lit {
    fn watch() -> Result<Self> {
        let (tx, news) = channel();
        let to = Box::new(tx);
        let call = DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS { Callback: Some(told), Context: (&raw const *to) as *mut _ };
        let mut handle = std::ptr::null_mut();
        let call = HANDLE((&raw const call) as *mut c_void);
        unsafe {
            PowerSettingRegisterNotification(&GUID_CONSOLE_DISPLAY_STATE, DEVICE_NOTIFY_CALLBACK, call, &mut handle)
                .ok()?;
        }
        Ok(Self { news, handle: HPOWERNOTIFY(handle as isize), _to: to })
    }

    /// Whether it went dark in time.
    fn dark(&self, within: Duration) -> bool {
        let end = Instant::now() + within;
        while let Ok(on) = self.news.recv_timeout(end.saturating_duration_since(Instant::now())) {
            if !on {
                return true;
            }
        }
        false
    }

    fn wait_for_light(&self) {
        while self.news.recv().is_ok_and(|on| !on) {}
    }
}

impl Drop for Lit {
    /// Waits for a call that is under way.
    fn drop(&mut self) {
        let _ = unsafe { PowerSettingUnregisterNotification(self.handle) };
    }
}

/// Keeps the computer from sleeping for as long as it exists.
struct Awake(HANDLE);

impl Awake {
    fn new() -> Result<Self> {
        let reason = PWSTR(w!("The screen was turned off by hand").as_ptr().cast_mut());
        unsafe {
            let request = Self(PowerCreateRequest(&REASON_CONTEXT {
                Version: 0,
                Flags: POWER_REQUEST_CONTEXT_SIMPLE_STRING,
                Reason: REASON_CONTEXT_0 { SimpleReasonString: reason },
            })?);
            PowerSetRequest(request.0, PowerRequestSystemRequired)?;
            Ok(request)
        }
    }
}

impl Drop for Awake {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) }; // and with it the request
    }
}

/// Returns once the screen is lit again, or `false` if it did not go dark.
fn off(file: &Path) -> std::result::Result<bool, String> {
    let Ok(one) = BUSY.try_lock() else { return Ok(true) };
    std::thread::sleep(LET_GO);
    put_back(file)?;
    let on_mains = plugged_in();
    let words = |e: windows::core::Error| e.message();
    let time = Time::now(on_mains).map_err(words)?;
    let awake = if on_mains { Some(Awake::new().map_err(words)?) } else { None };
    let lit = Lit::watch().map_err(words)?;
    std::fs::write(file, serde_json::to_vec(&time).unwrap_or_default()).map_err(|e| e.to_string())?;
    let asked = time.set(1).map_err(words);
    let dark = asked.is_ok() && lit.dark(PATIENCE);
    let restored = put_back(file);
    asked.and(restored)?;
    if dark {
        lit.wait_for_light();
    }
    drop((awake, one));
    Ok(dark)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_time_is_kept_in_full() {
        let t = Time { scheme: u128::MAX - 7, plugged_in: true, seconds: 3600 };
        let bytes = serde_json::to_vec(&t).unwrap();
        assert_eq!(serde_json::from_slice::<Time>(&bytes).unwrap(), t);
    }

    /// Really turns the screen off, until somebody touches the computer:
    /// `cargo test -p tinkercanvas-engine the_screen -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn the_screen_goes_dark() {
        let file = std::env::temp_dir().join(format!("tc-screen-{}.json", std::process::id()));
        let before = Time::now(plugged_in()).unwrap();
        let begun = Instant::now();
        let dark = off(&file);
        println!("dark: {dark:?}, lit again after {:?}", begun.elapsed());
        assert_eq!(Time::now(before.plugged_in).unwrap(), before);
        assert!(!file.exists() && dark.unwrap());
    }
}
