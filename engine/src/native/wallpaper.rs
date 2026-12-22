//! Watches the desktop wallpaper and takes a [`Palette`] from it.
//!
//! One thread does everything and is blocked except when Windows reports a
//! change: the shell writes the wallpaper, a slideshow's included, under
//! `HKCU\Control Panel\Desktop`, and the registry signals that. No polling.

use crate::log;
use crate::palette::{self, Palette};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;
use windows::Win32::Foundation::{CloseHandle, GENERIC_READ, HANDLE, WAIT_FAILED, WAIT_TIMEOUT};
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::{
    CLSCTX_ALL, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    CoUninitialize,
};
use windows::Win32::System::Registry::*;
use windows::Win32::System::Threading::{CreateEventW, INFINITE, SetEvent, WaitForMultipleObjects};
use windows::Win32::UI::Shell::{DSS_SLIDESHOW, DesktopWallpaper, IDesktopWallpaper};
use windows::core::{Error, HSTRING, PCWSTR, PWSTR, Result, w};

/// Quiet time after a change before looking: the shell writes several values,
/// some of them before the new picture is in place.
const SETTLE_MS: u32 = 400;
/// A picture that cannot be read may still be being copied; try again after
/// this long, this many times, then wait for the next change.
const RETRY_MS: u32 = 3000;
const RETRIES: u32 = 2;
/// Pictures are reduced to at most this many pixels a side.
const SAMPLE: u32 = 256;
/// Palettes remembered, so a slideshow's pictures are each decoded once.
const REMEMBERED: usize = 128;

struct Event(HANDLE);

// SAFETY: event handles may be used from any thread.
unsafe impl Send for Event {}
unsafe impl Sync for Event {}

impl Event {
    /// Resets itself when it ends a wait.
    fn new() -> Result<Self> {
        unsafe { CreateEventW(None, false, false, None) }.map(Self)
    }
}

impl Drop for Event {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

struct Shared {
    /// Ends the thread's wait, to look again or to stop.
    nudge: Event,
    stop: AtomicBool,
    palette: Mutex<Option<Palette>>,
}

/// Watches until dropped.
pub struct Watcher {
    shared: Arc<Shared>,
}

impl Watcher {
    /// Reads the current wallpaper at once, then after every change, calling
    /// `changed` from its own thread when the palette is a different one.
    pub fn start(changed: fn()) -> std::io::Result<Self> {
        let shared = Arc::new(Shared { nudge: Event::new()?, stop: AtomicBool::new(false), palette: Mutex::default() });
        let theirs = shared.clone();
        std::thread::Builder::new().name("wallpaper".into()).spawn(move || watch(&theirs, changed))?;
        Ok(Self { shared })
    }

    /// `None` until the first wallpaper was read, and when the wallpaper has no
    /// colour or cannot be read.
    pub fn palette(&self) -> Option<Palette> {
        *self.shared.palette.lock().unwrap()
    }

    /// Looks again, as after the primary monitor changed.
    pub fn nudge(&self) {
        let _ = unsafe { SetEvent(self.shared.nudge.0) };
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        // Not joined: it may be decoding, and has nothing to save.
        self.shared.stop.store(true, Ordering::Relaxed);
        self.nudge();
    }
}

fn watch(shared: &Shared, changed: fn()) {
    let com = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
    if let Err(e) = follow(shared, changed) {
        log!("wallpaper changes cannot be followed: {e}");
    }
    if com {
        unsafe { CoUninitialize() };
    }
}

/// The registry key the shell keeps the wallpaper in.
struct DesktopKey {
    key: HKEY,
    written: Event,
}

impl DesktopKey {
    fn open() -> Result<Self> {
        let (mut key, written) = (HKEY::default(), Event::new()?);
        unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, w!("Control Panel\\Desktop"), None, KEY_NOTIFY, &mut key) }.ok()?;
        Ok(Self { key, written })
    }

    /// Signals `written` at the next change, once.
    fn arm(&self) -> Result<()> {
        unsafe { RegNotifyChangeKeyValue(self.key, false, REG_NOTIFY_CHANGE_LAST_SET, Some(self.written.0), true) }.ok()
    }
}

