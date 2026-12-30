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

/// What ab-av1 writes to until the encode is complete.
pub fn partial_path(output: &Path) -> PathBuf {
    output.with_file_name(format!(
        ".tmp.ab-av1-encoding.{}",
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

pub fn encode(
    source: &Path,
    output: &Path,
    crf: &str,
    preset: u8,
    streams: &[Value],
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
    let has_cover = streams.iter().any(streams::is_cover);
    if tracks.keep_images && covers.len() != streams.iter().filter(|stream| streams::is_cover(stream)).count() {
        return Err("Each attached cover must be copied before encoding.".into());
    }
    let mut command: Vec<String> = ["encode", "--input"].map(String::from).into();
    command.extend([text(source), "--crf".into(), crf.into(), "--preset".into(), preset.to_string()]);
    command.extend(["--output".into(), text(output), "--verify".into(), "--fail-fast".into()]);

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
    for (option, value) in options {
        command.extend(["--enc".into(), format!("{option}={value}")]);
    }
    Ok(command)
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

/// What a line of the encoder says about its progress.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Progress {
    /// Between 0 and 1.
    pub part: Option<f64>,
    /// Frames per second.
    pub fps: Option<String>,
    /// Seconds.
    pub left: Option<f64>,
}

/// Reads a line such as `78%, 23 fps, eta 5 seconds`.
pub fn parse_progress(line: &str) -> Progress {
    static PART: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\b(\d+(?:\.\d+)?)%,").expect("a valid pattern"));
    static FPS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)\bfps\s*[:=]\s*(\d+(?:\.\d+)?)|(\d+(?:\.\d+)?)\s*fps\b").expect("a valid pattern")
    });
    static LEFT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)\beta\s*[:=]?\s*((?:\d+(?:\.\d+)?\s*[hms]\s*)+)").expect("a valid pattern")
    });
    static UNIT: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)(\d+(?:\.\d+)?)\s*([hms])").expect("a valid pattern"));
    let fps = FPS
        .captures(line)
        .and_then(|found| found.get(1).or(found.get(2)))
        .map(|value| value.as_str().to_owned());
    let left = LEFT.captures(line).map(|found| {
        let seconds = UNIT.captures_iter(&found[1]).map(|part| {
            let value: f64 = part[1].parse().unwrap_or(0.0);
            value
                * match &part[2] {
                    "h" | "H" => 3600.0,
                    "m" | "M" => 60.0,
                    _ => 1.0,
                }
        });
        seconds.sum()
    });
    let part = PART.captures(line).and_then(|found| found[1].parse::<f64>().ok());
    Progress { part: part.map(|percent| (percent / 100.0).min(1.0)), fps, left }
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

    fn command(streams: &[Value], tracks: Tracks, covers: &[Cover]) -> Vec<String> {
        encode(Path::new("input.mkv"), Path::new("output.mkv"), "18", 6, streams, &tracks, covers).unwrap()
    }

    fn encoder_options(command: &[String]) -> Vec<&str> {
        command.windows(2).filter(|pair| pair[0] == "--enc").map(|pair| pair[1].as_str()).collect()
    }

    fn plain() -> Vec<Value> {
        vec![
            json!({"index": 0, "codec_type": "video"}),
            json!({"index": 1, "codec_type": "audio", "tags": {"language": "eng"}}),
            json!({"index": 2, "codec_type": "audio", "tags": {"language": "ita"}}),
        ]
    }

    #[test]
    fn the_encode_command_is_the_one_of_the_python_app() {
        assert_eq!(
            command(&plain(), ALL, &[]).join(" "),
            "encode --input input.mkv --crf 18 --preset 6 --output output.mkv --verify --fail-fast \
             --enc max_interleave_delta=0 --enc bsf:v:0=av1_metadata"
        );
        assert_eq!(
            encoder_options(&command(&plain(), Tracks { filter: true, ..ALL }, &[])),
            [
                "max_interleave_delta=0",
                "bsf:v:0=av1_metadata",
                "map=-0",
                "map=0:0",
                "map=0:2",
                "map=0:1",
                "disposition:a:0=default",
                "disposition:a:1=0"
            ]
        );
    }

    #[test]
    fn covers_are_attached_and_not_mapped() {
        let streams = [
            json!({"index": 0, "codec_type": "video"}),
            json!({"index": 1, "codec_type": "attachment", "tags": {"filename": "font.ttf"}}),
            json!({"index": 2, "codec_type": "attachment", "tags": {"filename": "back.jpg"}}),
            json!({"index": 3, "codec_type": "video", "disposition": {"attached_pic": 1}}),
        ];
        let cover =
            Cover { path: "temp.jpg".into(), filename: "cover.jpg".into(), mimetype: "image/jpeg".into() };
        assert_eq!(
            encoder_options(&command(&streams, ALL, &[cover]))[2..],
            [
                "map=-0",
                "map=0:0",
                "map=0:1",
                "map=0:2",
                "attach=temp.jpg",
                "metadata:s:t:2=mimetype=image/jpeg",
                "metadata:s:t:2=filename=cover.jpg"
            ]
        );
        // Without images only the font stays.
        assert_eq!(
            encoder_options(&command(&streams, Tracks { keep_images: false, ..ALL }, &[]))[2..],
            ["map=-0", "map=0:0", "map=0:1"]
        );
        // A cover that was not copied would be lost.
        assert!(encode(Path::new("a"), Path::new("b"), "18", 6, &streams, &ALL, &[]).is_err());
    }

    #[test]
    fn values_the_encoder_does_not_know_are_refused() {
        for (crf, preset) in [("-1", 6), ("64", 6), ("bad", 6), ("NaN", 6), ("18", 14)] {
            assert!(encode(Path::new("a"), Path::new("b"), crf, preset, &plain(), &ALL, &[]).is_err());
        }
    }

    #[test]
    fn outputs_are_mkv_files_in_a_folder_beside_the_source() {
        assert_eq!(output_path(Path::new("D:\\media\\a.b.mp4")), Path::new("D:\\media\\Output\\a.b.mkv"));
        assert_eq!(
            partial_path(Path::new("D:\\Output\\a.mkv")),
            Path::new("D:\\Output\\.tmp.ab-av1-encoding.a.mkv")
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
    fn progress_and_log_lines_are_read() {
        let read = |line| {
            let progress = parse_progress(line);
            (progress.fps.unwrap_or_default(), progress.left.map(format_time).unwrap_or_default())
        };
        assert_eq!(
            read("00:02:23 Encoding #### (23 fps, eta 1m 04s)"),
            ("23".into(), "00:01:04".into())
        );
        assert_eq!(read("(0.6 fps, eta 0s)"), ("0.6".into(), "00:00:00".into()));
        assert_eq!(read("fps= 31.5 q=2"), ("31.5".into(), String::new()));
        assert_eq!(read("eta 2h 1m"), (String::new(), "02:01:00".into()));
        assert_eq!(parse_progress("encoding started"), Progress::default());
        // The way ab-av1 0.11 writes it.
        assert_eq!(
            parse_progress("[2026-12-30T15:09:27Z INFO  ab_av1::command::encode] 78%, 23 fps, eta 5 seconds"),
            Progress { part: Some(0.78), fps: Some("23".into()), left: Some(5.0) }
        );
        assert_eq!(parse_progress("3%, 9 fps, eta 4 minutes").left, Some(240.0));
        assert_eq!(parse_progress("Encoded 6.15 MiB (24%)"), Progress::default());
        assert_eq!(
            clean_line("[2026-10-31T10:00:00Z INFO  ab_av1::command::encode] encoding a.mkv "),
            "encoding a.mkv"
        );
        assert_eq!(clean_line("[other] text"), "[other] text");
    }
}