//! Wallpaper Studio: collections of pictures, fitted to each screen and shown
//! in turn as the desktop wallpaper.
//!
//! [`Studio`] is the one service behind it. It lives on the UI thread for as
//! long as the program runs, whatever is open or hidden; the window
//! ([`window`]), the desktop module and the status bar's panel ([`face`]) only
//! show it. Pictures are read and prepared on short-lived threads, and Windows
//! itself displays the finished file, so between two wallpapers nothing runs.
//!
//! Colours need nothing from here: the engine's adaptive colour follows
//! whatever wallpaper Windows shows.

pub mod cache;
pub mod face;
pub mod fit;
pub mod library;
mod playlist;
pub mod saver;
pub mod source;
mod watch;
pub mod window;

use crate::files::random;
use crate::picture::prepare_thread;
use crate::widgets;
use cache::Cache;
use engine::app::Services;
use engine::config::ConfigStore;
use engine::log;
use engine::native::display;
use engine::native::screens::{Before, Desktop};
use engine::widgets::{Options, Setting, defer, wake};
use fit::{Backdrop, Fit, Method, Preference};
use library::{Found, Library, key};
use playlist::{Playback, Step};
use slint::{Timer, TimerMode};
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use watch::Watch;
use windows::Win32::Foundation::FILETIME;
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Threading::{
    GetCurrentThread, GetSystemTimes, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN, THREAD_MODE_BACKGROUND_END,
};
use windows::Win32::UI::Shell::{
    QUNS_BUSY, QUNS_NOT_PRESENT, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState,
};

/// Its section of the configuration, `[widgets.wallpaper]`, which the desktop
/// module shares.
pub const ID: &str = "wallpaper";

/// While a game runs or the PC is locked, look again this often.
const LOOK_AGAIN: Duration = Duration::from_secs(30);
/// After starting, before a wallpaper that became due meanwhile.
const SETTLE: Duration = Duration::from_secs(8);
/// Pictures tried in a row before giving up until the next one is due.
const TRIES: usize = 25;
/// With the processors busier than this, the next picture is not prepared ahead.
const BUSY: f64 = 0.6;

/// The settings under `[widgets.wallpaper]`.
#[derive(Clone, Debug, PartialEq)]
pub struct Prefs {
    pub fit: Preference,
    pub minutes: f64,
    /// Waits while something fills the screen.
    pub considerate: bool,
    /// A different picture on each screen.
    pub each: bool,
    pub seasons: bool,
    pub cache_mb: f64,
    /// The screen saver's collection, if not the desktop's.
    pub saver_from: Option<String>,
    pub saver_seconds: f64,
}

impl Prefs {
    pub fn from(o: &Options) -> Self {
        let d = Preference::default();
        Self {
            fit: Preference {
                // By hand is for single pictures.
                method: o.text("fit").and_then(Method::parse).filter(|m| *m != Method::Manual).unwrap_or(d.method),
                crop: o.number("auto_crop").map_or(d.crop, |v| v.clamp(0.0, 1.0) as f32),
                backdrop: o.text("auto_backdrop").and_then(Backdrop::parse).unwrap_or(d.backdrop),
            },
            minutes: o.number("minutes").unwrap_or(30.0).clamp(1.0, 7.0 * 24.0 * 60.0),
            considerate: o.flag("pause_fullscreen").unwrap_or(true),
            each: o.flag("each_screen").unwrap_or(false),
            seasons: o.flag("seasons").unwrap_or(true),
            cache_mb: o.number("cache_mb").unwrap_or(500.0).clamp(50.0, 20_000.0),
            saver_from: o.text("saver_collection").filter(|c| !c.is_empty()).map(str::to_owned),
            saver_seconds: o.number("saver_seconds").unwrap_or(saver::DEFAULT_SECONDS).clamp(3.0, 86_400.0),
        }
    }

    fn seconds(&self) -> u64 {
        (self.minutes * 60.0) as u64
    }
}

enum Job {
    Shown(Shown),
    /// Which request, the picture and what is wrong with it.
    Failed(u32, PathBuf, String),
    Found(Found),
    /// Something changed in a folder.
    Touched,
    Restored(Result<(), String>),
}

struct Shown {
    request: u32,
    /// What Windows showed before, when this is the first one.
    before: Option<Before>,
    small: Option<PathBuf>,
}

/// One picture of a step, with what its fit depends on.
struct Wanted {
    path: PathBuf,
    own: Option<Fit>,
}

