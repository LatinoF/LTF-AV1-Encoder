//! Works through the files of a run, one after the other: probe, copy the
//! cover, find the CRF, encode, refresh the statistics, and compare. It has no
//! user interface and tells what happens with `Event`s.

use crate::commands::{self, Cover, Progress, Report, Search, Source, Tracks};
use crate::process::{Control, Step, Stop, read_lines};
use crate::tools::Programs;
use crate::{streams, tags};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

/// VMAF the automatic search tries to reach, the best first.
const TARGETS: [u32; 2] = [95, 90];
/// More than any step of MKVToolNix needs.
const FINISHING_LIMIT: Duration = Duration::from_secs(900);

/// The choices for a run, as they were when it started.
#[derive(Clone, Debug)]
pub struct Options {
    /// Nothing for the automatic search.
    pub crf: Option<u8>,
    /// Used when the search finds nothing.
    pub manual_crf: u8,
    pub preset: u8,
    pub filter_tracks: bool,
    pub keep_undetermined: bool,
    pub keep_images: bool,
    pub vmaf: bool,
}

/// What happens in a run. Files are named by their place in the list.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Started(usize),
    Log(String),
    /// The CRF of the file, and where it comes from.
    Crf(usize, String, String),
    Progress(Progress),
    /// Seconds the encoder worked, without pauses.
    EncodeTime(usize, f64),
    VmafStarted(usize),
    /// Mean and lowest score.
    Vmaf(usize, f64, f64),
    VmafFailed(usize, String),
    Done(usize),
    Failed(usize, String),
    /// The run ended early, in this file if it was in one.
    Canceled(Option<usize>),
    Finished,
}

fn name(path: &Path) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

pub fn run(files: &[PathBuf], options: &Options, programs: &Programs, control: &Control, tell: &dyn Fn(Event)) {
    let work = Work { options, programs, control, tell };
    for (index, source) in files.iter().enumerate() {
        if control.is_canceled() {
            tell(Event::Canceled(None));
            return;
        }
        match work.file(index, source) {
            Ok(()) => tell(Event::Done(index)),
            // A program that was ended also reports a failure.
            Err(Stop::Failed(reason)) if !control.is_canceled() => tell(Event::Failed(index, reason)),
            Err(_) => {
                tell(Event::Canceled(Some(index)));
                return;
            }
        }
    }
    tell(Event::Finished);
}

struct Work<'a> {
    options: &'a Options,
    programs: &'a Programs,
    control: &'a Control,
    tell: &'a dyn Fn(Event),
}

fn temporary(purpose: &str) -> Step<tempfile::TempDir> {
    Ok(tempfile::Builder::new().prefix(&format!("ltf-av1-{purpose}-")).tempdir()?)
}

