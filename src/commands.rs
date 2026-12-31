//! The command lines of the programs, and how their answers are read. The
//! options are those of the Python version of this app, one by one.

use crate::streams;
use regex::Regex;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

/// Highest CRF and preset of the encoder.
const MOST_CRF: f64 = 63.0;
pub const PRESETS: u8 = 14;

pub fn output_path(source: &Path) -> PathBuf {
    let mut name = source.file_stem().unwrap_or_default().to_owned();
    name.push(".mkv");
    source.parent().unwrap_or(Path::new("")).join("Output").join(name)
}

/// Where the video is until it is complete and checked.
pub fn partial_path(output: &Path) -> PathBuf {
    output.with_file_name(format!(
        ".tmp.encoding.{}",
        output.file_name().unwrap_or_default().to_string_lossy()
    ))
}

/// A cover that was copied out of the video.
#[derive(Clone, Debug, PartialEq)]
pub struct Cover {
    pub path: PathBuf,
    pub filename: String,
    pub mimetype: String,
}

pub struct Tracks {
    /// Only Italian, English, and Japanese audio and subtitles.
    pub filter: bool,
    /// Also those without a language.
    pub keep_undetermined: bool,
    pub keep_images: bool,
}

fn text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// What FFprobe says about a source.
#[derive(Clone, Debug, Default)]
pub struct Source {
    pub streams: Vec<Value>,
    /// Seconds.
    pub duration: Option<f64>,
}

/// Seconds a file lasts, from an answer of FFprobe about its format.
pub fn duration(probe: &Value) -> Option<f64> {
    let duration = &probe["format"]["duration"];
    duration.as_str()?.parse().ok().filter(|seconds: &f64| seconds.is_finite() && *seconds > 0.0)
}

/// Frames from one keyframe to the next, at most: 10 seconds. Nothing for
/// videos under 3 minutes, which are left to the encoder.
fn keyframes(source: &Source) -> Option<u32> {
    const SHORT: f64 = 180.0;
    const SECONDS: f64 = 10.0;
    let video = streams::main_video(&source.streams)?;
    let (top, bottom) = fraction(&video["avg_frame_rate"]).or_else(|| fraction(&video["r_frame_rate"]))?;
    source.duration.filter(|duration| *duration >= SHORT)?;
    Some((SECONDS * top as f64 / bottom as f64).round() as u32)
}