/// What a thread is to prepare and show.
struct Order {
    request: u32,
    now: Vec<Wanted>,
    next: Vec<Wanted>,
    general: Preference,
    limit: u64,
    /// Show it even if the wallpaper was changed outside TinkerCanvas.
    insist: bool,
    remember: bool,
}

/// What the module, the panel and the bar show.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Glance {
    pub title: String,
    pub path: Option<PathBuf>,
    pub small: Option<PathBuf>,
    pub collection: String,
    /// The collection plays because it is its season.
    pub seasonal: bool,
    pub favourite: bool,
    pub playing: bool,
    pub shuffle: bool,
    pub can_go_back: bool,
    /// Nothing was added yet.
    pub empty: bool,
    pub problem: String,
}

pub struct Studio {
    folder: PathBuf,
    cache: Cache,
    config: Rc<RefCell<ConfigStore>>,
    library: RefCell<Library>,
    play: RefCell<Playback>,
    prefs: RefCell<Prefs>,
    /// Goes up with every change, for views to notice.
    revision: Cell<u32>,
    timer: Timer,
    jobs: (Sender<Job>, Receiver<Job>),
    /// Arranges for [`news`]. Callable from any thread.
    on_news: fn(),
    /// The latest order; threads with an earlier one stop when they see it.
    request: Arc<AtomicU32>,
    /// Whether the latest order is for the next picture rather than a chosen one.
    going_on: Cell<bool>,
    failures: Cell<usize>,
    /// Screen sizes the wallpaper was last prepared for.
    screens: RefCell<Vec<(u32, u32)>>,
    small: RefCell<Option<PathBuf>>,
    problem: RefCell<String>,
    watch: RefCell<(Vec<PathBuf>, Option<Watch>)>,
    scanning: Cell<bool>,
    /// Something changed during the scan.
    again: Cell<bool>,
    /// Keys of pictures that changed, for the window to load again.
    stale_tiles: RefCell<Vec<String>>,
    worker: Worker,
}

thread_local! {
    static STUDIO: RefCell<Option<Rc<Studio>>> = const { RefCell::new(None) };
}

/// For [`Watch`], whose thread has nothing else to reach the service with.
type Line = (Sender<Job>, fn());
static TOUCHED: Mutex<Option<Line>> = Mutex::new(None);
/// What the thread that prepares and shows pictures is asked to do.
enum Work {
    Order(Order),
    GiveBack(Before),
}

/// One thread prepares and shows pictures, one thing at a time, so memory for
/// one picture is enough. Work that arrives while it is busy waits in a
/// single place, the latest replacing any before it: however many requests
/// come at once, there is one thread, and only the newest is carried out.
/// What it is doing meanwhile notices the newer request and stops.
#[derive(Clone, Default)]
struct Worker(Arc<(Mutex<Slot>, Condvar)>);

#[derive(Default)]
struct Slot {
    waiting: Option<Work>,
    started: bool,
    closed: bool,
}

impl Worker {
    fn slot(&self) -> std::sync::MutexGuard<'_, Slot> {
        self.0.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Leaves work for the thread. False if there is no thread yet: the
    /// caller starts it.
    fn put(&self, work: Work) -> bool {
        let mut slot = self.slot();
        slot.waiting = Some(work);
        self.0.1.notify_one();
        std::mem::replace(&mut slot.started, true)
    }

    /// For the thread: the next work, waiting for it. `None` once closed.
    fn take(&self) -> Option<Work> {
        let mut slot = self.slot();
        loop {
            if slot.closed {
                return None;
            }
            if let Some(work) = slot.waiting.take() {
                return Some(work);
            }
            slot = self.0.1.wait(slot).unwrap_or_else(|e| e.into_inner());
        }
    }

    /// The thread could not be started; the next request tries again.
    fn lost(&self) {
        self.slot().started = false;
    }

    fn close(&self) {
        self.slot().closed = true;
        self.0.1.notify_all();
    }
}

/// `None` until the host has started the application's module.
pub fn studio() -> Option<Rc<Studio>> {
    STUDIO.with_borrow(Clone::clone)
}

