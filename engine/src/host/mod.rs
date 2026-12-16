//! Application lifecycle and widget management.
//!
//! One thread owns every window. The host reacts to Windows messages, keeps the
//! shared tick running only as fast as [`activity`] allows, and passes readings
//! to the widgets. State lives in `Cell`s and short `RefCell` borrows because
//! many Win32 calls re-enter a window procedure before returning.

mod activity;

use crate::app::{Services, app};
use crate::config::{ConfigStore, Placement};
use crate::layout::{self, Edges, PhysicalRect, Rect};
use crate::log;
use crate::monitor::{MonitorService, Reading, Topic};
use crate::native::display::{self, Display};
use crate::native::glass::Glass;
use crate::native::startup;
use crate::native::tray::{self, Tray};
use crate::native::window::{Level, WidgetWindow, WindowDelegate};
use crate::native::{self, desktop, renderer};
use crate::theme::{SystemLook, Theme};
use crate::widgets::{Spec, Widget};
use activity::{Activity, BACKGROUND_DIVISOR, Conditions, Surroundings};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::{Rc, Weak};
use std::sync::atomic::{AtomicIsize, Ordering};
use std::time::Duration;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::RemoteDesktop::{
    NOTIFY_FOR_THIS_SESSION, WTSRegisterSessionNotification, WTSUnRegisterSessionNotification,
};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, w};

const WM_APP_TRAY: u32 = WM_APP + 1;
const WM_APP_STORAGE: u32 = WM_APP + 2;
const WM_APP_SURROUNDINGS: u32 = WM_APP + 3;
const WM_APP_MODULE: u32 = WM_APP + 4;

const TIMER_TICK: usize = 1;
/// Re-checks surroundings once window animations have finished.
const TIMER_SETTLE: usize = 2;
const SETTLE_MS: u32 = 300;
/// Enough processor time for a meaningful first CPU figure.
const FIRST_SAMPLE_MS: u32 = 250;
/// Frame interval while a bar or ring is moving.
const FRAME_MS: u32 = 33;

/// Margin of the default widget stack from the work area's corner.
const DEFAULT_MARGIN: f32 = 24.0;

thread_local! {
    static HOST: RefCell<Option<Rc<Host>>> = const { RefCell::new(None) };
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
}

struct Host {
    hwnd: HWND,
    this: Weak<Host>,
    // Dropped in order: windows before the compositor they use.
    slots: RefCell<Vec<Rc<Slot>>>,
    glass: Option<Glass>,
    config: Rc<RefCell<ConfigStore>>,
    /// Where the application's module keeps its own data.
    data_dir: PathBuf,
    theme: RefCell<Theme>,
    monitor: RefCell<MonitorService>,
    displays: RefCell<Vec<Display>>,
    tray: RefCell<Option<Tray>>,
    conditions: Cell<Conditions>,
    activity: Cell<Activity>,
    ticks: Cell<u32>,
    /// Frames presented since start, reported on exit.
    frames: Cell<u64>,
    tick_ms: Cell<Option<u32>>,
    taskbar_created: u32,
}

