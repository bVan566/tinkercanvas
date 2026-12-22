//! Application lifecycle and widget management.
//!
//! One thread owns every window. The host reacts to Windows messages, keeps the
//! shared tick running only as fast as [`activity`] allows, and passes readings
//! to the widgets. State lives in `Cell`s and short `RefCell` borrows because
//! many Win32 calls re-enter a window procedure before returning.

mod activity;
mod tuck;

use crate::app::{Services, app};
use crate::config::{ConfigStore, Mode, Placement};
use crate::layout::{self, Edges, PhysicalRect, Rect};
use crate::log;
use crate::monitor::{MonitorService, Reading, Topic};
use crate::native::appbar::Edge;
use crate::native::display::{self, Display};
use crate::native::glass::Glass;
use crate::native::sensor::{self, Sensor};
use crate::native::startup;
use crate::native::tray::{self, Tray};
use crate::native::wallpaper::Watcher;
use crate::native::window::{Level, WidgetWindow, WindowDelegate};
use crate::native::{self, desktop, menu, renderer};
use crate::theme::{SystemLook, Theme};
use crate::widgets::{MenuItem, Setting, Spec, Widget};
use activity::{Activity, BACKGROUND_DIVISOR, Conditions, Surroundings};
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::rc::{Rc, Weak};
use std::sync::atomic::{AtomicIsize, Ordering};
use std::time::{Duration, Instant};
use tuck::{Pointer, State, Tuck};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::RemoteDesktop::{
    NOTIFY_FOR_THIS_SESSION, WTSRegisterSessionNotification, WTSUnRegisterSessionNotification,
};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON};
use windows::Win32::UI::Shell::{ABN_FULLSCREENAPP, ABN_POSCHANGED};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, w};

const WM_APP_TRAY: u32 = WM_APP + 1;
const WM_APP_FINISHED: u32 = WM_APP + 2;
const WM_APP_SURROUNDINGS: u32 = WM_APP + 3;
const WM_APP_MODULE: u32 = WM_APP + 4;
const WM_APP_DEFERRED: u32 = WM_APP + 5;
const WM_APP_WAKE: u32 = WM_APP + 6;
const WM_APP_WALLPAPER: u32 = WM_APP + 7;
const WM_APP_DOCK: u32 = WM_APP + 8;

/// Entries the engine adds to every widget's right-click menu, above the
/// widgets' own ids.
const MENU_EDIT: u32 = 0xF001;
const MENU_REMOVE: u32 = 0xF002;
const MENU_SETTINGS: u32 = 0xF003;
const MENU_MODE: u32 = 0xF004;

const TIMER_TICK: usize = 1;
/// Re-checks surroundings once window animations have finished.
const TIMER_SETTLE: usize = 2;
const SETTLE_MS: u32 = 300;
/// Follows the pointer while a strip that hides is out, or about to be.
const TIMER_EDGE: usize = 3;
/// Enough processor time for a meaningful first CPU figure.
const FIRST_SAMPLE_MS: u32 = 250;
/// Frame interval while a bar or ring is moving.
const FRAME_MS: u32 = 33;
/// The same while a strip slides in or out.
const SLIDE_FRAME_MS: u32 = 10;
/// How long widgets take to move to the colours of a new wallpaper.
const FADE: Duration = Duration::from_millis(600);

/// Stealth Mode lies in front of other windows, so unlike widgets it never
/// rests behind them. It reads no more often than this instead.
const STEALTH_MIN_INTERVAL_MS: u32 = 2000;
/// With the strip out of sight only the date is followed.
const TUCKED_TICK_MS: u32 = 30_000;
/// GPU readings cost the most to collect.
const STEALTH_GPU_EVERY: Duration = Duration::from_secs(5);

/// Between a popup and the strip it belongs to, in layout units.
const POPUP_GAP: f32 = 6.0;

/// Margin of the default widget stack from the work area's corner.
const DEFAULT_MARGIN: f32 = 24.0;

thread_local! {
    static HOST: RefCell<Option<Rc<Host>>> = const { RefCell::new(None) };
    /// Work queued by [`defer`], run in order from the host's own message.
    static DEFERRED: RefCell<VecDeque<Box<dyn FnOnce()>>> = RefCell::default();
}

fn current() -> Option<Rc<Host>> {
    HOST.with(|h| h.try_borrow().ok().and_then(|h| h.clone()))
}

pub(crate) fn defer(f: Box<dyn FnOnce()>) {
    DEFERRED.with(|q| q.borrow_mut().push_back(f));
    post_to_host(WM_APP_DEFERRED, 0);
}

pub(crate) fn wake() {
    post_to_host(WM_APP_WAKE, 0);
}

pub(crate) fn store_settings(id: &'static str, changes: Vec<(&'static str, Setting)>) {
    defer(Box::new(move || {
        if let Some(h) = current() {
            h.store_settings(id, &changes);
        }
    }));
}

/// Once the current message has been handled: the click that asks for it comes
/// from a window this may close.
pub(crate) fn toggle_popup(id: &'static str, at: f32) {
    if let Some(h) = current() {
        h.toggle_popup(id, at);
    }
}

fn run_deferred() {
    // One at a time, so that work may queue more work.
    while let Some(f) = DEFERRED.with(|q| q.borrow_mut().pop_front()) {
        f();
    }
}
/// The host window, for callbacks that arrive without context.
static HOST_HWND: AtomicIsize = AtomicIsize::new(0);

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

struct Slot {
    spec: &'static Spec,
    widget: Box<dyn Widget>,
    window: Rc<WidgetWindow>,
    /// Where the widget currently is: display index and layout rectangle.
    place: Cell<(usize, Rect)>,
    activity: Cell<Activity>,
    /// A fullscreen application has its monitor. Widgets lie beneath one
    /// anyway; a docked window is hidden for it.
    yielding: Cell<bool>,
    tuck: Tuck,
}

impl Slot {
    fn docked(&self) -> bool {
        self.window.level() == Level::Docked
    }

    fn popup(&self) -> bool {
        self.window.level() == Level::Popup
    }

    fn set_visible(&self, visible: bool) {
        let may = visible && !(self.docked() && self.yielding.get());
        if let Some(s) = &*self.tuck.sensor.borrow() {
            s.set_on(may && self.tuck.gone() && self.tuck.state.get() == State::Away);
        }
        self.window.set_visible(may && !self.tuck.gone());
    }
}