/// Before uninstalling, with TinkerCanvas closed: puts back Windows' own
/// screen saver, and the wallpaper from before the Studio where one from here
/// is shown. The library, the settings and the pictures stay.
pub fn leave() {
    let config = engine::config_path();
    log::open(&config.with_file_name("uninstall.log"));
    let data = engine::app::app().module.map_or("data", |m| m.data_folder());
    let folder = config.with_file_name(data).join("wallpapers");
    saver::leave(&folder);
    let Some(before) = Playback::open(&folder.join("playback.json")).before else { return };
    prepare_thread();
    let Ok(desktop) = Desktop::new() else { return };
    let cache = key(&folder.join("cache"));
    let screens = desktop.screens().unwrap_or_default();
    let ours = screens.iter().filter_map(|s| desktop.wallpaper(s)).any(|p| p.parent().is_some_and(|d| key(d) == cache));
    if ours {
        match desktop.restore(&before) {
            Ok(()) => log!("wallpaper from before the Studio given back"),
            Err(e) => log!("wallpaper not given back: {}", e.message()),
        }
    }
}

pub fn start(services: &Services, on_news: fn()) {
    if studio().is_some() {
        return;
    }
    let folder = services.data_dir.join("wallpapers");
    let jobs = channel();
    TOUCHED.lock().unwrap().replace((jobs.0.clone(), on_news));
    let prefs = Prefs::from(&services.config.borrow().widget_options(ID));
    let studio = Rc::new(Studio {
        cache: Cache::new(folder.join("cache")),
        config: services.config.clone(),
        library: RefCell::new(Library::open(folder.join("library.json"))),
        play: RefCell::new(Playback::open(&folder.join("playback.json"))),
        prefs: RefCell::new(prefs),
        revision: Cell::new(1),
        timer: Timer::default(),
        jobs,
        on_news,
        request: Arc::default(),
        going_on: Cell::default(),
        failures: Cell::default(),
        screens: RefCell::new(sizes()),
        small: RefCell::default(),
        problem: RefCell::default(),
        watch: RefCell::default(),
        scanning: Cell::default(),
        again: Cell::default(),
        stale_tiles: RefCell::default(),
        worker: Worker::default(),
        folder,
    });
    STUDIO.set(Some(studio.clone()));
    std::thread::spawn(saver::keep_current);
    if studio.library.borrow().is_empty() {
        return; // nothing to do, and no thread for it
    }
    studio.rescan();
    if !studio.play.borrow().now.is_empty() {
        studio.order(false); // usually finds everything as it left it
    }
    studio.schedule(true);
}

pub fn stop() {
    TOUCHED.lock().unwrap().take();
    if let Some(s) = STUDIO.take() {
        s.request.fetch_add(1, Ordering::Relaxed);
        s.worker.close();
        s.save();
    }
}

/// Takes in what the threads have finished.
pub fn news() {
    if let Some(s) = studio() {
        while let Ok(job) = s.jobs.1.try_recv() {
            s.receive(job);
        }
    }
}

/// The configuration was reloaded, or the screens may have changed.
pub fn refresh() {
    let Some(s) = studio() else { return };
    let prefs = Prefs::from(&s.config.borrow().widget_options(ID));
    let last = s.prefs.replace(prefs.clone());
    let sizes = sizes();
    let resized = s.screens.borrow().as_slice() != sizes.as_slice() && !sizes.is_empty();
    if resized {
        s.screens.replace(sizes);
    }
    if (resized || prefs.fit != last.fit) && !s.play.borrow().now.is_empty() {
        s.order(false);
    }
    if prefs.minutes != last.minutes {
        s.play.borrow_mut().due = None;
        s.schedule(false);
    }
    if prefs != last || resized {
        s.changed();
    }
}

/// The screens' sizes in pixels, in the order [`Desktop::screens`] has them.
fn sizes() -> Vec<(u32, u32)> {
    let mut all: Vec<_> = display::enumerate().into_iter().map(|d| (!d.primary, d.bounds)).collect();
    all.sort_by_key(|(other, b)| (*other, b.left, b.top));
    all.iter().map(|(_, b)| (b.width().max(1) as u32, b.height().max(1) as u32)).collect()
}

fn unix() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn month() -> u8 {
    unsafe { GetLocalTime() }.wMonth as u8
}

/// Which collection plays in a month, and whether only because of its season.
fn playing(play: &Playback, library: &Library, seasons: bool, month: u8) -> (String, bool) {
    let season = library.in_season(month).filter(|_| seasons);
    match season.filter(|c| play.active.is_some() && play.skipped.as_ref() != Some(&c.id)) {
        Some(c) => (c.id.clone(), play.active() != c.id),
        None => (play.active().to_owned(), false),
    }
}

