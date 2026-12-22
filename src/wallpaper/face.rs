//! The current wallpaper with the slideshow's controls: the desktop module,
//! and the panel that opens from Stealth Mode's status bar.

use super::{ID, saver, studio, window};
use crate::picture;
use crate::settings::{SAVER_LABEL, SCREEN_OFF_LABEL};
use crate::widgets::ui::{self, Paper, WallpaperPanel, WallpaperWidget};
use engine::native::power;
use engine::widgets::{MenuItem, Options, Setting, Widget, defer, store};
use slint::{ComponentHandle, ModelRc, PlatformError, SharedString, VecModel};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;

const PLAY: u32 = 1;
const NEXT: u32 = 2;
const PREVIOUS: u32 = 3;
const SHUFFLE: u32 = 4;
const FAVOURITE: u32 = 5;
const STUDIO: u32 = 6;
const SAVER: u32 = 7;
const SCREEN_OFF: u32 = 8;
/// One for each of [`MINUTES`].
const EVERY: u32 = 20;
/// One for each of [`PARTS`].
const PART: u32 = 40;
/// One for each collection, in the order listed.
const COLLECTION: u32 = 100;

/// How often the wallpaper may change, in minutes.
pub const MINUTES: [(f64, &str); 9] = [
    (1.0, "Every minute"),
    (5.0, "Every 5 minutes"),
    (15.0, "Every 15 minutes"),
    (30.0, "Every 30 minutes"),
    (60.0, "Every hour"),
    (180.0, "Every 3 hours"),
    (360.0, "Every 6 hours"),
    (720.0, "Every 12 hours"),
    (1440.0, "Every day"),
];

/// What can be left out of the module, in `hide`.
const PARTS: [(&str, &str); 7] = [
    ("picture", "Picture"),
    ("collection", "Collection"),
    ("steps", "Previous and next"),
    ("play", "Play and pause"),
    ("shuffle", "Shuffle"),
    ("favourite", "Favourite"),
    ("studio", "Open Wallpaper Studio"),
];

/// A window with `Paper` from `ui/wallpaper.slint`.
trait View: 'static {
    fn paper(&self) -> Paper<'_>;
    fn theme(&self) -> ui::Theme<'_>;
    /// The room for the picture, in pixels.
    fn art(&self) -> (u32, u32);
    fn show(&self) -> Result<(), PlatformError>;
}

macro_rules! view {
    ($view:ty) => {
        impl View for $view {
            fn paper(&self) -> Paper<'_> {
                self.global()
            }
            fn theme(&self) -> ui::Theme<'_> {
                self.global()
            }
            fn art(&self) -> (u32, u32) {
                let scale = self.window().scale_factor();
                let pixels = |v: f32| (v * scale).round().max(1.0) as u32;
                (pixels(self.get_art_width()), pixels(self.get_art_height()))
            }
            fn show(&self) -> Result<(), PlatformError> {
                ComponentHandle::show(self)
            }
        }
    };
}
view!(WallpaperWidget);
view!(WallpaperPanel);

struct Face<V: View> {
    view: V,
    shown: Cell<u32>,
    /// The picture in the view, and the size it was made for.
    picture: RefCell<Option<(PathBuf, (u32, u32))>>,
    hidden: RefCell<Vec<String>>,
}

pub fn module() -> Result<Box<dyn Widget>, PlatformError> {
    Ok(Box::new(Face::on(WallpaperWidget::new()?)))
}

pub fn panel() -> Result<Box<dyn Widget>, PlatformError> {
    Ok(Box::new(Face::on(WallpaperPanel::new()?)))
}

/// Not inside the click itself: what it changes may redraw this very view.
fn later(f: impl Fn(&super::Studio) + Clone + 'static) {
    defer(move || {
        if let Some(s) = studio() {
            f(&s);
        }
    });
}

fn toggle_favourite(s: &super::Studio) {
    if let Some(path) = s.glance().path {
        s.toggle_favourite(&path);
    }
}

fn play_choice(s: &super::Studio, i: usize) {
    if let Some((id, _)) = s.choices().0.get(i) {
        s.play(id);
    }
}

impl<V: View> Face<V> {
    fn on(view: V) -> Self {
        let p = view.paper();
        p.on_previous(|| later(|s| s.previous()));
        p.on_next(|| later(|s| s.next()));
        p.on_toggle_play(|| later(|s| s.toggle_play()));
        p.on_toggle_shuffle(|| later(|s| s.toggle_shuffle()));
        p.on_toggle_favourite(|| later(toggle_favourite));
        p.on_choose(|i| later(move |s| play_choice(s, i as usize)));
        p.on_open(|| defer(window::open));
        p.on_show_saver(|| defer(saver::show_now));
        p.on_screen_off(|| defer(power::screen_off));
        let face = Self { view, shown: Cell::new(0), picture: RefCell::default(), hidden: RefCell::default() };
        face.refresh();
        face
    }

