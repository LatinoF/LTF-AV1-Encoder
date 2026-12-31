//! The part of the app that does the work: the run, updates, and the tools. It
//! ends with the window, unless there is a tray icon (`settings::TRAY`). It has
//! no user interface of its own; see `link`.

use crate::events::{self, AppEvent};
use crate::link::{self, Command, News, State};
use crate::process::Control;
use crate::queue::{self, Item, Queue};
use crate::settings::{self, AppSettings};
use crate::{bundled, instance, log, startup, tools, tray, update};
use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use windows_sys::Win32::{
    Foundation::{CloseHandle, HWND, LPARAM, LRESULT, WPARAM},
    System::{
        LibraryLoader::GetModuleHandleW,
        Threading::{INFINITE, OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject},
    },
    UI::WindowsAndMessaging::*,
};

/// Tries again to show the tray icon.
const TRAY_TIMER: usize = 1;
/// Tries again to reach the window.
const WINDOW_TIMER: usize = 2;
/// Gives unused memory back once the start is over.
const MEMORY_TIMER: usize = 3;
/// Without a tray icon there must be a window by then.
const ALONE_TIMER: usize = 4;
/// Saves the list of files.
const SAVE_TIMER: usize = 5;

struct Background {
    hwnd: HWND,
    settings: AppSettings,
    state: State,
    queue: Queue,
    /// Ends the programs that read the resolutions.
    probes: Arc<Control>,
    /// The state, the files, and the end of the log that the window knows.
    told: Option<State>,
    told_items: Option<Vec<Item>>,
    told_log: Option<u64>,
    /// The list as it was saved.
    saved: Vec<Item>,
    /// The window of the app while it is open.
    window: HWND,
    /// The process of a window that did not say hello yet.
    opening: Option<std::process::Child>,
    update: Option<update::Release>,
    /// An update that waits for the end of the run.
    ready: Option<PathBuf>,
    /// The tools are being looked at or downloaded.
    fetching: bool,
    /// The last download of them failed.
    tools_error: bool,
    /// Tools that wait for the end of the run.
    tools_ready: Vec<bundled::Tool>,
}

thread_local! {
    static BACKGROUND: RefCell<Option<Background>> = const { RefCell::new(None) };
}

/// Runs until the app ends. `by_windows` tells a start with Windows from one
/// by the user, who gets a window anyway.
pub fn run(by_windows: bool) {
    if !instance::claim() {
        return;
    }
    log::start();
    let settings = settings::load().unwrap_or_default();
    let Some(hwnd) = create_window() else {
        log::line("The background window could not be created");
        return;
    };
    events::wake(hwnd);
    if !settings::is_separate() {
        startup::update();
    }
    // Without a tray icon there is nothing else to start with.
    let open = by_windows && !(settings::TRAY && settings.start_minimized);
    if let Ok(app) = std::env::current_exe() {
        update::refresh_notes(&app);
    }
    let check_updates = settings.check_updates;
    let mut background = Background {
        hwnd,
        settings,
        state: State::default(),
        queue: Queue::default(),
        probes: Arc::default(),
        told: None,
        told_items: None,
        told_log: None,
        saved: Vec::new(),
        window: std::ptr::null_mut(),
        opening: None,
        update: None,
        ready: None,
        fetching: false,
        tools_error: false,
        tools_ready: Vec::new(),
    };
    background.show_tray();
    background.queue.log.add("Application Ready.");
    let unread = background.queue.restore(settings::load_queue());
    background.read_resolutions(unread);
    background.saved = background.queue.items.clone();
    background.look_for_updates(false, check_updates);
    if open {
        background.open();
    }
    BACKGROUND.set(Some(background));
    unsafe {
        SetTimer(hwnd, MEMORY_TIMER, 20_000, None);
        if !settings::TRAY {
            SetTimer(hwnd, ALONE_TIMER, 30_000, None);
        }
        let mut message: MSG = std::mem::zeroed();
        while GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) > 0 {
            DispatchMessageW(&message);
        }
    }
    if let Some(mut background) = BACKGROUND.take() {
        background.finish();
    }
}

