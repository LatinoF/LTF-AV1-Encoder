//! Starts the programs of a run without a console, and stops or pauses them
//! with everything they started. Each belongs to a job of Windows, which also
//! ends it should this app be gone.

use std::io::Read;
use std::os::windows::{io::AsRawHandle, process::CommandExt};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE},
    System::{
        JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_BASIC_PROCESS_ID_LIST, JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectBasicProcessIdList,
            JobObjectExtendedLimitInformation, QueryInformationJobObject, SetInformationJobObject,
            TerminateJobObject,
        },
        Threading::{
            CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW, CREATE_SUSPENDED, OpenProcess, PROCESS_SUSPEND_RESUME,
        },
    },
};

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtSuspendProcess(process: HANDLE) -> i32;
    fn NtResumeProcess(process: HANDLE) -> i32;
}

/// Why a step did not finish.
#[derive(Clone, Debug, PartialEq)]
pub enum Stop {
    Canceled,
    Failed(String),
}

impl From<String> for Stop {
    fn from(reason: String) -> Self {
        Self::Failed(reason)
    }
}

impl From<&str> for Stop {
    fn from(reason: &str) -> Self {
        Self::Failed(reason.into())
    }
}

impl From<std::io::Error> for Stop {
    fn from(error: std::io::Error) -> Self {
        Self::Failed(error.to_string())
    }
}

pub type Step<T> = Result<T, Stop>;

/// A program and all programs it starts.
struct Job {
    handle: HANDLE,
    /// Handles of its processes while they are suspended, by their ids.
    suspended: Mutex<Vec<(usize, isize)>>,
}

// Windows lets any thread use the handle.
unsafe impl Send for Job {}
unsafe impl Sync for Job {}

impl Job {
    fn new() -> std::io::Result<Self> {
        unsafe {
            let handle = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if handle.is_null() {
                return Err(std::io::Error::last_os_error());
            }
            let job = Self { handle, suspended: Mutex::default() };
            let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let size = size_of_val(&limits) as u32;
            if SetInformationJobObject(handle, JobObjectExtendedLimitInformation, (&raw const limits).cast(), size) == 0
            {
                return Err(std::io::Error::last_os_error());
            }
            Ok(job)
        }
    }

    fn terminate(&self) {
        unsafe { TerminateJobObject(self.handle, 1) };
    }

    fn processes(&self) -> Vec<usize> {
        const MOST: usize = 256;
        // The structure ends with a list whose length is up to the caller.
        let mut buffer = vec![0usize; size_of::<JOBOBJECT_BASIC_PROCESS_ID_LIST>() / size_of::<usize>() + MOST];
        let list = buffer.as_mut_ptr().cast::<JOBOBJECT_BASIC_PROCESS_ID_LIST>();
        unsafe {
            QueryInformationJobObject(
                self.handle,
                JobObjectBasicProcessIdList,
                list.cast(),
                (buffer.len() * size_of::<usize>()) as u32,
                std::ptr::null_mut(),
            );
            let count = ((*list).NumberOfProcessIdsInList as usize).min(MOST);
            std::slice::from_raw_parts((&raw const (*list).ProcessIdList).cast::<usize>(), count).to_vec()
        }
    }

    fn suspend(&self) {
        let Ok(mut suspended) = self.suspended.lock() else { return };
        // Again until none is new: one may start another meanwhile.
        loop {
            let before = suspended.len();
            for id in self.processes() {
                if suspended.iter().any(|(known, _)| *known == id) {
                    continue;
                }
                unsafe {
                    let process = OpenProcess(PROCESS_SUSPEND_RESUME, 0, id as u32);
                    if !process.is_null() {
                        NtSuspendProcess(process);
                        suspended.push((id, process as isize));
                    }
                }
            }
            if suspended.len() == before {
                return;
            }
        }
    }

    fn resume(&self) {
        let Ok(mut suspended) = self.suspended.lock() else { return };
        for (_, process) in suspended.drain(..) {
            unsafe {
                NtResumeProcess(process as HANDLE);
                CloseHandle(process as HANDLE);
            }
        }
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        self.resume();
        unsafe { CloseHandle(self.handle) };
    }
}

