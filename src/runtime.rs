//! The Windows App Runtime of Microsoft, which draws the window. A Windows
//! that does not have it gets it before the first window opens: for the user
//! who starts the app, so without administrator rights.

use crate::bundled;
use std::os::windows::process::CommandExt;
use windows_core::{GUID, HRESULT, IUnknown, Interface, PCWSTR, interface};
use windows_sys::Win32::{
    System::{
        Com::{CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize},
        Threading::CREATE_NO_WINDOW,
    },
    UI::WindowsAndMessaging::{IDRETRY, MB_ICONERROR, MB_RETRYCANCEL, MB_SETFOREGROUND, MessageBoxW},
};

const NAME: &str = "Windows App Runtime 2.7.2";
const LINK: &str = "https://aka.ms/windowsappsdk/2.7/2.7.2/windowsappruntimeinstall-x64.exe";
const HASH: &str = "868f590fb7c3d714f00de4131b2c2b7108147fe3f52e4c6cb00a343918305f4f";

/// True once the window can be opened; false when the user gave up.
pub fn ensure() -> bool {
    // Debug builds only: tests of the whole way on a computer that has it.
    let test = cfg!(debug_assertions) && std::env::var_os("LTF_RUNTIME_MISSING").is_some();
    if !test && windows_reactor::is_runtime_installed() {
        return true;
    }
    loop {
        match install() {
            Ok(done) => return done,
            Err(error) => {
                crate::log::line(&error);
                let text = wide(&format!("{error}\n\nLTF AV1 Encoder needs it to show its window."));
                let title = wide("LTF AV1 Encoder");
                let kind = MB_RETRYCANCEL | MB_ICONERROR | MB_SETFOREGROUND;
                if unsafe { MessageBoxW(std::ptr::null_mut(), text.as_ptr(), title.as_ptr(), kind) } != IDRETRY {
                    return false;
                }
            }
        }
    }
}

/// False when the user canceled it.
fn install() -> Result<bool, String> {
    let dialog = Dialog::open();
    let folder = tempfile::tempdir().map_err(|_| format!("Cannot save the {NAME}"))?;
    let installer = folder.path().join("WindowsAppRuntimeInstall.exe");
    let downloaded = bundled::download(LINK, &installer, NAME, |percent| {
        dialog.show(&format!("Downloading the {NAME} · {percent}%"), percent);
        !dialog.is_canceled()
    });
    if dialog.is_canceled() {
        return Ok(false);
    }
    downloaded?;
    if bundled::hash_of(&installer).as_deref() != Some(HASH) {
        return Err(format!("The download of the {NAME} is damaged"));
    }
    dialog.show(&format!("Installing the {NAME}"), 100);
    let result = std::process::Command::new(&installer).arg("--quiet").creation_flags(CREATE_NO_WINDOW).status();
    if windows_reactor::is_runtime_installed() {
        return Ok(true);
    }
    let reason = match result {
        Ok(status) => format!("error 0x{:08X}", status.code().unwrap_or_default()),
        Err(error) => error.to_string(),
    };
    Err(format!("The {NAME} could not be installed: {reason}"))
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

/// The progress window of Windows, which needs no runtime. The order is the one
/// of `IProgressDialog`.
#[interface("ebbc7c04-315e-11d2-b62f-006097df5bd4")]
unsafe trait IProgressDialog: IUnknown {
    fn start(
        &self,
        parent: isize,
        site: *mut core::ffi::c_void,
        flags: u32,
        reserved: *const core::ffi::c_void,
    ) -> HRESULT;
    fn stop(&self) -> HRESULT;
    fn set_title(&self, title: PCWSTR) -> HRESULT;
    fn set_animation(&self, module: isize, id: u32) -> HRESULT;
    fn is_canceled(&self) -> i32;
    fn set_progress(&self, done: u32, total: u32) -> HRESULT;
    fn set_progress_64(&self, done: u64, total: u64) -> HRESULT;
    fn set_line(&self, line: u32, text: PCWSTR, path: i32, reserved: *const core::ffi::c_void) -> HRESULT;
}

const PROGRESS_DIALOG: GUID = GUID::from_u128(0xf8383852_fcd3_11d1_a6b9_006097df5bd4);

/// Closed when dropped. Without one, the work goes on unseen.
struct Dialog(Option<IProgressDialog>);

impl Dialog {
    fn open() -> Self {
        unsafe {
            CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32);
            let mut dialog = std::ptr::null_mut();
            let (class, kind) = (PROGRESS_DIALOG, IProgressDialog::IID);
            CoCreateInstance(
                (&raw const class).cast(),
                std::ptr::null_mut(),
                CLSCTX_INPROC_SERVER,
                (&raw const kind).cast(),
                &mut dialog,
            );
            let dialog = (!dialog.is_null()).then(|| IProgressDialog::from_raw(dialog));
            if let Some(dialog) = &dialog {
                let _ = dialog.set_title(PCWSTR(wide("LTF AV1 Encoder").as_ptr()));
                let line = wide("Preparing the first start");
                let _ = dialog.set_line(1, PCWSTR(line.as_ptr()), 0, std::ptr::null());
                let _ = dialog.start(0, std::ptr::null_mut(), 0, std::ptr::null());
            }
            Self(dialog)
        }
    }

    fn show(&self, text: &str, percent: u64) {
        if let Some(dialog) = &self.0 {
            let text = wide(text);
            unsafe {
                let _ = dialog.set_line(2, PCWSTR(text.as_ptr()), 0, std::ptr::null());
                let _ = dialog.set_progress(percent as u32, 100);
            }
        }
    }

    fn is_canceled(&self) -> bool {
        self.0.as_ref().is_some_and(|dialog| unsafe { dialog.is_canceled() } != 0)
    }
}

impl Drop for Dialog {
    fn drop(&mut self) {
        if let Some(dialog) = self.0.take() {
            let _ = unsafe { dialog.stop() };
        }
        // The window starts without anything of this.
        unsafe { CoUninitialize() };
    }
}