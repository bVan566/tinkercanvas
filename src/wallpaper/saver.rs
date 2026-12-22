//! The collections as Windows' screen saver, instead of the one Windows has.
//!
//! Windows starts a screen saver as a program of its own: a copy of this one
//! named `.scr`, beside the configuration, which finds the same collections
//! there and only reads them. Windows decides when, and asks for the sign-in
//! afterwards if it is set to, as for any screen saver.

use super::library::{self, Library, key};
use super::playlist::Playback;
use super::source::Source;
use super::{Prefs, Studio, cache, fit, month, playing};
use crate::files::{random, write};
use crate::picture::prepare_thread;
use engine::config::ConfigStore;
use engine::log;
use engine::native::curtain::{self, Picture, Show};
use engine::native::screensaver::{self, Saver};
use engine::native::{display, tray, visual_preferences};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{SyncSender, sync_channel};
use std::time::Duration;
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, PostMessageW, WM_COMMAND};
use windows::core::{HSTRING, PCWSTR};

/// Between two pictures, in seconds.
pub const SECONDS: [(f64, &str); 6] = [
    (10.0, "Every 10 seconds"),
    (20.0, "Every 20 seconds"),
    (30.0, "Every 30 seconds"),
    (60.0, "Every minute"),
    (300.0, "Every 5 minutes"),
    (900.0, "Every 15 minutes"),
];
pub const DEFAULT_SECONDS: f64 = 20.0;

/// How long nobody is there before it starts, in minutes.
pub const WAITS: [(f64, &str); 9] = [
    (1.0, "After 1 minute"),
    (2.0, "After 2 minutes"),
    (3.0, "After 3 minutes"),
    (5.0, "After 5 minutes"),
    (10.0, "After 10 minutes"),
    (15.0, "After 15 minutes"),
    (30.0, "After 30 minutes"),
    (60.0, "After 1 hour"),
    (120.0, "After 2 hours"),
];

// --- Being the screen saver ----------------------------------------------

#[derive(Debug, PartialEq)]
pub enum Asked {
    Show,
    /// Its settings, from Windows' dialog.
    Settings,
    /// The small picture in Windows' dialog, which stays empty.
    Preview,
}

/// What Windows wants from a screen saver, by its first argument.
pub fn asked(first: Option<&str>, scr: bool) -> Option<Asked> {
    let Some(first) = first else { return scr.then_some(Asked::Settings) };
    let mut letters = first.strip_prefix(['/', '-'])?.chars();
    let letter = letters.next()?.to_ascii_lowercase();
    // `/c:1234`, but not `--config`.
    if !matches!(letters.next(), None | Some(':')) {
        return None;
    }
    match letter {
        's' => Some(Asked::Show),
        'c' => Some(Asked::Settings),
        'p' => Some(Asked::Preview),
        _ => None,
    }
}

/// Does what Windows asked for, if this was started as a screen saver.
pub fn answer() -> bool {
    let scr = std::env::current_exe().is_ok_and(|e| e.extension().is_some_and(|x| x.eq_ignore_ascii_case("scr")));
    let first = std::env::args().nth(1);
    match asked(first.as_deref(), scr) {
        None => return false,
        Some(Asked::Preview) => {}
        Some(Asked::Settings) => {
            if let Ok(running) = unsafe { FindWindowW(&HSTRING::from(engine::app::app().host_class), PCWSTR::null()) } {
                let studio = tray::WINDOW_FIRST as usize + crate::settings::STUDIO;
                let _ = unsafe { PostMessageW(Some(running), WM_COMMAND, WPARAM(studio), LPARAM(0)) };
            }
        }
        Some(Asked::Show) => show(),
    }
    true
}

fn show() {
    let config = engine::config_path();
    log::open(&config.with_file_name("screensaver.log"));
    if !config.exists() {
        return log!("no configuration at {}", config.display());
    }
    let prefs = Prefs::from(&ConfigStore::open(config.clone()).0.widget_options(super::ID));
    let folder = folder(&config);
    let screens: Vec<_> = display::enumerate().into_iter().map(|d| d.bounds).collect();
    let sizes: Vec<_> = screens.iter().map(|b| (b.width().max(1) as u32, b.height().max(1) as u32)).collect();
    let every = Duration::from_secs_f64(prefs.saver_seconds);
    // One picture waits while another is shown.
    let (tx, next) = sync_channel(0);
    std::thread::spawn(move || {
        prepare_thread();
        let library = Library::open(folder.join("library.json"));
        let play = Playback::open(&folder.join("playback.json"));
        supply(&library, &pictures(&library, &play, &prefs), &prefs, &sizes, &tx);
    });
    let nothing = "Wallpaper Studio has no pictures to show yet";
    if let Err(e) = curtain::run(&screens, Show { next, every, fades: visual_preferences().1, nothing }) {
        log!("not shown: {e}");
    }
}

