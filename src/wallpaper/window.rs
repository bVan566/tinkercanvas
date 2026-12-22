//! Wallpaper Studio's window, where collections are made and pictures are
//! looked at, fitted and chosen. Opened from the tray, the desktop module and
//! the status bar; the slideshow does not need it.
//!
//! However many pictures a collection has, only those near the part that is
//! seen have tiles, and only their small copies are kept in memory.

use super::face::MINUTES;
use super::fit::{self, BACKDROPS, Backdrop, Fit, METHODS, Manual, Method, Raster};
use super::library::{self, ALL, FAVOURITES, Photo, key};
use super::source::{PATTERN, Source};
use super::{Studio, cache, saver, studio};
use crate::picture::{self, prepare_thread};
use crate::widgets::ui::{self, CollectionRow, PictureTile, StudioWindow};
use engine::app::Services;
use engine::config::ConfigStore;
use engine::log;
use engine::native::app_window::{AppWindow, Options};
use engine::native::{dialog, power, prompt, renderer, tray};
use engine::theme::Theme;
use engine::widgets::{Setting, defer};
use slint::{ComponentHandle, Image, Model, ModelRc, Rgb8Pixel, SharedPixelBuffer, SharedString, VecModel};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

pub const MENU_LABEL: &str = "Wallpaper Studio…";

/// A picture in the overview, as in `studio.slint`.
const TILE: (f32, f32) = (176.0, 99.0);
/// Tiles are handed over in groups, so that the window is redrawn less often.
const GROUP: usize = 6;
/// Tiles kept in memory after they went out of sight.
const KEPT: usize = 90;
/// The longest side of the copy that previews are made from.
const COPY: u32 = 1600;
/// The longest side of a preview.
const PREVIEW: u32 = 900;

const CROPS: [f64; 3] = [0.1, 0.3, 0.5];
const LIMITS: [f64; 4] = [200.0, 500.0, 1000.0, 2000.0];

/// What each way to fit does, for the line below the choices.
fn about(method: Method) -> &'static str {
    match method {
        Method::Auto => "Crops a picture that nearly fits, and shows any other whole with something fitting around it.",
        Method::Original => "The whole picture, with black beside it.",
        Method::Fill => "Fills the screen and cuts the same off both sides.",
        Method::Smart => "Fills the screen and keeps the part that stands out most.",
        Method::Colour => "The whole picture, with colours taken from its own edges beside it.",
        Method::Blur => "The whole picture over a blurred, enlarged copy of itself.",
        Method::Mirror => "The whole picture, continued beyond its edges in reflection.",
        Method::Manual => "Drag the picture to place it, and turn the wheel to zoom.",
    }
}

fn label(method: Method) -> &'static str {
    match method {
        Method::Auto => "Automatic",
        Method::Original => "Original",
        Method::Fill => "Fill",
        Method::Smart => "Smart crop",
        Method::Colour => "Colours",
        Method::Blur => "Blur",
        Method::Mirror => "Mirror",
        Method::Manual => "By hand",
    }
}

enum Job {
    /// For which request: pictures, or why there is none.
    Tiles(u32, Vec<(PathBuf, Option<picture::Pixels>)>),
    /// The original, made once for each picture looked at.
    Before(PathBuf, Result<Arc<Copy>, String>),
    /// For which request.
    After(u32, Result<Raster, String>),
    CacheSize(u64),
}

/// A reduced copy of a picture, to make previews from.
struct Copy {
    raster: Raster,
    size: (u32, u32),
}

struct Window {
    view: StudioWindow,
    native: Rc<AppWindow>,
}

struct Manager {
    config: Rc<RefCell<ConfigStore>>,
    theme: RefCell<Theme>,
    window: RefCell<Option<Window>>,
    /// Id of the collection shown.
    selected: RefCell<String>,
    /// Its pictures that match the search, in order.
    listed: RefCell<Vec<PathBuf>>,
    /// The part of them that has tiles.
    seen: Cell<(usize, usize)>,
    tiles: Rc<VecModel<PictureTile>>,
    /// Small pictures by path; `None` for one that cannot be shown.
    images: RefCell<HashMap<String, Option<Image>>>,
    /// The picture looked at.
    open: RefCell<Option<PathBuf>>,
    copy: RefCell<Option<Arc<Copy>>>,
    /// The latest fit, shown before it is saved.
    trying: Cell<Option<Fit>>,
    now_small: RefCell<Option<PathBuf>>,
    jobs: (Sender<Job>, Receiver<Job>),
    tile_request: Arc<AtomicU32>,
    after_request: Arc<AtomicU32>,
    /// Saves an adjustment a moment after the last one.
    rest: slint::Timer,
    on_close: fn(),
    on_news: fn(),
}

thread_local! {
    static MANAGER: RefCell<Option<Rc<Manager>>> = const { RefCell::new(None) };
}

fn on(f: impl FnOnce(&Manager, &Studio)) {
    if let (Some(m), Some(s)) = (MANAGER.with_borrow(Clone::clone), studio()) {
        f(&m, &s);
    }
}

