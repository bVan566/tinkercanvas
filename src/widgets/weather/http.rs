//! HTTPS requests through WinHTTP, part of Windows: it follows the system
//! proxy settings and certificate store, and adds nothing to the program.

use std::ffi::c_void;
use windows::Win32::Networking::WinHttp::*;
use windows::core::{HSTRING, PCWSTR, w};

struct Handle(*mut c_void);

impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            let _ = unsafe { WinHttpCloseHandle(self.0) };
        }
    }
}

fn opened(h: *mut c_void) -> Result<Handle, String> {
    if h.is_null() { Err(failure(windows::core::Error::from_thread())) } else { Ok(Handle(h)) }
}

/// What the server answered, whatever the status.
pub struct Response {
    pub status: u32,
    pub body: String,
}

/// `https://{host}{path}`. Errors are only for requests that got no answer;
/// they never include the path, which may carry an API key.
pub fn get(host: &str, path: &str) -> Result<Response, String> {
    unsafe {
        let agent = HSTRING::from(format!("TinkerCanvas/{}", env!("CARGO_PKG_VERSION")));
        let session =
            opened(WinHttpOpen(&agent, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), 0))?;
        WinHttpSetTimeouts(session.0, 10_000, 10_000, 15_000, 15_000).map_err(failure)?;
        let connection = opened(WinHttpConnect(session.0, &HSTRING::from(host), INTERNET_DEFAULT_HTTPS_PORT, 0))?;
        let request = opened(WinHttpOpenRequest(
            connection.0,
            w!("GET"),
            &HSTRING::from(path),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        ))?;
        WinHttpSendRequest(request.0, None, None, 0, 0, 0).map_err(failure)?;
        WinHttpReceiveResponse(request.0, std::ptr::null_mut()).map_err(failure)?;
        let (mut status, mut size) = (0u32, 4u32);
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some((&raw mut status).cast()),
            &mut size,
            std::ptr::null_mut(),
        )
        .map_err(failure)?;
        let mut body = Vec::new();
        let mut chunk = vec![0u8; 16 * 1024];
        loop {
            let mut read = 0u32;
            WinHttpReadData(request.0, chunk.as_mut_ptr().cast(), chunk.len() as u32, &mut read).map_err(failure)?;
            if read == 0 {
                break;
            }
            body.extend_from_slice(&chunk[..read as usize]);
            if body.len() > 1 << 20 {
                return Err("the weather service sent too much".into());
            }
        }
        let body = String::from_utf8(body).map_err(|_| "the weather service sent unreadable text")?;
        Ok(Response { status, body })
    }
}

/// A short, plain reason for the widget to show.
fn failure(e: windows::core::Error) -> String {
    match (e.code().0 & 0xffff) as u32 {
        12002 => "the weather service did not answer in time".into(),
        12007 | 12029 | 12030 | 12031 => "no internet connection".into(),
        12175 | 12038 | 12044 | 12045 => "the weather service's certificate was not accepted".into(),
        n => format!("the weather service could not be reached (error {n})"),
    }
}