impl Studio {
    /// Something a view may show is different now.
    fn changed(&self) {
        self.revision.set(self.revision.get().wrapping_add(1));
        wake();
        defer(window::update);
    }

    fn save(&self) {
        self.play.borrow().save(&self.folder.join("playback.json"));
    }

    pub fn revision(&self) -> u32 {
        self.revision.get()
    }

    pub fn prefs(&self) -> Prefs {
        self.prefs.borrow().clone()
    }

    /// Saves one of the settings under `[widgets.wallpaper]`.
    pub fn change(&self, name: &str, setting: Setting) {
        widgets::change(&self.config, ID, name, setting);
    }

    pub fn screens(&self) -> Vec<(u32, u32)> {
        self.screens.borrow().clone()
    }

    pub fn cache(&self) -> &Cache {
        &self.cache
    }

    /// The collection that plays now: the chosen one, or one whose season it is.
    fn current(&self) -> (String, bool) {
        playing(&self.play.borrow(), &self.library.borrow(), self.prefs.borrow().seasons, month())
    }

    pub fn glance(&self) -> Glance {
        let (id, seasonal) = self.current();
        let (play, library) = (self.play.borrow(), self.library.borrow());
        let path = play.now.first().cloned();
        Glance {
            title: path.as_deref().map(library::title).unwrap_or_default(),
            small: self.small.borrow().clone().filter(|_| path.is_some()),
            collection: if play.active.is_some() { library.name(&id) } else { String::new() },
            seasonal,
            favourite: path.as_deref().and_then(|p| library.photo(p)).is_some_and(|p| p.favourite),
            playing: play.playing,
            shuffle: play.shuffle,
            can_go_back: play.has_previous(),
            empty: library.is_empty(),
            problem: self.problem.borrow().clone(),
            path,
        }
    }

    /// Ids and names of everything that can be played, and which one is.
    pub fn choices(&self) -> (Vec<(String, String)>, String) {
        let library = self.library.borrow();
        let own = library.collections.iter().map(|c| (c.id.clone(), c.name.clone()));
        let general = [library::ALL, library::FAVOURITES].map(|id| (id.to_owned(), library.name(id)));
        let all = general.into_iter().chain(own).collect();
        let active = self.play.borrow().active.clone().unwrap_or_default();
        (all, active)
    }

    // --- The slideshow ---------------------------------------------------

    /// How many different pictures are shown at a time.
    fn at_once(&self) -> usize {
        if self.prefs.borrow().each { self.screens.borrow().len().max(1) } else { 1 }
    }

    /// The pictures to play: those that can be read, as far as is known.
    fn members(&self) -> Vec<PathBuf> {
        let id = self.current().0;
        let library = self.library.borrow();
        let mut all = library.members(&id);
        all.retain(|p| !library.photo(p).is_some_and(|p| p.damaged));
        all
    }

    pub fn next(&self) {
        self.failures.set(0);
        self.go_on();
    }

    fn go_on(&self) {
        let members = self.members();
        let step = self.play.borrow_mut().next(&members, self.at_once(), random);
        if step.is_none() {
            let name = self.library.borrow().name(&self.current().0);
            self.problem.replace(format!("There are no pictures to show in “{name}”"));
        } else {
            let mut play = self.play.borrow_mut();
            // The button is also a way to begin.
            play.active.get_or_insert_with(|| library::ALL.into());
            play.settle(&members, self.at_once(), random);
        }
        self.restart_clock();
        if step.is_some() {
            self.going_on.set(true);
            self.order(true);
        }
        self.changed();
    }

    pub fn previous(&self) {
        if self.play.borrow_mut().previous().is_some() {
            self.going_on.set(false);
            self.restart_clock();
            self.order(true);
            self.changed();
        }
    }

    pub fn toggle_play(&self) {
        let playing = {
            let mut p = self.play.borrow_mut();
            p.playing = !p.playing;
            p.active.get_or_insert_with(|| library::ALL.into());
            p.playing
        };
        self.restart_clock();
        if playing && self.play.borrow().now.is_empty() {
            self.next();
        }
        self.changed();
    }

    pub fn toggle_shuffle(&self) {
        {
            let mut p = self.play.borrow_mut();
            p.shuffle = !p.shuffle;
            p.start_over();
        }
        self.save();
        self.changed();
    }

