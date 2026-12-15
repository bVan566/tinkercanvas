//! A small log beside the configuration: problems and state changes only.
//! Replaced at each start.

use std::fmt::Arguments;
use std::fs::File;
use std::io::Write;
use std::path::Path;
use std::sync::OnceLock;
use windows::Win32::System::SystemInformation::GetLocalTime;

static FILE: OnceLock<Option<File>> = OnceLock::new();

pub fn open(path: &Path) {
    let _ = FILE.set(File::create(path).ok());
    std::panic::set_hook(Box::new(|p| write(format_args!("panic: {p}"))));
}

pub fn write(message: Arguments) {
    if let Some(Some(file)) = FILE.get() {
        let t = unsafe { GetLocalTime() };
        let mut file = file;
        let _ = writeln!(file, "{:02}:{:02}:{:02}.{:03}  {message}", t.wHour, t.wMinute, t.wSecond, t.wMilliseconds);
    }
}

#[macro_export]
macro_rules! log {
    ($($arg:tt)*) => { $crate::log::write(format_args!($($arg)*)) };
}