/// Both are called from places where the window itself must
/// not be touched, and should arrange for [`close`] and [`news`].
pub fn start(services: &Services, on_close: fn(), on_news: fn()) {
    if MANAGER.with_borrow(Option::is_none) {
        MANAGER.set(Some(Rc::new(Manager {
            config: services.config.clone(),
            theme: RefCell::new(services.theme.clone()),
            window: RefCell::default(),
            selected: RefCell::new(ALL.into()),
            listed: RefCell::default(),
            seen: Cell::default(),
            tiles: Rc::default(),
            images: RefCell::default(),
            open: RefCell::default(),
            copy: RefCell::default(),
            trying: Cell::default(),
            now_small: RefCell::default(),
            jobs: channel(),
            tile_request: Arc::default(),
            after_request: Arc::default(),
            rest: slint::Timer::default(),
            on_close,
            on_news,
        })));
    }
}

pub fn open() {
    on(|m, s| {
        if m.window.borrow().is_none() {
            if let Err(e) = m.create() {
                return log!("Wallpaper Studio could not open: {e}");
            }
            s.rescan(); // folders that are not followed, as on a USB stick
            m.list(s);
            m.fill(s);
        }
        let native = m.window.borrow().as_ref().map(|w| w.native.clone());
        if let Some(w) = native {
            w.draw();
            w.bring_forward();
        }
    });
}

pub fn close() {
    on(|m, s| {
        m.keep(s);
        m.tile_request.fetch_add(1, Ordering::Relaxed);
        m.after_request.fetch_add(1, Ordering::Relaxed);
        drop(m.window.take());
        m.tiles.set_vec(Vec::new());
        m.images.take();
        m.listed.take();
        m.open.take();
        m.copy.take();
        m.now_small.take();
    });
}

pub fn stop() {
    close();
    MANAGER.take();
}

pub fn draw() -> bool {
    let window = MANAGER.with_borrow(Clone::clone);
    window.and_then(|m| m.window.borrow().as_ref().map(|w| w.native.clone())).is_some_and(|w| w.draw())
}

pub fn refresh(theme: &Theme) {
    on(|m, _| {
        m.theme.replace(theme.clone());
        let native = m.window.borrow().as_ref().map(|w| {
            engine::push_theme!(w.view.global::<ui::Theme>(), theme);
            w.native.clone()
        });
        if let Some(w) = native {
            w.set_interface_scale(theme.interface_scale);
        }
    });
    update();
}

/// The library, the slideshow or the settings changed.
pub fn update() {
    on(|m, s| {
        let stale = s.take_stale_tiles();
        if !stale.is_empty() {
            m.images.borrow_mut().retain(|k, _| !stale.contains(k));
        }
        if m.window.borrow().is_some() {
            m.list(s);
            m.fill(s);
        }
    });
}

/// Takes in what the threads have finished.
pub fn news() {
    on(|m, s| {
        while let Ok(job) = m.jobs.1.try_recv() {
            m.receive(job, s);
        }
    });
}

fn bytes(n: u64) -> String {
    match n as f64 / 1_048_576.0 {
        mb if mb >= 1024.0 => format!("{:.1} GB", mb / 1024.0),
        mb if mb >= 10.0 => format!("{mb:.0} MB"),
        mb => format!("{mb:.1} MB"),
    }
}

/// A picture's shape in words people use for screens, such as "16:9".
fn shape(w: u32, h: u32) -> String {
    if w == 0 || h == 0 {
        return String::new();
    }
    let ratio = w as f64 / h as f64;
    let known = [(1, 1), (5, 4), (4, 3), (3, 2), (16, 10), (16, 9), (2, 1), (21, 9), (32, 9)];
    for (a, b) in known {
        let r = a as f64 / b as f64;
        if (ratio / r - 1.0).abs() < 0.02 {
            return format!("{a}:{b}");
        }
        if (ratio * r - 1.0).abs() < 0.02 {
            return format!("{b}:{a}");
        }
    }
    if ratio > 1.0 { format!("{ratio:.2}:1") } else { format!("1:{:.2}", 1.0 / ratio) }
}

/// Which of the filters in `studio.slint` a picture passes.
fn passes(photo: Option<&Photo>, filter: i32) -> bool {
    let aspect = photo.filter(|p| p.width > 0 && p.height > 0).map(|p| p.width as f32 / p.height as f32);
    match filter {
        1 => aspect.is_some_and(|a| a > 1.1),
        2 => aspect.is_some_and(|a| a < 0.9),
        3 => aspect.is_some_and(|a| (0.9..=1.1).contains(&a)),
        4 => photo.is_some_and(|p| p.favourite),
        _ => true,
    }
}

fn nearest(choices: &[f64], v: f64) -> i32 {
    let distance = |i: &usize| (choices[*i] - v).abs();
    (0..choices.len()).min_by(|a, b| distance(a).total_cmp(&distance(b))).unwrap_or(0) as i32
}

/// What the switch does, and whether the sign-in follows.
fn about_saver(on: bool, signs_in: bool) -> &'static str {
    match (on, signs_in) {
        (false, _) => "Your pictures fill the screen while you are away, instead of Windows' own screen saver.",
        (true, true) => "Windows asks for your sign-in when you come back, as it did before.",
        (true, false) => "Windows does not ask for your sign-in when you come back, as it did not before.",
    }
}

fn texts<'a>(items: impl IntoIterator<Item = &'a str>) -> ModelRc<SharedString> {
    ModelRc::new(VecModel::from_iter(items.into_iter().map(SharedString::from)))
}

