//! Keeps FFmpeg, MKVToolNix, and ab-av1 beside the app at the versions it was made for.
//! `assets/tools.json` names them with the SHA-256 of each file and a package
//! on GitHub. Only what is missing or of another version is downloaded, so an
//! update of the app brings its tools along, and the app also works when it
//! was downloaded alone.

use crate::tools;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

/// The versions that were installed, so that not every start reads all files.
const RECORD: &str = "versions.json";
/// How long each read may take, not the whole download.
const PATIENCE: std::time::Duration = std::time::Duration::from_secs(60);

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Tool {
    pub name: String,
    pub version: String,
    /// The package: a zip with the files.
    link: String,
    /// SHA-256 of each file, by its place in the folder and in the package.
    files: BTreeMap<String, String>,
}

/// How the work goes on.
#[derive(Debug)]
pub enum Event {
    Progress(String),
    /// The tools that are ready for [Tool::install], maybe none.
    Done(Result<Vec<Tool>, String>),
}

fn list() -> Vec<Tool> {
    serde_json::from_str(include_str!("../assets/tools.json")).expect("assets/tools.json")
}

/// The folder to keep current. Nothing for test copies, unless they bring a
/// server of their own.
pub fn folder() -> Option<PathBuf> {
    if crate::settings::is_separate() && std::env::var_os("LTF_TOOLS_URL").is_none() {
        return None;
    }
    tools::own_folder()
}

/// Downloads what is not as it should be. The files in use stay untouched.
/// ab-av1 is only needed for the automatic CRF.
pub fn refresh(folder: &Path, auto_crf: bool, tell: impl Fn(Event)) {
    let mut ready = Vec::new();
    for tool in list().into_iter().filter(|tool| auto_crf || tool.name != "ab-av1") {
        tool.remove_old_files(folder);
        if !tool.is_wanted(folder) {
            let _ = fs::remove_dir_all(tool.staging(folder));
            continue;
        }
        if let Err(error) = tool.fetch(folder, |percent| tell(Event::Progress(format!("Downloading {tool} · {percent}%")))) {
            return tell(Event::Done(Err(error)));
        }
        ready.push(tool);
    }
    tell(Event::Done(Ok(ready)));
}

impl std::fmt::Display for Tool {
    fn fmt(&self, text: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(text, "{} {}", self.name, self.version)
    }
}

impl Tool {
    /// What has to be there for it to work.
    fn programs(&self) -> impl Iterator<Item = (&String, &String)> {
        self.files.iter().filter(|(file, _)| file.ends_with(".exe") || file.ends_with(".dll"))
    }

    fn staging(&self, folder: &Path) -> PathBuf {
        folder.join(format!("{}.download", self.name))
    }

    fn is_wanted(&self, folder: &Path) -> bool {
        if !self.programs().all(|(file, _)| folder.join(file).is_file()) {
            return true;
        }
        if read_record(folder).get(&self.name) == Some(&self.version) {
            return false;
        }
        let same = self.programs().all(|(file, hash)| hash_of(&folder.join(file)).as_ref() == Some(hash));
        if same {
            self.note(folder);
        }
        !same
    }

    fn note(&self, folder: &Path) {
        let mut record = read_record(folder);
        record.insert(self.name.clone(), self.version.clone());
        // Without it, the next start only takes longer.
        if let Ok(text) = serde_json::to_vec_pretty(&record) {
            let _ = fs::write(folder.join(RECORD), text);
        }
    }

    fn link(&self) -> String {
        #[cfg(debug_assertions)]
        if let Ok(server) = std::env::var("LTF_TOOLS_URL") {
            return format!("{server}/{}", self.link.rsplit('/').next().unwrap_or_default());
        }
        self.link.clone()
    }

    /// Downloads and checks the files into a folder of their own.
    fn fetch(&self, folder: &Path, progress: impl Fn(u64)) -> Result<(), String> {
        let staging = self.staging(folder);
        // From a start that ended before they could be installed.
        if self.files.iter().all(|(file, hash)| hash_of(&staging.join(file)).as_ref() == Some(hash)) {
            return Ok(());
        }
        let _ = fs::remove_dir_all(&staging);
        let result = self.fetch_into(&staging, progress);
        if result.is_err() {
            let _ = fs::remove_dir_all(&staging);
        }
        result
    }