pub fn run(config_path: PathBuf, open: bool) -> Result<()> {
    renderer::install();
    // Before any window exists, so input and timers are ready for composition.
    let glass = Glass::new().inspect_err(|e| log!("glass unavailable: {e}")).ok();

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
        monitor: RefCell::new(MonitorService::new(wake_for_storage)),
        displays: RefCell::new(display::enumerate()),
        tray: RefCell::default(),
        conditions: Cell::default(),
        activity: Cell::default(),
        ticks: Cell::new(0),
        frames: Cell::new(0),
        tick_ms: Cell::new(None),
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
            let wait = if self.render() {
                FRAME_MS
            } else {
                slint::platform::duration_until_next_timer_update()
                    .map_or(u32::MAX, |d| d.as_millis().clamp(1, u32::MAX as u128 - 1) as u32)
            };
            unsafe { MsgWaitForMultipleObjectsEx(None, wait, QS_ALLINPUT, MWMO_INPUTAVAILABLE) };
        }
    }

    /// A copy of the list, so no borrow is held across Win32 calls.
    fn slots(&self) -> Vec<Rc<Slot>> {
        self.slots.borrow().clone()
    }

    /// Draws what changed. Returns whether an animation wants another frame.
    fn render(&self) -> bool {
        let mut animating = false;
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
        for spec in offered() {
            if !self.config.borrow().widget(spec.id, &mut warnings).enabled {
                continue;
            }
            match existing.iter().find(|s| s.spec.id == spec.id) {
                Some(s) => next.push(s.clone()),
                None => next.push(Rc::new(self.create_slot(spec)?)),
            }
        }
        warnings.iter().for_each(|w| log!("{w}"));
        drop(self.slots.replace(next));
        drop(existing); // disabled widgets close here
        self.apply_look();
        Ok(())
    }

    fn create_slot(&self, spec: &'static Spec) -> Result<Slot> {
        let (widget, adapter) = renderer::with_adapter(spec.create)?;
        let delegate: Weak<dyn WindowDelegate> = self.this.clone();
        let window = WidgetWindow::new(spec.id, adapter, delegate)?;
        widget.show()?;
        Ok(Slot { spec, widget, window, place: Cell::default(), activity: Cell::new(Activity::Active) })
    }

    /// Applies theme, state and placement to every widget.
    fn apply_look(&self) {
        let theme = self.theme.borrow().clone();
        let c = self.conditions.get();
        for s in self.slots() {
            s.widget.apply_theme(&theme);
            s.widget.set_state(c.editing, c.paused);
            if let Err(e) = s.window.set_glass(self.glass.as_ref().filter(|_| theme.glass)) {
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
        for s in self.slots() {
            let saved = self.config.borrow().widget(s.spec.id, &mut Vec::new()).placement;
            let (index, rect) = match saved {
                Some(p) => (displays.iter().position(|d| d.id == p.monitor).unwrap_or(0), p.rect),
                None => (0, default_rect(s.spec, displays[0].area())),
            };
            let d = &displays[index];
            let rect = rect.clamped(d.area(), layout::scaled_min(s.spec.min_size, theme.interface_scale));
            s.place.set((index, rect));
            let scale = d.scale * theme.interface_scale;
            s.window.arrange(rect.to_physical(d.origin(), d.scale), scale, theme.corner_radius);
            // New text or colours may need drawing even where nothing moved.
            s.window.draw();
        }
    }

    fn reveal(&self) {
        let visible = !self.conditions.get().hidden;
        for s in self.slots() {
            s.window.draw();
            s.window.set_visible(visible);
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
        let topics: Vec<Topic> = self
            .slots()
            .iter()
            .filter(|s| s.activity.get() >= Activity::Background)
            .filter_map(|s| s.widget.topic())
            .collect();
        let readings = self.monitor.borrow_mut().sample(&topics);
        readings.iter().for_each(|r| self.distribute(r));
    }

    fn distribute(&self, reading: &Reading) {
        for s in self.slots() {
            if s.widget.topic() == Some(reading.topic()) {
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
            slots.iter().filter(|s| s.window.level() != level).for_each(|s| s.window.set_level(level));
        }

        let displays = self.displays.borrow().clone();
        for s in &slots {
            let around = if looking { self.surroundings(s, &survey, &displays) } else { Surroundings::default() };
            s.activity.set(c.activity(around));
        }
        let next = slots.iter().map(|s| s.activity.get()).max().unwrap_or_default();
        let last = self.activity.replace(next);
        if next != last {
            log!("{last:?} -> {next:?}");
            if last == Activity::Suspended {
                self.monitor.borrow_mut().resume();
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
        let Some(d) = displays.get(slot.place.get().0) else { return Surroundings::default() };
        if desktop::fullscreen_on(survey, d.bounds) {
            return Surroundings { fullscreen: true, covered: true };
        }
        let above = survey.iter().take_while(|w| w.hwnd != slot.window.hwnd());
        let covers = above.filter(|w| w.opaque && w.kind != desktop::Kind::Widget).map(|w| w.rect);
        Surroundings { fullscreen: false, covered: layout::fully_covered(slot.window.bounds(), covers) }
    }

    fn wanted_tick(&self) -> Option<u32> {
        let interval = self.config.borrow().current.monitoring.interval_ms;
        self.conditions.get().tick_ms(self.activity.get(), interval)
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
        if c == before {
            return;
        }
        self.conditions.set(c);
        for s in self.slots() {
            s.widget.set_state(c.editing, c.paused);
            s.window.draw(); // suspended widgets are otherwise not drawn
            if c.hidden != before.hidden {
                s.window.set_visible(!c.hidden);
            }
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
            tray::RELOAD => self.reload(),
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
            _ => {}
        }
    }

    fn reload(&self) {
        let warnings = self.config.borrow_mut().reload();
        warnings.iter().for_each(|w| log!("{w}"));
        self.theme.replace(resolve_theme(&self.config.borrow(), self.glass.is_some()));
        self.apply_monitoring();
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
        let theme = resolve_theme(&self.config.borrow(), self.glass.is_some());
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
                post: |value| post_to_host(WM_APP_MODULE, value),
            });
        }
    }

    /// Something came to the front or was minimized.
    fn surroundings_changed(&self) {
        let c = self.conditions.get();
        if !(c.hidden || c.locked) {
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
            WM_APP_SURROUNDINGS => self.surroundings_changed(),
            WM_APP_STORAGE => {
                let reading = self.monitor.borrow_mut().take_storage();
                if let Some(r) = reading {
                    self.distribute(&r);
                }
            }
            WM_APP_MODULE => {
                if let Some(m) = app().module {
                    m.message(w.0);
                }
            }
            WM_APP_TRAY if matches!(l.0 as u32 & 0xffff, WM_CONTEXTMENU | WM_LBUTTONUP) => {
                let c = self.conditions.get();
                if let Some(t) = &*self.tray.borrow() {
                    let startup = startup::enabled(app(), crate::explicit_config().as_deref());
                    let _ = t.show_menu(c.editing, c.paused, startup);
                }
            }
            WM_COMMAND => self.command(w.0 as u16),
            WM_DISPLAYCHANGE | WM_SETTINGCHANGE | WM_DPICHANGED => self.environment_changed(),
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

fn post_to_host(msg: u32, w: usize) {
    let hwnd = HWND(HOST_HWND.load(Ordering::Relaxed) as *mut _);
    let _ = unsafe { PostMessageW(Some(hwnd), msg, WPARAM(w), LPARAM(0)) };
}

fn wake_for_storage() {
    post_to_host(WM_APP_STORAGE, 0);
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