/// A window that is never shown. It is a normal one, since Windows tells only
/// those about a new taskbar and the end of the session.
fn create_window() -> Option<HWND> {
    use windows_sys::Win32::UI::HiDpi::{
        DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
    };
    let class: Vec<u16> = link::CLASS.encode_utf16().collect();
    let title: Vec<u16> = "LTF AV1 Encoder background\0".encode_utf16().collect();
    unsafe {
        // For a tray icon in the right size.
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let module = GetModuleHandleW(std::ptr::null());
        let mut description: WNDCLASSW = std::mem::zeroed();
        description.lpfnWndProc = Some(procedure);
        description.hInstance = module;
        description.lpszClassName = class.as_ptr();
        RegisterClassW(&description);
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            class.as_ptr(),
            title.as_ptr(),
            WS_POPUP,
            0,
            0,
            0,
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            module,
            std::ptr::null(),
        );
        (!hwnd.is_null()).then_some(hwnd)
    }
}

unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        events::WAKE => handle_events(),
        // Only noted here: this can come in the middle of something else.
        WM_COPYDATA => {
            return match unsafe { link::receive::<Command>(lparam) } {
                Some(command) => {
                    events::send(AppEvent::Command(command));
                    1
                }
                None => 0,
            };
        }
        WM_TIMER => events::send(AppEvent::Timer(wparam)),
        link::SHOW => events::send(AppEvent::Tray(tray::Event::Open)),
        tray::MESSAGE => {
            if let Some(event) = tray::clicked(hwnd, lparam) {
                events::send(AppEvent::Tray(event));
            }
        }
        // Windows shuts down or the user signs out: the app is ended right
        // after this. Undo here what must not outlive it.
        WM_ENDSESSION if wparam != 0 => BACKGROUND.with(|background| {
            if let Ok(mut background) = background.try_borrow_mut()
                && let Some(background) = background.as_mut()
            {
                background.finish();
            }
        }),
        WM_DESTROY => unsafe { PostQuitMessage(0) },
        _ if msg == tray::taskbar_created() => tray::restore(hwnd),
        _ => return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
    0
}

fn handle_events() {
    while let Some(event) = events::next() {
        let busy = BACKGROUND.with(|background| match background.try_borrow_mut() {
            Ok(mut background) => {
                if let Some(background) = background.as_mut() {
                    background.handle(event);
                    background.tell_window();
                    if background.saved != background.queue.items {
                        // Soon, since changes often come in groups.
                        unsafe { SetTimer(background.hwnd, SAVE_TIMER, 1000, None) };
                    }
                }
                None
            }
            Err(_) => Some(event),
        });
        if let Some(event) = busy {
            events::put_back(event);
            return;
        }
    }
}

impl Background {
    fn handle(&mut self, event: AppEvent) {
        match event {
            AppEvent::Tray(tray::Event::Open) => self.open(),
            AppEvent::Tray(tray::Event::Exit) => {
                if self.queue.run.is_active() {
                    // Only the window can ask.
                    self.state.ask_exit = true;
                    self.open();
                } else {
                    self.exit();
                }
            }
            AppEvent::Command(command) => self.obey(command),
            AppEvent::WindowEnded(window) => {
                // Nothing would be left to end the app with.
                if !settings::TRAY && window == self.window as isize {
                    self.window = std::ptr::null_mut();
                    if self.queue.run.is_active() {
                        // It crashed: closing it would have ended the run.
                        self.open();
                        unsafe { SetTimer(self.hwnd, ALONE_TIMER, 30_000, None) };
                    } else {
                        self.exit();
                    }
                }
            }
            AppEvent::Timer(id) => {
                unsafe { KillTimer(self.hwnd, id) };
                match id {
                    TRAY_TIMER => self.show_tray(),
                    MEMORY_TIMER => release_memory(),
                    SAVE_TIMER => self.save_queue(),
                    ALONE_TIMER if self.window.is_null() => {
                        // It may still install what it needs.
                        if self.queue.run.is_active() || instance::has_window() {
                            unsafe { SetTimer(self.hwnd, ALONE_TIMER, 30_000, None) };
                        } else {
                            self.exit();
                        }
                    }
                    _ => {}
                }
            }
            AppEvent::UpdateChecked(asked, result) => self.update_checked(asked, result),
            AppEvent::UpdateReady(result) => {
                self.state.update_busy = false;
                match result {
                    Ok(file) if self.queue.run.is_active() => {
                        self.state.update_busy = true;
                        self.state.update_note = "Will be installed when all files are done".into();
                        self.ready = Some(file);
                    }
                    Ok(file) => self.install_downloaded(&file),
                    Err(error) => self.state.update_note = error,
                }
                self.release_memory_soon();
            }
            AppEvent::Tools(event) => self.tools_changed(event),
            AppEvent::Encode(event) => {
                self.queue.handle(event);
                if !self.queue.run.is_active() {
                    self.state.ask_exit = false;
                    self.install_tools();
                    if let Some(file) = self.ready.take() {
                        self.state.update_busy = false;
                        self.install_downloaded(&file);
                    }
                    self.release_memory_soon();
                }
            }
            AppEvent::Resolution(id, resolution) => self.queue.set_resolution(id, resolution),
        }
    }