impl Drop for DesktopKey {
    fn drop(&mut self) {
        let _ = unsafe { RegCloseKey(self.key) };
    }
}

fn follow(shared: &Shared, changed: fn()) -> Result<()> {
    let desktop = DesktopKey::open()?;
    // Before the first look, so that a change meanwhile is not missed.
    desktop.arm()?;
    let handles = [shared.nudge.0, desktop.written.0];
    let mut memory = Memory::default();
    let mut failures = 0;
    while !shared.stop.load(Ordering::Relaxed) {
        let palette = memory.look();
        failures = if palette.is_ok() { 0 } else { failures + 1 };
        // Keep the present colours until trying again has failed as well.
        let decided = failures == 0 || failures > RETRIES;
        if decided {
            let palette = palette.unwrap_or_else(|e| {
                log!("wallpaper not readable, using the configured accent: {e}");
                None
            });
            if std::mem::replace(&mut *shared.palette.lock().unwrap(), palette) != palette {
                changed();
            }
        }
        // Until a change has settled, or it is time to try again.
        let mut wait = if decided { INFINITE } else { RETRY_MS };
        loop {
            let woke = unsafe { WaitForMultipleObjects(&handles, false, wait) };
            if woke == WAIT_FAILED {
                return Err(Error::from_thread());
            }
            if woke == WAIT_TIMEOUT || shared.stop.load(Ordering::Relaxed) {
                break;
            }
            if woke.0 == 1 {
                desktop.arm()?;
            }
            failures = 0;
            wait = SETTLE_MS;
        }
    }
    Ok(())
}

/// A picture's file and state, to tell whether it has been seen before.
type Source = (PathBuf, u64, Option<SystemTime>);

#[derive(Default)]
struct Memory {
    known: Vec<(Source, Option<Palette>)>,
}

impl Memory {
    fn look(&mut self) -> Result<Option<Palette>> {
        let path = match current()? {
            Wallpaper::Colour(c) => return Ok(palette::extract(&[c])),
            Wallpaper::Picture(p) => p,
        };
        // Windows keeps a copy of the picture it shows, for when the original
        // is on a drive that is gone.
        self.read(&path).or_else(|e| match windows_copy() {
            Some(copy) => self.read(&copy).map_err(|_| e),
            None => Err(e),
        })
    }

    fn read(&mut self, path: &Path) -> Result<Option<Palette>> {
        let meta = std::fs::metadata(path)?;
        let source = (path.to_owned(), meta.len(), meta.modified().ok());
        if let Some((_, p)) = self.known.iter().find(|(s, _)| *s == source) {
            return Ok(*p);
        }
        let p = palette::extract(&sample(path)?);
        if self.known.len() >= REMEMBERED {
            self.known.remove(0);
        }
        self.known.push((source, p));
        Ok(p)
    }
}

enum Wallpaper {
    Picture(PathBuf),
    Colour((u8, u8, u8)),
}

/// What the primary monitor shows.
fn current() -> Result<Wallpaper> {
    unsafe {
        let desktop: IDesktopWallpaper = CoCreateInstance(&DesktopWallpaper, None, CLSCTX_ALL)?;
        let mut path = String::new();
        for i in 0..desktop.GetMonitorDevicePathCount()? {
            let Ok(id) = desktop.GetMonitorDevicePathAt(i) else { continue };
            // The primary monitor is at the origin. Fails for detached ones.
            let rect = desktop.GetMonitorRECT(PCWSTR(id.0));
            if rect.is_ok_and(|r| (r.left, r.top) == (0, 0) && r.right > 0) {
                path = desktop.GetWallpaper(PCWSTR(id.0)).map(|s| take(s)).unwrap_or_default();
            }
            CoTaskMemFree(Some(id.0 as _));
        }
        if path.is_empty() {
            path = desktop.GetWallpaper(PCWSTR::null()).map(|s| take(s)).unwrap_or_default();
        }
        if !path.is_empty() {
            return Ok(Wallpaper::Picture(path.into()));
        }
        // Between two pictures of a slideshow there may be no path to tell.
        if desktop.GetStatus().is_ok_and(|s| s.0 & DSS_SLIDESHOW.0 != 0)
            && let Some(copy) = windows_copy()
        {
            return Ok(Wallpaper::Picture(copy));
        }
        let [r, g, b, _] = desktop.GetBackgroundColor()?.0.to_le_bytes();
        Ok(Wallpaper::Colour((r, g, b)))
    }
}