impl Work<'_> {
    fn log(&self, text: impl Into<String>) {
        (self.tell)(Event::Log(text.into()));
    }

    /// The search is a stage of its own, which comes third.
    fn stage(&self, number: u32, text: &str) {
        let search = u32::from(self.options.crf.is_none());
        let number = if number >= 3 { number + search } else { number };
        self.log(format!("Stage {number}/{}: {text}.", 5 + search));
    }

    fn file(&self, index: usize, source: &Path) -> Step<()> {
        let output = commands::output_path(source);
        self.stage(1, "Probing input");
        (self.tell)(Event::Started(index));
        let folder = output.parent().ok_or("The file has no folder.")?;
        std::fs::create_dir_all(folder).map_err(|error| format!("Cannot create {}: {error}", folder.display()))?;
        if output.exists() {
            return Err(format!("Output already exists: {}", output.display()).into());
        }
        let encoded = self.encode(index, source, &output);
        if encoded.is_err() {
            clean_up(&output);
        }
        let streams = encoded?;

        self.stage(4, "Finalizing Matroska metadata");
        self.log(format!("Refreshing MKV statistics for {}.", name(source)));
        if let Err(stop) = self.finalize(&output) {
            // Players and Explorer would show wrong data.
            let _ = std::fs::remove_file(&output);
            clean_up(&output);
            return Err(match stop {
                Stop::Failed(reason) => format!("Could not finalize Matroska metadata: {reason}").into(),
                Stop::Canceled => stop,
            });
        }

        if !self.options.vmaf {
            self.stage(5, "VMAF verification skipped (disabled)");
            return Ok(());
        }
        self.stage(5, "VMAF verification");
        (self.tell)(Event::VmafStarted(index));
        match self.vmaf(source, &output, &streams) {
            Ok((mean, lowest)) => (self.tell)(Event::Vmaf(index, mean, lowest)),
            // The video is fine without a score.
            Err(Stop::Failed(reason)) if !self.control.is_canceled() => {
                (self.tell)(Event::VmafFailed(index, reason));
            }
            Err(_) => return Err(Stop::Canceled),
        }
        Ok(())
    }

    /// Everything up to the encoded file. Returns the streams of the source.
    fn encode(&self, index: usize, source: &Path, output: &Path) -> Step<Vec<Value>> {
        let probe = self.probe(source)?;
        let has_cover = probe.streams.iter().any(streams::is_cover);
        // Lives until the encoder has attached the covers.
        let folder;
        let mut covers = Vec::new();
        if has_cover && self.options.keep_images {
            self.stage(2, "Extracting cover image");
            folder = temporary("cover")?;
            covers = self.covers(source, &probe.streams, folder.path())?;
        } else {
            let reason = if has_cover { "Keep Images disabled" } else { "no embedded cover" };
            self.stage(2, &format!("Cover extraction skipped ({reason})"));
        }
        let (crf, origin) = self.crf(source)?;
        (self.tell)(Event::Crf(index, crf.clone(), origin));
        let tracks = Tracks {
            filter: self.options.filter_tracks,
            keep_undetermined: self.options.keep_undetermined,
            keep_images: self.options.keep_images,
        };
        self.stage(3, "Encoding");
        let partial = commands::partial_path(output);
        let arguments = commands::encode(source, &partial, &crf, self.options.preset, &probe, &tracks, &covers)?;
        let started = Instant::now();
        let paused = self.control.paused_time();
        let worked = || started.elapsed().saturating_sub(self.control.paused_time() - paused).as_secs_f64();
        let (mut frames, mut position, mut tenths) = (0, 0.0, 0);
        let mut trouble = String::new();
        let code = self.listen(&self.programs.ffmpeg, arguments, |line| match commands::parse_report(line) {
            Report::Frames(number) => frames = number,
            Report::Position(seconds) => position = seconds,
            Report::Complete => {
                let progress = Progress::new(frames, position, probe.duration, worked());
                let reached = progress.part.map_or(0, |part| (part * 10.0) as u32);
                if let (true, Some(fps), Some(left)) = (reached > tenths, &progress.fps, progress.left) {
                    tenths = reached;
                    self.log(format!("{}%, {fps} fps, ETA {}", reached * 10, commands::format_time(left)));
                }
                (self.tell)(Event::Progress(progress));
            }
            Report::Trouble(text) => {
                self.log(text);
                // Without the parts of FFmpeg it comes from.
                trouble = text.rsplit_once("] ").map_or(text, |(_, reason)| reason).into();
            }
            Report::Other => {}
        })?;
        (self.tell)(Event::EncodeTime(index, worked()));
        self.control.go_on()?;
        if code != 0 {
            return Err(if trouble.is_empty() {
                format!("FFmpeg exited with code {code}.").into()
            } else {
                format!("FFmpeg could not encode the file: {trouble}").into()
            });
        }
        self.verify(&partial, probe.duration)?;
        std::fs::rename(&partial, output)?;
        Ok(probe.streams)
    }

    /// Whether a new video can be decoded to its end and is as long as its
    /// source. FFmpeg can also succeed with a source that was cut off.
    fn verify(&self, file: &Path, expected: Option<f64>) -> Step<()> {
        /// The last frame may take a little longer.
        const TOLERANCE: f64 = 2.0;
        self.log("Checking the encoded video.");
        let mut command = Command::new(&self.programs.ffmpeg);
        command.args(commands::decode(file));
        let result = self.control.run(command, None)?;
        if result.code != 0 {
            let reason = result.detail().lines().last().unwrap_or("it cannot be decoded");
            return Err(format!("The encoded video is damaged: {reason}").into());
        }
        let Some(expected) = expected else { return Ok(()) };
        let mut command = Command::new(&self.programs.ffprobe);
        command.args(["-v", "error", "-show_entries", "format=duration", "-of", "json"]).arg(file);
        let result = self.control.run(command, None)?;
        let probe: Value = serde_json::from_str(&result.output).unwrap_or_default();
        match commands::duration(&probe) {
            Some(duration) if (duration - expected).abs() <= TOLERANCE => Ok(()),
            Some(duration) => Err(format!(
                "The encoded video lasts {} instead of {}.",
                commands::format_time(duration),
                commands::format_time(expected)
            )
            .into()),
            None => Err("FFprobe cannot read the length of the encoded video.".into()),
        }
    }

    /// Runs a program and hands over what it writes. Returns its exit code.
    fn listen(&self, program: &Path, arguments: Vec<String>, line: impl FnMut(&str)) -> Step<i32> {
        let (reader, writer) = std::io::pipe()?;
        let mut command = Command::new(program);
        command.args(arguments).stdout(writer.try_clone()?).stderr(writer);
        let mut running = self.control.spawn(command)?;
        read_lines(reader, line);
        running.wait(None)
    }

    fn probe(&self, source: &Path) -> Step<Source> {
        let mut command = Command::new(&self.programs.ffprobe);
        command.args(["-v", "error", "-show_streams", "-show_format", "-of", "json"]).arg(source);
        let result = self.control.run(command, None)?;
        if result.code != 0 {
            return Err(format!("FFprobe cannot read the file: {}", result.detail()).into());
        }
        let mut probe: Value =
            serde_json::from_str(&result.output).map_err(|_| "FFprobe returned an invalid answer.")?;
        let duration = commands::duration(&probe);
        let streams = match probe["streams"].take() {
            Value::Array(streams) => streams,
            _ => Vec::new(),
        };
        if !streams.iter().any(|stream| streams::kind(stream) == "video") {
            return Err("The source file has no video stream.".into());
        }
        Ok(Source { streams, duration })
    }

    /// The CRF for a file, and where it comes from.
    fn crf(&self, source: &Path) -> Step<(String, String)> {
        if let Some(crf) = self.options.crf {
            return Ok((crf.to_string(), "Manual".into()));
        }
        // Third of six stages.
        self.log("Stage 3/6: Searching CRF (VMAF 95, fallback 90).");
        let file = name(source);
        let folder = temporary("crf-search")?;
        for target in TARGETS {
            self.control.go_on()?;
            self.log(format!("Searching for a CRF meeting VMAF {target} for {file}."));
            match self.search(source, target, folder.path()) {
                Ok(Some((crf, vmaf))) if vmaf >= f64::from(target) => {
                    return Ok((crf, format!("VMAF {target}")));
                }
                Ok(_) => {}
                Err(Stop::Failed(reason)) if !self.control.is_canceled() => {
                    self.log(format!("CRF search at VMAF {target} failed: {reason}"));
                }
                Err(_) => return Err(Stop::Canceled),
            }
            self.control.go_on()?;
            self.log(format!("No qualifying CRF at VMAF {target} for {file}."));
        }
        let manual = self.options.manual_crf;
        self.log(format!(
            "VMAF 95 and 90 searches failed; falling back to manual CRF {manual} for {file}."
        ));
        Ok((manual.to_string(), "Manual fallback".into()))
    }

    fn search(&self, source: &Path, target: u32, folder: &Path) -> Step<Option<(String, f64)>> {
        let mut found = None;
        let mut failed = false;
        let arguments = commands::crf_search(source, self.options.preset, target, folder);
        let code = self.listen(&self.programs.search, arguments, |line| match commands::parse_search(line) {
            Search::Sample { crf, vmaf } => {
                self.log(format!("CRF search sample: CRF {crf}, VMAF {vmaf:.2}."));
            }
            Search::Found { crf, vmaf } => found = Some((crf, vmaf)),
            Search::Failed(reason) => {
                failed = true;
                if let Some(reason) = reason {
                    self.log(format!("CRF search failed: {reason}"));
                }
            }
            Search::Text => self.log(line),
            Search::Other => {}
        })?;
        Ok(found.filter(|_| code == 0 && !failed))
    }

    /// Copies the covers to files, so that they can be attached unchanged.
    fn covers(&self, source: &Path, streams: &[Value], folder: &Path) -> Step<Vec<Cover>> {
        let is_mp4 = source.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("mp4"));
        let mut attachments = Vec::new();
        if !is_mp4 {
            let mut command = Command::new(&self.programs.mkvmerge);
            command.arg("-J").arg(source);
            let result = self.control.run(command, None)?;
            if result.code != 0 {
                return Err(format!("Could not read Matroska attachments: {}", result.detail()).into());
            }
            let mut listing: Value = serde_json::from_str(&result.output)
                .map_err(|error| format!("Could not read Matroska attachments: {error}"))?;
            if let Value::Array(list) = listing["attachments"].take() {
                attachments = list;
            }
        }
        let mut covers = Vec::new();
        for (number, stream) in streams.iter().filter(|stream| streams::is_cover(stream)).enumerate() {
            let (filename, mimetype) = describe_cover(stream, number);
            let extension = Path::new(&filename)
                .extension()
                .map_or("img".into(), |extension| extension.to_string_lossy().into_owned());
            let path = folder.join(format!("cover-{number}.{extension}"));
            let mut command;
            if is_mp4 {
                let index = stream["index"].as_i64().ok_or_else(|| {
                    format!("Could not identify embedded cover image {filename} in the MP4 stream list.")
                })?;
                command = Command::new(&self.programs.ffmpeg);
                command.args(["-v", "error", "-nostdin", "-i"]).arg(source);
                command.args(["-map", &format!("0:{index}"), "-frames:v", "1", "-c:v", "copy"]).arg(&path);
            } else {
                let same = |attachment: &Value, field: &str, value: &str| {
                    attachment[field].as_str().unwrap_or_default().to_lowercase() == value.to_lowercase()
                };
                let place = attachments
                    .iter()
                    .position(|attachment| same(attachment, "file_name", &filename))
                    .or_else(|| {
                        attachments.iter().position(|attachment| same(attachment, "content_type", &mimetype))
                    })
                    .ok_or_else(|| {
                        format!("Could not match embedded cover image {filename} to a Matroska attachment.")
                    })?;
                // Each belongs to one cover.
                let attachment = attachments.remove(place);
                command = Command::new(&self.programs.mkvextract);
                command.arg(source).arg("attachments").arg(format!("{}:{}", attachment["id"], path.display()));
            }
            let result = self.control.run(command, None)?;
            if result.code != 0 {
                return Err(format!("Could not extract the cover image {filename}: {}", result.detail()).into());
            }
            if !std::fs::metadata(&path).is_ok_and(|file| file.len() > 0) {
                return Err(format!("The extracted cover image {filename} is empty.").into());
            }
            covers.push(Cover { path, filename, mimetype });
        }
        Ok(covers)
    }

    /// Renews the statistics, which are still those of the source, and removes
    /// its title. Then checks both.
    fn finalize(&self, output: &Path) -> Step<()> {
        let run = |program: &Path, arguments: &[&std::ffi::OsStr]| -> Step<String> {
            let mut command = Command::new(program);
            command.args(arguments);
            let result = self.control.run(command, Some(FINISHING_LIMIT))?;
            if result.code != 0 {
                let program = program.file_stem().unwrap_or_default().to_string_lossy();
                return Err(format!("Command failed ({}): {program}\n{}", result.code, result.detail()).into());
            }
            Ok(result.output)
        };
        let folder = temporary("tags")?;
        let file = folder.path().join("tags.xml");
        let output = output.as_os_str();
        run(
            &self.programs.mkvpropedit,
            &[
                output,
                "--edit".as_ref(),
                "info".as_ref(),
                "--delete".as_ref(),
                "title".as_ref(),
                "--add-track-statistics-tags".as_ref(),
            ],
        )?;
        run(&self.programs.mkvextract, &[output, "tags".as_ref(), file.as_ref()])?;
        let unreadable = |error: String| format!("Could not read regenerated Matroska tags: {error}");
        let xml = std::fs::read_to_string(&file).map_err(|error| unreadable(error.to_string()))?;
        let xml = tags::with_english_statistics(&xml)
            .map_err(unreadable)?
            .ok_or("MKVToolNix did not produce track statistics tags.")?;
        std::fs::write(&file, xml)?;
        run(
            &self.programs.mkvpropedit,
            &[output, "--tags".as_ref(), format!("all:{}", file.display()).as_ref()],
        )?;
        let entries = "stream=codec_type,codec_name:stream_disposition=attached_pic:stream_tags=BPS-eng:format_tags=title";
        let probe = run(
            &self.programs.ffprobe,
            &[
                "-v".as_ref(),
                "error".as_ref(),
                "-show_entries".as_ref(),
                entries.as_ref(),
                "-of".as_ref(),
                "json".as_ref(),
                output,
            ],
        )?;
        let probe: Value = serde_json::from_str(&probe)
            .map_err(|_| "FFprobe returned invalid metadata after tag refresh.")?;
        let video = probe["streams"].as_array().and_then(|streams| streams::main_video(streams));
        if video.is_none_or(|video| video["tags"]["BPS-eng"].is_null()) {
            return Err("The encoded video is missing its refreshed BPS-eng tag.".into());
        }
        let titled = probe["format"]["tags"]
            .as_object()
            .is_some_and(|tags| tags.keys().any(|name| name.eq_ignore_ascii_case("title")));
        if titled {
            return Err("The source title tag remains on the encoded output.".into());
        }
        Ok(())
    }

    /// Mean and lowest VMAF of every tenth frame.
    fn vmaf(&self, source: &Path, encoded: &Path, streams: &[Value]) -> Step<(f64, f64)> {
        let threads = std::thread::available_parallelism().map_or(4, usize::from).min(8);
        let folder = temporary("vmaf")?;
        let mut command = Command::new(&self.programs.ffmpeg);
        command.args(commands::vmaf(source, encoded, streams, threads)).current_dir(folder.path());
        let result = self.control.run(command, None)?;
        if result.code != 0 {
            let detail = result.detail();
            return Err(if detail.is_empty() { "FFmpeg VMAF check failed.".into() } else { detail.into() });
        }
        let report = std::fs::read_to_string(folder.path().join("vmaf.json"))?;
        Ok(commands::parse_vmaf(&report)?)
    }
}

