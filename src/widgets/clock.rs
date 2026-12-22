//! The time and date, written the way Windows writes them for the user's
//! region. It wakes once a minute, or once a second when seconds are shown,
//! just after the change, so it costs next to nothing while a game runs.

use super::ui;
use engine::monitor::Topic;
use engine::widgets::{MenuItem, Options, Setting, Widget, store};
use slint::{ComponentHandle, PlatformError, Timer, TimerMode};
use std::cell::Cell;
use std::rc::{Rc, Weak};
use std::time::Duration;
use windows::Win32::Foundation::SYSTEMTIME;
use windows::Win32::Globalization::{
    DATE_LONGDATE, ENUM_DATE_FORMATS_FLAGS, GetDateFormatEx, GetLocaleInfoEx, GetTimeFormatEx, LOCALE_SMONTHDAY,
    LOCALE_STIMEFORMAT, TIME_FORMAT_FLAGS,
};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Time::{DYNAMIC_TIME_ZONE_INFORMATION, GetDynamicTimeZoneInformation};
use windows::core::{HSTRING, PCWSTR};

const ID: &str = "clock";
const AUTOMATIC: u32 = 1;
const TWELVE: u32 = 2;
const TWENTY_FOUR: u32 = 3;
const SECONDS: u32 = 4;

/// How hours are written.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Hours {
    /// As the Windows region writes them.
    #[default]
    Automatic,
    Twelve,
    TwentyFour,
}

impl Hours {
    pub fn from_setting(text: Option<&str>) -> Self {
        match text.map(str::trim) {
            Some("12") => Self::Twelve,
            Some("24") => Self::TwentyFour,
            _ => Self::Automatic,
        }
    }
}

struct Inner {
    view: ui::ClockWidget,
    hours: Cell<Hours>,
    seconds: Cell<bool>,
    timer: Timer,
}

struct Clock(Rc<Inner>);

pub fn create() -> Result<Box<dyn Widget>, PlatformError> {
    let inner = Rc::new(Inner {
        view: ui::ClockWidget::new()?,
        hours: Cell::default(),
        seconds: Cell::default(),
        timer: Timer::default(),
    });
    tick(&inner);
    Ok(Box::new(Clock(inner)))
}

/// Shows the time now and wakes again just after the next change.
fn tick(inner: &Rc<Inner>) {
    inner.show(&unsafe { GetLocalTime() });
    let weak: Weak<Inner> = Rc::downgrade(inner);
    inner.timer.start(TimerMode::SingleShot, until_next(inner.seconds.get()), move || {
        if let Some(inner) = weak.upgrade() {
            tick(&inner);
        }
    });
}

/// Time left until just after the next minute, or second, begins.
pub fn until_next(second: bool) -> Duration {
    let now = unsafe { GetLocalTime() };
    let ms = u64::from(now.wMilliseconds);
    let wait = if second { 1000 - ms } else { (60 - u64::from(now.wSecond)) * 1000 - ms };
    Duration::from_millis(wait + 20)
}

/// The date and the time now, as short as the region writes them.
pub fn brief(hours: Hours) -> (String, String) {
    let now = unsafe { GetLocalTime() };
    let (format, twelve) = time_format(&locale_time_pattern(), hours, false);
    let mut time = time_text(&now, &format);
    if twelve {
        time = format!("{time} {}", time_text(&now, "tt")).trim_end().to_owned();
    }
    let month_day = locale_text(LOCALE_SMONTHDAY, "MMMM d").replace("MMMM", "MMM");
    let text = |format: &str| date_text(&now, Some(format), ENUM_DATE_FORMATS_FLAGS(0));
    (join(&text("ddd"), &text(&month_day)), time)
}

