//! Plain text on the Windows clipboard.

use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::core::{Error, Result};

struct Open;

impl Open {
    fn new() -> Result<Self> {
        unsafe { OpenClipboard(None) }.map(|_| Self)
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        let _ = unsafe { CloseClipboard() };
    }
}

pub fn set(text: &str) -> Result<()> {
    let wide: Vec<u16> = text.replace("\r\n", "\n").replace('\n', "\r\n").encode_utf16().chain([0]).collect();
    let _open = Open::new()?;
    unsafe {
        EmptyClipboard()?;
        let memory = GlobalAlloc(GMEM_MOVEABLE, wide.len() * 2)?;
        let p = GlobalLock(memory);
        if p.is_null() {
            let _ = GlobalFree(Some(memory));
            return Err(Error::from_thread());
        }
        std::ptr::copy_nonoverlapping(wide.as_ptr(), p.cast(), wide.len());
        let _ = GlobalUnlock(memory);
        // Windows owns the memory once this succeeds.
        SetClipboardData(CF_UNICODETEXT.0.into(), Some(HANDLE(memory.0))).map(drop).inspect_err(|_| {
            let _ = GlobalFree(Some(memory));
        })
    }
}

pub fn get() -> Option<String> {
    let _open = Open::new().ok()?;
    unsafe {
        let memory = HGLOBAL(GetClipboardData(CF_UNICODETEXT.0.into()).ok()?.0);
        let p = GlobalLock(memory).cast::<u16>();
        if p.is_null() {
            return None;
        }
        let wide = std::slice::from_raw_parts(p, GlobalSize(memory) / 2);
        let end = wide.iter().position(|c| *c == 0).unwrap_or(wide.len());
        let text = String::from_utf16_lossy(&wide[..end]).replace("\r\n", "\n");
        let _ = GlobalUnlock(memory);
        Some(text)
    }
}