/// Copies and frees a string the shell allocated.
unsafe fn take(s: PWSTR) -> String {
    unsafe {
        let text = s.to_string().unwrap_or_default();
        CoTaskMemFree(Some(s.0 as _));
        text
    }
}

fn windows_copy() -> Option<PathBuf> {
    let roaming = std::env::var_os("APPDATA")?;
    Some(Path::new(&roaming).join("Microsoft\\Windows\\Themes\\TranscodedWallpaper"))
}

/// The picture reduced to a size that still has its small details, by Windows' own decoders.
fn sample(path: &Path) -> Result<Vec<(u8, u8, u8)>> {
    unsafe {
        let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let file = HSTRING::from(path.as_os_str());
        let decoder = wic.CreateDecoderFromFilename(&file, None, GENERIC_READ, WICDecodeMetadataCacheOnDemand)?;
        let frame = decoder.GetFrame(0)?;
        let (mut width, mut height) = (0, 0);
        frame.GetSize(&mut width, &mut height)?;
        let (width, height) = (width.clamp(1, SAMPLE), height.clamp(1, SAMPLE));
        let scaler = wic.CreateBitmapScaler()?;
        scaler.Initialize(&frame, width, height, WICBitmapInterpolationModeFant)?;
        let converter = wic.CreateFormatConverter()?;
        converter.Initialize(
            &scaler,
            &GUID_WICPixelFormat24bppBGR,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeCustom,
        )?;
        let mut bytes = vec![0u8; (width * height * 3) as usize];
        converter.CopyPixels(std::ptr::null(), width * 3, &mut bytes)?;
        Ok(bytes.as_chunks::<3>().0.iter().map(|p| (p[2], p[1], p[0])).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 24-bit bitmap file of one colour.
    fn bitmap((r, g, b): (u8, u8, u8)) -> Vec<u8> {
        let data = 100 * 300u32;
        let mut f = b"BM".to_vec();
        for v in [54 + data, 0, 54, 40, 100, 100, 1 | 24 << 16, 0, data, 0, 0, 0, 0] {
            f.extend(v.to_le_bytes());
        }
        f.extend([b, g, r].repeat(100 * 100));
        f
    }

    #[test]
    fn pictures_are_read_once_and_failures_reported() {
        let com = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
        let dir = std::env::temp_dir().join(format!("tinkercanvas-wallpaper-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut m = Memory::default();
        let (blue, green, bad) = (dir.join("blue.bmp"), dir.join("green.bmp"), dir.join("bad.jpg"));
        std::fs::write(&blue, bitmap((20, 60, 200))).unwrap();
        std::fs::write(&green, bitmap((10, 120, 60))).unwrap();
        std::fs::write(&bad, "not a picture").unwrap();
        let first = m.read(&blue).unwrap();
        assert_eq!(first, palette::extract(&[(20, 60, 200)]));
        assert_ne!(m.read(&green).unwrap(), first);
        assert_eq!(m.read(&blue).unwrap(), first);
        assert_eq!(m.known.len(), 2);
        assert!(m.read(&bad).is_err());
        assert!(m.read(&dir.join("missing.png")).is_err());
        drop(m); // before COM goes
        if com {
            unsafe { CoUninitialize() };
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}