/// Encodes with SVT-AV1 and copies everything else. The options are those of
/// ab-av1 0.11, which did this before.
pub fn encode(
    input: &Path,
    output: &Path,
    crf: &str,
    preset: u8,
    source: &Source,
    tracks: &Tracks,
    covers: &[Cover],
) -> Result<Vec<String>, String> {
    let crf = crf.trim();
    if !crf.parse::<f64>().is_ok_and(|value| (0.0..=MOST_CRF).contains(&value)) {
        return Err("CRF must be between 0 and 63.".into());
    }
    if preset >= PRESETS {
        return Err("Preset must be between 0 and 13.".into());
    }
    let streams = &source.streams;
    let has_cover = streams.iter().any(streams::is_cover);
    if tracks.keep_images && covers.len() != streams.iter().filter(|stream| streams::is_cover(stream)).count() {
        return Err("Each attached cover must be copied before encoding.".into());
    }

    let ordered = if tracks.filter {
        streams::filtered(streams, tracks.keep_undetermined)
    } else if has_cover {
        streams::main_video_first(streams)
    } else {
        streams.iter().collect()
    };
    let same_order = ordered.iter().copied().eq(streams.iter());
    let mapped: Vec<&Value> = ordered
        .into_iter()
        .filter(|stream| {
            !streams::is_cover(stream) && (tracks.keep_images || !streams::is_image_attachment(stream))
        })
        .collect();

    // Jellyfin shows a black picture without the first of them.
    let mut options: Vec<(String, String)> =
        vec![("max_interleave_delta".into(), "0".into()), ("bsf:v:0".into(), "av1_metadata".into())];
    if tracks.filter || mapped.len() != streams.len() || !same_order {
        options.extend(streams::mapping(&mapped)?);
    }
    if tracks.filter {
        options.extend(streams::audio_dispositions(&mapped));
        options.extend(streams::subtitle_dispositions(&mapped));
    }
    if tracks.keep_images {
        let attached = mapped.iter().filter(|stream| streams::kind(stream) == "attachment").count();
        for (index, cover) in covers.iter().enumerate() {
            let tag = format!("metadata:s:t:{}", attached + index);
            options.push(("attach".into(), text(&cover.path)));
            options.push((tag.clone(), format!("mimetype={}", cover.mimetype)));
            options.push((tag, format!("filename={}", cover.filename)));
        }
    }

    let keyframes = keyframes(source);
    let settings = format!("FFMPEG_ARGS=-c:v libsvtav1 -crf {crf} -preset {preset}");
    let mut command: Vec<String> = ["-hide_banner", "-nostdin", "-v", "error"].map(String::from).into();
    // Its state every second, for `parse_report`.
    command.extend(["-nostats", "-stats_period", "1", "-progress", "pipe:1"].map(String::from));
    // Stops at the first error instead of leaving a damaged video.
    command.extend(["-y", "-xerror", "-i"].map(String::from));
    command.push(text(input));
    command.extend(["-map", "0", "-c:v", "copy", "-c:v:0", "libsvtav1", "-metadata"].map(String::from));
    command.push(settings);
    command.extend(["-c:a", "copy", "-c:s", "copy"].map(String::from));
    for (option, value) in options {
        command.extend([format!("-{option}"), value]);
    }
    // Only here can the CRF have quarter steps. Keyframes also go where the
    // scene changes, unless the encoder decides about all of them.
    command.extend(["-svtav1-params".into(), format!("scd={}:crf={crf}", u8::from(keyframes.is_some()))]);
    if let Some(frames) = keyframes {
        command.extend(["-g".into(), frames.to_string()]);
    }
    command.extend(["-crf".into(), crf.into(), "-pix_fmt".into(), "yuv420p10le".into()]);
    command.extend(["-preset".into(), preset.to_string()]);
    // Matroska has no data streams, and is quicker to open with its index first.
    command.extend(["-dn", "-cues_to_front", "y"].map(String::from));
    command.push(text(output));
    Ok(command)
}

/// Decodes all video and audio, which shows whether a file is intact.
pub fn decode(file: &Path) -> Vec<String> {
    let mut command: Vec<String> =
        ["-hide_banner", "-nostdin", "-nostats", "-v", "error", "-xerror", "-i"].map(String::from).into();
    command.push(text(file));
    command.extend(["-map", "0:v?", "-map", "0:a?", "-f", "null", "-"].map(String::from));
    command
}

pub fn crf_search(source: &Path, preset: u8, vmaf: u32, temporary: &Path) -> Vec<String> {
    let mut command: Vec<String> = vec!["crf-search".into(), "--input".into(), text(source)];
    command.extend(["--preset".into(), preset.to_string(), "--min-vmaf".into(), vmaf.to_string()]);
    // The search always has a limit for the size; this one never matters.
    command.extend(["--max-encoded-percent", "1000", "--temp-dir"].map(String::from));
    command.extend([text(temporary), "--stdout-format".into(), "json".into()]);
    command
}