/// Keeps a model that says the same, so that nothing is built again.
fn put<T: Clone + PartialEq + 'static>(old: ModelRc<T>, new: Vec<T>, set: impl FnOnce(ModelRc<T>)) {
    if old.row_count() != new.len() || !old.iter().eq(new.iter().cloned()) {
        set(ModelRc::new(VecModel::from(new)));
    }
}

fn picture_of(r: &Raster) -> Image {
    let mut buffer = SharedPixelBuffer::<Rgb8Pixel>::new(r.w, r.h);
    let (pixels, _) = r.px.as_chunks::<4>();
    buffer.make_mut_slice().iter_mut().zip(pixels).for_each(|(to, [b, g, r, _])| *to = Rgb8Pixel::new(*r, *g, *b));
    Image::from_rgb8(buffer)
}

impl Manager {
    fn create(&self) -> Result<(), Box<dyn std::error::Error>> {
        let theme = self.theme.borrow().clone();
        let (view, adapter) = renderer::with_adapter(StudioWindow::new)?;
        engine::push_theme!(view.global::<ui::Theme>(), &theme);
        let v = view.global::<ui::Studio>();
        v.set_tiles(ModelRc::from(self.tiles.clone()));
        v.set_methods(texts(std::iter::once("As in Settings").chain(METHODS.iter().map(|m| label(*m)))));
        v.set_general_methods(texts(METHODS.iter().filter(|m| **m != Method::Manual).map(|m| label(*m))));
        v.set_intervals(texts(MINUTES.iter().map(|m| m.1)));
        v.set_saver_intervals(texts(saver::SECONDS.iter().map(|m| m.1)));
        v.set_saver_waits(texts(saver::WAITS.iter().map(|m| m.1)));
        connect(&v);
        let options = Options {
            title: "Wallpaper Studio",
            size: (1120.0, 760.0),
            min_size: (940.0, 660.0),
            interface_scale: theme.interface_scale,
            caption: (0x0f, 0x12, 0x16),
            on_close: self.on_close,
        };
        let native = AppWindow::new(adapter, &options)?;
        view.show()?;
        self.window.replace(Some(Window { view, native }));
        Ok(())
    }

    fn with_view(&self, f: impl FnOnce(&ui::Studio)) {
        if let Some(w) = self.window.borrow().as_ref() {
            f(&w.view.global::<ui::Studio>());
        }
    }

    fn scale(&self) -> f32 {
        self.window.borrow().as_ref().map_or(1.0, |w| w.view.window().scale_factor())
    }

    fn owner(&self) -> Option<windows::Win32::Foundation::HWND> {
        self.window.borrow().as_ref().map(|w| w.native.hwnd())
    }

    fn say(&self, text: &str, warn: bool) {
        self.with_view(|v| {
            v.set_status(text.into());
            v.set_warn(warn);
        });
    }

    // --- What is shown ---------------------------------------------------

    /// Finds the pictures to list, and brings their tiles up to date.
    fn list(&self, s: &Studio) {
        let (mut search, mut filter) = (String::new(), 0);
        self.with_view(|v| (search, filter) = (v.get_search().to_lowercase(), v.get_filter()));
        let words: Vec<&str> = search.split_whitespace().collect();
        s.with(|l| {
            if !l.exists(&self.selected.borrow()) {
                self.selected.replace(ALL.into());
            }
            let mut all = l.members(&self.selected.borrow());
            all.retain(|p| {
                let name = library::title(p).to_lowercase();
                words.iter().all(|w| name.contains(w)) && passes(l.photo(p), filter)
            });
            self.listed.replace(all);
        });
        self.with_view(|v| v.set_total(self.listed.borrow().len() as i32));
        self.lay_tiles(s);
    }

    /// Makes the tiles of the part that is seen.
    fn lay_tiles(&self, s: &Studio) {
        let listed = self.listed.borrow();
        let (first, count) = self.seen.get();
        let part = first.min(listed.len())..(first + count).min(listed.len());
        let mut missing = Vec::new();
        let tiles: Vec<PictureTile> = {
            let images = self.images.borrow();
            s.with(|l| {
                let one = |i: usize| {
                    let path = &listed[i];
                    let photo = l.photo(path).cloned().unwrap_or_default();
                    let image = images.get(&key(path));
                    if image.is_none() && !photo.damaged {
                        missing.push(path.clone());
                    }
                    let trouble = photo.damaged || matches!(image, Some(None));
                    let about = match () {
                        _ if trouble && !path.exists() => "Not there any more".into(),
                        _ if trouble => "Cannot be read".into(),
                        _ if photo.width == 0 => "Not on this PC yet".into(),
                        _ => format!("{} × {} · {}", photo.width, photo.height, shape(photo.width, photo.height)),
                    };
                    let picture = image.cloned().flatten();
                    PictureTile {
                        index: i as i32,
                        name: library::title(path).into(),
                        about: about.into(),
                        has_picture: picture.is_some(),
                        picture: picture.unwrap_or_default(),
                        trouble,
                        favourite: photo.favourite,
                        shown: s.shows(path),
                        own_fit: photo.fit.is_some(),
                    }
                };
                part.map(one).collect()
            })
        };
        if self.tiles.row_count() == tiles.len() {
            for (i, t) in tiles.into_iter().enumerate() {
                if self.tiles.row_data(i).as_ref() != Some(&t) {
                    self.tiles.set_row_data(i, t);
                }
            }
        } else {
            self.tiles.set_vec(tiles);
        }
        if !missing.is_empty() {
            self.load_tiles(missing, s);
        }
    }