    fn obey(&mut self, command: Command) {
        match command {
            Command::Hello(window) => {
                self.window = window as HWND;
                self.opening = None;
                (self.told, self.told_items, self.told_log) = (None, None, None);
                watch(self.window);
            }
            Command::Settings(settings) => {
                let had_auto_crf = std::mem::replace(&mut self.settings, *settings).auto_crf;
                // It needs a tool of its own, which is best there before a run.
                if self.settings.auto_crf && !had_auto_crf {
                    self.fetch_tools();
                }
            }
            Command::CheckUpdate => {
                if !std::mem::replace(&mut self.state.update_busy, true) {
                    self.state.update_note = "Checking for updates…".into();
                    self.look_for_updates(true, true);
                }
            }
            Command::InstallUpdate => self.install_update(),
            Command::Add(paths) => {
                let added = self.queue.add(paths);
                self.read_resolutions(added);
            }
            Command::Remove(id) => self.queue.remove(id),
            Command::RemoveCompleted => self.queue.remove_completed(),
            Command::ClearQueue => self.queue.clear(),
            Command::Start if !tools::are_complete(self.settings.auto_crf) && self.fetch_tools() => {
                self.notify("The encoding tools are still being downloaded. Settings, General shows how far it is.");
            }
            Command::Start => {
                let tell = |event| events::send(AppEvent::Encode(event));
                if let Err(error) = self.queue.start(&self.settings, tools::programs(self.settings.auto_crf), tell) {
                    self.notify(&error);
                }
            }
            Command::Pause(paused) => self.queue.set_paused(paused),
            Command::Stop => self.queue.stop(),
            Command::ClearLog => self.queue.log.clear(),
            Command::KeepRunning => self.state.ask_exit = false,
            Command::Exit => self.exit(),
        }
    }

    /// Reads them one after the other, beside everything else.
    fn read_resolutions(&self, files: Vec<(u64, PathBuf)>) {
        if files.is_empty() {
            return;
        }
        let control = self.probes.clone();
        std::thread::spawn(move || {
            for (id, path) in files {
                if control.is_canceled() {
                    return;
                }
                events::send(AppEvent::Resolution(id, queue::resolution(&path, &control)));
            }
        });
    }

    fn save_queue(&mut self) {
        match settings::save_queue(&self.queue.items) {
            Ok(()) => self.saved = self.queue.items.clone(),
            Err(error) => {
                log::line(&error);
                // Not again before the next change.
                self.saved = self.queue.items.clone();
            }
        }
    }

    /// Ends what still runs and saves what is left.
    fn finish(&mut self) {
        self.probes.cancel();
        if self.queue.run.is_active() {
            self.queue.stop_and_wait();
            while let Some(event) = events::next() {
                if let AppEvent::Encode(event) = event {
                    self.queue.handle(event);
                }
            }
        }
        if self.saved != self.queue.items {
            self.save_queue();
        }
    }

    fn show_tray(&self) {
        if settings::TRAY && !tray::show(self.hwnd) {
            // The taskbar may not be ready yet right after signing in.
            unsafe { SetTimer(self.hwnd, TRAY_TIMER, 3000, None) };
        }
    }

    /// Tells the window what changed since the last time.
    fn tell_window(&mut self) {
        if self.state.run != self.queue.run {
            self.state.run = self.queue.run.clone();
        }
        if self.window.is_null() || self.send_news() {
            return;
        }
        if unsafe { IsWindow(self.window) } == 0 {
            self.window = std::ptr::null_mut();
        } else {
            // Busy: as soon as it can.
            unsafe { SetTimer(self.hwnd, WINDOW_TIMER, 500, None) };
        }
    }

