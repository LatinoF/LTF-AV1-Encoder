//! The list of files and the run that works through it, as the window shows
//! them. Lives in the background process.

use crate::commands::{self, clean_line, output_path};
use crate::encode::{self, Event, Options};
use crate::process::Control;
use crate::report::{self, Entry};
use crate::settings::AppSettings;
use crate::tools::Programs;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

/// Files the app can encode.
pub const EXTENSIONS: [&str; 2] = ["mkv", "mp4"];
/// Lines of the log that are kept.
pub const MOST_LINES: usize = 5000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Status {
    #[default]
    Queued,
    Processing,
    Paused,
    Comparing,
    Completed,
    Failed,
    Canceled,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Vmaf {
    #[default]
    None,
    /// Mean and lowest.
    Scores(f64, f64),
    Unavailable,
}

/// A file in the list.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Item {
    pub id: u64,
    pub path: PathBuf,
    pub size: u64,
    /// Such as 1080p; empty until it was read.
    pub resolution: String,
    pub status: Status,
    pub vmaf: Vmaf,
    /// Why it failed.
    pub error: String,
}

impl Item {
    pub fn name(&self) -> String {
        name(&self.path)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Phase {
    /// Nothing ran since the list was changed.
    #[default]
    Ready,
    Running,
    Paused,
    /// About to end, since the user stopped it.
    Stopping,
    /// Ended with everything encoded.
    Completed,
    /// Ended, but some files failed.
    Partly,
    Canceled,
}

/// Time that goes on by itself, by the clock of Windows that all processes
/// share.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Clock {
    since: u64,
    /// Milliseconds at which it stands still.
    held: Option<u64>,
}

fn ticks() -> u64 {
    unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount64() }
}

impl Clock {
    fn start() -> Self {
        Self { since: ticks(), held: None }
    }

    /// One that stands still, for pictures.
    pub fn stopped_at(seconds: u64) -> Self {
        Self { since: 0, held: Some(seconds * 1000) }
    }

    fn milliseconds(self) -> u64 {
        self.held.unwrap_or_else(|| ticks().saturating_sub(self.since))
    }

    pub fn seconds(self) -> f64 {
        (self.milliseconds() / 1000) as f64
    }

    fn hold(&mut self, hold: bool) {
        let time = self.milliseconds();
        *self = if hold {
            Self { since: 0, held: Some(time) }
        } else {
            Self { since: ticks().saturating_sub(time), held: None }
        };
    }
}

/// How far the run is.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Run {
    pub phase: Phase,
    /// The file at work, from 1, and all files of the run.
    pub file: usize,
    pub total: usize,
    pub done: usize,
    /// Part of the file that is encoded, while it is known.
    pub part: Option<f64>,
    pub fps: Option<String>,
    /// Seconds.
    pub left: Option<f64>,
    pub clock: Clock,
}

impl Run {
    pub fn is_active(&self) -> bool {
        matches!(self.phase, Phase::Running | Phase::Paused | Phase::Stopping)
    }
}

/// What the user was told, with the time.
#[derive(Default)]
pub struct Log {
    pub lines: VecDeque<String>,
    /// Number of the first line that is kept.
    pub first: u64,
}

impl Log {
    pub fn add(&mut self, text: &str) {
        let mut time: windows_sys::Win32::Foundation::SYSTEMTIME = unsafe { std::mem::zeroed() };
        unsafe { windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut time) };
        self.lines.push_back(format!("[{:02}:{:02}:{:02}] {text}", time.wHour, time.wMinute, time.wSecond));
        if self.lines.len() > MOST_LINES {
            self.lines.pop_front();
            self.first += 1;
        }
    }

    pub fn next(&self) -> u64 {
        self.first + self.lines.len() as u64
    }

    pub fn clear(&mut self) {
        // One more, so that this shows as a change.
        self.first = self.next() + 1;
        self.lines.clear();
    }
}

