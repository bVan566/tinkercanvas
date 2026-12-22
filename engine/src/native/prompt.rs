//! A small dialog asking for one line of text: a standard Windows dialog,
//! so typing, Tab, Enter and Escape behave as everywhere else.

use super::instance;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::HSTRING;

const EDIT_ID: u16 = 100;

struct State {
    initial: HSTRING,
    result: Option<String>,
}

/// Runs its own message loop until closed, near the pointer. `None` if
/// cancelled; otherwise the text, trimmed.
pub fn text(title: &str, label: &str, initial: &str) -> Option<String> {
    let template = template(title, label);
    let mut state = State { initial: HSTRING::from(initial), result: None };
    unsafe {
        DialogBoxIndirectParamW(
            Some(instance()),
            template.as_ptr().cast(),
            None,
            Some(proc),
            LPARAM(&raw mut state as isize),
        );
    }
    state.result.map(|s| s.trim().to_owned())
}

unsafe extern "system" fn proc(dialog: HWND, msg: u32, w: WPARAM, l: LPARAM) -> isize {
    unsafe {
        match msg {
            WM_INITDIALOG => {
                SetWindowLongPtrW(dialog, GWLP_USERDATA, l.0);
                let state = &*(l.0 as *const State);
                let _ = SetDlgItemTextW(dialog, EDIT_ID as i32, &state.initial);
                if let Ok(edit) = GetDlgItem(Some(dialog), EDIT_ID as i32) {
                    SendMessageW(edit, 0x00B1 /* EM_SETSEL */, Some(WPARAM(0)), Some(LPARAM(-1)));
                    let _ = SetFocus(Some(edit));
                }
                let _ = SetForegroundWindow(dialog);
                0 // focus was set here
            }
            WM_COMMAND => {
                let state = GetWindowLongPtrW(dialog, GWLP_USERDATA) as *mut State;
                match (w.0 & 0xffff) as i32 {
                    id if id == IDOK.0 => {
                        let mut buffer = [0u16; 256];
                        let n = GetDlgItemTextW(dialog, EDIT_ID as i32, &mut buffer) as usize;
                        if let Some(state) = state.as_mut() {
                            state.result = Some(String::from_utf16_lossy(&buffer[..n]));
                        }
                        let _ = EndDialog(dialog, 1);
                        1
                    }
                    id if id == IDCANCEL.0 => {
                        let _ = EndDialog(dialog, 0);
                        1
                    }
                    _ => 0,
                }
            }
            _ => 0,
        }
    }
}

/// An in-memory dialog template: a label, a text box, OK and Cancel. Sizes
/// are dialog units, which follow the font and the monitor's DPI.
fn template(title: &str, label: &str) -> Vec<u32> {
    const CHILD: u32 = 0x5000_0000; // WS_CHILD | WS_VISIBLE
    const TABSTOP: u32 = 0x0001_0000;
    let mut t: Vec<u16> = Vec::with_capacity(256);
    let push32 = |t: &mut Vec<u16>, v: u32| t.extend([v as u16, (v >> 16) as u16]);
    let text = |t: &mut Vec<u16>, s: &str| t.extend(s.encode_utf16().chain([0]));
    // WS_POPUP | WS_CAPTION | WS_SYSMENU | DS_MODALFRAME | DS_SETFONT | DS_CENTERMOUSE
    push32(&mut t, 0x80C8_10C0);
    push32(&mut t, 0);
    t.extend([4, 0, 0, 240, 76]); // items, x, y, width, height
    t.extend([0, 0]); // no menu, default class
    text(&mut t, title);
    t.push(9);
    text(&mut t, "Segoe UI");
    let items: [(u32, [u16; 4], u16, &str); 4] = [
        (CHILD, [7, 7, 226, 16], 0x0082, label),                       // static
        (CHILD | TABSTOP | 0x0080_0080, [7, 26, 226, 14], 0x0081, ""), // edit: border, auto-scroll
        (CHILD | TABSTOP | 0x0001, [129, 52, 50, 14], 0x0080, "OK"),   // default button
        (CHILD | TABSTOP, [183, 52, 50, 14], 0x0080, "Cancel"),        // button
    ];
    let ids = [u16::MAX, EDIT_ID, IDOK.0 as u16, IDCANCEL.0 as u16];
    for ((style, [x, y, cx, cy], class, caption), id) in items.into_iter().zip(ids) {
        if t.len() % 2 == 1 {
            t.push(0); // each item starts on a 4-byte boundary
        }
        push32(&mut t, style);
        push32(&mut t, 0);
        t.extend([x, y, cx, cy, id, 0xFFFF, class]);
        text(&mut t, caption);
        t.push(0); // no creation data
    }
    if t.len() % 2 == 1 {
        t.push(0);
    }
    t.chunks(2).map(|c| c[0] as u32 | (c[1] as u32) << 16).collect()
}