    fn load_tiles(&self, paths: Vec<PathBuf>, s: &Studio) {
        let request = self.tile_request.fetch_add(1, Ordering::Relaxed) + 1;
        let (latest, cache, tx, news) =
            (self.tile_request.clone(), s.cache().clone(), self.jobs.0.clone(), self.on_news);
        let scale = self.scale();
        let (w, h) = ((TILE.0 * scale).round() as u32, (TILE.1 * scale).round() as u32);
        std::thread::spawn(move || {
            prepare_thread();
            for group in paths.chunks(GROUP) {
                if latest.load(Ordering::Relaxed) != request {
                    return; // other tiles are seen by now
                }
                let make = |path: &PathBuf| {
                    if library::in_cloud(path) {
                        return None; // looking must not download it
                    }
                    let bytes = std::fs::read(cache.small(path).ok()?).ok()?;
                    Some(picture::decode(&bytes, w, h).ok()?.rounded(6.0 * scale))
                };
                let made = group.iter().map(|p| (p.clone(), make(p))).collect();
                if tx.send(Job::Tiles(request, made)).is_ok() {
                    news();
                }
            }
        });
    }

    fn receive(&self, job: Job, s: &Studio) {
        match job {
            Job::Tiles(request, made) => {
                if self.window.borrow().is_none() {
                    return;
                }
                {
                    let mut images = self.images.borrow_mut();
                    for (path, pixels) in made {
                        images.insert(key(&path), pixels.map(|p| p.image()));
                    }
                    if images.len() > KEPT {
                        let listed = self.listed.borrow();
                        let (first, count) = self.seen.get();
                        let near: Vec<_> = listed.iter().skip(first).take(count).map(|p| key(p)).collect();
                        images.retain(|k, _| near.contains(k));
                    }
                }
                // Only what is still to come may be asked for again.
                if request == self.tile_request.load(Ordering::Relaxed) {
                    self.show_images();
                }
            }
            Job::Before(path, result) => {
                if self.open.borrow().as_deref() != Some(&path) {
                    return;
                }
                match result {
                    Ok(copy) => {
                        let image = picture_of(&copy.raster);
                        self.copy.replace(Some(copy));
                        self.with_view(|v| v.set_before(image));
                        self.try_fit(s);
                    }
                    Err(e) => self.with_view(|v| v.set_trouble(e.into())),
                }
            }
            Job::After(request, result) if request == self.after_request.load(Ordering::Relaxed) => match result {
                Ok(raster) => self.with_view(|v| {
                    v.set_after(picture_of(&raster));
                    v.set_has_after(true);
                }),
                Err(e) => self.with_view(|v| v.set_trouble(e.into())),
            },
            Job::After(..) => {}
            Job::CacheSize(n) => self.with_view(|v| {
                v.set_cache_size(
                    format!("{} in use. Made again when needed; your own files are never touched.", bytes(n)).into(),
                )
            }),
        }
    }

    /// Puts pictures that have arrived on their tiles.
    fn show_images(&self) {
        let (images, listed) = (self.images.borrow(), self.listed.borrow());
        for (i, mut tile) in self.tiles.iter().enumerate() {
            let image = listed.get(tile.index as usize).and_then(|p| images.get(&key(p)));
            match image {
                Some(Some(image)) if !tile.has_picture => {
                    tile.picture = image.clone();
                    tile.has_picture = true;
                    self.tiles.set_row_data(i, tile);
                }
                Some(None) if !tile.trouble && tile.about != "Not on this PC yet" => {
                    tile.trouble = true;
                    tile.about = "Cannot be read".into();
                    self.tiles.set_row_data(i, tile);
                }
                _ => {}
            }
        }
    }