    /// Plays a collection from now on.
    pub fn play(&self, id: &str) {
        if !self.library.borrow().exists(id) {
            return;
        }
        let season = self.library.borrow().in_season(month()).map(|c| c.id.clone());
        {
            let mut p = self.play.borrow_mut();
            p.active = Some(id.to_owned());
            p.playing = true;
            p.skipped = season.filter(|s| s != id);
            p.start_over();
        }
        self.next();
    }

    /// Shows one picture, on one screen or on all.
    pub fn show(&self, path: &Path, screen: Option<usize>) {
        let count = self.screens.borrow().len().max(1);
        let step = match screen {
            Some(i) if count > 1 && i < count => {
                let now = self.play.borrow().now.clone();
                // What the other screens show stays.
                let keep = |n: usize| now.get(n % now.len().max(1)).cloned().unwrap_or_else(|| path.to_owned());
                (0..count).map(|n| if n == i { path.to_owned() } else { keep(n) }).collect()
            }
            _ => vec![path.to_owned()],
        };
        self.play.borrow_mut().show(step);
        self.failures.set(0);
        self.going_on.set(false);
        self.restart_clock();
        self.order(true);
        self.changed();
    }

    pub fn shows(&self, path: &Path) -> bool {
        self.play.borrow().now.iter().any(|p| key(p) == key(path))
    }

    /// A full interval from now.
    fn restart_clock(&self) {
        self.play.borrow_mut().due = None;
        self.schedule(false);
        self.save();
    }

    fn schedule(&self, starting: bool) {
        self.timer.stop();
        let every = self.prefs.borrow().seconds();
        let mut play = self.play.borrow_mut();
        if !play.playing {
            play.due = None;
            return;
        }
        let now = unix();
        // A clock that was set back must not make it wait for longer.
        let due = play.due.map_or(now + every, |d| d.min(now + every));
        play.due = Some(due);
        let wait = Duration::from_secs(due.saturating_sub(now));
        self.wait(if starting { wait.max(SETTLE) } else { wait });
    }

    fn wait(&self, time: Duration) {
        self.timer.start(TimerMode::SingleShot, time, || {
            if let Some(s) = studio() {
                s.on_time();
            }
        });
    }

    fn on_time(&self) {
        if engaged(self.prefs.borrow().considerate) {
            return self.wait(LOOK_AGAIN);
        }
        let season = self.library.borrow().in_season(month()).map(|c| c.id.clone());
        {
            let mut p = self.play.borrow_mut();
            if p.skipped != season {
                p.skipped = None; // that season is over
            }
        }
        self.next();
    }

    /// Has the pictures in `now` prepared and shown.
    fn order(&self, insist: bool) {
        let (now, next, remember, playing) = {
            let (play, library) = (self.play.borrow(), self.library.borrow());
            let wanted = |step: Step| -> Vec<Wanted> {
                let one = |p: PathBuf| Wanted { own: library.photo(&p).and_then(|p| p.fit), path: p };
                step.into_iter().map(one).collect()
            };
            let next = if play.playing { play.upcoming(&library.members(play.active()), 1) } else { Step::new() };
            (wanted(play.now.clone()), wanted(next), play.before.is_none(), play.playing)
        };
        let prefs = self.prefs();
        let order = Order {
            request: self.request.fetch_add(1, Ordering::Relaxed) + 1,
            now,
            next,
            general: prefs.fit,
            limit: (prefs.cache_mb * 1024.0 * 1024.0) as u64,
            insist: insist || playing,
            remember,
        };
        self.send(Work::Order(order));
    }

