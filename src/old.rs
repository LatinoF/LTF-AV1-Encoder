//! Settings of the Python version of this app: settings.ini in the same
//! folder, or the registry, where versions before it kept them. They are only
//! read.

use crate::settings::{AppSettings, CRF_VALUES};
use std::collections::HashMap;
use std::path::Path;
use winreg::{RegKey, enums::HKEY_CURRENT_USER};

const KEY: &str = r"Software\LTF\LTF AV1 Encoder";

type Values = HashMap<String, String>;

/// Values by "section/name".
fn parse(ini: &str) -> Values {
    let mut section = "";
    let mut values = Values::new();
    for line in ini.lines().map(str::trim) {
        if let Some(name) = line.strip_prefix('[').and_then(|line| line.strip_suffix(']')) {
            section = name;
        } else if let Some((name, value)) = line.split_once('=') {
            values.insert(format!("{section}/{}", name.trim()), value.trim().trim_matches('"').to_owned());
        }
    }
    values
}

fn registry() -> Values {
    let mut values = Values::new();
    let user = RegKey::predef(HKEY_CURRENT_USER);
    for section in ["dropdowns", "encoding", "reports"] {
        let Ok(key) = user.open_subkey(format!("{KEY}\\{section}")) else { continue };
        for (name, value) in key.enum_values().flatten() {
            // Lists have one entry per line.
            values.insert(format!("{section}/{name}"), value.to_string().trim_matches('"').replace('\n', ","));
        }
    }
    values
}

fn convert(values: &Values) -> Option<AppSettings> {
    if values.is_empty() {
        return None;
    }
    let text = |name: &str| values.get(name).map(String::as_str);
    let number = |name: &str| text(name)?.parse::<u8>().ok();
    let flag = |name: &str| text(name).is_none_or(|value| !matches!(value, "false" | "0"));
    let hidden = |name: &str| -> Vec<u8> {
        text(name).unwrap_or_default().split(',').filter_map(|value| value.trim().parse().ok()).collect()
    };
    let mut settings = AppSettings::default();
    let known = |crf: &u8| CRF_VALUES.contains(crf);
    settings.auto_crf = text("encoding/crf") == Some("auto");
    settings.crf = number("encoding/crf")
        .filter(known)
        .or(number("encoding/manual_crf_fallback").filter(known))
        .unwrap_or(settings.crf);
    settings.preset = number("encoding/preset").unwrap_or(settings.preset);
    settings.show_auto_crf = flag("dropdowns/auto_crf_visible");
    settings.hidden_crf = hidden("dropdowns/hidden_crf_values");
    settings.hidden_presets = hidden("dropdowns/hidden_preset_values");
    settings.report = flag("reports/generate_report");
    settings.correct();
    Some(settings)
}

/// What the old app left, if anything. `folder` is the one of the settings.
pub fn load(folder: &Path) -> Option<AppSettings> {
    match std::fs::read_to_string(folder.join("settings.ini")) {
        Ok(ini) => convert(&parse(&ini)),
        // Tests must not depend on this PC.
        Err(_) if crate::settings::is_separate() || cfg!(test) => None,
        Err(_) => convert(&registry()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_settings_of_the_old_app_are_taken_over() {
        let read = |ini: &str| convert(&parse(ini)).unwrap();
        let settings = read(
            "[dropdowns]\nhidden_preset_values=0, 9, 10, 11, 12, 13\n\n[encoding]\nmanual_crf_fallback=16\n\
             crf=16\npreset=4\n\n[window]\nposition=@Point(10 10)\n",
        );
        assert_eq!(settings.hidden_presets, [0, 9, 10, 11, 12, 13]);
        assert_eq!((settings.auto_crf, settings.crf, settings.preset), (false, 16, 4));
        assert!(settings.report && settings.show_auto_crf);

        let settings = read(
            "[encoding]\ncrf=auto\nmanual_crf_fallback=24\n[dropdowns]\nhidden_crf_values=30\n\
             [reports]\ngenerate_report=false",
        );
        assert_eq!((settings.auto_crf, settings.crf, settings.preset), (true, 24, 6));
        assert_eq!(settings.hidden_crf, [30]);
        assert!(!settings.report);
        // Hidden, so the nearest one is chosen.
        let settings = read("[encoding]\ncrf=auto\npreset=13\n[dropdowns]\nauto_crf_visible=false\nhidden_preset_values=13");
        assert_eq!((settings.auto_crf, settings.crf, settings.preset), (false, 18, 12));
        assert!(convert(&parse("")).is_none());
    }
}