/// The run in progress.
struct Active {
    control: Arc<Control>,
    thread: Option<std::thread::JoinHandle<()>>,
    /// Its files, by their ids, in the order of the events.
    files: Vec<u64>,
    entries: Vec<Entry>,
    completed: Vec<bool>,
    options: Options,
    report: bool,
}

#[derive(Default)]
pub struct Queue {
    pub items: Vec<Item>,
    pub run: Run,
    pub log: Log,
    last_id: u64,
    active: Option<Active>,
}

fn name(path: &Path) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

/// Whether the app can encode it, by its name.
pub fn is_video(path: &Path) -> bool {
    path.extension().is_some_and(|extension| EXTENSIONS.iter().any(|known| extension.eq_ignore_ascii_case(known)))
}

fn options(settings: &AppSettings) -> Options {
    Options {
        crf: (!settings.auto_crf).then_some(settings.crf),
        manual_crf: settings.crf,
        preset: settings.preset,
        filter_tracks: settings.filter_tracks,
        keep_undetermined: settings.keep_undetermined,
        keep_images: settings.keep_images,
        vmaf: settings.vmaf,
    }
}

impl Queue {
    /// Adds the files that are videos and not in the list yet. Returns those
    /// whose resolution is to be read.
    pub fn add(&mut self, paths: Vec<PathBuf>) -> Vec<(u64, PathBuf)> {
        let mut added = Vec::new();
        if self.run.is_active() {
            return added;
        }
        for path in paths {
            let path = std::path::absolute(&path).unwrap_or(path);
            let same = |other: &Path| other.to_string_lossy().to_lowercase() == path.to_string_lossy().to_lowercase();
            let Some(file) = std::fs::metadata(&path).ok().filter(|file| file.is_file()) else { continue };
            if !is_video(&path) || self.items.iter().any(|item| same(&item.path)) {
                continue;
            }
            self.last_id += 1;
            added.push((self.last_id, path.clone()));
            self.items.push(Item { id: self.last_id, path, size: file.len(), ..Item::default() });
        }
        if !added.is_empty() {
            self.log.add(&format!("Queued {} file(s).", added.len()));
        }
        added
    }

    /// Takes over the list of the last time.
    pub fn restore(&mut self, items: Vec<Item>) -> Vec<(u64, PathBuf)> {
        for mut item in items.into_iter().filter(|item| item.path.is_file()) {
            self.last_id += 1;
            item.id = self.last_id;
            if matches!(item.status, Status::Processing | Status::Paused | Status::Comparing) {
                item.status = Status::Queued;
            }
            self.items.push(item);
        }
        let unread = self.items.iter().filter(|item| item.resolution.is_empty());
        unread.map(|item| (item.id, item.path.clone())).collect()
    }

    pub fn set_resolution(&mut self, id: u64, resolution: String) {
        if let Some(item) = self.items.iter_mut().find(|item| item.id == id) {
            item.resolution = resolution;
        }
    }

    pub fn remove(&mut self, id: u64) {
        if self.run.is_active() {
            return;
        }
        let Some(place) = self.items.iter().position(|item| item.id == id) else { return };
        let item = self.items.remove(place);
        if item.status == Status::Completed && !self.items.iter().any(|item| item.status == Status::Completed) {
            self.run = Run::default();
        }
        self.log.add(&format!("Removed {} from the queue.", item.name()));
    }

    pub fn remove_completed(&mut self) {
        let completed = self.items.iter().filter(|item| item.status == Status::Completed);
        for id in completed.map(|item| item.id).collect::<Vec<_>>() {
            self.remove(id);
        }
    }

    pub fn clear(&mut self) {
        if !self.run.is_active() {
            self.items.clear();
            self.run = Run::default();
            self.log.add("File queue cleared.");
        }
    }

