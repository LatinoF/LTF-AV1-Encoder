//! The Markdown report about a run, one in each output folder.

use crate::commands::{format_time, output_path};
use crate::encode::Options;
use std::path::{Path, PathBuf};

/// What is known about a completed file.
#[derive(Clone, Debug, Default)]
pub struct Entry {
    pub source: PathBuf,
    pub crf: Option<String>,
    /// Seconds the encoder worked.
    pub time: Option<f64>,
    /// Mean and lowest score.
    pub vmaf: Option<(f64, f64)>,
}

const NONE: &str = "N/A";

/// In units of 1000, as in the Python version of this app.
pub fn format_size(bytes: i64) -> String {
    let mut size = bytes as f64;
    if size.abs() < 1000.0 {
        return format!("{bytes} B");
    }
    let mut unit = "";
    for next in ["KB", "MB", "GB", "TB"] {
        size /= 1000.0;
        unit = next;
        if size.abs() < 1000.0 {
            break;
        }
    }
    format!("{size:.2} {unit}")
}

fn percent(saved: i64, of: i64) -> String {
    if of > 0 { format!("{:.2}%", saved as f64 / of as f64 * 100.0) } else { NONE.into() }
}

fn cell(text: &str) -> String {
    text.replace('|', "\\|").replace(['\r', '\n'], " ")
}

fn size(path: &Path) -> Option<i64> {
    std::fs::metadata(path).ok().map(|file| file.len() as i64)
}

/// A name that is not taken yet.
fn free_path(folder: &Path, name: &str) -> PathBuf {
    let first = folder.join(format!("{name}.md"));
    if !first.exists() {
        return first;
    }
    (1..).map(|number| folder.join(format!("{name} [{number}].md"))).find(|path| !path.exists()).unwrap_or(first)
}

fn text(entries: &[&Entry], options: &Options) -> String {
    let mut lines: Vec<String> = [
        "# LTF AV1 Encoder Report",
        "",
        "| File | CRF used | Encoding time | Original size | Encoded size | Saved | Saved % | VMAF mean | VMAF minimum |",
        "|---|---:|---:|---:|---:|---:|---:|---:|---:|",
    ]
    .map(String::from)
    .into();
    let mut sizes = Vec::new();
    for entry in entries {
        let original = size(&entry.source);
        let encoded = size(&output_path(&entry.source));
        let both = original.zip(encoded);
        sizes.extend(both);
        let shown = |size: Option<i64>| size.map_or(NONE.into(), format_size);
        let score = |score: Option<f64>| score.map_or(NONE.into(), |score| format!("{score:.2}"));
        let cells = [
            entry.source.file_name().unwrap_or_default().to_string_lossy().into_owned(),
            entry.crf.clone().or(options.crf.map(|crf| crf.to_string())).unwrap_or(NONE.into()),
            entry.time.map_or(NONE.into(), format_time),
            shown(original),
            shown(encoded),
            shown(both.map(|(original, encoded)| original - encoded)),
            both.map_or(NONE.into(), |(original, encoded)| percent(original - encoded, original)),
            score(entry.vmaf.map(|(mean, _)| mean)),
            score(entry.vmaf.map(|(_, lowest)| lowest)),
        ];
        lines.push(format!("| {} |", cells.map(|text| cell(&text)).join(" | ")));
    }
    lines.extend(["", "## Batch totals", ""].map(String::from));
    lines.push(format!("- Completed files: {}", entries.len()));
    if sizes.is_empty() {
        lines.push("- Size totals: N/A (no completed outputs)".into());
    } else {
        let original: i64 = sizes.iter().map(|(original, _)| original).sum();
        let encoded: i64 = sizes.iter().map(|(_, encoded)| encoded).sum();
        let saved = original - encoded;
        lines.push(format!("- Original size: {}", format_size(original)));
        lines.push(format!("- Encoded size: {}", format_size(encoded)));
        lines.push(format!("- Saved: {} ({})", format_size(saved), percent(saved, original)));
    }
    let times: Vec<f64> = entries.iter().filter_map(|entry| entry.time).collect();
    lines.push(format!(
        "- Total encoding time: {}",
        if times.is_empty() { NONE.into() } else { format_time(times.iter().sum()) }
    ));
    let crf = options.crf.map_or_else(
        || format!("Auto (VMAF 95 then 90; manual fallback {})", options.manual_crf),
        |crf| crf.to_string(),
    );
    let enabled = |value: bool| if value { "Enabled" } else { "Disabled" };
    let yes = |value: bool| if value { "Yes" } else { "No" };
    lines.extend(["", "## Settings used", ""].map(String::from));
    lines.push(format!("- CRF: {crf}"));
    lines.push(format!("- Preset: {}", options.preset));
    lines.push(format!("- VMAF check: {}", enabled(options.vmaf)));
    lines.push(format!("- Track filtering: {}", enabled(options.filter_tracks)));
    lines.push(format!("- Keep undetermined tracks: {}", yes(options.keep_undetermined)));
    lines.push(format!("- Keep Images: {}", yes(options.keep_images)));
    lines.push(String::new());
    lines.join("\n")
}

