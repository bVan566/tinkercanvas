//! Decides how much work the engine should be doing. Pure policy.

/// Ordered by how much work each state allows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Activity {
    /// No sampling, no rendering.
    #[default]
    Suspended,
    /// Covered by other windows: no rendering, occasional sampling.
    Background,
    /// Normal monitoring and presentation.
    Active,
}

/// Conditions that apply to every widget.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Conditions {
    pub paused: bool,
    pub hidden: bool,
    pub locked: bool,
    pub editing: bool,
}

/// What surrounds one widget on the desktop.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Surroundings {
    /// A fullscreen application owns this widget's monitor.
    pub fullscreen: bool,
    pub covered: bool,
}

/// In the background, sample on every nth tick.
pub const BACKGROUND_DIVISOR: u32 = 5;
/// While a fullscreen application runs, only look for its end this often.
const FULLSCREEN_WATCH_MS: u32 = 2000;

impl Conditions {
    pub fn activity(&self, s: Surroundings) -> Activity {
        if self.paused || self.hidden || self.locked {
            Activity::Suspended
        } else if self.editing {
            Activity::Active
        } else if s.fullscreen {
            Activity::Suspended
        } else if s.covered {
            Activity::Background
        } else {
            Activity::Active
        }
    }

    /// Timer period for an overall activity, or `None` when only an external
    /// event can end the suspension.
    pub fn tick_ms(&self, overall: Activity, interval_ms: u32) -> Option<u32> {
        match overall {
            Activity::Suspended if self.paused || self.hidden || self.locked => None,
            Activity::Suspended => Some(FULLSCREEN_WATCH_MS),
            _ => Some(interval_ms),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLEAR: Surroundings = Surroundings { fullscreen: false, covered: false };
    const GAME: Surroundings = Surroundings { fullscreen: true, covered: true };
    const COVERED: Surroundings = Surroundings { fullscreen: false, covered: true };

    #[test]
    fn surroundings_set_the_state() {
        let c = Conditions::default();
        assert_eq!(c.activity(CLEAR), Activity::Active);
        assert_eq!(c.activity(COVERED), Activity::Background);
        assert_eq!(c.activity(GAME), Activity::Suspended);
        // A game on one monitor leaves widgets on another running.
        assert_eq!(c.activity(GAME).max(c.activity(CLEAR)), Activity::Active);
    }

    #[test]
    fn explicit_suspension_stops_the_timer() {
        for c in [
            Conditions { paused: true, ..Default::default() },
            Conditions { hidden: true, ..Default::default() },
            Conditions { locked: true, editing: true, ..Default::default() },
        ] {
            assert_eq!(c.activity(CLEAR), Activity::Suspended);
            assert_eq!(c.tick_ms(Activity::Suspended, 1000), None);
        }
        let c = Conditions::default();
        assert_eq!(c.tick_ms(Activity::Suspended, 1000), Some(2000));
        assert_eq!(c.tick_ms(Activity::Active, 1000), Some(1000));
    }
}