    /// Starts to work through the list. `tell` takes the events to `handle`.
    pub fn start(
        &mut self,
        settings: &AppSettings,
        programs: Result<Programs, String>,
        tell: impl Fn(Event) + Send + 'static,
    ) -> Result<(), String> {
        if self.run.is_active() {
            return Ok(());
        }
        let programs = programs.inspect_err(|error| self.log.add(&format!("ERROR - {error}")))?;
        // Done already, and encoding it again could only fail.
        let is_done = |item: &Item| item.status == Status::Completed && output_path(&item.path).exists();
        let mut files = Vec::new();
        for item in self.items.iter_mut().filter(|item| !is_done(item)) {
            item.status = Status::Queued;
            item.vmaf = Vmaf::None;
            item.error.clear();
            files.push((item.id, item.path.clone()));
        }
        if files.is_empty() {
            return Err("All files are encoded already".into());
        }
        let options = options(settings);
        let crf = options.crf.map_or_else(
            || format!("Auto CRF (VMAF 95 then 90, manual fallback CRF {})", options.manual_crf),
            |crf| format!("CRF {crf}"),
        );
        self.log.add(&format!(
            "Started processing {} file(s) at {crf}, preset {}.",
            files.len(),
            options.preset
        ));
        self.run = Run { phase: Phase::Running, total: files.len(), clock: Clock::start(), ..Run::default() };
        let control = Arc::new(Control::default());
        let paths: Vec<PathBuf> = files.iter().map(|(_, path)| path.clone()).collect();
        let entries = paths.iter().map(|path| Entry { source: path.clone(), ..Entry::default() }).collect();
        let thread = {
            let (options, control) = (options.clone(), control.clone());
            std::thread::spawn(move || encode::run(&paths, &options, &programs, &control, &tell))
        };
        self.active = Some(Active {
            control,
            thread: Some(thread),
            completed: vec![false; files.len()],
            files: files.into_iter().map(|(id, _)| id).collect(),
            entries,
            options,
            report: settings.report,
        });
        Ok(())
    }

    pub fn set_paused(&mut self, paused: bool) {
        let Some(active) = &self.active else { return };
        let (from, to) = if paused { (Phase::Running, Phase::Paused) } else { (Phase::Paused, Phase::Running) };
        if self.run.phase != from {
            return;
        }
        active.control.set_paused(paused);
        self.run.phase = to;
        self.run.clock.hold(paused);
        for item in &mut self.items {
            match (paused, item.status) {
                (true, Status::Processing | Status::Comparing) => item.status = Status::Paused,
                (false, Status::Paused) => item.status = Status::Processing,
                _ => {}
            }
        }
        self.log.add(if paused { "Processing paused." } else { "Processing resumed." });
    }

    pub fn stop(&mut self) {
        if let Some(active) = &self.active
            && matches!(self.run.phase, Phase::Running | Phase::Paused)
        {
            self.run.phase = Phase::Stopping;
            active.control.cancel();
            self.log.add("Cancellation requested.");
        }
    }

    /// Stops the run and waits until its programs are gone and unfinished
    /// files are removed. The events that are left still have to be handled.
    pub fn stop_and_wait(&mut self) {
        self.stop();
        if let Some(thread) = self.active.as_mut().and_then(|active| active.thread.take()) {
            // The thread never waits for this one.
            let _ = thread.join();
        }
    }

    fn item(&mut self, index: usize) -> Option<&mut Item> {
        let id = *self.active.as_ref()?.files.get(index)?;
        self.items.iter_mut().find(|item| item.id == id)
    }

    fn name_of(&mut self, index: usize) -> String {
        self.item(index).map_or_else(|| format!("file {}", index + 1), |item| item.name())
    }

    fn entry(&mut self, index: usize, change: impl FnOnce(&mut Entry)) {
        if let Some(entry) = self.active.as_mut().and_then(|active| active.entries.get_mut(index)) {
            change(entry);
        }
    }

    fn set_status(&mut self, index: usize, status: Status) {
        let status = match status {
            Status::Processing | Status::Comparing if self.run.phase == Phase::Paused => Status::Paused,
            status => status,
        };
        if let Some(item) = self.item(index) {
            item.status = status;
        }
    }

