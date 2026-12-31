//! The window: its state and what every action does. Pages are in `views`.

use crate::{
    fonts, instance, layout,
    link::{self, Command, News, State},
    queue::{self, Item, Phase},
    settings::{self, AppSettings},
    startup, taskbar, window_state,
};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::time::Duration;
use windows_reactor::*;
use windows_sys::Win32::Foundation::HWND;

// Generated: every library has the same icons, not all of them in use.
#[allow(dead_code)]
mod icon_data;
mod icons;
mod picker;
mod views;
// Shared with the other LTF apps, so not all of it is in use.
#[allow(dead_code)]
mod widgets;

use icons::Icon;

pub const APP_NAME: &str = "LTF AV1 Encoder";
/// Title of the main window, including the version.
pub const WINDOW_TITLE: &str = concat!("LTF AV1 Encoder (", env!("CARGO_PKG_VERSION"), ")");

/// Recognizes the main window of any version, whose title may differ.
pub fn is_window_title(title: &str) -> bool {
    title.strip_prefix(APP_NAME).is_some_and(|rest| rest.is_empty() || rest.starts_with(" ("))
}

/// Size of the window at the first start: the whole Encoder page, or what the
/// screen has room for.
fn first_size() -> WindowSize {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::UI::{
        HiDpi::GetDpiForSystem,
        WindowsAndMessaging::{SPI_GETWORKAREA, SystemParametersInfoW},
    };
    static HEIGHT: std::sync::LazyLock<f64> = std::sync::LazyLock::new(|| {
        /// Title bar and some space around the window.
        const AROUND: f64 = 56.0;
        let mut area: RECT = unsafe { std::mem::zeroed() };
        let known = unsafe { SystemParametersInfoW(SPI_GETWORKAREA, 0, (&raw mut area).cast(), 0) } != 0;
        let scale = f64::from(unsafe { GetDpiForSystem() }.max(96)) / 96.0;
        let room = f64::from(area.bottom - area.top) / scale - AROUND;
        if known { room.clamp(480.0, 800.0).floor() } else { 800.0 }
    });
    WindowSize { width: 960.0, height: *HEIGHT }
}

const DEFAULT_ACCENT: (u8, u8, u8) = (0x28, 0x78, 0xD8);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Page {
    Encoder,
    Logs,
    Settings,
}

impl Page {
    const ALL: [Page; 3] = [Page::Encoder, Page::Logs, Page::Settings];
    /// All pages except Settings, which is a pinned button below them.
    const MENU: [Page; 2] = [Page::Encoder, Page::Logs];

    /// The name in the navigation.
    fn tag(self) -> &'static str {
        match self {
            Page::Encoder => "Encoder",
            Page::Logs => "Logs",
            Page::Settings => "Settings",
        }
    }

    fn from_tag(tag: &str) -> Option<Page> {
        Page::ALL.into_iter().find(|page| page.tag() == tag)
    }

    fn icon(self) -> Icon {
        match self {
            Page::Encoder => Icon::Film,
            Page::Logs => Icon::File,
            Page::Settings => Icon::Settings,
        }
    }
}