struct Host {
    hwnd: HWND,
    this: Weak<Host>,
    // Dropped in order: windows before the compositor they use.
    slots: RefCell<Vec<Rc<Slot>>>,
    glass: Option<Rc<Glass>>,
    config: Rc<RefCell<ConfigStore>>,
    /// Where the application's module keeps its own data.
    data_dir: PathBuf,
    theme: RefCell<Theme>,
    /// Only while adaptive colour is on.
    wallpaper: RefCell<Option<Watcher>>,
    /// The look being left for `theme`, and since when. `None` nearly always.
    fade: RefCell<Option<(Theme, Instant)>>,
    monitor: RefCell<MonitorService>,
    displays: RefCell<Vec<Display>>,
    tray: RefCell<Option<Tray>>,
    conditions: Cell<Conditions>,
    activity: Cell<Activity>,
    ticks: Cell<u32>,
    /// Frames presented since start, reported on exit.
    frames: Cell<u64>,
    tick_ms: Cell<Option<u32>>,
    /// When Stealth Mode last asked for GPU readings, and how often since it began.
    gpu_asked: Cell<(Option<Instant>, u32)>,
    /// Where along its strip a popup was asked for, in the strip's units.
    popup_at: Cell<f32>,
    menu_open: Cell<bool>,
    taskbar_created: u32,
}

pub fn run(config_path: PathBuf, open: bool) -> Result<()> {
    renderer::install();
    // Before any window exists, so input and timers are ready for composition.
    let glass = Glass::new().inspect_err(|e| log!("glass unavailable: {e}")).ok().map(Rc::new);

    let hwnd = create_host_window()?;
    HOST_HWND.store(hwnd.0 as isize, Ordering::Relaxed);
    let data_dir = config_path.with_file_name(app().module.map_or("data", |m| m.data_folder()));
    let (config, warnings) = ConfigStore::open(config_path);
    warnings.iter().for_each(|w| log!("{w}"));
    let theme = resolve_theme(&config, glass.is_some());

    let host = Rc::new_cyclic(|this| Host {
        hwnd,
        this: this.clone(),
        slots: RefCell::default(),
        glass,
        theme: RefCell::new(theme),
        wallpaper: RefCell::default(),
        fade: RefCell::default(),
        monitor: RefCell::new(MonitorService::new(wake_for_readings)),
        displays: RefCell::new(display::enumerate()),
        tray: RefCell::default(),
        conditions: Cell::default(),
        activity: Cell::default(),
        ticks: Cell::new(0),
        frames: Cell::new(0),
        tick_ms: Cell::new(None),
        gpu_asked: Cell::default(),
        popup_at: Cell::default(),
        menu_open: Cell::default(),
        taskbar_created: unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) },
        config: Rc::new(RefCell::new(config)),
        data_dir,
    });
    HOST.set(Some(host.clone()));
    host.start()?;
    if open && let Some(m) = app().module {
        m.open();
    }
    let hooks = hook_surroundings();

    host.message_loop();

    for h in hooks {
        let _ = unsafe { UnhookWinEvent(h) };
    }
    if let Some(m) = app().module {
        m.stop();
    }
    HOST.set(None);
    host.tray.take();
    host.slots.take(); // destroys the widget windows
    log!("stopped after {} ticks and {} frames", host.ticks.get(), host.frames.get());
    Ok(())
}

impl Host {
    fn start(&self) -> Result<()> {
        unsafe {
            let _ = WTSRegisterSessionNotification(self.hwnd, NOTIFY_FOR_THIS_SESSION);
        }
        self.follow_wallpaper();
        self.apply_monitoring();
        self.sync_widgets()?;
        self.start_module();
        // Readings that need no waiting are in the very first frame.
        self.sample();
        self.reveal();
        log!("{} widgets visible {:.0} ms after process start", self.slots().len(), native::process_age_ms());
        match Tray::new(self.hwnd, WM_APP_TRAY, self.theme.borrow().accent, app()) {
            Ok(t) => drop(self.tray.replace(Some(t))),
            Err(e) => log!("tray icon unavailable: {e}"),
        }
        self.assess();
        self.start_tick(FIRST_SAMPLE_MS);
        Ok(())
    }