    /// Nothing is known about the encoder any more.
    fn forget_progress(&mut self) {
        (self.run.part, self.run.fps, self.run.left) = (None, None, None);
    }

    pub fn handle(&mut self, event: Event) {
        match event {
            Event::Started(index) => {
                self.set_status(index, Status::Processing);
                self.forget_progress();
                (self.run.file, self.run.done) = (index + 1, index);
                let (name, total) = (self.name_of(index), self.run.total);
                self.log.add(&format!("Processing {name} ({}/{total}).", index + 1));
            }
            Event::Log(text) => {
                let text = clean_line(&text);
                // Already said, with its place in the list.
                let known = self.run.file > 0
                    && text.to_lowercase() == format!("encoding {}", self.name_of(self.run.file - 1)).to_lowercase();
                if !text.is_empty() && !known {
                    self.log.add(text);
                }
            }
            Event::Crf(index, crf, origin) => {
                let name = self.name_of(index);
                self.log.add(&format!("CRF for {name}: {crf} ({origin})."));
                self.entry(index, |entry| entry.crf = Some(crf));
            }
            Event::Progress(progress) => {
                self.run.part = progress.part.or(self.run.part);
                self.run.fps = progress.fps.or(self.run.fps.take());
                self.run.left = progress.left.or(self.run.left);
            }
            Event::EncodeTime(index, seconds) => {
                self.forget_progress();
                // The steps after it must not take the run back.
                self.run.part = Some(1.0);
                self.entry(index, |entry| entry.time = Some(seconds));
            }
            Event::VmafStarted(index) => {
                self.set_status(index, Status::Comparing);
                let name = self.name_of(index);
                self.log.add(&format!("Calculating VMAF for {name} (every 10th frame)."));
            }
            Event::Vmaf(index, mean, lowest) => {
                self.entry(index, |entry| entry.vmaf = Some((mean, lowest)));
                if let Some(item) = self.item(index) {
                    item.vmaf = Vmaf::Scores(mean, lowest);
                }
                let name = self.name_of(index);
                self.log.add(&format!("VMAF for {name}: mean {mean:.2}, minimum {lowest:.2}"));
            }
            Event::VmafFailed(index, reason) => {
                if let Some(item) = self.item(index) {
                    item.vmaf = Vmaf::Unavailable;
                }
                let name = self.name_of(index);
                self.log.add(&format!("VMAF unavailable for {name}: {reason}"));
            }
            Event::Done(index) => {
                self.set_status(index, Status::Completed);
                self.forget_progress();
                self.run.done = index + 1;
                if let Some(completed) = self.active.as_mut().and_then(|active| active.completed.get_mut(index)) {
                    *completed = true;
                }
                self.log.add(&format!("File {} completed successfully.", index + 1));
            }
            Event::Failed(index, reason) => {
                self.set_status(index, Status::Failed);
                self.forget_progress();
                self.run.done = index + 1;
                let name = self.name_of(index);
                self.log.add(&format!("ERROR - {name}: {reason}"));
                if let Some(item) = self.item(index) {
                    item.error = reason;
                }
            }
            Event::Canceled(index) => {
                if let Some(index) = index {
                    self.set_status(index, Status::Canceled);
                }
                self.end(Phase::Canceled);
            }
            Event::Finished => {
                let all = self.active.as_ref().is_some_and(|active| active.completed.iter().all(|completed| *completed));
                self.log.add(&format!(
                    "Completed {} file(s). Outputs are in each source Output folder.",
                    self.run.total
                ));
                self.end(if all { Phase::Completed } else { Phase::Partly });
            }
        }
    }