    fn fetch_into(&self, staging: &Path, progress: impl Fn(u64)) -> Result<(), String> {
        let unsaved = |_| format!("Cannot save {self} next to the app");
        fs::create_dir_all(staging).map_err(unsaved)?;
        let package = staging.join("package.zip");
        download(&self.link(), &package, &self.to_string(), |percent| {
            progress(percent);
            true
        })?;
        let damaged = || format!("The download of {self} is damaged; nothing was changed");
        let mut archive =
            File::open(&package).ok().and_then(|file| zip::ZipArchive::new(file).ok()).ok_or_else(damaged)?;
        // Only the files that are expected, whatever else is in there.
        for (name, hash) in &self.files {
            let target = staging.join(name);
            fs::create_dir_all(target.parent().unwrap_or(staging)).map_err(unsaved)?;
            let mut source = archive.by_name(name).map_err(|_| damaged())?;
            let mut file = File::create(&target).map_err(unsaved)?;
            std::io::copy(&mut source, &mut file).map_err(|_| damaged())?;
            drop(file);
            if hash_of(&target).as_ref() != Some(hash) {
                return Err(damaged());
            }
        }
        drop(archive);
        let _ = fs::remove_file(package);
        Ok(())
    }

    /// Puts the downloaded files in place: all of them, or none. One that is
    /// in use can be renamed, not overwritten, so it steps aside first.
    pub fn install(&self, folder: &Path) -> Result<(), String> {
        let staging = self.staging(folder);
        self.remove_old_files(folder);
        let mut moved: Vec<(PathBuf, bool)> = Vec::new();
        for file in self.files.keys() {
            let target = folder.join(file);
            let _ = fs::create_dir_all(target.parent().unwrap_or(folder));
            let had_one = target.exists();
            let aside = !had_one || fs::rename(&target, old(&target)).is_ok();
            if aside {
                moved.push((target.clone(), had_one));
            }
            if !aside || fs::rename(staging.join(file), &target).is_err() {
                // Back as it was.
                for (target, had_one) in moved.iter().rev() {
                    let _ = fs::remove_file(target);
                    if *had_one {
                        let _ = fs::rename(old(target), target);
                    }
                }
                return Err(format!("Cannot replace {}", self.name));
            }
        }
        self.note(folder);
        self.remove_old_files(folder);
        let _ = fs::remove_dir_all(staging);
        Ok(())
    }

    /// One that was still in use goes at the next start.
    fn remove_old_files(&self, folder: &Path) {
        for file in self.files.keys() {
            let _ = fs::remove_file(old(&folder.join(file)));
        }
    }
}

/// Saves what a link leads to. `progress` hears each percent and returns
/// false to give up.
pub fn download(link: &str, target: &Path, name: &str, progress: impl Fn(u64) -> bool) -> Result<(), String> {
    let interrupted = || format!("The download of {name} was interrupted");
    let unsaved = |_| format!("Cannot save the download of {name}");
    progress(0);
    let mut answer = reqwest::blocking::Client::builder()
        .user_agent(concat!("LTF AV1 Encoder/", env!("CARGO_PKG_VERSION")))
        .timeout(PATIENCE)
        .build()
        .and_then(|client| client.get(link).send())
        .and_then(reqwest::blocking::Response::error_for_status)
        .map_err(|_| format!("Cannot download {name}"))?;
    let size = answer.content_length().unwrap_or(0).max(1);
    let mut file = File::create(target).map_err(unsaved)?;
    let (mut buffer, mut done, mut shown) = (vec![0; 256 * 1024], 0, 0);
    loop {
        let count = answer.read(&mut buffer).map_err(|_| interrupted())?;
        if count == 0 {
            return Ok(());
        }
        file.write_all(&buffer[..count]).map_err(unsaved)?;
        done += count as u64;
        let percent = (done * 100 / size).min(100);
        if percent != shown {
            shown = percent;
            if !progress(percent) {
                return Err(interrupted());
            }
        }
    }
}