    fn refresh(&self) {
        let Some(s) = studio() else { return };
        let g = s.glance();
        if self.shown.replace(s.revision()) != s.revision() {
            let p = self.view.paper();
            p.set_title(g.title.as_str().into());
            let season = if g.seasonal { " · in season" } else { "" };
            p.set_collection(format!("{}{season}", g.collection).into());
            p.set_empty(g.empty);
            p.set_playing(g.playing);
            p.set_shuffle(g.shuffle);
            p.set_favourite(g.favourite);
            p.set_can_go_back(g.can_go_back);
            p.set_problem(g.problem.as_str().into());
            let (choices, active) = s.choices();
            p.set_active(choices.iter().position(|c| c.0 == active).map_or(-1, |i| i as i32));
            let names = choices.iter().map(|c| SharedString::from(&c.1));
            p.set_collections(ModelRc::new(VecModel::from_iter(names)));
        }
        let want = g.small.map(|p| (p, self.view.art()));
        if *self.picture.borrow() != want {
            let image = want.as_ref().and_then(|(path, (w, h))| {
                let pixels = picture::decode(&std::fs::read(path).ok()?, *w, *h).ok()?;
                Some(pixels.rounded(*h as f32 * 0.05).image())
            });
            self.view.paper().set_has_picture(image.is_some());
            self.view.paper().set_picture(image.unwrap_or_default());
            self.picture.replace(want);
        }
    }

    fn show_parts(&self) {
        let hidden = self.hidden.borrow();
        let on = |part: &str| !hidden.iter().any(|h| h == part);
        let p = self.view.paper();
        p.set_show_picture(on("picture"));
        p.set_show_collection(on("collection"));
        p.set_show_steps(on("steps"));
        p.set_show_play(on("play"));
        p.set_show_shuffle(on("shuffle"));
        p.set_show_favourite(on("favourite"));
        p.set_show_studio(on("studio"));
    }
}

/// An ampersand would underline the next letter.
fn plain(name: &str) -> String {
    name.replace('&', "&&")
}

impl<V: View> Widget for Face<V> {
    fn configure(&self, options: &Options) {
        self.hidden.replace(options.list("hide").unwrap_or_default());
        self.show_parts();
        self.refresh();
    }

    /// A change to the slideshow and a new size are both noticed here.
    fn poll(&self) {
        self.refresh();
    }

    fn menu(&self) -> Vec<MenuItem> {
        let Some(s) = studio() else { return Vec::new() };
        let g = s.glance();
        let mut menu = Vec::new();
        if !g.empty {
            let (choices, active) = s.choices();
            let names = choices.iter().zip(COLLECTION..);
            let minutes = s.prefs().minutes;
            menu.extend([
                MenuItem::item(NEXT, "Next wallpaper"),
                MenuItem::item(PREVIOUS, "Previous wallpaper"),
                MenuItem::check(PLAY, "Slideshow", g.playing),
                MenuItem::check(SHUFFLE, "Shuffle", g.shuffle),
                MenuItem::submenu(
                    "Change",
                    MINUTES.iter().zip(EVERY..).map(|((m, n), id)| MenuItem::check(id, *n, *m == minutes)).collect(),
                ),
                MenuItem::submenu(
                    "Collection",
                    names.map(|((id, name), n)| MenuItem::check(n, plain(name), *id == active)).collect(),
                ),
            ]);
            if g.path.is_some() {
                menu.push(MenuItem::check(FAVOURITE, "Favourite", g.favourite));
            }
        }
        let hidden = self.hidden.borrow();
        let part = |((id, name), n): (&(&str, &str), u32)| MenuItem::check(n, *name, !hidden.iter().any(|h| h == id));
        menu.extend([
            MenuItem::submenu("Show", PARTS.iter().zip(PART..).map(part).collect()),
            MenuItem::item(STUDIO, "Wallpaper Studio…"),
            MenuItem::item(SAVER, SAVER_LABEL),
            MenuItem::item(SCREEN_OFF, SCREEN_OFF_LABEL),
        ]);
        menu
    }

    fn choose(&self, id: u32) {
        match id {
            PLAY => later(|s| s.toggle_play()),
            NEXT => later(|s| s.next()),
            PREVIOUS => later(|s| s.previous()),
            SHUFFLE => later(|s| s.toggle_shuffle()),
            FAVOURITE => later(toggle_favourite),
            STUDIO => defer(window::open),
            SAVER => defer(saver::show_now),
            SCREEN_OFF => defer(power::screen_off),
            COLLECTION.. => later(move |s| play_choice(s, (id - COLLECTION) as usize)),
            PART.. => {
                let Some((part, _)) = PARTS.get((id - PART) as usize) else { return };
                let mut hidden = self.hidden.borrow().clone();
                if hidden.iter().any(|h| h == part) {
                    hidden.retain(|h| h != part);
                } else {
                    hidden.push((*part).to_owned());
                }
                store(ID, vec![("hide", if hidden.is_empty() { Setting::Remove } else { Setting::List(hidden) })]);
            }
            EVERY.. => {
                if let Some((minutes, _)) = MINUTES.get((id - EVERY) as usize) {
                    later(move |s| s.change("minutes", Setting::Number(*minutes)));
                }
            }
            _ => {}
        }
    }

    fn apply_theme(&self, t: &engine::theme::Theme) {
        engine::push_theme!(self.view.theme(), t);
    }

    fn set_state(&self, editing: bool, paused: bool) {
        self.view.theme().set_editing(editing);
        self.view.theme().set_paused(paused);
    }

    fn show(&self) -> Result<(), PlatformError> {
        self.view.show()
    }
}
