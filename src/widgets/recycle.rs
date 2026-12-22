//! The Windows Recycle Bin: whether it holds anything, a click to open it, and
//! a menu entry to empty it after asking.
//!
//! The shell says when the bin changes. A thread of its own waits for that and
//! counts what is in the bin, because counting a very full one takes a while.

use super::{capacity, ui};
use engine::log;
use engine::native::dialog;
use engine::widgets::{MenuItem, Widget, defer, wake};
use slint::{ComponentHandle, PlatformError};
use std::cell::Cell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

const OPEN: u32 = 1;
const EMPTY: u32 = 2;

/// The shell's news of the bin, and our own request to count again.
const WM_CHANGED: u32 = WM_APP + 1;
const WM_COUNT: u32 = WM_APP + 2;
/// Deleting many files brings many notifications; count once they pause.
const SETTLE_MS: u32 = 200;
/// Also counted this often while the widget can be seen, in case a program
/// changed the bin without telling the shell.
const RECHECK: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Contents {
    items: u64,
    bytes: u64,
}

impl Contents {
    /// Everything the user has in the bin, on all drives.
    fn now() -> windows::core::Result<Self> {
        let mut info = SHQUERYRBINFO { cbSize: size_of::<SHQUERYRBINFO>() as u32, ..Default::default() };
        unsafe { SHQueryRecycleBinW(PCWSTR::null(), &mut info)? };
        Ok(Self { items: info.i64NumItems.max(0) as u64, bytes: info.i64Size.max(0) as u64 })
    }

    fn count(&self) -> String {
        match self.items {
            0 => "Empty".into(),
            1 => "1 item".into(),
            n => format!("{n} items"),
        }
    }

    fn size(&self) -> String {
        const MB: u64 = 1 << 20;
        match self.bytes {
            b if b >= 1 << 30 => capacity(b),
            b if b >= MB => format!("{} MB", b / MB),
            b => format!("{} KB", b.div_ceil(1024)),
        }
    }
}

/// Counts the bin whenever it changes, until dropped.
struct Watcher {
    /// The thread's message-only window.
    hwnd: isize,
    /// `None` until counted, or if Windows does not say.
    contents: Arc<Mutex<Option<Contents>>>,
}

impl Watcher {
    fn start() -> Option<Self> {
        let contents = Arc::new(Mutex::new(None));
        let (theirs, (ready, window)) = (contents.clone(), mpsc::channel());
        std::thread::Builder::new().name("recycle bin".into()).spawn(move || watch(&theirs, &ready)).ok()?;
        Some(Self { hwnd: window.recv().ok()?, contents })
    }

    fn post(&self, msg: u32) {
        let _ = unsafe { PostMessageW(Some(HWND(self.hwnd as _)), msg, WPARAM(0), LPARAM(0)) };
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        self.post(WM_CLOSE);
    }
}

fn watch(contents: &Mutex<Option<Contents>>, ready: &mpsc::Sender<isize>) {
    unsafe {
        let class = w!("TinkerCanvasRecycleBin");
        // Fails harmlessly when the widget was on before.
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(proc), lpszClassName: class, ..Default::default() });
        let made = CreateWindowExW(WS_EX_LEFT, class, None, WS_POPUP, 0, 0, 0, 0, Some(HWND_MESSAGE), None, None, None);
        let Ok(hwnd) = made else { return };
        let registration = listen(hwnd);
        if registration == 0 {
            log!("the shell will not report Recycle Bin changes; checking now and then instead");
        }
        let _ = ready.send(hwnd.0 as isize);
        let _ = PostMessageW(Some(hwnd), WM_COUNT, WPARAM(0), LPARAM(0));
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            match msg.message {
                WM_TIMER | WM_COUNT => {
                    let _ = KillTimer(Some(hwnd), 1);
                    let now = Contents::now().inspect_err(|e| log!("Recycle Bin not readable: {e}")).ok();
                    if std::mem::replace(&mut *contents.lock().unwrap(), now) != now {
                        wake();
                    }
                }
                WM_CLOSE => break,
                _ => drop(DispatchMessageW(&msg)),
            }
        }
        if registration != 0 {
            let _ = SHChangeNotifyDeregister(registration);
        }
        let _ = DestroyWindow(hwnd);
    }
}

/// The shell sends its news rather than posting it, so it arrives here and not
/// in the thread's loop.
unsafe extern "system" fn proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        if msg != WM_CHANGED {
            return DefWindowProcW(hwnd, msg, w, l);
        }
        // Taking the details, though unused, is what frees them.
        let (mut items, mut event) = (std::ptr::null_mut(), 0);
        let lock = SHChangeNotification_Lock(HANDLE(w.0 as _), l.0 as u32, Some(&mut items), Some(&mut event));
        let _ = SHChangeNotification_Unlock(lock);
        SetTimer(Some(hwnd), 1, SETTLE_MS, None);
        LRESULT(0)
    }
}