fn folder(config: &Path) -> PathBuf {
    config.with_file_name("data").join("wallpapers")
}

/// The chosen collection, or the one on the desktop.
fn pictures(library: &Library, play: &Playback, prefs: &Prefs) -> Vec<PathBuf> {
    let id = match &prefs.saver_from {
        Some(id) if library.exists(id) => id.clone(),
        _ => playing(play, library, prefs.seasons, month()).0,
    };
    let mut all = library.members(&id);
    all.retain(|p| !library.photo(p).is_some_and(|p| p.damaged));
    all
}

/// Prepares pictures, shuffled, until nobody takes them or none can be read.
fn supply(library: &Library, all: &[PathBuf], prefs: &Prefs, sizes: &[(u32, u32)], tx: &SyncSender<Vec<Picture>>) {
    let mut round = Playback::default();
    round.shuffle = true;
    let mut failed = 0;
    while failed < all.len() {
        let at_once = if prefs.each { sizes.len() } else { 1 };
        let Some(step) = round.next(all, at_once, random) else { return };
        let one = |(i, size): (usize, &(u32, u32))| prepare(library, &step[i % step.len()], prefs, *size);
        match sizes.iter().enumerate().map(one).collect::<Result<Vec<_>, _>>() {
            Ok(pictures) => {
                failed = 0;
                if tx.send(pictures).is_err() || (all.len() <= at_once && step.len() == all.len()) {
                    return; // over, or it never changes
                }
            }
            Err(e) => {
                log!("{e}");
                failed += 1;
            }
        }
    }
}

fn prepare(library: &Library, path: &Path, prefs: &Prefs, size: (u32, u32)) -> Result<Picture, String> {
    if library::in_cloud(path) {
        return Err(format!("{} is only in the cloud", path.display())); // not to be downloaded for this
    }
    let make = || {
        let source = Source::open(path)?;
        let own = library.photo(path).and_then(|p| p.fit);
        cache::render(&source, &fit::decide(own, &prefs.fit, source.size(), size), size)
    };
    let r = make().map_err(|e: windows::core::Error| cache::explain(path, e.message()))?;
    Ok(Picture { w: r.w, h: r.h, px: r.px })
}

// --- Having Windows use it -----------------------------------------------

/// The program file under the name Windows expects.
fn program() -> PathBuf {
    engine::config_path().with_file_name("TinkerCanvas.scr")
}

fn is_ours(saver: &Saver, program: &Path) -> bool {
    let is = |name: &str| saver.file.as_deref().is_some_and(|f| key(Path::new(f)) == key(Path::new(name)));
    is(&program.display().to_string()) || is(&screensaver::registered_name(program))
}

/// Makes the `.scr` the same program as this one. A second name for the same
/// file where that works, otherwise a copy.
fn install(program: &Path) -> std::io::Result<()> {
    let exe = std::env::current_exe()?;
    let about = |p: &Path| std::fs::metadata(p).and_then(|m| Ok((m.len(), m.modified()?)));
    if about(program).ok() == Some(about(&exe)?) {
        return Ok(());
    }
    if program.exists() {
        std::fs::remove_file(program)?;
    }
    std::fs::hard_link(&exe, program).or_else(|_| std::fs::copy(&exe, program).map(drop))
}

/// Puts back the screen saver Windows had before this one, as kept in `file`,
/// or none if nothing was kept.
fn give_back(now: &Saver, file: &Path) -> Result<(), String> {
    let before = std::fs::read(file).ok().and_then(|b| serde_json::from_slice(&b).ok());
    let before = before.unwrap_or(Saver { file: None, active: false, seconds: now.seconds });
    screensaver::set(&before).map_err(|e| e.message())?;
    let _ = std::fs::remove_file(file);
    Ok(())
}

/// Before uninstalling: gives Windows its own screen saver back if it uses
/// this one, and removes the `.scr`, which would otherwise outlive the program.
pub fn leave(folder: &Path) {
    let (now, program) = (screensaver::current(), program());
    if is_ours(&now, &program) {
        match give_back(&now, &folder.join("screensaver.json")) {
            Ok(()) => log!("Windows' screen saver given back"),
            Err(e) => log!("screen saver not given back: {e}"),
        }
    }
    if program.exists()
        && let Err(e) = std::fs::remove_file(&program)
    {
        log!("{} not removed: {e}", program.display());
    }
}

/// How things are in Windows, for the settings.
pub struct State {
    pub on: bool,
    pub minutes: f64,
    pub signs_in: bool,
}

pub fn state() -> State {
    let now = screensaver::current();
    State {
        on: now.active && is_ours(&now, &program()),
        minutes: now.seconds as f64 / 60.0,
        signs_in: screensaver::asks_for_sign_in(),
    }
}

