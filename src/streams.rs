//! Which streams of a video are kept, in which order, and which of them play
//! by default. Streams are the objects of FFprobe.

use regex::Regex;
use serde_json::Value;
use std::path::Path;
use std::sync::LazyLock;

/// Languages that are kept, in the order of preference, with their names.
const LANGUAGES: [&[&str]; 3] =
    [&["it", "ita", "italian"], &["en", "eng", "english"], &["ja", "jpn", "japanese"]];
/// Rank of a subtitle without a language, after all of `LANGUAGES`.
const UNDETERMINED: usize = LANGUAGES.len();
const DISPOSITIONS: [&str; 17] = [
    "default",
    "dub",
    "original",
    "comment",
    "lyrics",
    "karaoke",
    "forced",
    "hearing_impaired",
    "visual_impaired",
    "clean_effects",
    "attached_pic",
    "timed_thumbnails",
    "captions",
    "descriptions",
    "metadata",
    "dependent",
    "still_image",
];
const IMAGES: [&str; 10] = ["avif", "bmp", "gif", "ico", "jpeg", "jpg", "png", "tif", "tiff", "webp"];

pub fn kind(stream: &Value) -> &str {
    stream["codec_type"].as_str().unwrap_or_default()
}

/// The first of these tags that is there.
pub fn tag(stream: &Value, names: &[&str]) -> String {
    names
        .iter()
        .find_map(|name| match &stream["tags"][name] {
            Value::Null => None,
            Value::String(text) => Some(text.clone()),
            other => Some(other.to_string()),
        })
        .unwrap_or_default()
}

fn has(stream: &Value, disposition: &str) -> bool {
    match &stream["disposition"][disposition] {
        Value::Bool(value) => *value,
        Value::Number(value) => value.as_f64() != Some(0.0),
        _ => false,
    }
}

/// A cover, which FFprobe lists as a video.
pub fn is_cover(stream: &Value) -> bool {
    has(stream, "attached_pic")
}

pub fn is_image_attachment(stream: &Value) -> bool {
    kind(stream) == "attachment"
        && (tag(stream, &["mimetype", "MIMETYPE"]).to_lowercase().starts_with("image/")
            || Path::new(&tag(stream, &["filename", "FILENAME"]).to_lowercase())
                .extension()
                .is_some_and(|extension| IMAGES.iter().any(|image| extension == *image)))
}

fn is_main_video(stream: &Value) -> bool {
    kind(stream) == "video" && !is_cover(stream)
}

pub fn main_video(streams: &[Value]) -> Option<&Value> {
    streams.iter().find(|stream| is_main_video(stream))
}

/// All streams, with the video before a cover that may precede it.
pub fn main_video_first(streams: &[Value]) -> Vec<&Value> {
    let main = streams.iter().position(is_main_video);
    let others = streams.iter().enumerate().filter(|(index, _)| Some(*index) != main);
    main.map(|index| &streams[index]).into_iter().chain(others.map(|(_, stream)| stream)).collect()
}

fn languages(stream: &Value) -> Vec<String> {
    ["language", "language_ietf", "language-ietf"]
        .iter()
        .map(|name| tag(stream, &[name]).trim().to_lowercase())
        .filter(|language| !language.is_empty())
        .collect()
}

/// Place of the stream's language in `LANGUAGES`.
fn rank(stream: &Value) -> Option<usize> {
    let spoken = languages(stream);
    LANGUAGES
        .iter()
        .position(|names| names.iter().any(|name| spoken.iter().any(|language| language.starts_with(name))))
}

/// The streams that stay when extra tracks are removed: the video first, then
/// the audio by language, then all others in their order.
pub fn filtered(streams: &[Value], keep_undetermined: bool) -> Vec<&Value> {
    let stays = |stream: &&Value| {
        !matches!(kind(stream), "audio" | "subtitle")
            || rank(stream).is_some()
            || keep_undetermined && languages(stream).iter().any(|language| language.starts_with("und"))
    };
    let kept: Vec<&Value> = streams.iter().filter(stays).collect();
    let mut order: Vec<usize> = kept.iter().position(|stream| is_main_video(stream)).into_iter().collect();
    for language in 0..LANGUAGES.len() {
        order.extend(
            (0..kept.len()).filter(|index| kind(kept[*index]) == "audio" && rank(kept[*index]) == Some(language)),
        );
    }
    let others: Vec<usize> = (0..kept.len()).filter(|index| !order.contains(index)).collect();
    order.into_iter().chain(others).map(|index| kept[index]).collect()
}

/// FFmpeg options that take exactly these streams.
pub fn mapping(streams: &[&Value]) -> Result<Vec<(String, String)>, String> {
    let mut options = vec![("map".to_owned(), "-0".to_owned())];
    for stream in streams {
        let index = stream["index"].as_i64().ok_or("FFprobe did not number the streams.")?;
        options.push(("map".into(), format!("0:{index}")));
    }
    Ok(options)
}

fn joined(flags: &[&str]) -> String {
    if flags.is_empty() { "0".into() } else { flags.join("+") }
}

/// The first audio plays by default and takes over any forced flag; all other
/// flags stay.
pub fn audio_dispositions(streams: &[&Value]) -> Vec<(String, String)> {
    let audio: Vec<&&Value> = streams.iter().filter(|stream| kind(stream) == "audio").collect();
    let forced = audio.iter().any(|stream| has(stream, "forced"));
    audio
        .iter()
        .enumerate()
        .map(|(index, stream)| {
            let mut flags: Vec<&str> = DISPOSITIONS
                .into_iter()
                .filter(|flag| !matches!(*flag, "default" | "forced") && has(stream, flag))
                .collect();
            if index == 0 {
                flags.insert(0, "default");
                if forced {
                    flags.push("forced");
                }
            }
            (format!("disposition:a:{index}"), joined(&flags))
        })
        .collect()
}