    fn end(&mut self, phase: Phase) {
        self.forget_progress();
        self.run.phase = phase;
        self.run.clock.hold(true);
        let Some(active) = self.active.take() else { return };
        if active.report {
            let completed = active.entries.into_iter().zip(active.completed).filter(|(_, completed)| *completed);
            for line in report::write(&completed.map(|(entry, _)| entry).collect::<Vec<_>>(), &active.options) {
                self.log.add(&line);
            }
        }
    }
}

/// Of a file that could not be read.
pub const UNKNOWN: &str = "Unknown";

/// Height of a video, such as 1080p.
pub fn resolution(path: &Path, control: &Control) -> String {
    let mut command = std::process::Command::new(crate::tools::ffprobe());
    command.args(["-v", "error", "-select_streams", "v:0", "-show_entries", "stream=height", "-of", "json"]);
    command.arg(path);
    let height = control
        .run(command, Some(Duration::from_secs(15)))
        .ok()
        .filter(|result| result.code == 0)
        .and_then(|result| commands::parse_height(&result.output));
    height.map_or(UNKNOWN.into(), |height| format!("{height}p"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::Progress;

    /// A list of two files whose run gets its events from the test.
    fn started(folder: &Path, settings: &AppSettings) -> Queue {
        let mut queue = Queue::default();
        let files = ["a.mkv", "B.MP4", "c.txt"].map(|name| folder.join(name));
        for file in &files {
            std::fs::write(file, "video").unwrap();
        }
        assert_eq!(queue.add(files.to_vec()).len(), 2);
        // The same file in other letters.
        assert!(queue.add(vec![folder.join("A.mkv"), folder.join("gone.mkv")]).is_empty());
        let nothing = PathBuf::from("nothing.exe");
        let programs = Programs {
            encoder: nothing.clone(),
            ffmpeg: nothing.clone(),
            ffprobe: nothing.clone(),
            mkvmerge: nothing.clone(),
            mkvextract: nothing.clone(),
            mkvpropedit: nothing,
        };
        queue.start(settings, Ok(programs), |_| {}).unwrap();
        // It works in the same folder as the tests.
        let _ = queue.active.as_mut().unwrap().thread.take().unwrap().join();
        queue
    }

    fn last(queue: &Queue) -> &str {
        queue.log.lines.back().unwrap().split_once("] ").unwrap().1
    }

    #[test]
    fn a_run_shows_what_happens_and_ends_with_a_report() {
        let folder = tempfile::tempdir().unwrap();
        let mut queue = started(folder.path(), &AppSettings::default());
        assert_eq!(last(&queue), "Started processing 2 file(s) at CRF 18, preset 6.");
        // Nothing changes the list meanwhile.
        queue.remove(1);
        queue.clear();
        assert_eq!((queue.items.len(), queue.run.phase, queue.run.total), (2, Phase::Running, 2));

        queue.handle(Event::Started(0));
        assert_eq!(last(&queue), "Processing a.mkv (1/2).");
        queue.handle(Event::Log("[2026-10-31T10:00:00Z INFO  ab_av1::command::encode] encoding a.mkv".into()));
        assert_eq!(last(&queue), "Processing a.mkv (1/2).");
        let progress = Progress { part: Some(0.5), fps: Some("23".into()), left: Some(64.0) };
        queue.handle(Event::Progress(progress));
        queue.handle(Event::Progress(Progress { left: Some(60.0), ..Progress::default() }));
        assert_eq!((queue.run.part, queue.run.fps.as_deref(), queue.run.left), (Some(0.5), Some("23"), Some(60.0)));
        queue.set_paused(true);
        assert_eq!((queue.items[0].status, queue.run.phase), (Status::Paused, Phase::Paused));
        queue.set_paused(false);
        assert_eq!((queue.items[0].status, queue.run.phase), (Status::Processing, Phase::Running));
        queue.handle(Event::EncodeTime(0, 2.0));
        assert_eq!((queue.run.part, queue.run.fps.as_deref()), (Some(1.0), None));
        queue.handle(Event::VmafStarted(0));
        assert_eq!(queue.items[0].status, Status::Comparing);
        queue.handle(Event::Vmaf(0, 95.0, 90.0));
        queue.handle(Event::Done(0));
        queue.handle(Event::Started(1));
        queue.handle(Event::Failed(1, "no".into()));
        assert_eq!(last(&queue), "ERROR - B.MP4: no");
        queue.handle(Event::Finished);
        assert_eq!((queue.run.phase, queue.run.done), (Phase::Partly, 2));
        assert!(last(&queue).starts_with("Report saved: "));
        assert_eq!(queue.items[0].vmaf, Vmaf::Scores(95.0, 90.0));
        assert_eq!((queue.items[1].status, queue.items[1].error.as_str()), (Status::Failed, "no"));

        // Without the last completed one, the result is no longer shown.
        queue.remove_completed();
        assert_eq!((queue.items.len(), queue.run.phase), (1, Phase::Ready));
    }

    #[test]
    fn what_is_encoded_is_not_encoded_again() {
        let folder = tempfile::tempdir().unwrap();
        let mut queue = started(folder.path(), &AppSettings { report: false, ..AppSettings::default() });
        for index in 0..2 {
            queue.handle(Event::Started(index));
            queue.handle(Event::Done(index));
        }
        queue.handle(Event::Finished);
        assert_eq!(queue.run.phase, Phase::Completed);
        assert!(!folder.path().join("Output").exists());
        std::fs::create_dir(folder.path().join("Output")).unwrap();
        std::fs::write(folder.path().join("Output\\a.mkv"), "").unwrap();
        let programs = crate::tools::Programs {
            encoder: "nothing.exe".into(),
            ffmpeg: "nothing.exe".into(),
            ffprobe: "nothing.exe".into(),
            mkvmerge: "nothing.exe".into(),
            mkvextract: "nothing.exe".into(),
            mkvpropedit: "nothing.exe".into(),
        };
        // The other result was moved away.
        queue.start(&AppSettings::default(), Ok(programs.clone()), |_| {}).unwrap();
        assert_eq!((queue.run.total, queue.items[0].status), (1, Status::Completed));
        queue.handle(Event::Started(0));
        assert_eq!(queue.items[1].status, Status::Processing);
        queue.stop_and_wait();
        queue.handle(Event::Canceled(Some(0)));
        assert_eq!((queue.items[1].status, queue.run.phase), (Status::Canceled, Phase::Canceled));

        std::fs::write(folder.path().join("Output\\B.mkv"), "").unwrap();
        queue.items[1].status = Status::Completed;
        assert!(queue.start(&AppSettings::default(), Ok(programs), |_| {}).is_err());
        assert!(!queue.run.is_active());
    }

    #[test]
    fn the_list_survives_and_the_log_does_not_grow_without_end() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("a.mkv");
        std::fs::write(&path, "").unwrap();
        let item = |path: PathBuf, status| Item { path, status, ..Item::default() };
        let mut queue = Queue::default();
        let unread = queue.restore(vec![
            item(folder.path().join("gone.mkv"), Status::Queued),
            item(path.clone(), Status::Comparing),
        ]);
        assert_eq!(unread, [(1, path)]);
        assert_eq!(queue.items[0].status, Status::Queued);
        for number in 0..=MOST_LINES {
            queue.log.add(&number.to_string());
        }
        assert_eq!((queue.log.lines.len(), queue.log.first), (MOST_LINES, 1));
        queue.log.clear();
        assert_eq!((queue.log.first, queue.log.next()), (MOST_LINES as u64 + 2, MOST_LINES as u64 + 2));
    }

    #[test]
    fn a_held_clock_stands_still() {
        let mut clock = Clock::start();
        clock.hold(true);
        let time = clock.milliseconds();
        std::thread::sleep(Duration::from_millis(60));
        assert_eq!(clock.milliseconds(), time);
        clock.hold(false);
        std::thread::sleep(Duration::from_millis(60));
        assert!(clock.milliseconds() > time);
    }
}