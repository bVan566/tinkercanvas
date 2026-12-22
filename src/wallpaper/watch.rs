//! Notices changes in folders of pictures. One thread, blocked until Windows
//! reports something; nothing is polled.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_FAILED, WAIT_TIMEOUT};
use windows::Win32::Storage::FileSystem::{
    FILE_NOTIFY_CHANGE_DIR_NAME, FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE,
    FindCloseChangeNotification, FindFirstChangeNotificationW, FindNextChangeNotification, GetDriveTypeW,
};
use windows::Win32::System::Threading::{CreateEventW, INFINITE, SetEvent, WaitForMultipleObjects};
use windows::core::{HSTRING, Result};

/// Files that are being copied change many times; look once they have stopped.
const QUIET_MS: u32 = 2000;
/// One thread can wait for no more than 64 things.
const MOST: usize = 63;
/// What `GetDriveTypeW` calls a disk that is built in.
const FIXED: u32 = 3;

struct Stop {
    event: HANDLE,
    asked: AtomicBool,
}

// SAFETY: event handles may be used from any thread.
unsafe impl Send for Stop {}
unsafe impl Sync for Stop {}

impl Drop for Stop {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.event) };
    }
}

/// Watches until dropped.
pub struct Watch(Arc<Stop>);

impl Watch {
    /// Calls `changed` from its own thread, some time after something changed.
    pub fn start(folders: Vec<PathBuf>, changed: fn()) -> Result<Self> {
        let event = unsafe { CreateEventW(None, true, false, None)? };
        let stop = Arc::new(Stop { event, asked: AtomicBool::new(false) });
        let theirs = stop.clone();
        std::thread::Builder::new().name("picture folders".into()).spawn(move || follow(&theirs, &folders, changed))?;
        Ok(Self(stop))
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.0.asked.store(true, Ordering::Relaxed);
        let _ = unsafe { SetEvent(self.0.event) };
    }
}

/// An open handle would keep a USB stick from being removed safely, and a
/// network folder may be slow or gone: those are only looked at when asked.
pub fn can_watch(folder: &Path) -> bool {
    let root = folder.ancestors().last().unwrap_or(folder);
    unsafe { GetDriveTypeW(&HSTRING::from(root)) == FIXED }
}

fn follow(stop: &Stop, folders: &[PathBuf], changed: fn()) {
    let what = FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_DIR_NAME | FILE_NOTIFY_CHANGE_LAST_WRITE;
    let open = |f: &PathBuf| unsafe { FindFirstChangeNotificationW(&HSTRING::from(f.as_path()), true, what) }.ok();
    let mut handles = vec![stop.event];
    handles.extend(folders.iter().filter(|f| can_watch(f)).filter_map(open).take(MOST));
    let (mut wait, mut news) = (INFINITE, false);
    while handles.len() > 1 {
        let woke = unsafe { WaitForMultipleObjects(&handles, false, wait) };
        if stop.asked.load(Ordering::Relaxed) || woke == WAIT_FAILED {
            break;
        }
        if woke == WAIT_TIMEOUT {
            if std::mem::take(&mut news) {
                changed();
            }
            wait = INFINITE;
            continue;
        }
        let i = woke.0 as usize;
        if i == 0 || i >= handles.len() {
            break;
        }
        (wait, news) = (QUIET_MS, true);
        if unsafe { FindNextChangeNotification(handles[i]) }.is_err() {
            // The folder itself is gone.
            let _ = unsafe { FindCloseChangeNotification(handles.remove(i)) };
        }
    }
    if news && !stop.asked.load(Ordering::Relaxed) {
        changed();
    }
    handles[1..].iter().for_each(|h| drop(unsafe { FindCloseChangeNotification(*h) }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU32;
    use std::time::{Duration, Instant};

    #[test]
    fn a_new_file_is_noticed_once() {
        static NEWS: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!("tinkercanvas-watch-test-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("in")).unwrap();
        let w = Watch::start(vec![dir.clone(), dir.join("missing")], || {
            NEWS.fetch_add(1, Ordering::Relaxed);
        });
        std::thread::sleep(Duration::from_millis(200));
        (0..5).for_each(|i| std::fs::write(dir.join(format!("in/{i}.jpg")), b"x").unwrap());
        let start = Instant::now();
        while NEWS.load(Ordering::Relaxed) == 0 && start.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(NEWS.load(Ordering::Relaxed), 1);
        drop(w);
        let _ = std::fs::remove_dir_all(dir);
    }
}