    /// False if the window did not take something.
    fn send_news(&mut self) -> bool {
        if self.told_items.as_ref() != Some(&self.queue.items) {
            if !link::send(self.window, &News::Queue(self.queue.items.clone())) {
                return false;
            }
            self.told_items = Some(self.queue.items.clone());
        }
        let log = &self.queue.log;
        if self.told_log != Some(log.next()) {
            // Lines the window has not seen, unless some of them are gone.
            let known = self.told_log.filter(|told| *told >= log.first);
            let skip = known.map_or(0, |told| (told - log.first) as usize);
            let lines = log.lines.iter().skip(skip).cloned().collect();
            if !link::send(self.window, &News::Log { all: known.is_none(), lines }) {
                return false;
            }
            self.told_log = Some(log.next());
        }
        if self.told.as_ref() != Some(&self.state) {
            if !link::send(self.window, &News::State(Box::new(self.state.clone()))) {
                return false;
            }
            self.told = Some(self.state.clone());
        }
        true
    }

    fn window_open(&self) -> bool {
        !self.window.is_null() && unsafe { IsWindow(self.window) } != 0
    }

    /// Opens the window, or brings it to the front.
    fn open(&mut self) {
        // One that fades out is not visible: the new one waits for its end.
        if self.window_open() && unsafe { IsWindowVisible(self.window) } != 0 {
            instance::bring_to_front(self.window);
            return;
        }
        // A second click while it starts.
        if self.opening.as_mut().is_some_and(|window| matches!(window.try_wait(), Ok(None))) {
            return;
        }
        let opened = std::env::current_exe().and_then(|app| std::process::Command::new(app).spawn());
        match opened {
            Ok(window) => {
                unsafe { AllowSetForegroundWindow(window.id()) };
                self.opening = Some(window);
            }
            Err(error) => log::line(&format!("The window could not be opened: {error}")),
        }
    }

    /// Closes the window and waits for its process, for a moment.
    fn close_window(&mut self) {
        if !self.window_open() {
            return;
        }
        unsafe {
            let mut id = 0;
            GetWindowThreadProcessId(self.window, &mut id);
            let process = OpenProcess(PROCESS_SYNCHRONIZE, 0, id);
            PostMessageW(self.window, link::LEAVE, 0, 0);
            if !process.is_null() {
                WaitForSingleObject(process, 5000);
                CloseHandle(process);
            }
        }
        self.window = std::ptr::null_mut();
    }

    fn exit(&mut self) {
        if self.window_open() {
            unsafe { PostMessageW(self.window, link::LEAVE, 0, 0) };
        }
        tray::remove(self.hwnd);
        unsafe { DestroyWindow(self.hwnd) };
    }

    fn notify(&mut self, text: &str) {
        self.state.notice = (self.state.notice.0 + 1, text.into());
    }

    /// Tries again after a failed download. False if the app does not look
    /// after its tools.
    fn fetch_tools(&mut self) -> bool {
        if !self.fetching {
            self.look_for_updates(false, false);
        }
        self.fetching
    }

    /// Looks after the tools, then for a new version of the app.
    fn look_for_updates(&mut self, asked: bool, app: bool) {
        let folder = bundled::folder().filter(|_| !self.fetching && self.tools_ready.is_empty());
        self.fetching |= folder.is_some();
        let auto_crf = self.settings.auto_crf;
        std::thread::spawn(move || {
            if let Some(folder) = folder {
                bundled::refresh(&folder, auto_crf, |event| events::send(AppEvent::Tools(event)));
            }
            if app {
                if !asked {
                    // After the start, so it never slows it down.
                    std::thread::sleep(Duration::from_secs(5));
                }
                events::send(AppEvent::UpdateChecked(asked, update::check()));
            }
        });
    }

    fn tools_changed(&mut self, event: bundled::Event) {
        match event {
            bundled::Event::Progress(note) => {
                self.state.update_busy = true;
                self.state.update_note = note;
            }
            bundled::Event::Done(result) => {
                self.fetching = false;
                self.tools_error = result.is_err();
                match result {
                    Ok(tools) if tools.is_empty() => {}
                    Ok(tools) => {
                        self.tools_ready = tools;
                        if self.queue.run.is_active() {
                            self.state.update_note = "New tools will be installed when all files are done".into();
                        } else {
                            self.install_tools();
                        }
                    }
                    Err(error) => {
                        self.state.update_busy = false;
                        self.queue.log.add(&error);
                        if !tools::are_complete(self.settings.auto_crf) {
                            self.notify(&error);
                        }
                        self.state.update_note = error;
                    }
                }
                self.release_memory_soon();
            }
        }
    }