fn is_named_forced(stream: &Value) -> bool {
    static FORCED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\bforced\b").expect("a valid pattern"));
    ["title", "name", "handler_name"].iter().any(|name| FORCED.is_match(&tag(stream, &[name])))
}

/// The forced subtitle of the preferred language shows by default, no other;
/// all other flags stay.
pub fn subtitle_dispositions(streams: &[&Value]) -> Vec<(String, String)> {
    let subtitles: Vec<&&Value> = streams.iter().filter(|stream| kind(stream) == "subtitle").collect();
    let default = subtitles
        .iter()
        .enumerate()
        .filter(|(_, stream)| has(stream, "forced") || is_named_forced(stream))
        .filter_map(|(index, stream)| {
            let undetermined =
                || languages(stream).iter().any(|language| language == "und" || language.starts_with("und-"));
            rank(stream).or_else(|| undetermined().then_some(UNDETERMINED)).map(|rank| (rank, index))
        })
        .min()
        .map(|(_, index)| index);
    subtitles
        .iter()
        .enumerate()
        .map(|(index, stream)| {
            let named = is_named_forced(stream);
            let mut flags: Vec<&str> = DISPOSITIONS
                .into_iter()
                .filter(|flag| *flag != "default" && (has(stream, flag) || *flag == "forced" && named))
                .collect();
            if default == Some(index) {
                flags.insert(0, "default");
            }
            (format!("disposition:s:{index}"), joined(&flags))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn audio(index: i64, language: &str) -> Value {
        json!({"index": index, "codec_type": "audio", "tags": {"language": language}})
    }

    fn indexes(streams: &[&Value]) -> Vec<i64> {
        streams.iter().map(|stream| stream["index"].as_i64().unwrap()).collect()
    }

    #[test]
    fn preferred_languages_stay_in_their_order() {
        let streams = [
            json!({"index": 0, "codec_type": "video", "disposition": {"attached_pic": 1}}),
            json!({"index": 1, "codec_type": "video"}),
            audio(2, "jpn"),
            audio(3, "fra"),
            audio(4, "en-US"),
            audio(5, "ita"),
            audio(6, "und"),
            json!({"index": 7, "codec_type": "subtitle", "tags": {"language": "deu"}}),
            json!({"index": 8, "codec_type": "subtitle", "tags": {"language-ietf": "it"}}),
            json!({"index": 9, "codec_type": "subtitle"}),
            json!({"index": 10, "codec_type": "attachment"}),
        ];
        assert_eq!(indexes(&filtered(&streams, true)), [1, 5, 4, 2, 0, 6, 8, 10]);
        assert_eq!(indexes(&filtered(&streams, false)), [1, 5, 4, 2, 0, 8, 10]);
        assert_eq!(indexes(&main_video_first(&streams))[..3], [1, 0, 2]);
    }

    #[test]
    fn the_first_audio_takes_default_and_forced_and_others_keep_their_flags() {
        let streams = [
            json!({"index": 1, "codec_type": "audio", "disposition": {"original": 1, "default": 0}}),
            json!({"index": 2, "codec_type": "audio", "disposition": {"default": 1, "forced": 1, "hearing_impaired": 1}}),
        ];
        assert_eq!(
            audio_dispositions(&streams.iter().collect::<Vec<_>>()),
            [
                ("disposition:a:0".into(), "default+original+forced".into()),
                ("disposition:a:1".into(), "hearing_impaired".into())
            ]
        );
    }

    #[test]
    fn the_forced_subtitle_of_the_preferred_language_is_the_default() {
        let subtitle = |language: &str, title: &str, forced: i32| {
            json!({"codec_type": "subtitle", "tags": {"language": language, "title": title},
                "disposition": {"default": 1, "forced": forced}})
        };
        let values = |streams: &[Value]| {
            let all: Vec<&Value> = streams.iter().collect();
            subtitle_dispositions(&all).into_iter().map(|(_, value)| value).collect::<Vec<_>>()
        };
        assert_eq!(
            values(&[
                subtitle("jpn", "Forced", 0),
                subtitle("ita", "Signs [FORCED]", 0),
                subtitle("ita", "Signs", 1),
                subtitle("und", "Forced", 1),
            ]),
            ["forced", "default+forced", "forced", "forced"]
        );
        // One without a language is the last resort, and none is needed.
        assert_eq!(values(&[subtitle("ita", "", 0), subtitle("und", "Forced", 0)]), ["0", "default+forced"]);
        assert_eq!(values(&[subtitle("ita", "Unforced", 0)]), ["0"]);
        assert_eq!(values(&[subtitle("fra", "", 1)]), ["forced"]);
    }

    #[test]
    fn image_attachments_are_told_from_fonts() {
        let attachment = |filename: &str, mimetype: &str| {
            json!({"codec_type": "attachment", "tags": {"filename": filename, "mimetype": mimetype}})
        };
        assert!(is_image_attachment(&attachment("a", "image/jpeg")));
        assert!(is_image_attachment(&attachment("Cover.JPG", "")));
        assert!(!is_image_attachment(&attachment("font.ttf", "application/x-truetype-font")));
    }
}