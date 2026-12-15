//! Documented, unprivileged Windows sources for the readings.

use super::DriveInfo;
use windows::Win32::Foundation::FILETIME;
use windows::Win32::Storage::FileSystem::{
    GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW,
};
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::GetSystemTimes;
use windows::core::HSTRING;

const DRIVE_FIXED: u32 = 3;

pub struct CpuClock {
    last: Option<(u64, u64)>,
}

impl CpuClock {
    pub fn start() -> Self {
        Self { last: times() }
    }

    /// Busy share of all processor time since the previous call.
    pub fn load(&mut self) -> Option<f32> {
        let now = times()?;
        let (idle0, total0) = self.last.replace(now)?;
        let total = now.1.saturating_sub(total0);
        let idle = now.0.saturating_sub(idle0);
        (total > 0).then(|| (1.0 - idle as f32 / total as f32).clamp(0.0, 1.0))
    }
}

fn times() -> Option<(u64, u64)> {
    let (mut idle, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default());
    unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)) }.ok()?;
    let n = |f: FILETIME| (f.dwHighDateTime as u64) << 32 | f.dwLowDateTime as u64;
    Some((n(idle), n(kernel) + n(user))) // kernel time includes idle time
}

pub fn memory() -> Option<(u64, u64)> {
    let mut m = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    unsafe { GlobalMemoryStatusEx(&mut m) }.ok()?;
    Some((m.ullTotalPhys - m.ullAvailPhys, m.ullTotalPhys))
}

pub fn fixed_drives() -> Vec<DriveInfo> {
    let mask = unsafe { GetLogicalDrives() };
    (0..26u8).filter(|i| mask & (1 << i) != 0).filter_map(|i| drive((b'A' + i) as char)).collect()
}

fn drive(letter: char) -> Option<DriveInfo> {
    let root = HSTRING::from(format!("{letter}:\\"));
    unsafe {
        if GetDriveTypeW(&root) != DRIVE_FIXED {
            return None;
        }
        let (mut total, mut free) = (0, 0);
        // Fails for locked or unformatted volumes, which have nothing to show.
        GetDiskFreeSpaceExW(&root, None, Some(&mut total), Some(&mut free)).ok()?;
        let mut name = [0u16; 64];
        let label = match GetVolumeInformationW(&root, Some(&mut name), None, None, None, None) {
            Ok(()) => String::from_utf16_lossy(&name[..name.iter().position(|c| *c == 0).unwrap_or(0)]),
            Err(_) => String::new(),
        };
        Some(DriveInfo { letter, label, used: total - free, free, total })
    }
}