/// Asks the shell for [`WM_CHANGED`] when something enters or leaves the bin.
unsafe fn listen(hwnd: HWND) -> u32 {
    unsafe {
        let Ok(bin) = SHGetKnownFolderIDList(&FOLDERID_RecycleBinFolder, 0, None) else { return 0 };
        let entry = SHChangeNotifyEntry { pidl: bin, fRecursive: true.into() };
        let sources = SHCNRF_InterruptLevel | SHCNRF_ShellLevel | SHCNRF_NewDelivery;
        // A file entering the bin is only an "extended" event.
        let events = (SHCNE_DISKEVENTS.0 | SHCNE_EXTENDED_EVENT.0) as i32;
        let id = SHChangeNotifyRegister(hwnd, sources, events, WM_CHANGED, 1, &entry);
        ILFree(Some(bin as *const ITEMIDLIST));
        id
    }
}

struct RecycleBin {
    view: ui::RecycleWidget,
    watcher: Option<Watcher>,
    checked: Cell<Instant>,
    /// What the view shows.
    shown: Cell<Option<Contents>>,
}

pub fn create() -> Result<Box<dyn Widget>, PlatformError> {
    let view = ui::RecycleWidget::new()?;
    view.on_open(|| defer(open));
    let checked = Cell::new(Instant::now());
    Ok(Box::new(RecycleBin { view, watcher: Watcher::start(), checked, shown: Cell::default() }))
}

fn open() {
    let bin = w!("shell:RecycleBinFolder");
    let result = unsafe { ShellExecuteW(None, w!("open"), bin, PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL) };
    if result.0 as isize <= 32 {
        log!("the Recycle Bin could not be opened");
    }
}

/// Asks, then empties the bin, on a thread of its own so that the widgets keep
/// going meanwhile. The shell's notification then updates the icon.
fn empty() {
    static ASKING: AtomicBool = AtomicBool::new(false);
    if ASKING.swap(true, Ordering::Relaxed) {
        return;
    }
    let spawned = std::thread::Builder::new().name("empty bin".into()).spawn(|| {
        match Contents::now() {
            Ok(c) if c.items > 0 && dialog::confirm("Empty Recycle Bin", &question(&c)) => {
                // Already confirmed, by a question that defaults to no.
                if let Err(e) = unsafe { SHEmptyRecycleBinW(None, PCWSTR::null(), SHERB_NOCONFIRMATION) } {
                    log!("the Recycle Bin was not emptied: {e}");
                }
            }
            Ok(_) => {}
            Err(e) => log!("Recycle Bin not readable, so not emptied: {e}"),
        }
        ASKING.store(false, Ordering::Relaxed);
    });
    if spawned.is_err() {
        ASKING.store(false, Ordering::Relaxed);
    }
}

fn question(c: &Contents) -> String {
    let what = if c.items == 1 { "the 1 item".into() } else { format!("all {} items", c.items) };
    format!("Permanently delete {what} ({}) in the Recycle Bin?\n\nThis cannot be undone.", c.size())
}

impl Widget for RecycleBin {
    fn poll(&self) {
        let Some(w) = &self.watcher else { return };
        if self.checked.get().elapsed() >= RECHECK {
            self.checked.set(Instant::now());
            w.post(WM_COUNT);
        }
        let now = *w.contents.lock().unwrap();
        if self.shown.replace(now) == now {
            return;
        }
        let c = now.unwrap_or_default();
        self.view.set_full(c.items > 0);
        self.view.set_count(now.map_or("–".into(), |c| c.count()).into());
        self.view.set_size(if c.items > 0 { c.size() } else { String::new() }.into());
    }

    fn menu(&self) -> Vec<MenuItem> {
        let full = self.shown.get().is_some_and(|c| c.items > 0);
        vec![
            MenuItem::item(OPEN, "Open Recycle Bin"),
            MenuItem::Item { id: EMPTY, label: "Empty Recycle Bin…".into(), checked: false, enabled: full },
        ]
    }

    fn choose(&self, id: u32) {
        match id {
            OPEN => open(),
            EMPTY => empty(),
            _ => {}
        }
    }

    engine::theme_glue!(view, ui::Theme);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contents_read_naturally() {
        let c = |items, bytes| Contents { items, bytes };
        assert_eq!(c(0, 0).count(), "Empty");
        assert_eq!(c(1, 10).count(), "1 item");
        assert_eq!((c(12, 0).count(), c(12, 1500).size()), ("12 items".into(), "2 KB".into()));
        assert_eq!((c(1, 5 << 20).size(), c(1, 3 << 30).size()), ("5 MB".into(), "3.0 GB".into()));
        assert!(question(&c(1, 10)).starts_with("Permanently delete the 1 item (1 KB)"));
        assert!(question(&c(3, 10)).contains("all 3 items"));
    }
}