    /// Puts downloaded tools in place. Nothing may run with them.
    fn install_tools(&mut self) {
        let tools = std::mem::take(&mut self.tools_ready);
        let Some(folder) = bundled::folder().filter(|_| !tools.is_empty()) else { return };
        self.state.update_busy = false;
        for tool in tools {
            let note = match tool.install(&folder) {
                Ok(()) => format!("{tool} was installed"),
                Err(error) => error,
            };
            self.queue.log.add(&note);
            self.state.update_note = note;
        }
        tools::prepare();
        // Files that were added while there was nothing to read them with.
        let unknown = self.queue.items.iter().filter(|item| item.resolution == queue::UNKNOWN);
        self.read_resolutions(unknown.map(|item| (item.id, item.path.clone())).collect());
    }

    fn update_checked(&mut self, asked: bool, result: Result<Option<update::Release>, String>) {
        self.state.update_busy = false;
        match result {
            Ok(Some(release)) => {
                self.state.update_note = format!("Version {} is available", release.version);
                self.state.update = Some(release.version.clone());
                self.update = Some(release);
                if !asked && self.settings.auto_update {
                    self.install_update();
                }
            }
            Ok(None) => {
                self.update = None;
                self.state.update = None;
                // Nobody asked, so nothing to answer.
                if asked && !self.tools_error {
                    self.state.update_note = "You have the latest version".into();
                }
            }
            Err(error) => self.state.update_note = error,
        }
        self.release_memory_soon();
    }

    fn install_update(&mut self) {
        let Some(release) = self.update.clone().filter(|_| !self.state.update_busy) else {
            return;
        };
        let Ok(executable) = std::env::current_exe() else {
            self.state.update_note = "Cannot locate the app to update it".into();
            return;
        };
        self.state.update_busy = true;
        self.state.update_note = format!("Downloading version {}…", release.version);
        std::thread::spawn(move || {
            events::send(AppEvent::UpdateReady(update::download(&release, &executable)));
        });
    }

    fn install_downloaded(&mut self, file: &std::path::Path) {
        if let Err(error) = self.restart_into_update(file) {
            self.state.update_note = error;
        }
    }

    /// Puts the downloaded version in place and starts it as this one is now:
    /// with the window if it is open, otherwise in the tray.
    fn restart_into_update(&mut self, downloaded: &std::path::Path) -> Result<(), String> {
        let app = std::env::current_exe().map_err(|_| "Cannot locate the app to update it")?;
        update::install(downloaded, &app)?;
        let mut command = std::process::Command::new(&app);
        command.arg(update::ARGUMENT).arg(std::process::id().to_string());
        if self.window_open() {
            self.close_window();
        } else {
            command.arg(update::HIDDEN);
        }
        let started = command
            .spawn()
            .map_err(|_| "The update is installed. Close and start the app again to use it.")?;
        unsafe { AllowSetForegroundWindow(started.id()) };
        self.exit();
        Ok(())
    }

    fn release_memory_soon(&self) {
        unsafe { SetTimer(self.hwnd, MEMORY_TIMER, 5000, None) };
    }
}

/// Reports the end of the window's process, also when it crashed.
fn watch(window: HWND) {
    if settings::TRAY {
        return;
    }
    let mut id = 0;
    unsafe { GetWindowThreadProcessId(window, &mut id) };
    let window = window as isize;
    std::thread::spawn(move || {
        unsafe {
            let process = OpenProcess(PROCESS_SYNCHRONIZE, 0, id);
            if !process.is_null() {
                WaitForSingleObject(process, INFINITE);
                CloseHandle(process);
            }
        }
        events::send(AppEvent::WindowEnded(window));
    });
}

/// Hands the memory the process is not using back to Windows: its working
/// set shrinks to what it touches next.
fn release_memory() {
    use windows_sys::Win32::System::{
        Memory::{GetProcessHeaps, HeapCompact},
        Threading::{GetCurrentProcess, SetProcessWorkingSetSize},
    };
    unsafe {
        // Free blocks at the end of each heap go back first.
        let mut heaps = [std::ptr::null_mut(); 64];
        let count = GetProcessHeaps(heaps.len() as u32, heaps.as_mut_ptr()) as usize;
        for heap in heaps.iter().take(count.min(heaps.len())) {
            HeapCompact(*heap, 0);
        }
        SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
    }
}