    fn receive(&self, job: Job) {
        match job {
            Job::Shown(s) if s.request == self.request.load(Ordering::Relaxed) => {
                self.failures.set(0);
                self.small.replace(s.small);
                self.problem.take();
                if let Some(before) = s.before {
                    self.play.borrow_mut().before.get_or_insert(before);
                    self.save();
                }
                self.changed();
            }
            Job::Failed(request, path, why) if request == self.request.load(Ordering::Relaxed) => {
                log!("wallpapers: {why}");
                self.play.borrow_mut().undo(&path);
                self.failures.set(self.failures.get() + 1);
                if self.going_on.get() && self.failures.get() < TRIES.min(self.members().len()) {
                    self.go_on();
                } else {
                    self.problem.replace(why);
                    self.save();
                }
                self.changed();
            }
            Job::Shown(_) | Job::Failed(..) => {}
            Job::Found(mut found) => {
                self.scanning.set(false);
                let replaced = std::mem::take(&mut found.replaced);
                let new = self.library.borrow_mut().take(found);
                self.replaced(replaced);
                if let Some(new) = new.filter(|n| !n.is_empty()) {
                    log!("wallpapers: {} new pictures", new.len());
                    self.play.borrow_mut().welcome(&new, random);
                }
                self.follow_folders();
                if self.again.take() {
                    self.rescan();
                }
                self.changed();
            }
            Job::Touched => self.rescan(),
            Job::Restored(result) => {
                match result {
                    Ok(()) => {
                        // Nothing from here is shown any more; only the way of playing stays.
                        let mut p = self.play.borrow_mut();
                        let shuffle = p.shuffle;
                        *p = Playback::default();
                        p.shuffle = shuffle;
                        self.problem.take();
                        self.small.take();
                    }
                    Err(e) => drop(self.problem.replace(format!("Windows did not take its wallpaper back ({e})"))),
                }
                self.save();
                self.changed();
            }
        }
    }

    /// Puts back what Windows showed before the first wallpaper from here.
    pub fn give_back(&self) {
        let Some(before) = self.play.borrow().before.clone() else { return };
        self.play.borrow_mut().playing = false;
        self.restart_clock();
        self.request.fetch_add(1, Ordering::Relaxed);
        self.send(Work::GiveBack(before));
    }

    /// Hands work to the one thread that prepares and shows pictures, started
    /// the first time. It replaces anything still waiting there.
    fn send(&self, work: Work) {
        if !self.worker.put(work) {
            let worker = self.worker.clone();
            let (cache, latest, tx, news) =
                (self.cache.clone(), self.request.clone(), self.jobs.0.clone(), self.on_news);
            let run = move || {
                prepare_thread();
                while let Some(work) = worker.take() {
                    match work {
                        Work::Order(order) => carry_out_order(&cache, &order, &latest, &tx, news),
                        Work::GiveBack(before) => {
                            let done = Desktop::new().and_then(|d| d.restore(&before)).map_err(|e| e.message());
                            let _ = tx.send(Job::Restored(done));
                            news();
                        }
                    }
                }
            };
            if std::thread::Builder::new().name("wallpapers".into()).spawn(run).is_err() {
                self.worker.lost();
            }
        }
    }

    pub fn can_give_back(&self) -> bool {
        self.play.borrow().before.is_some()
    }

    // --- The library -----------------------------------------------------

    /// Reads from the library. Not to be kept.
    pub fn with<T>(&self, f: impl FnOnce(&Library) -> T) -> T {
        f(&self.library.borrow())
    }

    /// Changes the library, saves it and looks through its folders again.
    pub fn edit<T>(&self, f: impl FnOnce(&mut Library) -> T) -> T {
        let result = {
            let mut l = self.library.borrow_mut();
            let result = f(&mut l);
            l.save();
            result
        };
        let gone = self.play.borrow().active.as_ref().is_some_and(|id| !self.library.borrow().exists(id));
        if gone {
            self.play.borrow_mut().active = Some(library::ALL.into());
            self.save();
        }
        self.rescan();
        self.changed();
        result
    }

    /// Looks through the folders off the UI thread.
    pub fn rescan(&self) {
        if self.scanning.replace(true) {
            return self.again.set(true);
        }
        let survey = self.library.borrow().survey();
        let (tx, news) = (self.jobs.0.clone(), self.on_news);
        std::thread::spawn(move || {
            prepare_thread();
            let found = quietly(|| library::scan(&survey));
            let _ = tx.send(Job::Found(found));
            news();
        });
    }

    pub fn scanning(&self) -> bool {
        self.scanning.get()
    }

    /// Some pictures are other files now: what was prepared from them goes,
    /// and one that is shown is prepared and shown again. Nothing made from
    /// other pictures is touched.
    fn replaced(&self, paths: Vec<PathBuf>) {
        if paths.is_empty() {
            return;
        }
        log!("wallpapers: {} pictures changed", paths.len());
        self.stale_tiles.borrow_mut().extend(paths.iter().map(|p| key(p)));
        let shown = paths.iter().any(|p| self.shows(p));
        let cache = self.cache.clone();
        std::thread::spawn(move || {
            prepare_thread();
            let in_use = in_use();
            let gone: usize = quietly(|| paths.iter().map(|p| cache.forget(p, &in_use)).sum());
            log!("wallpapers: {gone} out-of-date prepared pictures deleted");
        });
        if shown {
            self.order(false);
        }
    }