    /// Everything but the tiles.
    fn fill(&self, s: &Studio) {
        let g = s.glance();
        let prefs = s.prefs();
        let (choices, active) = s.choices();
        let selected = self.selected.borrow().clone();
        let count = |n: usize| if n == 1 { "1 picture".to_owned() } else { format!("{n} pictures") };
        let rows = choices.iter().map(|(id, name)| CollectionRow {
            name: name.as_str().into(),
            about: s.with(|l| count(l.members(id).len())).into(),
            icon: match id.as_str() {
                ALL => "\u{e7aa}",
                FAVOURITES => "\u{eb51}",
                _ => "\u{e8b7}",
            }
            .into(),
            playing: *id == active && g.playing,
        });
        let rows: Vec<_> = rows.collect();
        let (folders, season, total) = s.with(|l| {
            let c = l.collection(&selected);
            let name = |p: &Path| p.file_name().map_or_else(|| p.display().to_string(), |n| n.to_string_lossy().into());
            let folders: Vec<SharedString> =
                c.into_iter().flat_map(|c| &c.folders).map(|f| name(&f.path).into()).collect();
            (folders, c.and_then(|c| c.season), l.members(&selected).len())
        });
        let listed = self.listed.borrow().len();
        let facts = match () {
            _ if s.scanning() && total == 0 => "Looking for pictures…".into(),
            _ if listed != total => format!("{listed} of {}", count(total)),
            _ => count(total),
        };
        self.with_view(|v| {
            v.set_selected(choices.iter().position(|c| c.0 == selected).map_or(0, |i| i as i32));
            v.set_name(choices.iter().find(|c| c.0 == selected).map(|c| c.1.as_str()).unwrap_or_default().into());
            v.set_facts(facts.into());
            v.set_own(selected != ALL && selected != FAVOURITES);
            v.set_playing_this(g.playing && active == selected);
            put(v.get_collections(), rows, |m| v.set_collections(m));
            put(v.get_folders(), folders, |m| v.set_folders(m));
            let (from, to) = season.unwrap_or_default();
            v.set_season_from(from as i32);
            v.set_season_to(to as i32);
            v.set_scanning(s.scanning());

            v.set_now_title(g.title.as_str().into());
            let state = if g.playing { "playing" } else { "paused" };
            let season = if g.seasonal { " (in season)" } else { "" };
            let what =
                if g.collection.is_empty() { String::new() } else { format!("{}{season} · {state}", g.collection) };
            v.set_now_about(what.into());
            v.set_playing(g.playing);
            v.set_shuffle(g.shuffle);
            v.set_can_go_back(g.can_go_back);
            v.set_interval(nearest(&MINUTES.map(|m| m.0), prefs.minutes));
            if !g.problem.is_empty() {
                v.set_status(format!("{}.", g.problem).into());
                v.set_warn(true);
            } else if v.get_warn() {
                v.set_status("".into());
                v.set_warn(false);
            }

            v.set_general_method(METHODS.iter().position(|m| *m == prefs.fit.method).unwrap_or(0) as i32);
            v.set_auto_crop(nearest(&CROPS, prefs.fit.crop as f64));
            v.set_auto_backdrop(BACKDROPS.iter().position(|b| *b == prefs.fit.backdrop).unwrap_or(0) as i32);
            v.set_considerate(prefs.considerate);
            v.set_each_screen(prefs.each);
            v.set_seasons(prefs.seasons);
            v.set_cache_limit(nearest(&LIMITS, prefs.cache_mb));
            v.set_adaptive(self.config.borrow().current.appearance.adaptive_color);
            v.set_can_give_back(s.can_give_back());
            let now = saver::state();
            v.set_saver(now.on);
            v.set_saver_wait(nearest(&saver::WAITS.map(|w| w.0), now.minutes));
            v.set_saver_about(about_saver(now.on, now.signs_in).into());
            v.set_saver_interval(nearest(&saver::SECONDS.map(|m| m.0), prefs.saver_seconds));
            let from = prefs.saver_from.as_ref().and_then(|id| choices.iter().position(|c| c.0 == *id));
            v.set_saver_choice(from.map_or(0, |i| i as i32 + 1));
            let names = std::iter::once("Same as the desktop").chain(choices.iter().map(|c| c.1.as_str()));
            put(v.get_saver_choices(), names.map(SharedString::from).collect(), |m| v.set_saver_choices(m));
            let names =
                s.screens().into_iter().enumerate().map(|(i, (w, h))| format!("Screen {} ({w} × {h})", i + 1).into());
            put(v.get_screens(), names.collect(), |m| v.set_screens(m));
        });
        if *self.now_small.borrow() != g.small {
            let image = g.small.as_ref().and_then(|p| {
                let scale = self.scale();
                let (w, h) = ((85.0 * scale).round() as u32, (48.0 * scale).round() as u32);
                Some(picture::decode(&std::fs::read(p).ok()?, w, h).ok()?.rounded(5.0 * scale).image())
            });
            self.with_view(|v| {
                v.set_now_has_picture(image.is_some());
                v.set_now_picture(image.unwrap_or_default());
            });
            self.now_small.replace(g.small);
        }
        self.fill_picture(s);
    }

    /// The facts about the picture that is looked at.
    fn fill_picture(&self, s: &Studio) {
        let Some(path) = self.open.borrow().clone() else { return };
        let photo = s.with(|l| l.photo(&path).cloned()).unwrap_or_default();
        let screen = self.screen(s);
        let (w, h) = (photo.width, photo.height);
        let mut facts = vec![format!("{w} × {h}"), shape(w, h), bytes(photo.bytes)];
        if w > 0 {
            let (cover, whole) =
                (screen.0 as f32 / w as f32, (screen.0 as f32 / w as f32).min(screen.1 as f32 / h as f32));
            if whole > 1.5 {
                facts.push("small for this screen".into());
            } else if cover > 0.0 && fit::cropped((w, h), screen) < 0.01 {
                facts.push("the shape of this screen".into());
            }
        } else {
            facts = vec!["Not on this PC yet".into()];
        }
        let own = self.trying.get().or(photo.fit);
        let method = own.and_then(|f| METHODS.iter().position(|m| *m == f.method)).map_or(0, |i| i as i32 + 1);
        let manual = own.unwrap_or_default().manual;
        let general = s.prefs().fit.method;
        self.with_view(|v| {
            v.set_title(library::title(&path).into());
            v.set_about(facts.join("  ·  ").into());
            v.set_place(path.display().to_string().into());
            v.set_favourite(photo.favourite);
            v.set_shown(s.shows(&path));
            v.set_screen_aspect(screen.0 as f32 / screen.1 as f32);
            if w > 0 {
                v.set_before_aspect((w as f32 / h as f32).clamp(0.05, 20.0));
            }
            v.set_method(method);
            v.set_method_about(match own {
                Some(f) => about(f.method).into(),
                None => format!("{}: {}", label(general), about(general)).into(),
            });
            v.set_zoom(manual.zoom);
            v.set_across(manual.x);
            v.set_down(manual.y);
            v.set_backdrop(BACKDROPS.iter().position(|b| *b == manual.backdrop).unwrap_or(0) as i32);
        });
    }

