//! Puts text on the clipboard.

use windows_sys::Win32::{
    Foundation::GlobalFree,
    System::{
        DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData},
        Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock},
    },
};

/// Text in the format of the clipboard.
const UNICODE_TEXT: u32 = 13;

pub fn copy(text: &str) -> Result<(), String> {
    const FAILED: &str = "Cannot use the clipboard";
    let text: Vec<u16> = text.encode_utf16().chain([0]).collect();
    unsafe {
        if OpenClipboard(crate::window_state::window()) == 0 {
            return Err(FAILED.into());
        }
        EmptyClipboard();
        let memory = GlobalAlloc(GMEM_MOVEABLE, size_of_val(text.as_slice()));
        let target = if memory.is_null() { std::ptr::null_mut() } else { GlobalLock(memory) };
        let mut copied = false;
        if !target.is_null() {
            std::ptr::copy_nonoverlapping(text.as_ptr(), target.cast(), text.len());
            GlobalUnlock(memory);
            // From then on it belongs to Windows.
            copied = !SetClipboardData(UNICODE_TEXT, memory).is_null();
        }
        if !copied && !memory.is_null() {
            GlobalFree(memory);
        }
        CloseClipboard();
        if copied { Ok(()) } else { Err(FAILED.into()) }
    }
}