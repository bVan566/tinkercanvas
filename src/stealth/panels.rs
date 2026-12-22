//! What opens from the status bar because it needs more room than a bar has:
//! a month calendar, the weather's forecast and the wallpaper with its
//! slideshow. Each exists only while it is open.

use crate::month::{Month, today};
use crate::widgets::clock::{date_text, locale_text};
use crate::widgets::ui::{self, CalendarDay, CalendarWindow};
use crate::widgets::weather;
use engine::widgets::{Spec, Widget};
use slint::{ComponentHandle, ModelRc, PlatformError, SharedString, VecModel};
use std::cell::Cell;
use std::rc::Rc;
use windows::Win32::Foundation::SYSTEMTIME;
use windows::Win32::Globalization::{ENUM_DATE_FORMATS_FLAGS, LOCALE_IFIRSTDAYOFWEEK, LOCALE_SSHORTESTDAYNAME1};

pub const CALENDAR: &str = "stealth.calendar";
pub const FORECAST: &str = "stealth.forecast";
pub const WALLPAPER: &str = "stealth.wallpaper";

pub const POPUPS: &[Spec] = &[
    Spec {
        id: CALENDAR,
        name: "Calendar",
        default_enabled: true,
        default_size: (264.0, 308.0),
        min_size: (264.0, 308.0),
        create: calendar,
    },
    Spec {
        id: FORECAST,
        name: "Forecast",
        default_enabled: true,
        default_size: (580.0, 314.0),
        min_size: (580.0, 314.0),
        create: weather::panel::create,
    },
    Spec {
        id: WALLPAPER,
        name: "Wallpaper",
        default_enabled: true,
        default_size: (500.0, 314.0),
        min_size: (500.0, 314.0),
        create: crate::wallpaper::face::panel,
    },
];

struct Calendar {
    view: CalendarWindow,
    month: Rc<Shown>,
}

fn calendar() -> Result<Box<dyn Widget>, PlatformError> {
    let view = CalendarWindow::new()?;
    let month = Rc::new(Shown::new());
    let names = month.names().into_iter().map(SharedString::from);
    view.set_day_names(ModelRc::new(VecModel::from_iter(names)));
    month.show(&view);
    let (weak, its) = (view.as_weak(), month.clone());
    view.on_turn_month(move |by| {
        if let Some(v) = weak.upgrade() {
            its.turn(by);
            its.show(&v);
        }
    });
    Ok(Box::new(Calendar { view, month }))
}

impl Widget for Calendar {
    fn poll(&self) {
        self.month.refresh(&self.view);
    }

    engine::theme_glue!(view, ui::Theme);
}

/// The month shown, which need not be this one.
struct Shown {
    month: Cell<Month>,
    today: Cell<(Month, i32)>,
    /// The day weeks begin with, from Sunday = 0.
    first: i32,
}

impl Shown {
    fn new() -> Self {
        let now = today();
        // Windows counts from Monday = 0.
        let first = locale_text(LOCALE_IFIRSTDAYOFWEEK, "6").parse().unwrap_or(6);
        Self { month: Cell::new(now.0), today: Cell::new(now), first: (first + 1) % 7 }
    }

    /// Short names of the days, from the first of the week.
    fn names(&self) -> Vec<String> {
        // Windows names them from Monday.
        (0..7).map(|i| locale_text(LOCALE_SSHORTESTDAYNAME1 + ((self.first + 6 + i) % 7) as u32, "")).collect()
    }

    /// Zero goes back to the current month.
    fn turn(&self, by: i32) {
        self.month.set(if by == 0 { self.today.get().0 } else { self.month.get().plus(by) });
    }

    fn show(&self, view: &CalendarWindow) {
        let month = self.month.get();
        let at = SYSTEMTIME { wYear: month.year as u16, wMonth: month.month as u16, wDay: 1, ..Default::default() };
        view.set_month(date_text(&at, Some("MMMM yyyy"), ENUM_DATE_FORMATS_FLAGS(0)).into());
        view.set_days(ModelRc::new(VecModel::from(days(month, self.first, self.today.get()))));
    }

    /// Follows the date past midnight, and the month with it if it was shown.
    fn refresh(&self, view: &CalendarWindow) {
        let (now, before) = (today(), self.today.get());
        if now != before {
            self.today.set(now);
            if self.month.get() == before.0 {
                self.month.set(now.0);
            }
            self.show(view);
        }
    }
}

/// Six weeks of cells, with blank ones around the month.
fn days(month: Month, first: i32, today: (Month, i32)) -> Vec<CalendarDay> {
    let blank = (month.weekday(1) - first).rem_euclid(7);
    let cell = |i: i32| {
        let day = i - blank + 1;
        let day = if (1..=month.days()).contains(&day) { day } else { 0 };
        CalendarDay { day, today: day > 0 && today == (month, day) }
    };
    (0..42).map(cell).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn months_fill_six_weeks() {
        let december = Month { year: 2026, month: 12 };
        let from_sunday = days(december, 0, (december, 19));
        assert_eq!(from_sunday.len(), 42);
        assert_eq!((from_sunday[1].day, from_sunday[2].day), (0, 1)); // a Tuesday
        assert_eq!((from_sunday[32].day, from_sunday[33].day), (31, 0));
        assert!(from_sunday[20].today && from_sunday.iter().filter(|d| d.today).count() == 1);
        assert_eq!(days(december, 1, (december, 19))[1].day, 1); // weeks from Monday
        // The longest month, starting as late in the week as it can, still fits.
        let may = Month { year: 2027, month: 5 };
        assert_eq!(days(may, 0, (december, 19))[36].day, 31);
    }

    #[test]
    fn panels_belong_to_stealth_mode() {
        assert!(POPUPS.iter().all(|p| p.id.starts_with("stealth.")));
        assert!(super::super::SURFACES.iter().all(|s| POPUPS.iter().all(|p| p.id != s.id)));
    }
}