    /// The screen that previews are for.
    fn screen(&self, s: &Studio) -> (u32, u32) {
        let mut chosen = 0;
        self.with_view(|v| chosen = v.get_screen() as usize);
        let all = s.screens();
        all.get(chosen).or(all.first()).copied().unwrap_or((1920, 1080))
    }

    // --- One picture -----------------------------------------------------

    fn look_at(&self, path: PathBuf, s: &Studio) {
        self.keep(s);
        self.trying.set(None);
        self.copy.take();
        self.open.replace(Some(path.clone()));
        self.with_view(|v| {
            v.set_view(1);
            v.set_trouble("".into());
            v.set_has_after(false);
            v.set_before(Image::default());
            v.set_after(Image::default());
        });
        self.fill_picture(s);
        let (tx, news) = (self.jobs.0.clone(), self.on_news);
        std::thread::spawn(move || {
            prepare_thread();
            let made =
                Source::open(&path).and_then(|s| Ok(Arc::new(Copy { raster: s.reduced(COPY)?, size: s.size() })));
            let _ = tx.send(Job::Before(path.clone(), made.map_err(|e| cache::explain(&path, e.message()))));
            news();
        });
    }

    /// Makes the preview for the fit as it is now.
    fn try_fit(&self, s: &Studio) {
        let (Some(path), Some(copy)) = (self.open.borrow().clone(), self.copy.borrow().clone()) else { return };
        let own = self.trying.get().or_else(|| s.with(|l| l.photo(&path).and_then(|p| p.fit)));
        let screen = self.screen(s);
        let recipe = fit::decide(own, &s.prefs().fit, copy.size, screen);
        // The same work as for the screen itself, with fewer pixels.
        let size = super::source::within(screen, (PREVIEW, PREVIEW));
        let request = self.after_request.fetch_add(1, Ordering::Relaxed) + 1;
        let (latest, tx, news) = (self.after_request.clone(), self.jobs.0.clone(), self.on_news);
        std::thread::spawn(move || {
            static ONE: Mutex<()> = Mutex::new(());
            let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
            if latest.load(Ordering::Relaxed) != request {
                return; // dragged further meanwhile
            }
            prepare_thread();
            let made = Source::from_copy(&copy.raster, copy.size).and_then(|s| cache::render(&s, &recipe, size));
            let _ = tx.send(Job::After(request, made.map_err(|e| e.message())));
            news();
        });
    }

    /// Tries a fit, and saves it once it has been left alone for a moment.
    fn set_fit(&self, fit: Fit, s: &Studio) {
        self.trying.set(Some(fit));
        self.fill_picture(s);
        self.try_fit(s);
        self.rest.start(slint::TimerMode::SingleShot, std::time::Duration::from_millis(700), || {
            on(|m, s| m.keep(s));
        });
    }

    /// Saves a fit that was being tried.
    fn keep(&self, s: &Studio) {
        self.rest.stop();
        if let (Some(fit), Some(path)) = (self.trying.take(), self.open.borrow().clone()) {
            s.set_fit(&path, Some(fit));
        }
    }

    fn own_fit(&self, s: &Studio) -> Fit {
        let saved = || self.open.borrow().as_deref().and_then(|p| s.with(|l| l.photo(p).and_then(|p| p.fit)));
        self.trying.get().or_else(saved).unwrap_or_default()
    }

    fn step(&self, by: i32, s: &Studio) {
        let Some(path) = self.open.borrow().clone() else { return };
        if by == 0 {
            self.fill_picture(s); // another screen
            return self.try_fit(s);
        }
        let next = {
            let listed = self.listed.borrow();
            if listed.is_empty() {
                return;
            }
            let at = listed.iter().position(|p| *p == path).unwrap_or(0) as i32;
            listed[(at + by).rem_euclid(listed.len() as i32) as usize].clone()
        };
        self.look_at(next, s);
    }

    fn done(&self, s: &Studio) {
        self.keep(s);
        self.after_request.fetch_add(1, Ordering::Relaxed);
        self.open.take();
        self.copy.take();
        self.with_view(|v| {
            v.set_view(0);
            v.set_before(Image::default());
            v.set_after(Image::default());
        });
        self.list(s);
        self.fill(s);
    }

    // --- Collections -----------------------------------------------------

    fn select(&self, id: String, s: &Studio) {
        self.selected.replace(id);
        self.with_view(|v| {
            v.set_scroll(0.0);
            v.set_search("".into());
            v.set_filter(0);
        });
        self.done(s);
    }

    fn new_collection(&self, s: &Studio) {
        let name = prompt::text("New collection", "A name for the collection.", "");
        if let Some(name) = name.filter(|n| !n.is_empty()) {
            let id = s.edit(|l| l.create(&name));
            self.select(id, s);
            self.say("Now add pictures, or a folder of them.", false);
        }
    }

    fn rename(&self, s: &Studio) {
        let id = self.selected.borrow().clone();
        let name = prompt::text("Rename collection", "Its new name.", &s.with(|l| l.name(&id)));
        if let Some(name) = name.filter(|n| !n.is_empty()) {
            s.edit(|l| l.collection_mut(&id).map(|c| c.name = name));
        }
    }