#[derive(Default)]
struct Pause {
    since: Option<Instant>,
    before: Duration,
    job: Option<Arc<Job>>,
}

/// Lets another thread cancel or pause what runs.
#[derive(Default)]
pub struct Control {
    canceled: AtomicBool,
    pause: Mutex<Pause>,
    changed: Condvar,
}

impl Control {
    fn lock(&self) -> MutexGuard<'_, Pause> {
        self.pause.lock().unwrap_or_else(|broken| broken.into_inner())
    }

    pub fn cancel(&self) {
        self.canceled.store(true, Ordering::Release);
        if let Some(job) = &self.lock().job {
            job.terminate();
        }
        self.changed.notify_all();
    }

    pub fn is_canceled(&self) -> bool {
        self.canceled.load(Ordering::Acquire)
    }

    /// Nothing if it was canceled.
    pub fn go_on(&self) -> Step<()> {
        if self.is_canceled() { Err(Stop::Canceled) } else { Ok(()) }
    }

    /// Pauses the program that runs, and holds back the next one.
    pub fn set_paused(&self, paused: bool) {
        let mut pause = self.lock();
        match (paused, pause.since) {
            (true, None) => {
                pause.since = Some(Instant::now());
                if let Some(job) = &pause.job {
                    job.suspend();
                }
            }
            (false, Some(since)) => {
                pause.before += since.elapsed();
                pause.since = None;
                if let Some(job) = &pause.job {
                    job.resume();
                }
            }
            _ => {}
        }
        drop(pause);
        self.changed.notify_all();
    }

    /// Time spent in pauses so far.
    pub fn paused_time(&self) -> Duration {
        let pause = self.lock();
        pause.before + pause.since.map_or(Duration::ZERO, |since| since.elapsed())
    }

    /// Starts a program, after a pause if there is one.
    pub fn spawn(&self, mut command: Command) -> Step<Running<'_>> {
        let mut pause = self.lock();
        while pause.since.is_some() && !self.is_canceled() {
            pause = self.changed.wait(pause).unwrap_or_else(|broken| broken.into_inner());
        }
        self.go_on()?;
        let program = std::path::Path::new(command.get_program())
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let job = Arc::new(Job::new()?);
        // Suspended until it belongs to the job, so nothing it starts escapes.
        let mut child = command
            .stdin(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP | CREATE_SUSPENDED)
            .spawn()
            .map_err(|error| match error.kind() {
                std::io::ErrorKind::NotFound if program.starts_with("mkv") => {
                    format!("{program} was not found. Install MKVToolNix and add it to PATH.")
                }
                std::io::ErrorKind::NotFound => format!("{program} was not found."),
                _ => format!("{program} could not start: {error}"),
            })?;
        let process = child.as_raw_handle() as HANDLE;
        unsafe {
            if AssignProcessToJobObject(job.handle, process) == 0 {
                let error = std::io::Error::last_os_error();
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("{program} could not start: {error}").into());
            }
            NtResumeProcess(process);
        }
        pause.job = Some(job.clone());
        drop(pause);
        // Canceled while it started.
        if self.is_canceled() {
            job.terminate();
        }
        Ok(Running { child, job, control: self })
    }

    /// Runs a program to its end and returns what it wrote.
    pub fn run(&self, mut command: Command, limit: Option<Duration>) -> Step<Output> {
        command.stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut running = self.spawn(command)?;
        let collect = |pipe: Option<Box<dyn Read + Send>>| {
            std::thread::spawn(move || {
                let mut bytes = Vec::new();
                if let Some(mut pipe) = pipe {
                    let _ = pipe.read_to_end(&mut bytes);
                }
                String::from_utf8_lossy(&bytes).into_owned()
            })
        };
        let output = collect(running.child.stdout.take().map(|pipe| Box::new(pipe) as _));
        let errors = collect(running.child.stderr.take().map(|pipe| Box::new(pipe) as _));
        let code = running.wait(limit);
        let output = output.join().unwrap_or_default();
        let errors = errors.join().unwrap_or_default();
        self.go_on()?;
        Ok(Output { code: code?, output, errors })
    }
}

pub struct Output {
    pub code: i32,
    pub output: String,
    pub errors: String,
}