/// Name and type of a cover, from its tags or its format.
fn describe_cover(stream: &Value, number: usize) -> (String, String) {
    const TYPES: [(&str, &str); 11] = [
        ("jpg", "image/jpeg"),
        ("jpeg", "image/jpeg"),
        ("png", "image/png"),
        ("webp", "image/webp"),
        ("gif", "image/gif"),
        ("bmp", "image/bmp"),
        ("tiff", "image/tiff"),
        ("tif", "image/tiff"),
        ("avif", "image/avif"),
        ("ico", "image/vnd.microsoft.icon"),
        ("svg", "image/svg+xml"),
    ];
    let tag = |names| streams::tag(stream, names).trim().to_owned();
    let filename = tag(&["filename", "FILENAME"]);
    let mut filename = name(Path::new(&filename));
    let mut mimetype = tag(&["mimetype", "MIMETYPE"]);
    if mimetype.is_empty() {
        let extension = Path::new(&filename).extension().unwrap_or_default().to_string_lossy().to_lowercase();
        let known = TYPES.iter().find(|(known, _)| *known == extension).map(|(_, mimetype)| *mimetype);
        mimetype = known
            .unwrap_or(match stream["codec_name"].as_str().unwrap_or_default().to_lowercase().as_str() {
                "mjpeg" => "image/jpeg",
                "png" => "image/png",
                "webp" => "image/webp",
                _ => "application/octet-stream",
            })
            .to_owned();
    }
    if filename.is_empty() {
        let extension = TYPES.iter().find(|(_, known)| *known == mimetype).map_or("img", |(known, _)| *known);
        filename = format!("cover-{number}.{extension}");
    }
    (filename, mimetype)
}