/// As short as possible: 24, 21.5.
pub fn format_crf(crf: f64) -> String {
    let text = format!("{crf:.4}");
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

/// What a line of the search says.
#[derive(Debug, PartialEq)]
pub enum Search {
    Sample { crf: String, vmaf: f64 },
    Found { crf: String, vmaf: f64 },
    /// It ended without a result, for the reason if there is one.
    Failed(Option<String>),
    /// Something else the program reports.
    Other,
    /// Not a message, but text for the log.
    Text,
}

pub fn parse_search(line: &str) -> Search {
    let Ok(message) = serde_json::from_str::<Value>(line) else { return Search::Text };
    let number = |name: &str| {
        let value = &message[name];
        value.as_f64().or_else(|| value.as_str()?.trim().parse().ok()).filter(|value: &f64| value.is_finite())
    };
    let scores = number("crf").map(format_crf).zip(number("vmaf"));
    match (message["type"].as_str(), scores) {
        (Some("sample-encode-done"), Some((crf, vmaf))) => Search::Sample { crf, vmaf },
        (Some("crf-search-done"), Some((crf, vmaf))) => Search::Found { crf, vmaf },
        (Some("crf-search-done"), None) => Search::Failed(None),
        (Some("crf-search-error"), _) => {
            Search::Failed(Some(message["message"].as_str().unwrap_or("unknown error").to_owned()))
        }
        _ => Search::Other,
    }
}

/// Frame rate of FFprobe, such as 24000/1001, in its lowest terms.
fn fraction(value: &Value) -> Option<(u64, u64)> {
    let (top, bottom) = value.as_str()?.split_once('/').unwrap_or((value.as_str()?, "1"));
    let (top, bottom) = (top.trim().parse::<u64>().ok()?, bottom.trim().parse::<u64>().ok()?);
    let (mut divisor, mut rest) = (top, bottom);
    while rest != 0 {
        (divisor, rest) = (rest, divisor % rest);
    }
    (top > 0 && bottom > 0).then(|| (top / divisor, bottom / divisor))
}

/// Compares both videos and writes the result to vmaf.json in the folder it
/// runs in.
pub fn vmaf(source: &Path, encoded: &Path, streams: &[Value], threads: usize) -> Vec<String> {
    let video = streams::main_video(streams).unwrap_or(&Value::Null);
    let side = |name: &str| video[name].as_u64().unwrap_or(0);
    let large = side("width").max(side("height")) >= 3840;
    let hdr = matches!(video["color_transfer"].as_str(), Some("smpte2084" | "arib-std-b67"));
    // Frame by frame at a constant rate: rounded times of the container would
    // compare each frame with the one beside it.
    let timeline = match (fraction(&video["avg_frame_rate"]), fraction(&video["r_frame_rate"])) {
        (Some(average), Some(nominal)) if average == nominal => {
            format!("settb=expr=1/{},setpts=N*{}", average.0, average.1)
        }
        _ => "setpts=PTS-STARTPTS".into(),
    };
    let model = match (large, hdr) {
        (true, true) => ":model='version=vmaf_4k_v0.6.1neg'",
        (true, false) => ":model='version=vmaf_4k_v0.6.1'",
        (false, true) => ":model='version=vmaf_v0.6.1neg'",
        (false, false) => "",
    };
    let graph = format!(
        "[0:V]format=yuv420p10le,{timeline}[ref];[1:V]format=yuv420p10le,{timeline}[dist];\
         [dist][ref]libvmaf=log_path=vmaf.json:log_fmt=json:n_threads={threads}:n_subsample=10{model}"
    );
    let mut command: Vec<String> =
        ["-hide_banner", "-v", "error", "-nostdin", "-nostats", "-i"].map(String::from).into();
    command.extend([text(source), "-i".into(), text(encoded), "-lavfi".into(), graph]);
    command.extend(["-f", "null", "-"].map(String::from));
    command
}

/// Mean and lowest score.
pub fn parse_vmaf(report: &str) -> Result<(f64, f64), String> {
    let report: Value = serde_json::from_str(report).unwrap_or_default();
    let scores = &report["pooled_metrics"]["vmaf"];
    scores["mean"]
        .as_f64()
        .zip(scores["min"].as_f64())
        .ok_or_else(|| "FFmpeg returned an invalid VMAF report.".into())
}

/// Height of the video in an answer of FFprobe.
pub fn parse_height(probe: &str) -> Option<u64> {
    let probe: Value = serde_json::from_str(probe).ok()?;
    probe["streams"][0]["height"].as_u64().filter(|height| *height > 0)
}

/// Hours, minutes, and seconds.
pub fn format_time(seconds: f64) -> String {
    let total = seconds.max(0.0).round_ties_even() as u64;
    format!("{:02}:{:02}:{:02}", total / 3600, total / 60 % 60, total % 60)
}

/// How far the encoder is.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Progress {
    /// Between 0 and 1.
    pub part: Option<f64>,
    /// Frames per second.
    pub fps: Option<String>,
    /// Seconds.
    pub left: Option<f64>,
}