impl Inner {
    fn show(&self, now: &SYSTEMTIME) {
        let v = &self.view;
        let pattern = locale_time_pattern();
        let (format, twelve) = time_format(&pattern, self.hours.get(), self.seconds.get());
        v.set_time(time_text(now, &format).into());
        v.set_suffix(if twelve { time_text(now, "tt") } else { String::new() }.into());
        let weekday = date_text(now, Some("dddd"), ENUM_DATE_FORMATS_FLAGS(0));
        let month_day = date_text(now, Some(&locale_text(LOCALE_SMONTHDAY, "MMMM d")), ENUM_DATE_FORMATS_FLAGS(0));
        v.set_day(join(&weekday, &month_day).into());
        v.set_long_date(date_text(now, None, DATE_LONGDATE).into());
        v.set_zone(zone_name().into());
        v.set_ready(true);
    }
}

fn join(a: &str, b: &str) -> String {
    match (a.is_empty(), b.is_empty()) {
        (false, false) => format!("{a}, {b}"),
        (false, true) => a.to_owned(),
        _ => b.to_owned(),
    }
}

/// The user's long time pattern, such as "h:mm:ss tt" or "HH:mm:ss".
fn locale_time_pattern() -> String {
    locale_text(LOCALE_STIMEFORMAT, "h:mm:ss tt")
}

/// A pattern of the user's region, such as its month and day ("MMMM d").
pub fn locale_text(kind: u32, fallback: &str) -> String {
    let mut buffer = [0u16; 80];
    let n = unsafe { GetLocaleInfoEx(PCWSTR::null(), kind, Some(&mut buffer)) };
    if n > 1 { String::from_utf16_lossy(&buffer[..n as usize - 1]) } else { fallback.into() }
}

/// The format for the time without its AM/PM marker, and whether it is a
/// 12-hour clock (so the marker is shown beside it).
fn time_format(pattern: &str, hours: Hours, seconds: bool) -> (String, bool) {
    let twelve = match hours {
        Hours::Twelve => true,
        Hours::TwentyFour => false,
        Hours::Automatic => !pattern.contains('H'),
    };
    let letter = if twelve { 'h' } else { 'H' };
    // Keep the region's leading zero only when its own clock matches this one.
    let padded = if hours == Hours::Automatic { pattern.contains(&format!("{letter}{letter}")) } else { !twelve };
    let hour = if padded { format!("{letter}{letter}") } else { letter.to_string() };
    // The separator after the hour, such as ':' or '.'.
    let separator = pattern
        .char_indices()
        .find(|(_, c)| *c == 'h' || *c == 'H')
        .and_then(|(i, _)| pattern[i..].chars().find(|c| *c != 'h' && *c != 'H'))
        .filter(|c| !c.is_alphanumeric() && !c.is_whitespace())
        .unwrap_or(':');
    let mut format = format!("{hour}{separator}mm");
    if seconds {
        format.push_str(&format!("{separator}ss"));
    }
    (format, twelve)
}

fn time_text(at: &SYSTEMTIME, format: &str) -> String {
    let mut buffer = [0u16; 64];
    let format = HSTRING::from(format);
    let n = unsafe { GetTimeFormatEx(PCWSTR::null(), TIME_FORMAT_FLAGS(0), Some(at), &format, Some(&mut buffer)) };
    if n > 1 { String::from_utf16_lossy(&buffer[..n as usize - 1]) } else { String::new() }
}

pub fn date_text(at: &SYSTEMTIME, format: Option<&str>, flags: ENUM_DATE_FORMATS_FLAGS) -> String {
    let mut buffer = [0u16; 128];
    let format = format.map(HSTRING::from);
    let pattern = format.as_ref().map_or(PCWSTR::null(), |f| PCWSTR(f.as_ptr()));
    let n = unsafe { GetDateFormatEx(PCWSTR::null(), flags, Some(at), pattern, Some(&mut buffer), PCWSTR::null()) };
    if n > 1 { String::from_utf16_lossy(&buffer[..n as usize - 1]) } else { String::new() }
}