#[derive(Clone)]
pub enum Message {
    Nothing,
    NavSelection(Option<String>),
    Navigate(&'static str),
    PaneChanged(bool),
    WindowResized(WindowSize),
    ColorScheme(bool),

    /// From the background process.
    News(News),
    /// The window is about to end the app while it is at work.
    AskExit,
    ExitDialogClosed(ContentDialogResult),
    /// Follows the window and finds the background process; tries again by
    /// itself, since neither may be there right after the start.
    Connect,
    StatusExpired(u64),
    /// The time goes on.
    Tick,

    ChooseFiles,
    FilesChosen(Vec<PathBuf>),
    FilesDragged(bool),
    FilesDropped(DroppedData),
    RemoveFile(u64),
    RemoveCompleted,
    ClearFiles,
    /// Nothing for the automatic search.
    SetCrf(Option<u8>),
    SetPreset(u8),
    SetFilterTracks(bool),
    SetKeepUndetermined(bool),
    SetVmaf(bool),
    SetKeepImages(bool),
    Start,
    Pause(bool),
    Stop,
    CopyLog,
    ClearLog,

    SetReport(bool),
    ShowAutoCrf(bool),
    ShowCrf(u8, bool),
    ShowPreset(u8, bool),

    SettingsTabSelected(&'static str),
    SetStartWithWindows(bool),
    SetStartMinimized(bool),
    SetCloseToTray(bool),
    SetMinimizeToTray(bool),
    SetCheckUpdates(bool),
    SetAutoUpdate(bool),
    CheckUpdates,
    InstallUpdate,

    SetTheme(&'static str),
    SetFont(&'static str),
    SetIconLibrary(&'static str),
    SetIconType(&'static str),
    SetAccent(Color),
    OpenColorPicker,
    ColorPicked(Option<Color>),
    /// Saves a changed accent and follows high contrast.
    AppearanceTick(Option<Color>),

    OpenDataFolder,
    ResetPreferences,
    ResetDialogClosed(ContentDialogResult),
}

pub struct MainWindow {
    page: Page,
    pane_open: bool,
    window: WindowSize,
    is_dark: bool,

    settings: AppSettings,
    settings_writable: bool,
    /// Beside the title of the page, for a few seconds.
    status: String,
    /// The status that is about to disappear, and the number of that wait.
    expiring: String,
    status_round: u64,
    start_with_windows: bool,

    /// What the background process said last.
    state: State,
    items: Vec<Item>,
    log: VecDeque<String>,
    /// Number of the first line in the log.
    log_first: u64,
    /// Files are held over the list.
    dragging: bool,
    /// A file dialog is open.
    choosing: bool,
    /// A `Tick` is on its way.
    ticking: bool,
    /// The taskbar shows that the app is at work.
    work_shown: bool,
    taskbar_ready: bool,
    confirm_exit: bool,
    /// Its window, null while there is none.
    background: isize,
    /// The user knows about the update that can be installed.
    update_known: bool,

    settings_tab: &'static str,
    high_contrast_color: Option<Color>,
    /// The accent was changed and is saved with the next appearance check.
    accent_changed: bool,
    /// Color the picker starts with; open while there is one.
    color_pick: Option<(u8, u8, u8)>,
    confirm_reset: bool,
}

fn configured_accent(settings: &AppSettings) -> Color {
    let (r, g, b) = AppSettings::parse_accent(&settings.accent_color).unwrap_or(DEFAULT_ACCENT);
    Color::rgb(r, g, b)
}

fn apply_font(id: &str) -> Result<(), String> {
    let font = fonts::find(id);
    crate::accent::set_font(font.source()?.as_deref())?;
    layout::set_text_scale(font.width);
    Ok(())
}

impl MainWindow {
    fn save_settings(&mut self) {
        if !self.settings_writable {
            self.status = "Settings could not be loaded; the existing file was not overwritten.".into();
        } else if let Err(error) = settings::save(&self.settings) {
            self.status = error;
        }
        self.tell(&Command::Settings(Box::new(self.settings.clone())));
    }

    /// Changes one setting. Controls also report values they were just given,
    /// which are not worth a write.
    fn change<T: PartialEq>(&mut self, field: impl Fn(&mut AppSettings) -> &mut T, value: T) -> bool {
        let field = field(&mut self.settings);
        if *field == value {
            return false;
        }
        *field = value;
        self.settings.correct();
        self.save_settings();
        window_state::set_hiding(self.settings.closes_to_tray(), self.settings.minimizes_to_tray());
        true
    }

    /// Tells the background process something; nothing in a preview.
    fn tell(&self, command: &Command) {
        if self.background != 0 {
            link::send(self.background as HWND, command);
        }
    }

    /// Takes over what the background process says.
    fn follow(&mut self, state: State, context: &ComponentContext<Self>) {
        let notice = (state.notice != self.state.notice).then(|| state.notice.1.clone());
        // Also true right after the window was opened.
        if state.ask_exit && !self.state.ask_exit {
            self.confirm_exit = true;
        }
        self.state = state;
        if let Some(notice) = notice.filter(|notice| !notice.is_empty()) {
            self.status = notice;
        }
        let working = self.state.run.is_active();
        self.confirm_exit &= working;
        window_state::set_ask_first(working);
        self.show_work();
        self.tick(context);
        if let Some(version) = &self.state.update
            && !std::mem::replace(&mut self.update_known, true)
            && !self.settings.auto_update
        {
            self.status = format!("Version {version} is available: install it in Settings, General");
        }
    }

    fn show_work(&mut self) {
        let working = self.state.run.is_active();
        if std::mem::replace(&mut self.work_shown, working) != working {
            taskbar::show_work(window_state::window(), working);
        }
    }

    /// Lets the time on the page go on while it does.
    fn tick(&mut self, context: &ComponentContext<Self>) {
        if self.state.run.phase == Phase::Running && !std::mem::replace(&mut self.ticking, true) {
            context.spawn_background(|_| {
                std::thread::sleep(Duration::from_secs(1));
                Message::Tick
            });
        }
    }

    fn add_log(&mut self, all: bool, lines: Vec<String>) {
        if all {
            // New numbers, so that nothing on screen is taken for the same.
            self.log_first += self.log.len() as u64;
            self.log.clear();
        }
        self.log.extend(lines);
        while self.log.len() > queue::MOST_LINES {
            self.log.pop_front();
            self.log_first += 1;
        }
    }

    /// Adds the videos among them.
    fn add_files(&mut self, paths: Vec<PathBuf>) {
        let any = !paths.is_empty();
        let videos: Vec<PathBuf> = paths.into_iter().filter(|path| queue::is_video(path)).collect();
        if !videos.is_empty() {
            self.tell(&Command::Add(videos));
        } else if any {
            self.status = "Only MKV and MP4 files can be added".into();
        }
    }

    fn connect(&mut self, context: &ComponentContext<Self>) {
        let sender = context.sender();
        let attached = window_state::attach(move |said| {
            sender.send(match said {
                window_state::Said::News(news) => Message::News(news),
                window_state::Said::Closing => Message::AskExit,
            });
        });
        self.background = if attached { link::background() as isize } else { 0 };
        if self.background != 0 {
            self.tell(&Command::Hello(window_state::window() as isize));
        } else {
            context.spawn_background(|_| {
                std::thread::sleep(Duration::from_millis(50));
                Message::Connect
            });
        }
    }

    /// Clears the status a few seconds after it appears.
    fn expire_status(&mut self, context: &ComponentContext<Self>) {
        const SHOWN: Duration = Duration::from_secs(6);
        if self.status == self.expiring {
            return;
        }
        // Ends the earlier wait too, so a new message has its full time.
        self.status_round += 1;
        if !self.status.is_empty() {
            let round = self.status_round;
            context.spawn_background(move |_| {
                std::thread::sleep(SHOWN);
                Message::StatusExpired(round)
            });
        }
        self.expiring = self.status.clone();
    }

    /// Files and a run for the pictures of a preview. "done" shows its end.
    fn show_example(&mut self, wanted: &str) {
        use queue::{Clock, Run, Status, Vmaf};
        let done = wanted == "done";
        let files = [
            ("The Long Way Home (2021).mkv", 14_820_000_000, "1080p", Status::Completed),
            ("Night Shift S01E01 A Very Long Episode Title That Goes On.mkv", 3_410_000_000, "2160p", Status::Completed),
            ("Night Shift S01E02.mkv", 3_290_000_000, "2160p", if done { Status::Failed } else { Status::Processing }),
            ("Night Shift S01E03.mp4", 3_120_000_000, "1080p", if done { Status::Canceled } else { Status::Queued }),
            ("Holiday.mp4", 845_000_000, "", Status::Queued),
        ];
        self.items = files
            .into_iter()
            .zip(1..)
            .map(|((name, size, resolution, status), id)| Item {
                id,
                path: PathBuf::from("D:\\Videos").join(name),
                size,
                resolution: resolution.into(),
                status,
                vmaf: if id == 1 { Vmaf::Scores(95.42, 81.07) } else { Vmaf::None },
                error: if status == Status::Failed { "FFmpeg exited with code 1.".into() } else { String::new() },
            })
            .collect();
        self.state.run = Run {
            phase: if done { Phase::Partly } else { Phase::Running },
            file: if wanted == "waiting" { 1 } else { 3 },
            total: 5,
            done: match wanted {
                "done" => 5,
                "waiting" => 0,
                _ => 2,
            },
            part: (wanted != "waiting").then_some(0.45),
            fps: Some("23".into()),
            left: Some(1864.0),
            clock: Clock::stopped_at(9215),
        };
        self.log = (0..60).map(|line| format!("[12:00:{line:02}] {line}%, 23 fps, eta 5 minutes")).collect();
    }

    fn show_accent(&mut self) {
        let color = self.high_contrast_color.unwrap_or_else(|| configured_accent(&self.settings));
        if let Err(error) = crate::accent::set_accent(color) {
            self.status = error;
        }
    }

    fn handle(&mut self, message: Message, context: &ComponentContext<Self>) {
        match message {
            Message::Nothing => {}
            Message::NavSelection(tag) => {
                if let Some(page) = tag.as_deref().and_then(Page::from_tag) {
                    self.page = page;
                }
            }
            Message::Navigate(tag) => {
                if let Some(page) = Page::from_tag(tag) {
                    self.page = page;
                }
            }
            Message::PaneChanged(open) => self.pane_open = open,
            Message::WindowResized(size) => self.window = size,
            Message::ColorScheme(dark) => self.is_dark = dark,

            Message::News(News::State(state)) => self.follow(*state, context),
            Message::News(News::Queue(items)) => self.items = items,
            Message::News(News::Log { all, lines }) => self.add_log(all, lines),
            Message::AskExit => self.confirm_exit = true,
            Message::ExitDialogClosed(result) => {
                // Reported again after one of the buttons closed it.
                if std::mem::take(&mut self.confirm_exit) {
                    self.tell(if result == ContentDialogResult::Primary {
                        &Command::Exit
                    } else {
                        &Command::KeepRunning
                    });
                }
            }
            Message::Tick => {
                self.ticking = false;
                self.tick(context);
            }

            Message::ChooseFiles => {
                if !std::mem::replace(&mut self.choosing, true) {
                    context.spawn_background(|_| {
                        let files = rfd::FileDialog::new()
                            .set_title("Add MKV and MP4 files")
                            .add_filter("Video files", &queue::EXTENSIONS)
                            .pick_files();
                        Message::FilesChosen(files.unwrap_or_default())
                    });
                }
            }
            Message::FilesChosen(files) => {
                self.choosing = false;
                self.add_files(files);
            }
            Message::FilesDragged(over) => self.dragging = over,
            Message::FilesDropped(data) => {
                self.dragging = false;
                if let DroppedData::StorageItems(items) = data {
                    self.add_files(items.into_iter().map(|item| item.path.into()).collect());
                }
            }
            Message::RemoveFile(id) => self.tell(&Command::Remove(id)),
            Message::RemoveCompleted => self.tell(&Command::RemoveCompleted),
            Message::ClearFiles => self.tell(&Command::ClearQueue),
            Message::SetCrf(None) => {
                self.change(|settings| &mut settings.auto_crf, true);
            }
            Message::SetCrf(Some(crf)) => {
                if self.settings.auto_crf || self.settings.crf != crf {
                    self.settings.auto_crf = false;
                    self.settings.crf = crf;
                    self.save_settings();
                }
            }
            Message::SetPreset(preset) => {
                self.change(|settings| &mut settings.preset, preset);
            }
            Message::SetFilterTracks(value) => {
                self.change(|settings| &mut settings.filter_tracks, value);
            }
            Message::SetKeepUndetermined(value) => {
                self.change(|settings| &mut settings.keep_undetermined, value);
            }
            Message::SetVmaf(value) => {
                self.change(|settings| &mut settings.vmaf, value);
            }
            Message::SetKeepImages(value) => {
                self.change(|settings| &mut settings.keep_images, value);
            }
            Message::Start => self.tell(&Command::Start),
            Message::Pause(paused) => self.tell(&Command::Pause(paused)),
            Message::Stop => self.tell(&Command::Stop),
            Message::CopyLog => {
                let text: Vec<&str> = self.log.iter().map(String::as_str).collect();
                self.status = match crate::clipboard::copy(&text.join("\r\n")) {
                    Ok(()) => "The log is on the clipboard".into(),
                    Err(error) => error,
                };
            }
            Message::ClearLog => self.tell(&Command::ClearLog),

            Message::SetReport(value) => {
                self.change(|settings| &mut settings.report, value);
            }
            Message::ShowAutoCrf(shown) => {
                self.change(|settings| &mut settings.show_auto_crf, shown);
            }
            Message::ShowCrf(crf, shown) => {
                if self.settings.hidden_crf.contains(&crf) == shown {
                    self.settings.show_crf(crf, shown);
                    self.save_settings();
                }
            }
            Message::ShowPreset(preset, shown) => {
                if self.settings.hidden_presets.contains(&preset) == shown {
                    self.settings.show_preset(preset, shown);
                    self.save_settings();
                }
            }

            Message::Connect => self.connect(context),
            Message::StatusExpired(round) => {
                if round == self.status_round {
                    self.status.clear();
                }
            }

            Message::SettingsTabSelected(tab) => {
                if self.settings_tab != tab {
                    self.settings_tab = tab;
                    self.status.clear();
                }
            }
            Message::SetStartWithWindows(value) => {
                if self.start_with_windows != value {
                    match startup::set(value) {
                        Ok(()) => self.start_with_windows = value,
                        Err(error) => self.status = error,
                    }
                }
            }
            Message::SetStartMinimized(value) => {
                self.change(|settings| &mut settings.start_minimized, value);
            }
            Message::SetCloseToTray(value) => {
                self.change(|settings| &mut settings.close_to_tray, value);
            }
            Message::SetMinimizeToTray(value) => {
                self.change(|settings| &mut settings.minimize_to_tray, value);
            }
            Message::SetCheckUpdates(value) => {
                self.change(|settings| &mut settings.check_updates, value);
            }
            Message::SetAutoUpdate(value) => {
                self.change(|settings| &mut settings.auto_update, value);
            }
            Message::CheckUpdates => {
                // The answer appears next to the button.
                self.update_known = true;
                self.tell(&Command::CheckUpdate);
            }
            Message::InstallUpdate => self.tell(&Command::InstallUpdate),

            Message::SetTheme(theme) => {
                if AppSettings::is_valid_theme(theme) {
                    self.change(|settings| &mut settings.theme, theme.into());
                }
            }
            Message::SetFont(font) => {
                if self.settings.font != font {
                    match apply_font(font) {
                        Ok(()) => {
                            self.change(|settings| &mut settings.font, font.into());
                        }
                        Err(error) => self.status = error,
                    }
                }
            }
            Message::SetIconLibrary(library) => {
                if self.change(|settings| &mut settings.icon_pack, library.into()) {
                    icons::select(library, &self.settings.icon_type);
                }
            }
            Message::SetIconType(kind) => {
                if icons::has_both_types(&self.settings.icon_pack)
                    && self.change(|settings| &mut settings.icon_type, kind.into())
                {
                    icons::select(&self.settings.icon_pack, kind);
                }
            }
            Message::SetAccent(color) => {
                let value = crate::color::to_hex((color.r, color.g, color.b));
                if self.settings.accent_color != value {
                    self.settings.accent_color = value;
                    self.accent_changed = true;
                    self.show_accent();
                }
            }
            Message::OpenColorPicker => {
                self.color_pick =
                    Some(AppSettings::parse_accent(&self.settings.accent_color).unwrap_or(DEFAULT_ACCENT));
            }
            Message::ColorPicked(color) => {
                self.color_pick = None;
                if let Some(color) = color {
                    self.handle(Message::SetAccent(color), context);
                }
            }
            Message::AppearanceTick(high_contrast) => {
                // Should the background process ever be gone, start it again.
                if !settings::is_preview() && !window_state::is_leaving() {
                    let background = link::background();
                    if background.is_null() {
                        instance::start_background();
                    }
                    // Without one, `connect` is still trying.
                    if self.background != 0 && background as isize != self.background {
                        self.connect(context);
                    }
                }
                // The first time may have come before the taskbar was ready.
                if !std::mem::replace(&mut self.taskbar_ready, true) {
                    self.work_shown = false;
                    self.show_work();
                }
                if std::mem::take(&mut self.accent_changed) {
                    self.save_settings();
                }
                if high_contrast != self.high_contrast_color {
                    self.high_contrast_color = high_contrast;
                    self.show_accent();
                }
                context.spawn_background(|_| {
                    std::thread::sleep(Duration::from_secs(3));
                    Message::AppearanceTick(crate::accent::high_contrast_color())
                });
            }

            Message::OpenDataFolder => {
                let opened = settings::config_path().and_then(|path| {
                    let folder = path.parent().ok_or("Cannot locate the app data folder")?;
                    std::fs::create_dir_all(folder).map_err(|_| "Cannot create the app data folder")?;
                    open::that(folder).map_err(|_| "Cannot open the app data folder".to_owned())
                });
                self.status = opened.err().unwrap_or_default();
            }
            Message::ResetPreferences => self.confirm_reset = true,
            Message::ResetDialogClosed(result) => {
                // Reported again after one of the buttons closed it.
                if !std::mem::take(&mut self.confirm_reset) || result != ContentDialogResult::Primary {
                    return;
                }
                // Keep here what is data rather than a preference.
                self.settings = AppSettings::default();
                self.settings_writable = true;
                self.status = "Settings restored to defaults".into();
                icons::select(&self.settings.icon_pack, &self.settings.icon_type);
                if let Err(error) = apply_font(&self.settings.font) {
                    self.status = error;
                }
                self.show_accent();
                self.save_settings();
                window_state::set_hiding(self.settings.closes_to_tray(), self.settings.minimizes_to_tray());
            }
        }
    }
}

impl Component for MainWindow {
    type Input = ();
    type Message = Message;

    fn create(_input: &(), context: &ComponentContext<Self>) -> Self {
        let loaded = settings::load();
        let settings_writable = loaded.is_ok();
        let settings_error = loaded.as_ref().err().cloned();
        let settings = loaded.unwrap_or_default();
        let font_error = apply_font(&settings.font).err();
        set_font_previews(fonts::previews());
        icons::select(&settings.icon_pack, &settings.icon_type);
        let high_contrast_color = crate::accent::high_contrast_color();
        let accent_error =
            crate::accent::set_accent(high_contrast_color.unwrap_or_else(|| configured_accent(&settings))).err();

        let preview = settings::is_preview();
        window_state::set_hiding(settings.closes_to_tray(), settings.minimizes_to_tray());
        if !preview {
            context.spawn_background(|_| Message::Connect);
        }
        context.spawn_background(|_| {
            std::thread::sleep(Duration::from_secs(3));
            Message::AppearanceTick(crate::accent::high_contrast_color())
        });

        // Debug previews can open on another page or tab, by its name in small
        // letters, or with a dialog.
        let wanted = std::env::var("LTF_START_PAGE").ok().filter(|_| preview).unwrap_or_default();
        let tab = views::SETTINGS_TABS.into_iter().map(|(name, ..)| name).find(|name| name.to_lowercase() == wanted);
        let page = Page::ALL.into_iter().find(|page| page.tag().to_lowercase() == wanted);
        let mut window = Self {
            page: if tab.is_some() || matches!(wanted.as_str(), "picker" | "reset") {
                Page::Settings
            } else {
                page.unwrap_or(Page::Encoder)
            },
            pane_open: false,
            window: first_size(),
            is_dark: true,
            color_pick: (wanted == "picker").then_some(DEFAULT_ACCENT),
            confirm_reset: wanted == "reset",
            settings,
            settings_writable,
            status: settings_error.or(font_error).or(accent_error).unwrap_or_default(),
            expiring: String::new(),
            status_round: 0,
            start_with_windows: startup::is_enabled(),
            state: State::default(),
            items: Vec::new(),
            log: VecDeque::new(),
            log_first: 0,
            dragging: false,
            choosing: false,
            ticking: false,
            work_shown: false,
            taskbar_ready: false,
            confirm_exit: wanted == "exit",
            background: 0,
            update_known: false,
            settings_tab: tab.unwrap_or(views::SETTINGS_TABS[0].0),
            high_contrast_color,
            accent_changed: false,
        };
        if preview && !matches!(wanted.as_str(), "" | "encoder") {
            window.show_example(&wanted);
        }
        window
    }

    fn update(&mut self, message: Message, context: &ComponentContext<Self>) {
        self.handle(message, context);
        self.expire_status(context);
    }

    fn view(&self, _input: &(), context: &mut ViewContext<Self>) -> View {
        context.window_title(WINDOW_TITLE);
        context.on_window_size(context.callback(Message::WindowResized));
        let first = first_size();
        context.window_visuals(
            WindowVisuals::new()
                .client_size(first.width, first.height)
                .constraints(WindowConstraints {
                    min_width: Some(760.0),
                    min_height: Some(480.0),
                    ..Default::default()
                })
                .theme(match self.settings.theme.as_str() {
                    "light" => WindowTheme::Light,
                    "system" => WindowTheme::System,
                    _ => WindowTheme::Dark,
                })
                .backdrop(WindowBackdrop::Mica),
        );
        context.on_color_scheme(
            context.callback(|scheme| Message::ColorScheme(scheme == ColorScheme::Dark)),
        );

        let items = Page::MENU.into_iter().map(|page| {
            KeyedView::new(
                page.tag(),
                NavigationViewItem::new()
                    .tag(page.tag())
                    .is_selected(self.page == page)
                    .slots([
                        SlotView::new(NavigationViewItemSlot::Content, page.tag()),
                        SlotView::new(NavigationViewItemSlot::Icon, page.icon().view()),
                    ]),
            )
        });

        // Transparent instead of empty, so clicks on free space register.
        let page = Border::new()
            .background(Color::transparent())
            .padding(layout::CONTENT_PADDING)
            .content(self.page_view(context));
        // Only the lines of the log scroll, not their page.
        let content = if self.page == Page::Logs {
            page
        } else {
            ScrollViewer::new()
                .automation_id(format!("scroll-{}", self.page.tag()))
                .vertical_scroll_bar_visibility(ScrollBarVisibility::Auto)
                .horizontal_scroll_bar_visibility(ScrollBarVisibility::Disabled)
                .content(page)
        };

        let settings_active = self.page == Page::Settings;
        let footer = Button::new()
            .style(ButtonStyle::Subtle)
            .automation_name(Page::Settings.tag())
            .width(if self.pane_open {
                layout::OPEN_NAVIGATION_WIDTH - 8.0
            } else {
                layout::CLOSED_NAVIGATION_WIDTH - 8.0
            })
            .height(36.0)
            .margin(Thickness::new(4.0, 2.0, 4.0, 4.0))
            .horizontal_alignment(HorizontalAlignment::Left)
            .horizontal_content_alignment(HorizontalAlignment::Left)
            .on_click(context.message(Message::Navigate(Page::Settings.tag())))
            .content(widgets::padded(
                0.0,
                StackPanel::new().orientation(Orientation::Horizontal).children((
                    Border::new()
                        .width(3.0)
                        .height(16.0)
                        .corner_radius(2.0)
                        .background(if settings_active {
                            Brush::Theme(ThemeBrush::Accent)
                        } else {
                            Brush::Solid(Color::transparent())
                        })
                        .content(View::empty()),
                    Border::new()
                        .margin(Thickness::new(8.0, 0.0, if self.pane_open { 16.0 } else { 0.0 }, 0.0))
                        .content(widgets::small_icon(Icon::Settings)),
                    widgets::middle(if self.pane_open { "Settings" } else { "" }),
                )),
            ));

        let navigation = NavigationView::new()
            .pane_display_mode(NavigationViewPaneDisplayMode::Left)
            .open_pane_length(layout::OPEN_NAVIGATION_WIDTH)
            .is_back_button_visible(NavigationViewBackButtonVisible::Collapsed)
            .is_settings_visible(false)
            .always_show_header(false)
            .is_pane_open(self.pane_open)
            .on_is_pane_open_changed(context.callback(Message::PaneChanged))
            .on_selected_tag_changed(context.callback(Message::NavSelection))
            .slots([
                SlotView::collection(NavigationViewSlot::MenuItems, items),
                SlotView::new(NavigationViewSlot::PaneFooter, footer),
                SlotView::new(NavigationViewSlot::Content, content),
            ]);
        let mut layers = vec![navigation];
        layers.extend(self.dialogs(context));
        Grid::new().keyed_children(
            layers
                .into_iter()
                .enumerate()
                // Keyed by font, which applies to new controls only.
                .map(|(index, layer)| KeyedView::new(format!("{index}-{}", self.settings.font), layer)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_titles_of_other_apps_are_not_taken() {
        assert!(is_window_title(WINDOW_TITLE));
        assert!(!is_window_title(&format!("{APP_NAME} Pro")));
    }
}