impl Output {
    /// What the program said about its failure.
    pub fn detail(&self) -> &str {
        let errors = self.errors.trim();
        if errors.is_empty() { self.output.trim() } else { errors }
    }
}

pub struct Running<'a> {
    child: Child,
    job: Arc<Job>,
    control: &'a Control,
}

impl Running<'_> {
    /// Waits for the end, up to a limit that does not count pauses.
    pub fn wait(&mut self, limit: Option<Duration>) -> Step<i32> {
        let Some(limit) = limit else {
            return Ok(self.child.wait()?.code().unwrap_or(-1));
        };
        let started = Instant::now();
        let paused = self.control.paused_time();
        loop {
            if let Some(status) = self.child.try_wait()? {
                return Ok(status.code().unwrap_or(-1));
            }
            if started.elapsed().saturating_sub(self.control.paused_time() - paused) > limit {
                self.job.terminate();
                let _ = self.child.wait();
                return Err(format!("It took longer than {} seconds.", limit.as_secs()).into());
            }
            std::thread::sleep(Duration::from_millis(30));
        }
    }
}

impl Drop for Running<'_> {
    fn drop(&mut self) {
        self.job.terminate();
        let _ = self.child.wait();
        self.control.lock().job = None;
    }
}

/// Hands over each line as soon as it is there. Programs also end one with a
/// carriage return, to write over it on a console.
pub fn read_lines(mut from: impl Read, mut line: impl FnMut(&str)) {
    let mut buffer = [0; 8192];
    let mut rest = Vec::new();
    loop {
        let count = match from.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => count,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        };
        for byte in &buffer[..count] {
            if matches!(byte, b'\n' | b'\r') {
                if !rest.is_empty() {
                    line(&String::from_utf8_lossy(&rest));
                    rest.clear();
                }
            } else {
                rest.push(*byte);
            }
        }
    }
    if !rest.is_empty() {
        line(&String::from_utf8_lossy(&rest));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Starts another program that would go on for a while.
    fn long() -> Command {
        let mut command = Command::new("cmd.exe");
        command.args(["/c", "ping -n 30 127.0.0.1 & rem"]);
        command
    }

    #[test]
    fn canceling_ends_a_program_and_what_it_started() {
        let control = Arc::new(Control::default());
        let other = control.clone();
        let started = Instant::now();
        let run = std::thread::spawn(move || other.run(long(), None).err());
        std::thread::sleep(Duration::from_millis(600));
        control.cancel();
        // The pipes stay open as long as anything of it lives.
        assert_eq!(run.join().unwrap(), Some(Stop::Canceled));
        assert!(started.elapsed() < Duration::from_secs(10));
        assert_eq!(control.run(long(), None).err(), Some(Stop::Canceled));
    }

    #[test]
    fn a_pause_holds_a_program_and_does_not_count() {
        let control = Arc::new(Control::default());
        let other = control.clone();
        let run = std::thread::spawn(move || {
            let mut command = Command::new("cmd.exe");
            command.args(["/c", "ping -n 3 127.0.0.1"]);
            other.run(command, Some(Duration::from_secs(4))).map(|output| output.code)
        });
        std::thread::sleep(Duration::from_millis(500));
        control.set_paused(true);
        std::thread::sleep(Duration::from_secs(5));
        assert!(!run.is_finished());
        control.set_paused(false);
        assert_eq!(run.join().unwrap(), Ok(0));
        assert!(control.paused_time() >= Duration::from_secs(5));
    }

    #[test]
    fn a_program_that_takes_too_long_is_ended() {
        let result = Control::default().run(long(), Some(Duration::from_millis(500)));
        assert!(matches!(result.err(), Some(Stop::Failed(_))));
    }

    #[test]
    fn a_missing_program_is_named() {
        let result = Control::default().run(Command::new("mkvnothing.exe"), None);
        assert_eq!(
            result.err(),
            Some("mkvnothing was not found. Install MKVToolNix and add it to PATH.".into())
        );
    }

    #[test]
    fn lines_end_with_a_new_line_or_a_carriage_return() {
        let mut lines = Vec::new();
        read_lines(&b"one\r\ntwo\rthree \xff"[..], |line| lines.push(line.to_owned()));
        assert_eq!(lines, ["one", "two", "three \u{fffd}"]);
    }
}