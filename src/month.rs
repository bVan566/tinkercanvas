//! The months of the calendar, for the views that show one.

use windows::Win32::System::SystemInformation::GetLocalTime;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Month {
    pub year: i32,
    /// 1 to 12.
    pub month: i32,
}

impl Month {
    pub fn plus(self, by: i32) -> Self {
        let n = self.year * 12 + self.month - 1 + by;
        Self { year: n.div_euclid(12), month: n.rem_euclid(12) + 1 }
    }

    pub fn days(self) -> i32 {
        match self.month {
            2 if self.year % 4 == 0 && (self.year % 100 != 0 || self.year % 400 == 0) => 29,
            2 => 28,
            4 | 6 | 9 | 11 => 30,
            _ => 31,
        }
    }

    /// Day of the week, from Sunday = 0 (Sakamoto's method).
    pub fn weekday(self, day: i32) -> i32 {
        const SHIFT: [i32; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
        let y = if self.month < 3 { self.year - 1 } else { self.year };
        (y + y / 4 - y / 100 + y / 400 + SHIFT[self.month as usize - 1] + day).rem_euclid(7)
    }
}

/// The current month, and the day of it.
pub fn today() -> (Month, i32) {
    let now = unsafe { GetLocalTime() };
    (Month { year: now.wYear.into(), month: now.wMonth.into() }, now.wDay.into())
}