    /// Pictures whose small copies changed since the window last asked.
    pub fn take_stale_tiles(&self) -> Vec<String> {
        std::mem::take(&mut self.stale_tiles.borrow_mut())
    }

    fn follow_folders(&self) {
        let folders = self.library.borrow().folders();
        let mut watch = self.watch.borrow_mut();
        if watch.0 == folders {
            return;
        }
        fn touched() {
            if let Some((tx, news)) = &*TOUCHED.lock().unwrap() {
                let _ = tx.send(Job::Touched);
                news();
            }
        }
        let next = if folders.is_empty() { None } else { Watch::start(folders.clone(), touched).ok() };
        *watch = (folders, next);
    }

    pub fn toggle_favourite(&self, path: &Path) {
        {
            let mut l = self.library.borrow_mut();
            let photo = l.photo_mut(path);
            photo.favourite = !photo.favourite;
            l.save();
        }
        self.changed();
    }

    /// Gives a picture a fit of its own, or with `None` the general one again.
    pub fn set_fit(&self, path: &Path, fit: Option<Fit>) {
        {
            let mut l = self.library.borrow_mut();
            let photo = l.photo_mut(path);
            if photo.fit == fit {
                return;
            }
            photo.fit = fit;
            l.save();
        }
        if self.shows(path) {
            self.order(false);
        }
        self.changed();
    }

    /// Deletes the prepared pictures, except what is on the screen.
    pub fn clear_cache(&self) {
        let in_use = in_use();
        let gone = self.cache.trim(0, &in_use);
        log!("wallpapers: {gone} prepared pictures deleted");
        if !self.play.borrow().now.is_empty() {
            self.order(false); // the small copy is wanted again
        }
        self.changed();
    }
}

/// The files Windows shows at the moment.
fn in_use() -> Vec<PathBuf> {
    let Ok(desktop) = Desktop::new() else { return Vec::new() };
    desktop.screens().unwrap_or_default().iter().filter_map(|s| desktop.wallpaper(s)).collect()
}

/// Carries out an order on the worker, unless a newer one has come.
fn carry_out_order(cache: &Cache, order: &Order, latest: &AtomicU32, tx: &Sender<Job>, news: fn()) {
    let stale = || latest.load(Ordering::Relaxed) != order.request;
    if stale() {
        return;
    }
    match carry_out(cache, order, &stale) {
        Ok(None) => {}
        Ok(Some((shown, used, sizes))) => {
            let _ = tx.send(Job::Shown(shown));
            news();
            look_ahead(cache, order, used, &sizes, &stale);
        }
        Err((path, why)) => {
            let _ = tx.send(Job::Failed(order.request, path, why));
            news();
        }
    }
}

type Done = Option<(Shown, Vec<PathBuf>, Vec<(u32, u32)>)>;

/// Prepares the pictures of an order and has Windows show them. `None` if it
/// was overtaken by another. An error names the picture that is to blame.
fn carry_out(cache: &Cache, order: &Order, stale: &dyn Fn() -> bool) -> Result<Done, (PathBuf, String)> {
    let Some(first) = order.now.first() else { return Ok(None) };
    let blame = |e: windows::core::Error| (first.path.clone(), format!("Windows did not take the wallpaper ({e})"));
    let desktop = Desktop::new().map_err(blame)?;
    let screens = desktop.screens().map_err(blame)?;
    let mut files = Vec::new();
    for (i, screen) in screens.iter().enumerate() {
        let wanted = &order.now[i % order.now.len()];
        let file = prepare(cache, wanted, &order.general, (screen.width, screen.height));
        files.push(file.map_err(|e| (wanted.path.clone(), e))?);
        if stale() {
            return Ok(None);
        }
    }
    let shown: Vec<Option<PathBuf>> = screens.iter().map(|s| desktop.wallpaper(s)).collect();
    let ours = shown.iter().flatten().any(|p| p.parent() == files[0].parent());
    let before = if order.remember && !ours { desktop.before().ok() } else { None };
    if order.insist || ours {
        for ((screen, file), shown) in screens.iter().zip(&files).zip(&shown) {
            if shown.as_ref() != Some(file) {
                desktop.show(screen, file).map_err(blame)?;
            }
        }
    }
    let sizes = screens.iter().map(|s| (s.width, s.height)).collect();
    let small = cache.small(&first.path).ok();
    files.extend(small.clone());
    Ok(Some((Shown { request: order.request, before, small }, files, sizes)))
}