/// The current name of the Windows time zone, such as "Pacific Daylight Time".
fn zone_name() -> String {
    let mut info = DYNAMIC_TIME_ZONE_INFORMATION::default();
    let kind = unsafe { GetDynamicTimeZoneInformation(&mut info) };
    let name: &[u16] = if kind == 2 { &info.DaylightName } else { &info.StandardName };
    let end = name.iter().position(|&c| c == 0).unwrap_or(name.len());
    String::from_utf16_lossy(&name[..end])
}

impl Widget for Clock {
    fn topic(&self) -> Option<Topic> {
        None
    }

    fn configure(&self, options: &Options) {
        let i = &self.0;
        i.hours.set(Hours::from_setting(options.text("hours")));
        i.seconds.set(options.flag("seconds").unwrap_or(false));
        tick(i);
    }

    /// While visible, also checked with each sample: corrects the time at once
    /// after sleep or a change of time zone.
    fn poll(&self) {
        let now = unsafe { GetLocalTime() };
        self.0.show(&now);
    }

    fn menu(&self) -> Vec<MenuItem> {
        let i = &self.0;
        let hours = i.hours.get();
        vec![
            MenuItem::submenu(
                "Hours",
                vec![
                    MenuItem::check(AUTOMATIC, "Automatic (Windows region)", hours == Hours::Automatic),
                    MenuItem::check(TWELVE, "12-hour", hours == Hours::Twelve),
                    MenuItem::check(TWENTY_FOUR, "24-hour", hours == Hours::TwentyFour),
                ],
            ),
            MenuItem::check(SECONDS, "Show seconds", i.seconds.get()),
        ]
    }

    fn choose(&self, id: u32) {
        let change = match id {
            AUTOMATIC => ("hours", Setting::Remove),
            TWELVE => ("hours", Setting::Text("12".into())),
            TWENTY_FOUR => ("hours", Setting::Text("24".into())),
            SECONDS => ("seconds", if self.0.seconds.get() { Setting::Remove } else { Setting::Flag(true) }),
            _ => return,
        };
        store(ID, vec![change]);
    }

    fn apply_theme(&self, t: &engine::theme::Theme) {
        engine::push_theme!(self.0.view.global::<ui::Theme>(), t);
    }

    fn set_state(&self, editing: bool, paused: bool) {
        let g = self.0.view.global::<ui::Theme>();
        g.set_editing(editing);
        g.set_paused(paused);
    }

    fn show(&self) -> Result<(), PlatformError> {
        self.0.view.show()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_follow_the_region_unless_chosen() {
        let us = "h:mm:ss tt";
        assert_eq!(time_format(us, Hours::Automatic, false), ("h:mm".into(), true));
        assert_eq!(time_format(us, Hours::Automatic, true), ("h:mm:ss".into(), true));
        assert_eq!(time_format(us, Hours::TwentyFour, false), ("HH:mm".into(), false));
        let uk = "HH:mm:ss";
        assert_eq!(time_format(uk, Hours::Automatic, false), ("HH:mm".into(), false));
        assert_eq!(time_format(uk, Hours::Twelve, false), ("h:mm".into(), true));
        let finnish = "H.mm.ss";
        assert_eq!(time_format(finnish, Hours::Automatic, true), ("H.mm.ss".into(), false));
        let korean = "tt h:mm:ss";
        assert_eq!(time_format(korean, Hours::Automatic, false), ("h:mm".into(), true));
        assert_eq!(Hours::from_setting(Some("24")), Hours::TwentyFour);
        assert_eq!(Hours::from_setting(Some("x")), Hours::Automatic);
        assert_eq!(join("Wednesday", "December 16"), "Wednesday, December 16");
        assert_eq!(join("", "December 16"), "December 16");
        let (date, time) = brief(Hours::TwentyFour);
        assert!(!date.is_empty() && time.len() >= 5, "{date} {time}");
        assert!(until_next(false) <= Duration::from_millis(60_020));
    }
}