    fn remove(&self, s: &Studio) {
        let id = self.selected.borrow().clone();
        let name = s.with(|l| l.name(&id));
        let question = format!("Remove the collection “{name}”? The pictures themselves stay where they are.");
        if dialog::confirm("Wallpaper Studio", &question) {
            s.edit(|l| l.remove(&id));
            self.select(ALL.into(), s);
        }
    }

    fn add_images(&self, s: &Studio) {
        let files = dialog::pick_files(self.owner(), "Add pictures", ("Pictures", PATTERN));
        if files.is_empty() {
            return;
        }
        let id = self.selected.borrow().clone();
        let n = s.edit(|l| l.add_images(&id, &files));
        self.say(&format!("{n} added."), false);
    }

    fn add_folder(&self, s: &Studio) {
        let Some(folder) = dialog::pick_folder(self.owner(), "Add a folder of pictures") else { return };
        let id = self.selected.borrow().clone();
        let new = s.edit(|l| l.add_folder(&id, &folder));
        let name = folder.file_name().unwrap_or(folder.as_os_str()).to_string_lossy().into_owned();
        let follows = if super::watch::can_watch(&folder) {
            "New pictures in it are added by themselves."
        } else {
            "It is looked through again each time this window opens."
        };
        self.say(
            &if new { format!("“{name}” was added. {follows}") } else { format!("“{name}” is in it already.") },
            false,
        );
    }
}

/// Runs after the click: it may open a dialog or change the view it came from.
fn later(f: impl FnOnce(&Manager, &Studio) + 'static) {
    defer(move || on(f));
}