/// Writes the reports about the completed files. Returns a line for the log
/// about each.
pub fn write(entries: &[Entry], options: &Options) -> Vec<String> {
    let mut folders: Vec<(&Path, Vec<&Entry>)> = Vec::new();
    for entry in entries {
        let folder = entry.source.parent().unwrap_or(Path::new(""));
        // Windows does not tell capital letters apart.
        let lower = |folder: &Path| folder.to_string_lossy().to_lowercase();
        match folders.iter_mut().find(|(known, _)| lower(known) == lower(folder)) {
            Some((_, entries)) => entries.push(entry),
            None => folders.push((folder, vec![entry])),
        }
    }
    let crf = options.crf.map_or("Auto CRF".into(), |crf| format!("CRF{crf}"));
    let name = format!("LTF AV1 Encoder Report [{crf}] [P{}]", options.preset);
    folders
        .into_iter()
        .map(|(folder, entries)| {
            let output = folder.join("Output");
            let path = free_path(&output, &name);
            let written = std::fs::create_dir_all(&output).and_then(|()| std::fs::write(&path, text(&entries, options)));
            match written {
                Ok(()) => format!("Report saved: {}", path.display()),
                Err(error) => format!("Could not write report for {}: {error}", folder.display()),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const OPTIONS: Options = Options {
        crf: None,
        manual_crf: 16,
        preset: 4,
        filter_tracks: true,
        keep_undetermined: false,
        keep_images: true,
        vmaf: true,
    };

    #[test]
    fn a_report_is_written_beside_the_outputs_and_never_replaced() {
        let folder = tempfile::tempdir().unwrap();
        let source = folder.path().join("a|b.mkv".replace('|', "_"));
        std::fs::write(&source, vec![0; 4000]).unwrap();
        std::fs::create_dir(folder.path().join("Output")).unwrap();
        std::fs::write(output_path(&source), vec![0; 1000]).unwrap();
        let entry =
            Entry { source, crf: Some("21.5".into()), time: Some(3661.0), vmaf: Some((95.234, 80.0)) };
        let gone = Entry { source: folder.path().join("gone.mkv"), ..Entry::default() };
        for _ in 0..2 {
            assert!(write(&[entry.clone(), gone.clone()], &OPTIONS)[0].starts_with("Report saved: "));
        }
        let name = "Output\\LTF AV1 Encoder Report [Auto CRF] [P4]";
        assert!(folder.path().join(format!("{name} [1].md")).is_file());
        let report = std::fs::read_to_string(folder.path().join(format!("{name}.md"))).unwrap();
        for line in [
            "| a_b.mkv | 21.5 | 01:01:01 | 4.00 KB | 1.00 KB | 3.00 KB | 75.00% | 95.23 | 80.00 |",
            "| gone.mkv | N/A | N/A | N/A | N/A | N/A | N/A | N/A | N/A |",
            "- Completed files: 2",
            "- Saved: 3.00 KB (75.00%)",
            "- Total encoding time: 01:01:01",
            "- CRF: Auto (VMAF 95 then 90; manual fallback 16)",
            "- Track filtering: Enabled",
            "- Keep undetermined tracks: No",
        ] {
            assert!(report.lines().any(|found| found == line), "{line}\n{report}");
        }
        assert!(write(&[], &OPTIONS).is_empty());
    }

    #[test]
    fn each_source_folder_gets_its_own_report() {
        let folder = tempfile::tempdir().unwrap();
        let entry = |place: &str| {
            let source = folder.path().join(place);
            std::fs::create_dir_all(source.parent().unwrap()).unwrap();
            Entry { source, ..Entry::default() }
        };
        // Mixed, and one folder in other letters.
        let entries = ["One\\a.mkv", "Two\\b.mkv", "one\\c.mkv", "One\\Sub\\d.mkv"].map(entry);
        assert_eq!(write(&entries, &OPTIONS).len(), 3);
        for (place, files) in [("One", vec!["a.mkv", "c.mkv"]), ("Two", vec!["b.mkv"]), ("One\\Sub", vec!["d.mkv"])] {
            let output = folder.path().join(place).join("Output");
            let reports: Vec<_> = std::fs::read_dir(output).unwrap().map(|file| file.unwrap().path()).collect();
            assert_eq!(reports.len(), 1, "{place}");
            let report = std::fs::read_to_string(&reports[0]).unwrap();
            let named: Vec<&str> =
                report.lines().filter_map(|line| line.strip_prefix("| ")?.split(" | ").next()).skip(1).collect();
            assert_eq!(named, files, "{place}");
            assert!(report.contains(&format!("- Completed files: {}\n", files.len())));
        }
        assert!(!folder.path().join("Output").exists());
    }
    #[test]
    fn sizes_have_the_unit_that_fits() {
        assert_eq!(
            [999, 1000, 3_200_000_000, -2_500_000].map(format_size),
            ["999 B", "1.00 KB", "3.20 GB", "-2.50 MB"]
        );
        assert_eq!(cell("a|b\nc"), "a\\|b c");
    }
}