    fn message_loop(&self) {
        let mut msg = MSG::default();
        loop {
            // Before handling messages: an animation started by one begins at
            // Slint's current tick, which must not be left over from the last wake-up.
            slint::platform::update_timers_and_animations();
            unsafe {
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    if msg.message == WM_QUIT {
                        return;
                    }
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            slint::platform::update_timers_and_animations();
            let animating = self.render();
            let wait = if self.step_slides() {
                SLIDE_FRAME_MS
            } else if animating {
                FRAME_MS
            } else {
                slint::platform::duration_until_next_timer_update()
                    .map_or(u32::MAX, |d| d.as_millis().clamp(1, u32::MAX as u128 - 1) as u32)
            };
            unsafe { MsgWaitForMultipleObjectsEx(None, wait, QS_ALLINPUT, MWMO_INPUTAVAILABLE) };
        }
    }

    /// Stealth only if the application has one.
    fn mode(&self) -> Mode {
        if app().stealth.is_empty() { Mode::Canvas } else { self.config.borrow().current.mode }
    }

    /// A copy of the list, so no borrow is held across Win32 calls.
    fn slots(&self) -> Vec<Rc<Slot>> {
        self.slots.borrow().clone()
    }

    /// Draws what changed. Returns whether an animation wants another frame.
    fn render(&self) -> bool {
        let mut animating = self.step_fade();
        for s in self.slots().iter().filter(|s| s.activity.get() == Activity::Active) {
            self.frames.set(self.frames.get() + s.window.draw() as u64);
            animating |= s.window.animating();
        }
        animating | app().module.is_some_and(|m| m.draw())
    }

    // --- Widgets ---------------------------------------------------------

    /// Creates, removes and arranges widgets to match the configuration.
    fn sync_widgets(&self) -> Result<()> {
        let mut warnings = Vec::new();
        let mut next = Vec::new();
        let existing = self.slots();
        let (specs, level) = match self.mode() {
            Mode::Canvas => (app().widgets, Level::Bottom),
            Mode::Stealth => (app().stealth, Level::Docked),
        };
        for spec in specs {
            if !self.config.borrow().widget(spec.id, spec.default_enabled, &mut warnings).enabled {
                continue;
            }
            match existing.iter().find(|s| s.spec.id == spec.id) {
                Some(s) => next.push(s.clone()),
                None => next.push(Rc::new(self.create_slot(spec, level)?)),
            }
        }
        warnings.iter().for_each(|w| log!("{w}"));
        if self.mode() == Mode::Stealth {
            next.extend(existing.iter().filter(|s| s.popup()).cloned());
        }
        for s in &next {
            let options = self.config.borrow().widget_options(s.spec.id);
            s.widget.configure(&options);
        }
        drop(self.slots.replace(next));
        drop(existing); // disabled widgets close here
        self.apply_look();
        Ok(())
    }

    fn create_slot(&self, spec: &'static Spec, level: Level) -> Result<Slot> {
        let (widget, adapter) = renderer::with_adapter(spec.create)?;
        let delegate: Weak<dyn WindowDelegate> = self.this.clone();
        let window = WidgetWindow::new(spec.id, level, adapter, delegate)?;
        widget.show()?;
        let activity = Cell::new(Activity::Active);
        Ok(Slot {
            spec,
            widget,
            window,
            place: Cell::default(),
            activity,
            yielding: Cell::default(),
            tuck: Tuck::default(),
        })
    }

    fn toggle_popup(&self, id: &str, at: f32) {
        let open = self.slots().iter().any(|s| s.spec.id == id);
        self.close_popups();
        let c = self.conditions.get();
        let spec = app().popups.iter().find(|s| s.id == id);
        let Some(spec) = spec.filter(|_| !open && !c.hidden && !c.locked && self.mode() == Mode::Stealth) else {
            return;
        };
        self.popup_at.set(at);
        let slot = match self.create_slot(spec, Level::Popup) {
            Ok(s) => Rc::new(s),
            Err(e) => return log!("{id} could not be opened: {e}"),
        };
        let options = self.config.borrow().widget_options(id);
        slot.widget.configure(&options);
        self.slots.borrow_mut().push(slot.clone());
        self.apply_look();
        self.sample(); // figures are there in its first frame
        slot.window.draw();
        slot.set_visible(true);
        slot.window.take_focus();
        self.assess();
    }

    fn close_popups(&self) {
        let (open, rest): (Vec<_>, Vec<_>) = self.slots().into_iter().partition(|s| s.popup());
        if !open.is_empty() {
            self.slots.replace(rest);
            drop(open); // closes the windows, with nothing borrowed
            self.assess();
        }
    }

    /// Applies theme, state and placement to every widget.
    fn apply_look(&self) {
        self.fade.take();
        let theme = self.theme.borrow().clone();
        let c = self.conditions.get();
        for s in self.slots() {
            s.widget.apply_theme(&theme);
            s.widget.set_state(c.editing, c.paused);
            if let Err(e) = s.window.set_glass(self.glass.as_deref().filter(|_| theme.glass)) {
                log!("glass failed for {}: {e}", s.spec.id);
            }
        }
        self.arrange();
    }

    /// Puts each widget at its saved or default place. If its monitor is gone
    /// it is shown on the primary one, and the saved assignment is kept.
    fn arrange(&self) {
        let displays = self.displays.borrow().clone();
        if displays.is_empty() {
            return; // no monitor right now; WM_DISPLAYCHANGE will follow
        }
        let theme = self.theme.borrow().clone();
        let slots = self.slots();
        let saved: Vec<_> =
            slots.iter().map(|s| self.config.borrow().widget(s.spec.id, true, &mut Vec::new()).placement).collect();
        // Widgets that were never placed go where nothing else is, on the
        // primary monitor, after those that were.
        let mut taken: Vec<Rect> = Vec::new();
        let order =
            (0..slots.len()).filter(|i| saved[*i].is_some()).chain((0..slots.len()).filter(|i| saved[*i].is_none()));
        for i in order {
            let s = &slots[i];
            if s.docked() {
                self.dock(s, &displays, &theme);
                continue;
            }
            if s.popup() {
                continue; // below, once its strip has its place
            }
            let min = layout::scaled_min(s.spec.min_size, theme.interface_scale);
            let (index, rect) = match &saved[i] {
                Some(p) => (displays.iter().position(|d| d.id == p.monitor).unwrap_or(0), p.rect),
                None => {
                    let area = displays[0].area();
                    let free = layout::free_spot(area, s.spec.default_size, DEFAULT_MARGIN, &taken);
                    (0, free.unwrap_or_else(|| default_rect(s.spec, area)))
                }
            };
            let d = &displays[index];
            let rect = rect.clamped(d.area(), min);
            if index == 0 {
                taken.push(rect);
            }
            s.place.set((index, rect));
            let scale = d.scale * theme.interface_scale;
            s.window.arrange(rect.to_physical(d.origin(), d.scale), scale, theme.corner_radius);
            // New text or colours may need drawing even where nothing moved.
            s.window.draw();
        }
        let Some(strip) = slots.iter().find(|s| s.docked()) else { return };
        let index = strip.place.get().0;
        for s in slots.iter().filter(|s| s.popup()) {
            let d = &displays[index];
            let scale = d.scale * theme.interface_scale;
            let px = |v: f32| (v * scale).round() as i32;
            let size = (px(s.spec.default_size.0), px(s.spec.default_size.1));
            // Its own place, as the strip may be on its way in.
            let along = strip.place.get().1.to_physical(d.origin(), d.scale);
            let centre = along.left + px(self.popup_at.get());
            let rect = layout::beside(along, d.bounds, size, px(POPUP_GAP), centre);
            s.place.set((index, Rect::from_physical(rect, d.origin(), d.scale)));
            s.window.arrange(rect, scale, theme.corner_radius);
            s.window.draw();
        }
    }

    /// Puts a docked window along its edge, the whole width of its monitor.
    /// While everything is hidden its place is given back to other windows.
    fn dock(&self, s: &Slot, displays: &[Display], theme: &Theme) {
        let options = self.config.borrow().widget_options(s.spec.id);
        let edge = Edge::from_setting(options.text("edge"));
        let index = options.text("monitor").and_then(|m| displays.iter().position(|d| d.id == m)).unwrap_or(0);
        let d = &displays[index];
        let scale = d.scale * theme.interface_scale;
        let thickness = (s.spec.default_size.1 * scale).round() as i32;
        // Along the bottom the pointer has the taskbar to find.
        let hides = edge == Edge::Top && options.flag("autohide").unwrap_or(true);
        let changed = s.tuck.set_on(hides);
        if hides {
            let mut sensor = s.tuck.sensor.borrow_mut();
            if sensor.is_none() {
                match Sensor::new(self.hwnd) {
                    Ok(new) => *sensor = Some(new),
                    Err(e) => {
                        log!("the bar cannot hide: {e}");
                        drop(sensor);
                        s.tuck.set_on(false);
                    }
                }
            }
        }
        if let Some(sensor) = &*s.tuck.sensor.borrow() {
            sensor.place(d.bounds);
        }
        if changed && hides {
            self.follow_pointer();
        }
        let rect = if self.conditions.get().hidden || s.tuck.on() {
            s.window.release();
            edge.strip(d.bounds, thickness)
        } else {
            s.window.reserve(edge, d.bounds, thickness)
        };
        s.place.set((index, Rect::from_physical(rect, d.origin(), d.scale)));
        s.window.arrange(rect, scale, 0.0);
        s.window.draw();
    }

    // --- Strips that hide ------------------------------------------------

    /// Looks where the pointer is until every strip rests out of sight.
    fn follow_pointer(&self) {
        unsafe { SetTimer(Some(self.hwnd), TIMER_EDGE, tuck::WATCH_MS, None) };
    }

    fn edge_touched(&self) {
        for s in self.slots().iter().filter(|s| s.tuck.resting() && s.tuck.state.get() == State::Away) {
            s.tuck.state.set(State::Touched(Instant::now()));
            s.set_visible(!self.conditions.get().hidden); // clicks go to the window there
            self.follow_pointer();
        }
    }

    fn pointer_moved(&self) {
        let slots = self.slots();
        let hiding = || slots.iter().filter(|s| s.tuck.on());
        for s in hiding() {
            let before = s.tuck.state.get();
            let next = before.next(self.pointer(s), Instant::now());
            if next == before {
                continue;
            }
            if next.out() && !before.out() {
                self.assess(); // a video may have gone fullscreen unannounced
                if s.yielding.get() || self.conditions.get().hidden {
                    s.tuck.state.set(State::Passed);
                    continue;
                }
                s.tuck.state.set(next);
                s.widget.poll();
                s.window.draw();
                self.assess();
            } else {
                s.tuck.state.set(next);
            }
            s.set_visible(!self.conditions.get().hidden);
        }
        if hiding().all(|s| s.tuck.state.get() == State::Away) {
            let _ = unsafe { KillTimer(Some(self.hwnd), TIMER_EDGE) };
        }
    }

    fn pointer(&self, s: &Slot) -> Pointer {
        let mut at = POINT::default();
        let (index, place) = s.place.get();
        let displays = self.displays.borrow();
        let Some(d) = displays.get(index).filter(|_| unsafe { GetCursorPos(&mut at) }.is_ok()) else {
            return Pointer::default(); // no pointer, as while the screen is locked
        };
        let strip = place.to_physical(d.origin(), d.scale);
        let along = (strip.left..strip.right).contains(&at.x);
        let down = |key: i32| unsafe { GetAsyncKeyState(key) } < 0;
        Pointer {
            at_edge: along && (strip.top..strip.top + sensor::THICKNESS).contains(&at.y),
            over_strip: along && (strip.top..strip.bottom).contains(&at.y),
            pressed: down(VK_LBUTTON.0.into()) || down(VK_RBUTTON.0.into()),
            busy: self.menu_open.get() || s.window.held() || self.slots.borrow().iter().any(|s| s.popup()),
        }
    }

    /// Moves strips that are sliding. Returns whether one goes on.
    fn step_slides(&self) -> bool {
        let animate = self.theme.borrow().animate;
        let slots = self.slots();
        for s in slots.iter().filter(|s| s.tuck.on()) {
            if let Some(share) = s.tuck.step(animate) {
                s.window.slide(share);
                s.set_visible(!self.conditions.get().hidden);
                if s.tuck.resting() {
                    self.assess(); // it needs no more readings
                }
            }
        }
        slots.iter().any(|s| s.tuck.sliding())
    }

    fn reveal(&self) {
        let visible = !self.conditions.get().hidden;
        for s in self.slots() {
            s.window.draw();
            s.set_visible(visible);
        }
    }

    // --- Monitoring ------------------------------------------------------

    fn apply_monitoring(&self) {
        let every = self.config.borrow().current.monitoring.storage_interval_s;
        let mut m = self.monitor.borrow_mut();
        m.set_storage_interval(Duration::from_secs(every.into()));
        m.invalidate_storage();
    }

    fn sample(&self) {
        let mut topics: Vec<Topic> = self
            .slots()
            .iter()
            .filter(|s| s.activity.get() >= Activity::Background)
            .flat_map(|s| s.widget.topics())
            .collect();
        if self.mode() == Mode::Stealth && topics.contains(&Topic::Gpu) {
            // The first two start the measurement, so they are not held back.
            let (last, times) = self.gpu_asked.get();
            if times < 2 || last.is_none_or(|t| t.elapsed() >= STEALTH_GPU_EVERY) {
                self.gpu_asked.set((Some(Instant::now()), times.saturating_add(1)));
            } else {
                topics.retain(|t| *t != Topic::Gpu);
            }
        }
        let readings = self.monitor.borrow_mut().sample(&topics);
        readings.iter().for_each(|r| self.distribute(r));
        self.poll();
    }

    /// Lets widgets that gather their own data collect it, while they can be seen.
    fn poll(&self) {
        for s in self.slots().iter().filter(|s| s.activity.get() >= Activity::Background) {
            s.widget.poll();
        }
    }

    // --- Widget settings and menus ---------------------------------------

    fn store_settings(&self, id: &str, changes: &[(&'static str, Setting)]) {
        let options = {
            let mut config = self.config.borrow_mut();
            for (key, setting) in changes {
                config.set_widget_setting(id, key, setting);
            }
            if let Err(e) = config.save() {
                log!("setting of {id} not saved: {e}");
            }
            config.widget_options(id)
        };
        if let Some(s) = self.slots().iter().find(|s| s.spec.id == id) {
            s.widget.configure(&options);
            s.widget.poll();
            s.window.draw();
            if s.docked() {
                self.arrange(); // it may have another edge
            }
        }
    }

    /// Turns a widget on or off, as from the tray's Widgets menu. A widget
    /// turned on keeps the place it is first given, so it stays put when
    /// others move.
    fn set_widget_enabled(&self, id: &str, on: bool) {
        {
            let mut config = self.config.borrow_mut();
            config.set_enabled(id, on);
            if let Err(e) = config.save() {
                log!("widget setting not saved: {e}");
            }
        }
        if let Err(e) = self.sync_widgets() {
            log!("widget could not be created: {e}");
        }
        if on {
            let unplaced = self.config.borrow().widget(id, true, &mut Vec::new()).placement.is_none();
            let slot = self.slots().into_iter().find(|s| s.spec.id == id);
            if let Some(s) = slot.filter(|_| unplaced) {
                let (index, rect) = s.place.get();
                let monitor = self.displays.borrow().get(index).map(|d| d.id.clone());
                if let Some(monitor) = monitor {
                    let mut config = self.config.borrow_mut();
                    config.set_placement(id, &Placement { monitor, rect });
                    if let Err(e) = config.save() {
                        log!("layout not saved: {e}");
                    }
                }
            }
            self.change_conditions(|c| c.hidden = false);
        }
        log!("{id} widget {}", if on { "on" } else { "off" });
        self.sample();
        self.reveal();
        self.assess();
    }

    fn widget_menu(&self, id: &str) {
        let Some(slot) = self.slots().into_iter().find(|s| s.spec.id == id) else { return };
        let mut items = slot.widget.menu();
        if !items.is_empty() {
            items.push(MenuItem::Separator);
        }
        let settings = app().module.and_then(|m| m.widget_menu_label());
        if let Some(label) = settings {
            items.push(MenuItem::item(MENU_SETTINGS, label));
        }
        if slot.docked() {
            items.push(MenuItem::item(MENU_MODE, "Switch to Canvas Mode"));
        } else {
            items.push(MenuItem::item(MENU_EDIT, "Edit layout"));
            items.push(MenuItem::item(MENU_REMOVE, format!("Remove {} widget", slot.spec.name)));
        }
        self.menu_open.set(true);
        let choice = menu::popup(self.hwnd, &items);
        self.menu_open.set(false);
        match choice {
            Some(MENU_MODE) => post_command(tray::TOGGLE_MODE),
            Some(MENU_EDIT) => self.change_conditions(|c| (c.editing, c.hidden) = (true, false)),
            Some(MENU_REMOVE) => self.set_widget_enabled(slot.spec.id, false),
            Some(MENU_SETTINGS) => {
                let id = slot.spec.id;
                self.start_module();
                defer(Box::new(move || {
                    if let Some(m) = app().module {
                        m.open_for(id);
                    }
                }));
            }
            // After the menu has fully closed, in case the choice opens a dialog.
            Some(choice) => defer(Box::new(move || slot.widget.choose(choice))),
            None => {}
        }
    }

    fn distribute(&self, reading: &Reading) {
        for s in self.slots() {
            if s.widget.topics().contains(&reading.topic()) {
                s.widget.update(reading);
            }
        }
    }

    fn on_tick(&self) {
        slint::platform::update_timers_and_animations();
        self.assess();
        let n = self.ticks.get().wrapping_add(1);
        self.ticks.set(n);
        match self.activity.get() {
            Activity::Active => self.sample(),
            Activity::Background if n.is_multiple_of(BACKGROUND_DIVISOR) => self.sample(),
            _ => {}
        }
        if let Some(m) = app().module {
            m.tick();
        }
        // Modal drag and menu loops bypass our own loop, so draw here as well.
        self.render();
    }

    // --- Activity --------------------------------------------------------

    /// Re-evaluates surroundings, window level and activity.
    fn assess(&self) {
        let slots = self.slots();
        let c = self.conditions.get();
        let handles: Vec<HWND> = slots.iter().map(|s| s.window.hwnd()).collect();
        // Nothing around us matters while everything is off.
        let looking = !(c.hidden || c.locked || handles.is_empty());
        let survey = if looking { desktop::survey(&handles) } else { Vec::new() };

        if looking {
            let level = if c.editing || desktop::desktop_raised(&survey) { Level::Raised } else { Level::Bottom };
            slots
                .iter()
                .filter(|s| !s.docked() && !s.popup() && s.window.level() != level)
                .for_each(|s| s.window.set_level(level));
        }

        let displays = self.displays.borrow().clone();
        for s in &slots {
            let mut around = if looking { self.surroundings(s, &survey, &displays) } else { Surroundings::default() };
            if looking && s.docked() {
                s.yielding.set(around.fullscreen);
                if around.fullscreen {
                    s.tuck.put_away();
                }
                s.set_visible(true);
            }
            if s.tuck.resting() {
                around = Surroundings { fullscreen: true, covered: true }; // as good as
            }
            s.activity.set(c.activity(around));
        }
        let next = slots.iter().map(|s| s.activity.get()).max().unwrap_or_default();
        let last = self.activity.replace(next);
        if next != last {
            // One that hides does this too often to mention.
            if !slots.iter().any(|s| s.tuck.on()) {
                log!("{last:?} -> {next:?}");
            }
            if last == Activity::Suspended {
                self.monitor.borrow_mut().resume();
                self.gpu_asked.take();
                if let Some(m) = app().module {
                    m.resumed(); // something may have changed meanwhile
                }
                self.start_tick(FIRST_SAMPLE_MS);
            } else if next == Activity::Active {
                self.start_tick(1); // refresh stale figures at once
            }
        }
        self.settle_tick();
    }

    fn surroundings(&self, slot: &Slot, survey: &[desktop::TopLevel], displays: &[Display]) -> Surroundings {
        if slot.popup() {
            return Surroundings::default(); // in front of everything for as long as it is open
        }
        let Some(d) = displays.get(slot.place.get().0) else { return Surroundings::default() };
        if desktop::fullscreen_on(survey, d.bounds) {
            return Surroundings { fullscreen: true, covered: true };
        }
        if slot.docked() {
            // Only this lies over one; nothing else covers it.
            let fullscreen = desktop::fullscreen_in_front(survey, d.bounds);
            return Surroundings { fullscreen, covered: fullscreen };
        }
        let above = survey.iter().take_while(|w| w.hwnd != slot.window.hwnd());
        let covers = above.filter(|w| w.opaque && w.kind != desktop::Kind::Widget).map(|w| w.rect);
        Surroundings { fullscreen: false, covered: layout::fully_covered(slot.window.bounds(), covers) }
    }

    fn wanted_tick(&self) -> Option<u32> {
        let mut interval = self.config.borrow().current.monitoring.interval_ms;
        if self.mode() == Mode::Stealth {
            interval = interval.max(STEALTH_MIN_INTERVAL_MS);
        }
        let tick = self.conditions.get().tick_ms(self.activity.get(), interval);
        let slots = self.slots.borrow();
        let resting = !slots.is_empty() && slots.iter().all(|s| s.tuck.resting() && !s.yielding.get());
        tick.map(|ms| if resting { TUCKED_TICK_MS } else { ms })
    }

    /// Starts the tick with a one-off first delay. The first tick then finds
    /// the regular period differs and adopts it.
    fn start_tick(&self, first_ms: u32) {
        if self.wanted_tick().is_some() {
            self.set_timer(Some(first_ms));
        }
    }

    /// Brings the timer in line with the current activity.
    fn settle_tick(&self) {
        let want = self.wanted_tick();
        // A short first delay in progress is replaced only by the tick itself.
        let starting = self.tick_ms.get().is_some_and(|ms| ms <= FIRST_SAMPLE_MS && Some(ms) != want);
        if want.is_none() || (want != self.tick_ms.get() && !starting) {
            self.set_timer(want);
        }
    }

    fn set_timer(&self, ms: Option<u32>) {
        if self.tick_ms.replace(ms) == ms {
            return;
        }
        unsafe {
            match ms {
                // Tolerance lets Windows batch our wake-up with others.
                Some(ms) => drop(SetCoalescableTimer(Some(self.hwnd), TIMER_TICK, ms, None, ms / 10)),
                None => drop(KillTimer(Some(self.hwnd), TIMER_TICK)),
            }
        }
    }

    fn change_conditions(&self, f: impl FnOnce(&mut Conditions)) {
        let before = self.conditions.get();
        let mut c = before;
        f(&mut c);
        c.editing &= self.mode() == Mode::Canvas; // docked windows have no layout to edit
        if c == before {
            return;
        }
        self.conditions.set(c);
        if c.hidden || c.locked {
            self.close_popups();
        }
        for s in self.slots() {
            s.widget.set_state(c.editing, c.paused);
            s.window.draw(); // suspended widgets are otherwise not drawn
            if c.hidden != before.hidden {
                if c.hidden {
                    s.tuck.put_away();
                } else if s.tuck.on() {
                    s.tuck.peek();
                    self.follow_pointer();
                }
                s.set_visible(!c.hidden);
            }
        }
        if c.hidden != before.hidden && self.slots().iter().any(|s| s.docked()) {
            self.arrange(); // takes the screen edge, or gives it back
        }
        self.assess();
    }

    // --- Commands and system events --------------------------------------

    fn command(&self, id: u16) {
        match id {
            tray::SHOW_ALL => self.change_conditions(|c| c.hidden = false),
            tray::HIDE_ALL => self.change_conditions(|c| (c.hidden, c.editing) = (true, false)),
            tray::TOGGLE_EDIT => self.change_conditions(|c| {
                c.editing = !c.editing;
                c.hidden &= !c.editing;
            }),
            tray::START_EDIT => self.change_conditions(|c| (c.editing, c.hidden) = (true, false)),
            tray::RELOAD => self.reload(),
            tray::TOGGLE_MODE => self.toggle_mode(),
            tray::TOGGLE_PAUSE => self.change_conditions(|c| c.paused = !c.paused),
            tray::OPEN => {
                self.start_module();
                app().module.inspect(|m| m.open());
            }
            tray::ABOUT => {
                self.start_module();
                app().module.inspect(|m| m.about());
            }
            tray::TOGGLE_STARTUP => {
                let config = crate::explicit_config();
                let on = !startup::enabled(app(), config.as_deref());
                match startup::set(app(), on, config.as_deref()) {
                    Ok(()) => log!("start with Windows {}", if on { "on" } else { "off" }),
                    Err(e) => log!("start with Windows could not be changed: {e}"),
                }
            }
            tray::EXIT => drop(unsafe { DestroyWindow(self.hwnd) }),
            n if (tray::WINDOW_FIRST..tray::WIDGET_FIRST).contains(&n) => {
                self.start_module();
                app().module.inspect(|m| m.open_window((n - tray::WINDOW_FIRST) as usize));
            }
            n if n >= tray::WIDGET_FIRST => {
                if let Some(spec) = app().widgets.get((n - tray::WIDGET_FIRST) as usize) {
                    let on = self.config.borrow().widget(spec.id, spec.default_enabled, &mut Vec::new()).enabled;
                    self.set_widget_enabled(spec.id, !on);
                }
            }
            _ => {}
        }
    }

    fn toggle_mode(&self) {
        let next = if self.mode() == Mode::Canvas { Mode::Stealth } else { Mode::Canvas };
        {
            let mut config = self.config.borrow_mut();
            config.set("desktop", "mode", &Setting::Text(next.name().into()));
            if let Err(e) = config.save() {
                log!("mode not saved: {e}");
                return; // reloading would bring the old one back
            }
        }
        self.change_conditions(|c| (c.editing, c.hidden) = (false, false));
        self.reload();
        log!("{} mode", next.name());
    }

    /// Starts or stops taking colours from the wallpaper, as configured.
    fn follow_wallpaper(&self) {
        let on = self.config.borrow().current.appearance.adaptive_color;
        let mut watcher = self.wallpaper.borrow_mut();
        if !on {
            *watcher = None;
        } else if watcher.is_none() {
            match Watcher::start(|| post_to_host(WM_APP_WALLPAPER, 0)) {
                Ok(w) => *watcher = Some(w),
                Err(e) => log!("adaptive colour unavailable: {e}"),
            }
        }
    }

    fn resolve_theme(&self) -> Theme {
        let config = self.config.borrow();
        let mut theme = resolve_theme(&config, self.glass.is_some());
        theme.paint(&config.current.appearance, self.wallpaper.borrow().as_ref().and_then(Watcher::palette));
        theme
    }

    /// The wallpaper has other colours. Nothing moves, so only those are applied.
    fn wallpaper_changed(&self) {
        let Some(palette) = self.wallpaper.borrow().as_ref().map(Watcher::palette) else { return };
        let mut theme = self.theme.borrow().clone();
        theme.paint(&self.config.borrow().current.appearance, palette);
        if theme == *self.theme.borrow() {
            return;
        }
        let (r, g, b) = theme.accent;
        log!("{} accent #{r:02x}{g:02x}{b:02x}", if palette.is_some() { "wallpaper" } else { "configured" });
        let before = self.shown_theme();
        self.theme.replace(theme.clone());
        self.fade.replace(theme.animate.then(|| (before, Instant::now())));
        if !self.step_fade() {
            self.show_colours();
        }
        if let Some(m) = app().module {
            m.refresh(&theme, false);
        }
    }

    /// The theme as it looks right now, part way through a fade.
    fn shown_theme(&self) -> Theme {
        let theme = self.theme.borrow();
        match &*self.fade.borrow() {
            Some((from, since)) => {
                let t = (since.elapsed().as_secs_f32() / FADE.as_secs_f32()).min(1.0);
                theme.blended(from, t * t * (3.0 - 2.0 * t))
            }
            None => theme.clone(),
        }
    }

    /// Moves a fade on. Returns whether it goes on; without one, or with no
    /// widget being drawn, there is nothing to wait for.
    fn step_fade(&self) -> bool {
        let Some(since) = self.fade.borrow().as_ref().map(|(_, since)| *since) else { return false };
        if since.elapsed() >= FADE || self.activity.get() != Activity::Active {
            self.fade.take();
            self.show_colours();
            return false;
        }
        let theme = self.shown_theme();
        self.slots().iter().for_each(|s| s.widget.apply_theme(&theme));
        true
    }

    /// Gives every widget the final colours, the ones not being drawn included:
    /// a paused widget can still be seen.
    fn show_colours(&self) {
        let theme = self.theme.borrow().clone();
        for s in self.slots() {
            s.widget.apply_theme(&theme);
            s.window.draw();
        }
    }

    fn reload(&self) {
        let warnings = self.config.borrow_mut().reload();
        warnings.iter().for_each(|w| log!("{w}"));
        self.follow_wallpaper();
        let theme = self.resolve_theme();
        self.theme.replace(theme);
        self.apply_monitoring();
        self.gpu_asked.take();
        self.change_conditions(|_| {}); // the mode may allow no editing
        if let Err(e) = self.sync_widgets() {
            log!("widget could not be created: {e}");
        }
        self.start_module();
        if let Some(m) = app().module {
            m.refresh(&self.theme.borrow().clone(), true);
        }
        self.sample();
        self.reveal();
        self.assess();
        log!("configuration reloaded");
    }

    /// Monitors, DPI, taskbar or visual preferences changed.
    fn environment_changed(&self) {
        let displays = display::enumerate();
        let theme = self.resolve_theme();
        if displays == *self.displays.borrow() && theme == *self.theme.borrow() {
            return;
        }
        self.displays.replace(displays);
        self.theme.replace(theme);
        self.apply_look();
        if let Some(m) = app().module {
            m.refresh(&self.theme.borrow().clone(), false);
        }
        self.assess();
    }

    fn start_module(&self) {
        if let Some(m) = app().module {
            m.start(Services {
                data_dir: self.data_dir.clone(),
                config: self.config.clone(),
                theme: self.theme.borrow().clone(),
                glass: self.glass.clone(),
                post: |value| post_to_host(WM_APP_MODULE, value),
            });
        }
    }

    /// Something came to the front or was minimized.
    fn surroundings_changed(&self) {
        let c = self.conditions.get();
        if !(c.hidden || c.locked) {
            // For a popup that Windows did not give the focus, so cannot lose it.
            let front = unsafe { GetForegroundWindow() };
            if self.slots().iter().any(|s| s.popup() && s.window.hwnd() != front) {
                self.close_popups();
            }
            self.assess();
            unsafe { SetTimer(Some(self.hwnd), TIMER_SETTLE, SETTLE_MS, None) };
        }
    }

    fn handle(&self, msg: u32, w: WPARAM, l: LPARAM) -> Option<LRESULT> {
        match msg {
            WM_TIMER if w.0 == TIMER_TICK => {
                // Adopt the regular period after a one-off first delay.
                if self.tick_ms.get() != self.wanted_tick() {
                    self.set_timer(self.wanted_tick());
                }
                self.on_tick();
            }
            WM_TIMER if w.0 == TIMER_SETTLE => {
                let _ = unsafe { KillTimer(Some(self.hwnd), TIMER_SETTLE) };
                self.assess();
            }
            WM_TIMER if w.0 == TIMER_EDGE => self.pointer_moved(),
            sensor::WM_TOUCHED => self.edge_touched(),
            WM_APP_SURROUNDINGS => self.surroundings_changed(),
            WM_APP_FINISHED => {
                let readings = self.monitor.borrow_mut().take_finished();
                readings.iter().for_each(|r| self.distribute(r));
            }
            WM_APP_MODULE => {
                if let Some(m) = app().module {
                    m.message(w.0);
                }
            }
            WM_APP_DEFERRED => run_deferred(),
            WM_APP_WAKE => self.poll(),
            WM_APP_WALLPAPER => self.wallpaper_changed(),
            WM_APP_DOCK => {
                self.displays.replace(display::enumerate());
                self.arrange();
            }
            WM_APP_TRAY if matches!(l.0 as u32 & 0xffff, WM_CONTEXTMENU | WM_LBUTTONUP) => {
                let c = self.conditions.get();
                let startup = startup::enabled(app(), crate::explicit_config().as_deref());
                let enabled: Vec<bool> = {
                    let config = self.config.borrow();
                    offered().map(|s| config.widget(s.id, s.default_enabled, &mut Vec::new()).enabled).collect()
                };
                if let Some(t) = &*self.tray.borrow() {
                    let _ = t.show_menu(self.mode(), c.editing, c.paused, startup, &enabled);
                }
            }
            WM_COMMAND => self.command(w.0 as u16),
            WM_DISPLAYCHANGE | WM_SETTINGCHANGE | WM_DPICHANGED => {
                // Another monitor may be the primary one now.
                if msg == WM_DISPLAYCHANGE
                    && let Some(w) = &*self.wallpaper.borrow()
                {
                    w.nudge();
                }
                self.environment_changed();
            }
            // A volume may have arrived or left.
            WM_DEVICECHANGE => {
                self.monitor.borrow_mut().invalidate_storage();
                return None;
            }
            WM_WTSSESSION_CHANGE => match w.0 as u32 {
                WTS_SESSION_LOCK => self.change_conditions(|c| c.locked = true),
                WTS_SESSION_UNLOCK => self.change_conditions(|c| c.locked = false),
                _ => {}
            },
            WM_CLOSE => drop(unsafe { DestroyWindow(self.hwnd) }),
            WM_DESTROY => unsafe {
                let _ = WTSUnRegisterSessionNotification(self.hwnd);
                PostQuitMessage(0);
            },
            m if m == self.taskbar_created => {
                if let Some(t) = &*self.tray.borrow() {
                    t.add();
                }
                let slots = self.slots();
                if slots.iter().any(|s| s.docked()) {
                    slots.iter().for_each(|s| s.window.forget_reservation());
                    self.arrange();
                }
            }
            _ => return None,
        }
        Some(LRESULT(0))
    }
}

impl WindowDelegate for Host {
    fn editing(&self) -> bool {
        self.conditions.get().editing
    }

    fn constrain(&self, id: &'static str, rect: PhysicalRect, edges: Edges) -> PhysicalRect {
        let displays = self.displays.borrow();
        let center = ((rect.left + rect.right) / 2, (rect.top + rect.bottom) / 2);
        let index = display::index_at(&displays, center.0, center.1);
        let Some(d) = displays.get(index) else { return rect };
        let slots = self.slots.borrow();
        let Some(slot) = slots.iter().find(|s| s.spec.id == id) else { return rect };
        let neighbours: Vec<Rect> =
            slots.iter().filter(|s| s.spec.id != id && s.place.get().0 == index).map(|s| s.place.get().1).collect();
        let min = layout::scaled_min(slot.spec.min_size, self.theme.borrow().interface_scale);
        let r = Rect::from_physical(rect, d.origin(), d.scale);
        layout::snap(r, edges, d.area(), min, &neighbours).to_physical(d.origin(), d.scale)
    }

    fn drag_finished(&self, id: &'static str, rect: PhysicalRect) {
        let displays = self.displays.borrow().clone();
        let index = display::index_at(&displays, (rect.left + rect.right) / 2, (rect.top + rect.bottom) / 2);
        let Some(d) = displays.get(index) else { return };
        // Back to whole layout units; physical rounding must not accumulate.
        let r = Rect::from_physical(rect, d.origin(), d.scale);
        let rect = Rect { x: r.x.round(), y: r.y.round(), w: r.w.round(), h: r.h.round() };
        let saved = {
            let mut config = self.config.borrow_mut();
            config.set_placement(id, &Placement { monitor: d.id.clone(), rect });
            config.save()
        };
        if let Err(e) = saved {
            log!("layout not saved: {e}");
        }
        self.arrange(); // settles the widget at its new monitor's DPI
    }

    fn context_menu(&self, id: &'static str) {
        // Outside the widget's own window procedure: a choice may close it.
        defer(Box::new(move || {
            if let Some(h) = current() {
                h.widget_menu(id);
            }
        }));
    }

    fn dismiss(&self, id: &'static str) {
        // Not from within its own window procedure.
        defer(Box::new(move || {
            if let Some(h) = current().filter(|h| h.slots().iter().any(|s| s.spec.id == id)) {
                h.close_popups();
            }
        }));
    }

    fn dock_news(&self, code: u32) {
        // Posted: this may arrive while Windows is answering a request of ours.
        match code {
            ABN_POSCHANGED => post_to_host(WM_APP_DOCK, 0),
            ABN_FULLSCREENAPP => post_to_host(WM_APP_SURROUNDINGS, 0),
            _ => {}
        }
    }
}

/// The widgets this application shows.
fn offered() -> impl Iterator<Item = &'static Spec> {
    app().widgets.iter()
}

/// Widgets stack down the right edge of the primary monitor until moved.
fn default_rect(spec: &Spec, area: (f32, f32)) -> Rect {
    let above = offered().take_while(|s| s.id != spec.id);
    let y = DEFAULT_MARGIN + above.map(|s| s.default_size.1 + layout::GAP).sum::<f32>();
    let (w, h) = spec.default_size;
    Rect { x: ((area.0 - w - DEFAULT_MARGIN) / layout::GRID).floor() * layout::GRID, y, w, h }
}

fn resolve_theme(config: &ConfigStore, blur_available: bool) -> Theme {
    let (transparency, animations) = native::visual_preferences();
    let look = SystemLook { transparency, animations, blur_available, font: native::interface_font() };
    let theme = Theme::resolve(&config.current.appearance, &look);
    log!(
        "Windows transparency {transparency}, animations {animations}; using glass {}, motion {}",
        theme.glass,
        theme.animate
    );
    theme
}

/// Sends a tray command to the host, as if chosen from its menu. From the UI thread.
pub(crate) fn post_command(id: u16) {
    post_to_host(WM_COMMAND, id as usize);
}

fn post_to_host(msg: u32, w: usize) {
    let hwnd = HWND(HOST_HWND.load(Ordering::Relaxed) as *mut _);
    let _ = unsafe { PostMessageW(Some(hwnd), msg, WPARAM(w), LPARAM(0)) };
}

fn wake_for_readings() {
    post_to_host(WM_APP_FINISHED, 0);
}

/// Asks to be told when the foreground window changes or a window is minimized
/// or restored. Delivered through our own message queue; nothing is injected.
fn hook_surroundings() -> Vec<HWINEVENTHOOK> {
    unsafe extern "system" fn changed(_: HWINEVENTHOOK, _: u32, _: HWND, _: i32, _: i32, _: u32, _: u32) {
        post_to_host(WM_APP_SURROUNDINGS, 0);
    }
    let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
    [(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND), (EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND)]
        .into_iter()
        .map(|(first, last)| unsafe { SetWinEventHook(first, last, None, Some(changed), 0, 0, flags) })
        .collect()
}

/// An invisible top-level window. Message-only windows miss the broadcasts
/// (display, settings, taskbar, devices) the host depends on.
fn create_host_window() -> windows::core::Result<HWND> {
    unsafe extern "system" fn proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        let host = HOST.with(|h| h.try_borrow().ok().and_then(|h| h.clone()));
        host.and_then(|h| h.handle(msg, w, l)).unwrap_or_else(|| unsafe { DefWindowProcW(hwnd, msg, w, l) })
    }
    let class = HSTRING::from(app().host_class);
    unsafe {
        let instance = native::instance();
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(proc),
            hInstance: instance,
            lpszClassName: PCWSTR(class.as_ptr()),
            ..Default::default()
        });
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            &class,
            &HSTRING::from(app().name),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance),
            None,
        )
    }
}