fn prepare(cache: &Cache, w: &Wanted, general: &Preference, screen: (u32, u32)) -> Result<PathBuf, String> {
    let source = source::Source::open(&w.path).map_err(|e| cache::explain(&w.path, e.message()))?;
    let recipe = fit::decide(w.own, general, source.size(), screen);
    drop(source);
    cache.wallpaper(&w.path, &recipe, screen)
}

/// Prepares the next picture while there is nothing else to do, and keeps the
/// cache within its limit.
fn look_ahead(cache: &Cache, order: &Order, mut used: Vec<PathBuf>, sizes: &[(u32, u32)], stale: &dyn Fn() -> bool) {
    quietly(|| {
        if !order.next.is_empty() && !saving_power() && load() < BUSY {
            for (i, size) in sizes.iter().enumerate() {
                if stale() {
                    break;
                }
                let wanted = &order.next[i % order.next.len()];
                if !library::in_cloud(&wanted.path) {
                    used.extend(prepare(cache, wanted, &order.general, *size).ok());
                }
            }
        }
        cache.trim(order.limit, &used);
    });
}

/// Runs something as background work, which Windows lets everything else go before.
fn quietly<T>(f: impl FnOnce() -> T) -> T {
    let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN) };
    let result = f();
    let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_END) };
    result
}

/// The part of all processors in use, over a moment.
fn load() -> f64 {
    let times = || {
        let (mut idle, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default());
        let _ = unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)) };
        let n = |t: FILETIME| (t.dwHighDateTime as u64) << 32 | t.dwLowDateTime as u64;
        (n(idle), n(kernel) + n(user))
    };
    let a = times();
    std::thread::sleep(Duration::from_millis(500));
    let b = times();
    let whole = b.1.saturating_sub(a.1).max(1) as f64;
    1.0 - (b.0.saturating_sub(a.0) as f64 / whole).min(1.0)
}

/// Windows' energy saver is on.
fn saving_power() -> bool {
    let mut s = SYSTEM_POWER_STATUS::default();
    unsafe { GetSystemPowerStatus(&mut s) }.is_ok() && s.SystemStatusFlag == 1
}

/// Nobody is there to see a new wallpaper, or if `fullscreen` counts, a game,
/// film or presentation fills the screen.
fn engaged(fullscreen: bool) -> bool {
    let Ok(state) = (unsafe { SHQueryUserNotificationState() }) else { return false };
    state == QUNS_NOT_PRESENT
        || (fullscreen && [QUNS_BUSY, QUNS_RUNNING_D3D_FULL_SCREEN, QUNS_PRESENTATION_MODE].contains(&state))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn order(request: u32) -> Work {
        let (general, limit, insist, remember) = (Preference::default(), 0, false, false);
        Work::Order(Order { request, now: Vec::new(), next: Vec::new(), general, limit, insist, remember })
    }

    fn request(work: Option<Work>) -> Option<u32> {
        work.map(|w| if let Work::Order(o) = w { o.request } else { 0 })
    }

    /// A burst of requests needs one thread, and only the newest is done.
    #[test]
    fn the_worker_keeps_only_the_newest() {
        let worker = Worker::default();
        assert!(!worker.put(order(1)), "the first starts the thread");
        assert!(worker.put(order(2)) && worker.put(order(3)), "later ones do not");
        assert_eq!(request(worker.take()), Some(3));
        let theirs = worker.clone();
        let thread = std::thread::spawn(move || (request(theirs.take()), request(theirs.take())));
        std::thread::sleep(Duration::from_millis(50));
        worker.put(order(4));
        std::thread::sleep(Duration::from_millis(50));
        worker.close();
        assert_eq!(thread.join().unwrap(), (Some(4), None), "it waits for work, and stops when closed");
        worker.lost();
        assert!(!worker.put(order(5)), "a thread that could not start is started again");
    }

    #[test]
    fn settings_have_sensible_defaults() {
        let p = Prefs::from(&Options::default());
        assert_eq!((p.fit, p.seconds()), (Preference::default(), 1800));
        assert!(p.considerate && p.seasons && !p.each);
    }

    #[test]
    fn the_processors_are_never_more_than_busy() {
        assert!((0.0..=1.0).contains(&load()));
    }
}