/// Removes what an encode left unfinished, and its folder unless there is
/// something else in it.
fn clean_up(output: &Path) {
    let _ = std::fs::remove_file(commands::partial_path(output));
    if let Some(folder) = output.parent() {
        let _ = std::fs::remove_dir(folder);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    const PLAIN: &str = r#"{"streams":[{"index":0,"codec_type":"video"},{"index":1,"codec_type":"audio"}],
        "format":{"duration":"100"}}"#;

    /// Batch files in place of the real programs.
    struct Stage {
        folder: tempfile::TempDir,
        source: PathBuf,
        options: Options,
    }

    impl Stage {
        /// `search` and `encode` are what ab-av1 and FFmpeg do, by batch lines.
        /// `encode` finds the name of the output in %OUT%.
        fn new(streams: &str, search: &str, encode: &str) -> Self {
            let folder = tempfile::tempdir().unwrap();
            let write = |name: &str, text: &str| {
                std::fs::write(folder.path().join(name), format!("@echo off\r\n{}\r\n", text.replace('\n', "\r\n")))
                    .unwrap();
            };
            std::fs::write(folder.path().join("probe.json"), streams).unwrap();
            std::fs::write(
                folder.path().join("checked.json"),
                r#"{"streams":[{"codec_type":"video","tags":{"BPS-eng":"1"}}],"format":{"duration":"100.4"}}"#,
            )
            .unwrap();
            std::fs::write(
                folder.path().join("tags.xml"),
                "<Tags><Tag><Simple><Name>_STATISTICS_TAGS</Name></Simple></Tag></Tags>",
            )
            .unwrap();
            write(
                "ffprobe.cmd",
                "if \"%~3\"==\"-show_streams\" (type \"%~dp0probe.json\") else (type \"%~dp0checked.json\")",
            );
            write("mkvpropedit.cmd", "echo %~2>>\"%~dp0propedit.txt\"");
            write(
                "mkvextract.cmd",
                "if \"%~2\"==\"tags\" (copy /y \"%~dp0tags.xml\" \"%~3\" >nul) else (echo %~3>>\"%~dp0extract.txt\"\n\
                 for /f \"tokens=1* delims=:\" %%a in (\"%~3\") do echo picture>\"%%b\")",
            );
            write(
                "mkvmerge.cmd",
                r#"echo {"attachments":[{"id":7,"file_name":"cover.jpg","content_type":"image/jpeg"}]}"#,
            );
            // Also the comparison, which comes with other options.
            write(
                "ffmpeg.cmd",
                &format!(
                    "if \"%~3\"==\"-nostats\" goto check\nif not \"%~3\"==\"-v\" exit /b 1\n\
                     echo %*>>\"%~dp0calls.txt\"\n\
                     :next\nset \"OUT=%~1\"\nshift\nif not \"%~1\"==\"\" goto next\n\
                     {encode}\nexit /b 0\n:check\n\
                     if exist \"%~dp0damaged\" (echo no more data 1>&2\nexit /b 1)\nexit /b 0"
                ),
            );
            write("ab-av1.cmd", &format!("echo %*>>\"%~dp0calls.txt\"\n{search}"));
            let source = folder.path().join("input.mkv");
            std::fs::write(&source, "video").unwrap();
            let options = Options {
                crf: Some(18),
                manual_crf: 22,
                preset: 4,
                filter_tracks: false,
                keep_undetermined: true,
                keep_images: true,
                vmaf: false,
            };
            Self { folder, source, options }
        }

        fn programs(&self) -> Programs {
            let file = |name: &str| self.folder.path().join(format!("{name}.cmd"));
            Programs {
                search: file("ab-av1"),
                ffmpeg: file("ffmpeg"),
                ffprobe: file("ffprobe"),
                mkvmerge: file("mkvmerge"),
                mkvextract: file("mkvextract"),
                mkvpropedit: file("mkvpropedit"),
            }
        }

        fn run(&self) -> Vec<Event> {
            self.run_with(&Control::default(), |_| {})
        }

        fn run_with(&self, control: &Control, on: impl Fn(&Event)) -> Vec<Event> {
            let events = Mutex::new(Vec::new());
            run(std::slice::from_ref(&self.source), &self.options, &self.programs(), control, &|event| {
                on(&event);
                events.lock().unwrap().push(event);
            });
            events.into_inner().unwrap()
        }

        fn read(&self, name: &str) -> String {
            std::fs::read_to_string(self.folder.path().join(name)).unwrap_or_default()
        }

        fn output(&self) -> PathBuf {
            commands::output_path(&self.source)
        }
    }

    const ENCODE: &str = "echo Svt[info]: Encoder 1>&2\necho frame=600\necho out_time_us=25000000\necho progress=continue\n\
                          echo x>\"%OUT%\"";
    const FAILS: &str = "echo {\"type\":\"crf-search-error\",\"message\":\"no\"}\nexit /b 1";

    fn stages(events: &[Event]) -> Vec<&str> {
        events
            .iter()
            .filter_map(|event| match event {
                Event::Log(text) => text.strip_prefix("Stage "),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_file_goes_through_all_stages() {
        let stage = Stage::new(PLAIN, "", ENCODE);
        let events = stage.run();
        assert_eq!(
            stages(&events),
            [
                "1/5: Probing input.",
                "2/5: Cover extraction skipped (no embedded cover).",
                "3/5: Encoding.",
                "4/5: Finalizing Matroska metadata.",
                "5/5: VMAF verification skipped (disabled).",
            ],
            "{events:?}"
        );
        let quarter = |event: &Event| matches!(event, Event::Progress(Progress { part: Some(0.25), fps: Some(_), left: Some(_) }));
        assert!(events.iter().any(quarter), "{events:?}");
        assert!(!events.iter().any(|event| matches!(event, Event::Log(text) if text.contains("Svt"))));
        assert!(events.contains(&Event::Crf(0, "18".into(), "Manual".into())));
        assert_eq!(events[events.len() - 2..], [Event::Done(0), Event::Finished]);
        assert!(stage.output().is_file());
        // Once for the statistics, once for the tags.
        assert_eq!(stage.read("propedit.txt").split_whitespace().collect::<Vec<_>>(), ["--edit", "--tags"]);

        // A second run does not touch the result.
        let again = stage.run();
        assert!(matches!(&again[again.len() - 2], Event::Failed(0, reason) if reason.contains("already exists")));
        assert!(stage.output().is_file());
    }

    #[test]
    fn the_search_goes_from_95_to_90_to_the_manual_value() {
        let search = |search: &str| {
            let mut stage = Stage::new(PLAIN, search, ENCODE);
            stage.options.crf = None;
            let events = stage.run();
            let crf = events.iter().find_map(|event| match event {
                Event::Crf(_, crf, origin) => Some(format!("{crf} {origin}")),
                _ => None,
            });
            let calls = stage.read("calls.txt");
            let targets: Vec<String> = calls
                .lines()
                .filter_map(|line| line.split("--min-vmaf ").nth(1))
                .map(|rest| rest[..2].to_owned())
                .collect();
            (crf.unwrap_or_default(), targets.join(" "), events)
        };
        let good = r#"echo {"type":"sample-encode-done","crf":21.5,"vmaf":95.2}
echo {"type":"crf-search-done","crf":21.5,"vmaf":95.2}"#;
        let (crf, targets, events) = search(good);
        assert_eq!((crf.as_str(), targets.as_str()), ("21.5 VMAF 95", "95"));
        assert!(events.contains(&Event::Log("CRF search sample: CRF 21.5, VMAF 95.20.".into())));
        assert_eq!(stages(&events)[2..4], ["3/6: Searching CRF (VMAF 95, fallback 90).", "4/6: Encoding."]);
        assert_eq!(stages(&events)[5], "6/6: VMAF verification skipped (disabled).");
        // Good enough only for the second target.
        let (crf, targets, _) = search(r#"echo {"type":"crf-search-done","crf":24,"vmaf":90.4}"#);
        assert_eq!((crf.as_str(), targets.as_str()), ("24 VMAF 90", "95 90"));
        for broken in [FAILS, "echo nothing"] {
            let (crf, targets, _) = search(broken);
            assert_eq!((crf.as_str(), targets.as_str()), ("22 Manual fallback", "95 90"));
        }
    }

    #[test]
    fn covers_are_copied_through_mkvtoolnix_and_attached() {
        let streams = r#"{"streams":[{"index":0,"codec_type":"video"},{"index":1,"codec_type":"video",
            "codec_name":"mjpeg","disposition":{"attached_pic":1},"tags":{"filename":"cover.jpg"}}]}"#;
        let stage = Stage::new(streams, "", ENCODE);
        let events = stage.run();
        assert!(events.contains(&Event::Done(0)), "{events:?}");
        assert_eq!(stages(&events)[1], "2/5: Extracting cover image.");
        assert!(stage.read("extract.txt").starts_with("7:"));
        assert!(stage.read("calls.txt").contains("filename=cover.jpg"));
    }

    #[test]
    fn a_failure_names_its_reason_and_leaves_nothing() {
        let stage = Stage::new(PLAIN, "", "echo x>\"%OUT%\"\nexit /b 3");
        let events = stage.run();
        assert!(events.contains(&Event::Failed(0, "FFmpeg exited with code 3.".into())), "{events:?}");
        assert_eq!(events.last(), Some(&Event::Finished));

        // FFmpeg says why it failed.
        let stage = Stage::new(PLAIN, "", "echo frame=1\necho [out#0 @ 01] [mux] Disk full 1>&2\nexit /b 3");
        let events = stage.run();
        assert!(events.contains(&Event::Failed(0, "FFmpeg could not encode the file: Disk full".into())), "{events:?}");

        // It can also succeed with a video that is not whole.
        let stage = Stage::new(PLAIN, "", ENCODE);
        std::fs::write(stage.folder.path().join("damaged"), "").unwrap();
        let events = stage.run();
        assert!(events.contains(&Event::Failed(0, "The encoded video is damaged: no more data".into())), "{events:?}");
        assert!(!stage.output().parent().unwrap().exists());
        let stage = Stage::new(&PLAIN.replace("100", "103"), "", ENCODE);
        let events = stage.run();
        let reason = "The encoded video lasts 00:01:40 instead of 00:01:43.";
        assert!(events.contains(&Event::Failed(0, reason.into())), "{events:?}");
        assert!(!stage.output().parent().unwrap().exists());
        // Without its statistics the file is not kept.
        let stage = Stage::new(PLAIN, "", ENCODE);
        std::fs::write(stage.folder.path().join("checked.json"), r#"{"streams":[],"format":{"duration":"100"}}"#).unwrap();
        let events = stage.run();
        assert!(events.iter().any(|event| matches!(event, Event::Failed(0, reason) if reason.contains("BPS-eng"))));
        assert!(!stage.output().parent().unwrap().exists());

        let stage = Stage::new(r#"{"streams":[{"codec_type":"audio"}]}"#, "", ENCODE);
        assert!(stage.run().contains(&Event::Failed(0, "The source file has no video stream.".into())));
    }

    #[test]
    fn a_failed_comparison_does_not_fail_the_file() {
        let mut stage = Stage::new(PLAIN, "", ENCODE);
        stage.options.vmaf = true;
        let events = stage.run();
        assert!(events.contains(&Event::VmafFailed(0, "FFmpeg VMAF check failed.".into())), "{events:?}");
        assert!(events.contains(&Event::Done(0)));
    }

    #[test]
    fn canceling_removes_only_what_is_unfinished() {
        for auto in [false, true] {
            let wait = "ping -n 30 127.0.0.1 >nul";
            let encode = format!("echo x>\"%OUT%\"\necho waiting\n{wait}");
            let mut stage = Stage::new(PLAIN, &format!("echo waiting\n{wait}"), &encode);
            if auto {
                stage.options.crf = None;
            }
            let control = Arc::new(Control::default());
            let started = Instant::now();
            let events = stage.run_with(&control, |event| {
                if *event == Event::Log("waiting".into()) {
                    let control = control.clone();
                    std::thread::spawn(move || {
                        std::thread::sleep(Duration::from_millis(300));
                        control.cancel();
                    });
                }
            });
            assert!(started.elapsed() < Duration::from_secs(15));
            assert_eq!(events.last(), Some(&Event::Canceled(Some(0))), "{events:?}");
            assert!(!stage.output().parent().unwrap().exists());
            assert!(stage.source.is_file());
        }
        // Another video in the folder stays.
        let folder = tempfile::tempdir().unwrap();
        let output = folder.path().join("Output\\a.mkv");
        std::fs::create_dir(output.parent().unwrap()).unwrap();
        std::fs::write(commands::partial_path(&output), "").unwrap();
        std::fs::write(output.with_file_name("b.mkv"), "").unwrap();
        clean_up(&output);
        assert!(!commands::partial_path(&output).exists() && output.with_file_name("b.mkv").exists());
    }

    #[test]
    fn covers_without_a_name_or_type_get_one() {
        let cover = |text: &str| describe_cover(&serde_json::from_str(text).unwrap(), 2);
        assert_eq!(cover(r#"{"codec_name":"mjpeg"}"#), ("cover-2.jpg".into(), "image/jpeg".into()));
        assert_eq!(
            cover(r#"{"codec_name":"mjpeg","tags":{"FILENAME":"a/front.png"}}"#),
            ("front.png".into(), "image/png".into())
        );
        assert_eq!(cover("{}"), ("cover-2.img".into(), "application/octet-stream".into()));
    }
}