impl Progress {
    /// From what is done after so many seconds of work.
    pub fn new(frames: u64, position: f64, duration: Option<f64>, worked: f64) -> Self {
        let part = duration
            .filter(|duration| *duration > 0.0 && position > 0.0)
            .map(|duration| (position / duration).min(1.0));
        let fps = (frames > 0 && worked > 0.0).then(|| {
            let fps = frames as f64 / worked;
            if fps < 10.0 { format!("{fps:.1}") } else { format!("{fps:.0}") }
        });
        Self { part, fps, left: part.map(|part| worked * (1.0 - part) / part) }
    }
}

/// What a line of FFmpeg with `-progress` says.
#[derive(Debug, PartialEq)]
pub enum Report<'a> {
    Frames(u64),
    /// Seconds of the video that are written.
    Position(f64),
    /// All values of this moment were told.
    Complete,
    /// Another value, or what the encoder says about itself.
    Other,
    /// Something went wrong.
    Trouble(&'a str),
}

pub fn parse_report(line: &str) -> Report<'_> {
    static VALUE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^([a-z0-9_]+)=\s*(\S*)$").expect("a valid pattern"));
    let line = line.trim();
    let Some(found) = VALUE.captures(line) else {
        let harmless = line.is_empty() || line.starts_with("Svt[") && !line.starts_with("Svt[error]");
        return if harmless { Report::Other } else { Report::Trouble(line) };
    };
    match &found[1] {
        "frame" => found[2].parse().map_or(Report::Other, Report::Frames),
        // Not known at first.
        "out_time_us" => found[2].parse().map_or(Report::Other, |time: f64| Report::Position(time / 1e6)),
        "progress" => Report::Complete,
        _ => Report::Other,
    }
}