/// After an update the `.scr` is still the old program.
pub fn keep_current() {
    let program = program();
    if is_ours(&screensaver::current(), &program)
        && let Err(e) = install(&program)
    {
        log!("screen saver not brought up to date: {e}");
    }
}

/// Starts it now, without waiting for Windows. No sign-in is asked for after it.
pub fn show_now() {
    let mut command = std::process::Command::new(std::env::current_exe().unwrap_or_default());
    command.arg("/s");
    if let Some(c) = engine::explicit_config() {
        command.arg("--config").arg(c);
    }
    if let Err(e) = command.spawn() {
        log!("screen saver not started: {e}");
    }
}

impl Studio {
    fn saver_before(&self) -> PathBuf {
        self.folder.join("screensaver.json")
    }

    /// Takes the place of Windows' screen saver, or gives it back.
    pub fn use_as_saver(&self, on: bool) {
        if let Err(e) = self.switch_saver(on) {
            log!("screen saver not changed: {e}");
            self.problem.replace(format!("Windows' screen saver could not be changed ({e})"));
        }
        self.changed();
    }

    fn switch_saver(&self, on: bool) -> Result<(), String> {
        let (now, program, file) = (screensaver::current(), program(), self.saver_before());
        let ours = is_ours(&now, &program);
        if on {
            install(&program).map_err(|e| e.to_string())?;
            if !ours {
                write(&file, &serde_json::to_vec_pretty(&now).unwrap_or_default()).map_err(|e| e.to_string())?;
            }
            let seconds = if now.seconds == 0 { 600 } else { now.seconds };
            let name = screensaver::registered_name(&program);
            screensaver::set(&Saver { file: Some(name), active: true, seconds }).map_err(|e| e.message())
        } else if ours {
            give_back(&now, &file)
        } else {
            Ok(())
        }
    }

    pub fn set_saver_wait(&self, minutes: f64) {
        let now = screensaver::current();
        if is_ours(&now, &program())
            && let Err(e) = screensaver::set(&Saver { seconds: (minutes * 60.0) as u32, ..now })
        {
            log!("screen saver's time not changed: {e}");
        }
        self.changed();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::picture::tests::png;

    #[test]
    fn windows_is_understood() {
        for show in ["/s", "/S", "-s"] {
            assert_eq!(asked(Some(show), false), Some(Asked::Show));
        }
        assert_eq!(asked(Some("/c:4711"), true), Some(Asked::Settings));
        assert_eq!(asked(Some("/p"), true), Some(Asked::Preview));
        assert_eq!(asked(None, true), Some(Asked::Settings));
        for other in [None, Some("--background"), Some("--config"), Some("-start"), Some("/")] {
            assert_eq!(asked(other, false), None, "{other:?}");
        }
    }

    #[test]
    fn it_knows_itself_in_windows_settings() {
        let program = Path::new(r"C:\Users\me\TinkerCanvas.scr");
        let saver = |file: Option<&str>| Saver { file: file.map(Into::into), active: true, seconds: 60 };
        assert!(is_ours(&saver(Some(r"c:\users\ME\tinkercanvas.SCR")), program));
        assert!(!is_ours(&saver(Some(r"C:\Windows\system32\PhotoScreensaver.scr")), program));
        assert!(!is_ours(&saver(None), program));
    }

    #[test]
    fn pictures_that_cannot_be_read_are_passed_over() {
        prepare_thread();
        let dir = std::env::temp_dir().join(format!("tc-saver-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (good, bad) = (dir.join("good.png"), dir.join("bad.png"));
        std::fs::write(&good, png(40, 30)).unwrap();
        std::fs::write(&bad, b"no picture").unwrap();
        let library = Library::open(dir.join("library.json"));
        let prefs = Prefs::from(&Default::default());
        let sizes = [(64, 36), (36, 64)];
        let run = |all: Vec<PathBuf>, take: usize| {
            let (tx, rx) = sync_channel(0);
            std::thread::scope(|s| {
                let (library, prefs) = (&library, &prefs);
                s.spawn(move || {
                    prepare_thread();
                    supply(library, &all, prefs, &sizes, &tx)
                });
                let got: Vec<_> = rx.iter().take(take).collect();
                drop(rx);
                got
            })
        };
        let got = run(vec![bad.clone(), good.clone()], 3);
        assert_eq!(got.len(), 3);
        for step in &got {
            let shapes: Vec<_> = step.iter().map(|p| (p.w, p.h, p.px.len())).collect();
            assert_eq!(shapes, [(64, 36, 64 * 36 * 4), (36, 64, 64 * 36 * 4)]);
        }
        assert!(run(vec![bad], 3).is_empty(), "it gives up when there is nothing to read");
        assert_eq!(run(vec![good], 3).len(), 1, "one picture is sent once");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
