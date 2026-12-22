//! A docked strip that stays out of sight until the pointer rests against its
//! edge of the screen, and leaves again once the pointer has.

use crate::native::sensor::Sensor;
use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant};

/// How long the pointer must rest at the edge. Reaching for a window's tabs or
/// its close button, which end there too, is over sooner.
const REST: Duration = Duration::from_millis(200);
/// How long the strip stays after the pointer has left it.
const LINGER: Duration = Duration::from_millis(400);
/// How long it shows itself at first, so that one knows where it went.
const PEEK: Duration = Duration::from_millis(2500);
const SLIDE: Duration = Duration::from_millis(160);
/// How often the pointer is looked at while something is about to happen.
pub const WATCH_MS: u32 = 50;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Away,
    /// The pointer has been at the edge since then.
    Touched(Instant),
    /// It is there for something else, such as clicking a window's tab.
    Passed,
    Out,
    /// The pointer left the strip then.
    Leaving(Instant),
}

/// Where the pointer is and what it is doing.
#[derive(Clone, Copy, Debug, Default)]
pub struct Pointer {
    pub at_edge: bool,
    pub over_strip: bool,
    pub pressed: bool,
    /// The strip is in use otherwise: a panel or menu of it is open.
    pub busy: bool,
}

impl State {
    pub fn out(self) -> bool {
        matches!(self, State::Out | State::Leaving(_))
    }

    pub fn next(self, p: Pointer, now: Instant) -> State {
        let wanted = p.over_strip || p.busy;
        match self {
            State::Touched(_) | State::Passed if !p.at_edge => State::Away,
            State::Touched(_) if p.pressed => State::Passed,
            State::Touched(since) if now.saturating_duration_since(since) >= REST => State::Out,
            State::Out if !wanted => State::Leaving(now),
            State::Leaving(_) if wanted => State::Out,
            State::Leaving(since) if now.saturating_duration_since(since) >= LINGER => State::Away,
            same => same,
        }
    }
}

pub struct Tuck {
    on: Cell<bool>,
    pub state: Cell<State>,
    /// How much of the strip has slid in, from 0 to 1.
    shown: Cell<f32>,
    stepped: Cell<Instant>,
    pub sensor: RefCell<Option<Sensor>>,
}

impl Default for Tuck {
    fn default() -> Self {
        Self {
            on: Cell::default(),
            state: Cell::new(State::Out),
            shown: Cell::new(1.0),
            stepped: Cell::new(Instant::now()),
            sensor: RefCell::default(),
        }
    }
}

impl Tuck {
    pub fn on(&self) -> bool {
        self.on.get()
    }

    /// Returns whether that is a change.
    pub fn set_on(&self, on: bool) -> bool {
        if self.on.replace(on) == on {
            return false;
        }
        if on {
            self.peek();
        } else {
            self.state.set(State::Out);
            self.shown.set(1.0);
            self.sensor.take();
        }
        true
    }

    /// Shows the strip for a moment.
    pub fn peek(&self) {
        self.state.set(State::Leaving(Instant::now() + PEEK));
    }

    /// At once, without sliding.
    pub fn put_away(&self) {
        if self.on() {
            self.state.set(State::Away);
            self.shown.set(0.0);
        }
    }

    /// Nothing of it is on the screen.
    pub fn gone(&self) -> bool {
        self.on() && self.shown.get() == 0.0
    }

    /// Nothing of it is on the screen, nor about to be.
    pub fn resting(&self) -> bool {
        self.gone() && !self.state.get().out()
    }

    /// Moves the slide on. The share of the strip to show now, if that changed.
    pub fn step(&self, animate: bool) -> Option<f32> {
        let now = Instant::now();
        // The wait before a slide is not part of it.
        let passed = (now - self.stepped.replace(now)).min(Duration::from_millis(33));
        let to = if self.state.get().out() { 1.0 } else { 0.0 };
        let from = self.shown.get();
        if !self.on() || from == to {
            return None;
        }
        let by = if animate { passed.as_secs_f32() / SLIDE.as_secs_f32() } else { 1.0 };
        let shown = if to > from { (from + by).min(to) } else { (from - by).max(to) };
        self.shown.set(shown);
        Some(1.0 - (1.0 - shown).powi(3))
    }

    pub fn sliding(&self) -> bool {
        self.on() && self.shown.get() != if self.state.get().out() { 1.0 } else { 0.0 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOWHERE: Pointer = Pointer { at_edge: false, over_strip: false, pressed: false, busy: false };
    const EDGE: Pointer = Pointer { at_edge: true, over_strip: true, ..NOWHERE };

    #[test]
    fn resting_at_the_edge_brings_it_out() {
        let t = Instant::now();
        let touched = State::Touched(t);
        assert_eq!(touched.next(EDGE, t + REST / 2), touched);
        assert_eq!(touched.next(EDGE, t + REST), State::Out);
        assert_eq!(touched.next(NOWHERE, t + REST), State::Away);
    }

    #[test]
    fn a_click_at_the_edge_is_meant_for_the_window_there() {
        let t = Instant::now();
        let passed = State::Touched(t).next(Pointer { pressed: true, ..EDGE }, t + REST);
        assert_eq!(passed, State::Passed);
        assert_eq!(passed.next(EDGE, t + REST * 9), State::Passed); // until the pointer has left
        assert_eq!(passed.next(NOWHERE, t + REST * 9), State::Away);
    }

    #[test]
    fn it_leaves_a_moment_after_the_pointer() {
        let t = Instant::now();
        assert_eq!(State::Out.next(EDGE, t), State::Out);
        assert_eq!(State::Out.next(Pointer { busy: true, ..NOWHERE }, t), State::Out);
        let leaving = State::Out.next(NOWHERE, t);
        assert_eq!(leaving, State::Leaving(t));
        assert_eq!(leaving.next(EDGE, t + LINGER), State::Out);
        assert_eq!(leaving.next(NOWHERE, t + LINGER / 2), leaving);
        assert_eq!(leaving.next(NOWHERE, t + LINGER), State::Away);
        assert_eq!(State::Leaving(t + PEEK).next(NOWHERE, t + LINGER), State::Leaving(t + PEEK));
    }

    #[test]
    fn it_slides_out_and_rests() {
        let tuck = Tuck::default();
        assert!(!tuck.gone() && tuck.step(true).is_none());
        assert!(tuck.set_on(true) && !tuck.set_on(true));
        tuck.state.set(State::Away);
        assert!(tuck.sliding() && !tuck.resting());
        assert_eq!(tuck.step(false), Some(0.0));
        assert!(tuck.resting());
        tuck.peek();
        assert!(tuck.gone() && !tuck.resting());
        assert!(tuck.set_on(false) && !tuck.gone());
    }
}