fn connect(v: &ui::Studio) {
    v.on_seen(|first, count| {
        later(move |m, s| {
            let next = (first.max(0) as usize, count.max(0) as usize);
            if m.seen.replace(next) != next {
                m.lay_tiles(s);
            }
        })
    });
    v.on_filtered(|| {
        later(|m, s| {
            m.with_view(|v| v.set_scroll(0.0));
            m.list(s);
            m.fill(s);
        })
    });
    v.on_select(|i| {
        later(move |m, s| {
            if let Some((id, _)) = s.choices().0.get(i as usize).cloned() {
                m.say("", false);
                m.select(id, s);
            }
        })
    });
    v.on_new_collection(|| later(|m, s| m.new_collection(s)));
    v.on_rename(|| later(|m, s| m.rename(s)));
    v.on_remove(|| later(|m, s| m.remove(s)));
    v.on_add_images(|| later(|m, s| m.add_images(s)));
    v.on_add_folder(|| later(|m, s| m.add_folder(s)));
    v.on_remove_folder(|i| {
        later(move |m, s| {
            let id = m.selected.borrow().clone();
            s.edit(|l| l.remove_folder(&id, i as usize));
            m.say("The folder is not used any more. Its pictures stay where they are.", false);
        })
    });
    v.on_play_this(|| later(|m, s| s.play(&m.selected.borrow().clone())));
    v.on_set_season(|from, to| {
        later(move |m, s| {
            let id = m.selected.borrow().clone();
            let season = (from > 0).then_some((from as u8, to.max(1) as u8));
            s.edit(|l| l.collection_mut(&id).map(|c| c.season = season));
        })
    });

    v.on_open(|i| {
        later(move |m, s| {
            let path = m.listed.borrow().get(i as usize).cloned();
            if let Some(path) = path {
                m.look_at(path, s);
            }
        })
    });
    v.on_use(|i| {
        later(move |m, s| {
            let path = m.listed.borrow().get(i as usize).cloned();
            if let Some(path) = path {
                s.show(&path, None);
            }
        })
    });
    v.on_step(|by| later(move |m, s| m.step(by, s)));
    v.on_done(|| later(|m, s| m.done(s)));
    v.on_show_on(|screen| {
        later(move |m, s| {
            m.keep(s);
            let path = m.open.borrow().clone();
            if let Some(path) = path {
                s.show(&path, usize::try_from(screen).ok());
            }
        })
    });
    v.on_toggle_favourite(|| {
        later(|m, s| {
            let path = m.open.borrow().clone();
            if let Some(path) = path {
                s.toggle_favourite(&path);
            }
        })
    });
    v.on_set_method(|i| {
        later(move |m, s| match (i as usize).checked_sub(1).and_then(|i| METHODS.get(i)) {
            Some(method) => m.set_fit(Fit { method: *method, ..m.own_fit(s) }, s),
            None => {
                m.rest.stop();
                m.trying.set(None);
                let path = m.open.borrow().clone();
                if let Some(path) = path {
                    s.set_fit(&path, None);
                }
                m.fill_picture(s);
                m.try_fit(s);
            }
        })
    });
    v.on_adjust(|zoom, x, y| {
        later(move |m, s| {
            let fit = m.own_fit(s);
            m.set_fit(Fit { method: Method::Manual, manual: Manual { zoom, x, y, ..fit.manual } }, s);
        })
    });
    v.on_set_backdrop(|i| {
        later(move |m, s| {
            let (mut fit, Some(backdrop)) = (m.own_fit(s), BACKDROPS.get(i as usize)) else { return };
            fit.manual.backdrop = *backdrop;
            m.set_fit(fit, s);
        })
    });
    v.on_reveal(|| {
        later(|m, _| {
            if let Some(path) = &*m.open.borrow() {
                dialog::reveal(path);
            }
        })
    });
    v.on_drop(|| {
        later(|m, s| {
            let Some(path) = m.open.borrow().clone() else { return };
            let id = m.selected.borrow().clone();
            m.done(s);
            s.edit(|l| l.drop_image(&id, &path));
            m.say(&format!("{} was taken out. The file itself stays where it is.", library::title(&path)), false);
        })
    });

    v.on_previous(|| later(|_, s| s.previous()));
    v.on_next(|| later(|_, s| s.next()));
    v.on_toggle_play(|| later(|_, s| s.toggle_play()));
    v.on_toggle_shuffle(|| later(|_, s| s.toggle_shuffle()));
    v.on_open_now(|| {
        later(|m, s| {
            if let Some(path) = s.glance().path {
                m.look_at(path, s);
            }
        })
    });

    v.on_open_settings(|| {
        later(|m, s| {
            m.keep(s);
            m.open.take();
            m.with_view(|v| v.set_view(2));
            m.measure_cache(s);
        })
    });
    v.on_set_interval(|i| {
        later(move |_, s| {
            if let Some((minutes, _)) = MINUTES.get(i as usize) {
                s.change("minutes", Setting::Number(*minutes));
            }
        })
    });
    v.on_set_general_method(|i| {
        later(move |_, s| {
            let method = METHODS.get(i as usize).copied().unwrap_or_default();
            s.change("fit", if method == Method::Auto { Setting::Remove } else { Setting::Text(method.id().into()) });
        })
    });
    v.on_set_auto_crop(|i| later(move |_, s| s.change("auto_crop", Setting::Number(CROPS[i.clamp(0, 2) as usize]))));
    v.on_set_auto_backdrop(|i| {
        later(move |_, s| {
            let b = BACKDROPS.get(i as usize).copied().unwrap_or_default();
            s.change("auto_backdrop", if b == Backdrop::Blur { Setting::Remove } else { Setting::Text(b.id().into()) });
        })
    });
    // On unless it was turned off.
    let switch = |on: bool| if on { Setting::Remove } else { Setting::Flag(false) };
    v.on_set_considerate(move |on| later(move |_, s| s.change("pause_fullscreen", switch(on))));
    v.on_set_seasons(move |on| later(move |_, s| s.change("seasons", switch(on))));
    v.on_set_each_screen(|on| {
        later(move |_, s| s.change("each_screen", if on { Setting::Flag(true) } else { Setting::Remove }))
    });
    v.on_set_cache_limit(|i| later(move |_, s| s.change("cache_mb", Setting::Number(LIMITS[i.clamp(0, 3) as usize]))));
    v.on_clear_cache(|| {
        later(|m, s| {
            s.clear_cache();
            m.measure_cache(s);
        })
    });
    v.on_set_adaptive(|on| {
        later(move |m, _| {
            {
                let mut config = m.config.borrow_mut();
                config.set("appearance", "adaptive_color", &Setting::Flag(on));
                if let Err(e) = config.save() {
                    log!("settings not saved: {e}");
                }
            }
            engine::command(tray::RELOAD);
        })
    });
    v.on_give_back(|| later(|_, s| s.give_back()));
    v.on_set_saver(|on| later(move |_, s| s.use_as_saver(on)));
    v.on_set_saver_wait(|i| {
        later(move |_, s| {
            if let Some((minutes, _)) = saver::WAITS.get(i as usize) {
                s.set_saver_wait(*minutes);
            }
        })
    });
    v.on_set_saver_interval(|i| {
        later(move |_, s| {
            if let Some((seconds, _)) = saver::SECONDS.get(i as usize) {
                s.change("saver_seconds", Setting::Number(*seconds));
            }
        })
    });
    v.on_set_saver_choice(|i| {
        later(move |_, s| {
            let id = (i as usize).checked_sub(1).and_then(|i| s.choices().0.get(i).map(|c| c.0.clone()));
            s.change("saver_collection", id.map_or(Setting::Remove, Setting::Text));
        })
    });
    v.on_show_saver(|| later(|_, _| saver::show_now()));
    v.on_screen_off(|| later(|_, _| power::screen_off()));
}

impl Manager {
    fn measure_cache(&self, s: &Studio) {
        let (cache, tx, news) = (s.cache().clone(), self.jobs.0.clone(), self.on_news);
        std::thread::spawn(move || {
            let _ = tx.send(Job::CacheSize(cache.bytes()));
            news();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shapes_have_their_usual_names() {
        let expect = [
            ((3840, 2160), "16:9"),
            ((1080, 1920), "9:16"),
            ((2400, 2400), "1:1"),
            ((3440, 1440), "2.39:1"),
            ((0, 5), ""),
        ];
        expect.iter().for_each(|((w, h), name)| assert_eq!(shape(*w, *h), *name));
        assert_eq!(shape(100, 700), "1:7.00");
    }

    #[test]
    fn filters_go_by_shape() {
        let p = |width, height| Photo { width, height, ..Default::default() };
        assert!(passes(Some(&p(1600, 900)), 1) && !passes(Some(&p(1600, 900)), 2));
        assert!(passes(Some(&p(900, 1600)), 2) && passes(Some(&p(1000, 1000)), 3));
        assert!(passes(None, 0) && !passes(None, 1) && !passes(Some(&p(0, 0)), 3));
        assert_eq!((nearest(&CROPS, 0.28), nearest(&LIMITS, 9000.0)), (1, 3));
    }
}