fn old(file: &Path) -> PathBuf {
    let mut name = file.as_os_str().to_owned();
    name.push(".old");
    name.into()
}

fn read_record(folder: &Path) -> BTreeMap<String, String> {
    fs::read(folder.join(RECORD)).ok().and_then(|text| serde_json::from_slice(&text).ok()).unwrap_or_default()
}

pub fn hash_of(file: &Path) -> Option<String> {
    let mut file = File::open(file).ok()?;
    let mut context = ring::digest::Context::new(&ring::digest::SHA256);
    let mut buffer = vec![0; 1024 * 1024];
    loop {
        match file.read(&mut buffer).ok()? {
            0 => break,
            count => context.update(&buffer[..count]),
        }
    }
    Some(context.finish().as_ref().iter().map(|byte| format!("{byte:02x}")).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool(folder: &Path, text: &str) -> Tool {
        let sample = folder.join("sample");
        fs::write(&sample, text).unwrap();
        let hash = hash_of(&sample).unwrap();
        Tool {
            name: "Test".into(),
            version: "2".into(),
            link: String::new(),
            files: [("sub/ltf-one.exe".into(), hash.clone()), ("sub/ltf-two.exe".into(), hash)].into(),
        }
    }

    fn put(folder: &Path, text: &str) {
        fs::create_dir_all(folder.join("sub")).unwrap();
        for name in ["sub/ltf-one.exe", "sub/ltf-two.exe"] {
            fs::write(folder.join(name), text).unwrap();
        }
    }

    #[test]
    fn the_list_is_complete() {
        let tools = list();
        assert_eq!(tools.iter().map(|tool| tool.name.as_str()).collect::<Vec<_>>(), ["ab-av1", "FFmpeg", "MKVToolNix"]);
        for tool in tools {
            assert!(tool.link.starts_with("https://github.com/LatinoF/LTF-AV1-Encoder/releases/download/v"));
            assert!(tool.link.ends_with(&format!("/{}-{}.zip", tool.name, tool.version)));
            assert!(tool.programs().count() > 0);
            assert!(tool.files.iter().all(|(file, hash)| hash.len() == 64 && !file.contains("..") && !file.contains('\\')));
        }
    }

    #[test]
    fn only_missing_and_other_versions_are_wanted() {
        let folder = tempfile::tempdir().unwrap();
        let (folder, tool) = (folder.path(), tool(folder.path(), "new"));
        assert!(tool.is_wanted(folder));
        put(folder, "old");
        assert!(tool.is_wanted(folder));
        put(folder, "new");
        assert!(!tool.is_wanted(folder));
        assert_eq!(read_record(folder)["Test"], "2");
        // Files the user put there stay until the app needs another version.
        put(folder, "own");
        assert!(!tool.is_wanted(folder));
        assert!(Tool { version: "3".into(), ..tool.clone() }.is_wanted(folder));
        fs::remove_file(folder.join("sub/ltf-two.exe")).unwrap();
        assert!(tool.is_wanted(folder));
    }

    #[test]
    fn all_files_are_replaced_or_none() {
        let folder = tempfile::tempdir().unwrap();
        let (folder, tool) = (folder.path(), tool(folder.path(), "new"));
        let read = |name: &str| fs::read_to_string(folder.join(name)).unwrap();
        put(folder, "old");
        put(&tool.staging(folder), "new");
        fs::remove_file(tool.staging(folder).join("sub/ltf-two.exe")).unwrap();
        assert!(tool.install(folder).is_err());
        assert_eq!((read("sub/ltf-one.exe"), read("sub/ltf-two.exe")), ("old".into(), "old".into()));
        put(&tool.staging(folder), "new");
        tool.install(folder).unwrap();
        assert_eq!((read("sub/ltf-one.exe"), read("sub/ltf-two.exe")), ("new".into(), "new".into()));
        assert!(!tool.is_wanted(folder));
        assert!(!tool.staging(folder).exists());
        assert_eq!(fs::read_dir(folder.join("sub")).unwrap().count(), 2);
    }
}