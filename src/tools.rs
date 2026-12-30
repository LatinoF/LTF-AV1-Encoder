//! The programs the app works with: ab-av1, FFmpeg, and MKVToolNix, in the
//! folder `tools` beside it. PATH is only asked for one that is not there yet.

use std::path::{Path, PathBuf};

/// Where the programs of a run are.
#[derive(Clone, Debug)]
pub struct Programs {
    pub encoder: PathBuf,
    pub ffmpeg: PathBuf,
    pub ffprobe: PathBuf,
    pub mkvmerge: PathBuf,
    pub mkvextract: PathBuf,
    pub mkvpropedit: PathBuf,
}

const ENCODER: &str = "ab-av1.exe";

/// The folder with the programs that come with the app: beside it, or further
/// up when it runs where it was built.
fn folder() -> Option<PathBuf> {
    // Test builds run away from their tools.
    #[cfg(debug_assertions)]
    if let Some(folder) = std::env::var_os("LTF_TOOLS_DIR") {
        return Some(folder.into());
    }
    let app = std::env::current_exe().ok()?;
    let mut folders = app.ancestors().skip(1).map(|folder| folder.join("tools"));
    let beside = folders.next()?;
    let has_encoder = |folder: &PathBuf| folder.join(ENCODER).is_file();
    Some(if has_encoder(&beside) { beside } else { folders.find(has_encoder).unwrap_or(beside) })
}

/// The one beside the app, unless it works with another one. Only that one is
/// kept current: where the app was built, the folder belongs to the source.
pub fn own_folder() -> Option<PathBuf> {
    let beside = std::env::current_exe().ok()?.with_file_name("tools");
    (folder()? == beside).then_some(beside)
}

/// Whether no program is missing.
pub fn are_complete() -> bool {
    [ENCODER, "ffmpeg/ffmpeg.exe", "ffmpeg/ffprobe.exe", "mkvtoolnix/mkvmerge.exe", "mkvtoolnix/mkvextract.exe", "mkvtoolnix/mkvpropedit.exe"]
        .iter()
        .all(|place| find(place).is_some())
}

/// Puts the FFmpeg of the app first on PATH, since ab-av1 looks for it there.
pub fn prepare() {
    let Some(ffmpeg) = folder().map(|folder| folder.join("ffmpeg")) else { return };
    if let Some(path) = with_bundled(&ffmpeg, &std::env::var_os("PATH").unwrap_or_default()) {
        // Safe on Windows, also while other threads read it.
        unsafe { std::env::set_var("PATH", path) };
    }
}

/// PATH with the folder first, once. Nothing unless both programs are there.
fn with_bundled(ffmpeg: &Path, path: &std::ffi::OsStr) -> Option<std::ffi::OsString> {
    if !ffmpeg.join("ffmpeg.exe").is_file() || !ffmpeg.join("ffprobe.exe").is_file() {
        return None;
    }
    let same = |other: &Path| {
        let plain = |path: &Path| path.to_string_lossy().trim_end_matches('\\').to_lowercase();
        plain(other) == plain(ffmpeg)
    };
    let others = std::env::split_paths(path).filter(|entry| !entry.as_os_str().is_empty() && !same(entry));
    std::env::join_paths(std::iter::once(ffmpeg.to_owned()).chain(others)).ok()
}

fn on_path(name: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?).map(|folder| folder.join(name)).find(|file| file.is_file())
}

/// A program by its place in the folder of the tools.
fn find(place: &str) -> Option<PathBuf> {
    let own = folder().map(|folder| place.split('/').fold(folder, |path, part| path.join(part)));
    own.filter(|file| file.is_file()).or_else(|| on_path(name_of(place)))
}

fn name_of(place: &str) -> &str {
    place.rsplit('/').next().unwrap_or(place)
}

/// Its file, or only its name, so that the error can say what is missing.
fn locate(place: &str) -> PathBuf {
    find(place).unwrap_or_else(|| name_of(place).into())
}

pub fn ffprobe() -> PathBuf {
    locate("ffmpeg/ffprobe.exe")
}

/// Everything a run needs, or what is missing.
pub fn programs() -> Result<Programs, String> {
    Ok(Programs {
        encoder: find(ENCODER).ok_or("ab-av1 was not found. \"Check now\" in Settings, General downloads it.")?,
        ffmpeg: locate("ffmpeg/ffmpeg.exe"),
        ffprobe: ffprobe(),
        mkvmerge: locate("mkvtoolnix/mkvmerge.exe"),
        mkvextract: locate("mkvtoolnix/mkvextract.exe"),
        mkvpropedit: locate("mkvtoolnix/mkvpropedit.exe"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bundled_ffmpeg_comes_first_and_only_once() {
        let folder = tempfile::tempdir().unwrap();
        let tools = folder.path().join("ffmpeg");
        std::fs::create_dir(&tools).unwrap();
        let path = std::env::join_paths([Path::new("C:\\Other"), &tools]).unwrap();
        std::fs::write(tools.join("ffmpeg.exe"), "").unwrap();
        // Half of it is no use.
        assert!(with_bundled(&tools, &path).is_none());
        std::fs::write(tools.join("ffprobe.exe"), "").unwrap();
        let joined = with_bundled(&tools, &path).unwrap();
        assert_eq!(std::env::split_paths(&joined).collect::<Vec<_>>(), [tools, "C:\\Other".into()]);
    }
}