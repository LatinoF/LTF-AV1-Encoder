//! The moving progress on the button of the window in the taskbar.

use std::ffi::c_void;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows_sys::core::{GUID, HRESULT};

const TASKBAR_LIST: GUID = GUID::from_u128(0x56fdf344_fd6d_11d0_958a_006097c9a090);
const TASKBAR_LIST_3: GUID = GUID::from_u128(0xea1afb91_9e28_4b86_90e9_9e9f8a5eefaf);
const NOTHING: i32 = 0;
const INDETERMINATE: i32 = 1;

/// The start of `ITaskbarList3`, up to what is used here.
#[repr(C)]
struct Methods {
    query_interface: usize,
    add_ref: usize,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    initialize: unsafe extern "system" fn(*mut c_void) -> HRESULT,
    others: [usize; 6],
    set_progress_state: unsafe extern "system" fn(*mut c_void, HWND, i32) -> HRESULT,
}

/// Shows that the app is at work. Only for the thread of the window, where COM
/// is ready. A failure changes nothing that matters.
pub fn show_work(window: HWND, working: bool) {
    let mut list: *mut c_void = std::ptr::null_mut();
    unsafe {
        CoCreateInstance(&TASKBAR_LIST, std::ptr::null_mut(), CLSCTX_INPROC_SERVER, &TASKBAR_LIST_3, &mut list);
        if list.is_null() {
            return;
        }
        let methods = &**list.cast::<*const Methods>();
        if (methods.initialize)(list) >= 0 {
            (methods.set_progress_state)(list, window, if working { INDETERMINATE } else { NOTHING });
        }
        (methods.release)(list);
    }
}