/// A line of ab-av1 without its own time and the name of its part.
pub fn clean_line(line: &str) -> &str {
    static PREFIX: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^\[\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?Z\s+(?:TRACE|DEBUG|INFO|WARN|ERROR)\s+[^\]]+\]\s*")
            .expect("a valid pattern")
    });
    line[PREFIX.find(line).map_or(0, |found| found.end())..].trim()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const ALL: Tracks = Tracks { filter: false, keep_undetermined: true, keep_images: true };

    fn source(streams: &[Value]) -> Source {
        Source { streams: streams.to_vec(), duration: Some(60.0) }
    }

    fn command(source: &Source, tracks: Tracks, covers: &[Cover]) -> Vec<String> {
        encode(Path::new("input.mkv"), Path::new("output.mkv"), "18", 6, source, &tracks, covers).unwrap()
    }

    /// What is between the copied codecs and the settings of the encoder.
    fn stream_options(command: &[String]) -> String {
        let command = command.join(" ");
        let (_, options) = command.split_once("-c:s copy ").unwrap();
        options.split_once(" -svtav1-params").unwrap().0.to_owned()
    }
    fn plain() -> Vec<Value> {
        vec![
            json!({"index": 0, "codec_type": "video"}),
            json!({"index": 1, "codec_type": "audio", "tags": {"language": "eng"}}),
            json!({"index": 2, "codec_type": "audio", "tags": {"language": "ita"}}),
        ]
    }

    #[test]
    fn the_encode_command_is_the_one_of_ab_av1() {
        let mut film = source(&plain());
        film.streams[0]["avg_frame_rate"] = json!("24000/1001");
        assert_eq!(
            command(&film, ALL, &[]).join(" "),
            "-hide_banner -nostdin -v error -nostats -stats_period 1 -progress pipe:1 \
             -y -xerror -i input.mkv -map 0 -c:v copy -c:v:0 libsvtav1 \
             -metadata FFMPEG_ARGS=-c:v libsvtav1 -crf 18 -preset 6 -c:a copy -c:s copy \
             -max_interleave_delta 0 -bsf:v:0 av1_metadata -svtav1-params scd=0:crf=18 \
             -crf 18 -pix_fmt yuv420p10le -preset 6 -dn -cues_to_front y output.mkv"
        );
        // From 3 minutes on, there is a keyframe at least every 10 seconds.
        film.duration = Some(180.0);
        assert!(command(&film, ALL, &[]).join(" ").contains(" -svtav1-params scd=1:crf=18 -g 240 -crf 18 "));
        film.streams[0]["avg_frame_rate"] = json!("0/0");
        assert!(command(&film, ALL, &[]).join(" ").contains(" -svtav1-params scd=0:crf=18 -crf 18 "));

        assert_eq!(
            stream_options(&command(&source(&plain()), Tracks { filter: true, ..ALL }, &[])),
            "-max_interleave_delta 0 -bsf:v:0 av1_metadata -map -0 -map 0:0 -map 0:2 -map 0:1 \
             -disposition:a:0 default -disposition:a:1 0"
        );
    }
    #[test]
    fn covers_are_attached_and_not_mapped() {
        let streams = source(&[
            json!({"index": 0, "codec_type": "video"}),
            json!({"index": 1, "codec_type": "attachment", "tags": {"filename": "font.ttf"}}),
            json!({"index": 2, "codec_type": "attachment", "tags": {"filename": "back.jpg"}}),
            json!({"index": 3, "codec_type": "video", "disposition": {"attached_pic": 1}}),
        ]);
        let cover =
            Cover { path: "temp.jpg".into(), filename: "cover.jpg".into(), mimetype: "image/jpeg".into() };
        assert_eq!(
            stream_options(&command(&streams, ALL, &[cover])),
            "-max_interleave_delta 0 -bsf:v:0 av1_metadata -map -0 -map 0:0 -map 0:1 -map 0:2 -attach temp.jpg \
             -metadata:s:t:2 mimetype=image/jpeg -metadata:s:t:2 filename=cover.jpg"
        );
        // Without images only the font stays.
        assert_eq!(
            stream_options(&command(&streams, Tracks { keep_images: false, ..ALL }, &[])),
            "-max_interleave_delta 0 -bsf:v:0 av1_metadata -map -0 -map 0:0 -map 0:1"
        );
        // A cover that was not copied would be lost.
        assert!(encode(Path::new("a"), Path::new("b"), "18", 6, &streams, &ALL, &[]).is_err());
    }

    #[test]
    fn values_the_encoder_does_not_know_are_refused() {
        for (crf, preset) in [("-1", 6), ("64", 6), ("bad", 6), ("NaN", 6), ("18", 14)] {
            assert!(encode(Path::new("a"), Path::new("b"), crf, preset, &source(&plain()), &ALL, &[]).is_err());
        }
    }

    #[test]
    fn outputs_are_mkv_files_in_a_folder_beside_the_source() {
        assert_eq!(output_path(Path::new("D:\\media\\a.b.mp4")), Path::new("D:\\media\\Output\\a.b.mkv"));
        assert_eq!(
            partial_path(Path::new("D:\\Output\\a.mkv")),
            Path::new("D:\\Output\\.tmp.encoding.a.mkv")
        );
    }

    #[test]
    fn the_search_reads_and_writes_what_ab_av1_expects() {
        assert_eq!(
            crf_search(Path::new("a.mkv"), 4, 95, Path::new("T")).join(" "),
            "crf-search --input a.mkv --preset 4 --min-vmaf 95 --max-encoded-percent 1000 --temp-dir T \
             --stdout-format json"
        );
        assert_eq!(
            parse_search(r#"{"type":"crf-search-done","crf":21.5,"vmaf":95.2}"#),
            Search::Found { crf: "21.5".into(), vmaf: 95.2 }
        );
        assert_eq!(
            parse_search(r#"{"type":"sample-encode-done","crf":24.0,"vmaf":90}"#),
            Search::Sample { crf: "24".into(), vmaf: 90.0 }
        );
        assert_eq!(
            parse_search(r#"{"type":"crf-search-error","message":"no"}"#),
            Search::Failed(Some("no".into()))
        );
        assert_eq!(parse_search(r#"{"type":"crf-search-done"}"#), Search::Failed(None));
        assert_eq!(parse_search(r#"{"type":"new"}"#), Search::Other);
        assert_eq!(parse_search("Error: x"), Search::Text);
        assert_eq!([format_crf(30.0), format_crf(0.0), format_crf(22.25)], ["30", "0", "22.25"]);
    }

    #[test]
    fn vmaf_compares_frame_by_frame_with_the_right_model() {
        let graph = |video: Value| vmaf(Path::new("a"), Path::new("b"), &[video], 8)[10].clone();
        let film = graph(json!({"codec_type": "video", "width": 1920, "height": 1080,
            "avg_frame_rate": "24000/1001", "r_frame_rate": "24000/1001"}));
        assert_eq!(film.matches("settb=expr=1/24000,setpts=N*1001").count(), 2);
        assert!(film.ends_with(
            "[dist][ref]libvmaf=log_path=vmaf.json:log_fmt=json:n_threads=8:n_subsample=10"
        ));
        let hdr = graph(json!({"codec_type": "video", "width": 3840, "height": 1600,
            "color_transfer": "smpte2084", "avg_frame_rate": "0/0", "r_frame_rate": "50/2"}));
        assert!(hdr.contains("setpts=PTS-STARTPTS") && hdr.ends_with("vmaf_4k_v0.6.1neg'"));
        assert_eq!(fraction(&json!("50/2")), Some((25, 1)));
        assert_eq!(
            parse_vmaf(r#"{"pooled_metrics":{"vmaf":{"mean":97.36,"min":84.27}}}"#).unwrap(),
            (97.36, 84.27)
        );
        assert!(parse_vmaf("{}").is_err());
    }

    #[test]
    fn progress_is_read_from_the_values_of_ffmpeg() {
        assert_eq!(parse_report("frame=42"), Report::Frames(42));
        assert_eq!(parse_report("out_time_us=1750000"), Report::Position(1.75));
        assert_eq!(parse_report("progress=continue"), Report::Complete);
        for line in ["out_time_us=N/A", "bitrate= 512.3kbits/s", "stream_0_0_q=18.0", "Svt[info]: SVT", ""] {
            assert_eq!(parse_report(line), Report::Other);
        }
        assert_eq!(parse_report("Svt[error]: no"), Report::Trouble("Svt[error]: no"));
        assert_eq!(parse_report("Error opening input: x=1 y"), Report::Trouble("Error opening input: x=1 y"));

        assert_eq!(
            Progress::new(240, 10.0, Some(40.0), 20.0),
            Progress { part: Some(0.25), fps: Some("12".into()), left: Some(60.0) }
        );
        assert_eq!(Progress::new(3, 0.0, Some(40.0), 2.0), Progress { fps: Some("1.5".into()), ..Progress::default() });
        assert_eq!(Progress::new(0, 0.0, None, 0.0), Progress::default());
        assert_eq!(duration(&json!({"format": {"duration": "12.5"}})), Some(12.5));
        assert_eq!(duration(&json!({"format": {"duration": "N/A"}})), None);
    }

    #[test]
    fn lines_of_the_search_lose_their_prefix() {
        assert_eq!(
            clean_line("[2026-10-31T10:00:00Z INFO  ab_av1::command::crf_search] crf 24 "),
            "crf 24"
        );
        assert_eq!(clean_line("[other] text"), "[other] text");
    }
}