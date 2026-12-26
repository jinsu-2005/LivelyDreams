use crate::{app_data_dir, AppThemePreset};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;

/// Data-driven application theme schema used for both built-in themes and online-installed
/// custom JSON themes stored under `<AppData>\Themes\*.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThemeDefinition {
    pub id: String,
    pub name: String,
    pub subtitle: String,
    #[serde(default)]
    pub author: String,
    pub is_dark: bool,
    #[serde(default)]
    pub is_system_default: bool,
    #[serde(default)]
    pub is_custom: bool,
    pub default_accent: String,
    pub bg_canvas: String,
    pub bg_rail: String,
    pub bg_surface: String,
    pub bg_elevated: String,
    pub bg_hover: String,
    pub bg_popover: String,
    pub bg_modal: String,
    pub text_primary: String,
    pub text_secondary: String,
    pub text_muted: String,
}

pub fn themes_dir() -> PathBuf {
    app_data_dir().join("Themes")
}

pub fn validate_hex_color(s: &str) -> bool {
    let bytes = s.trim().as_bytes();
    bytes.len() == 7 && bytes[0] == b'#' && bytes[1..].iter().all(|b| b.is_ascii_hexdigit())
}

pub fn sanitize_theme_id(raw: &str) -> Option<String> {
    let cleaned: String = raw
        .trim()
        .to_ascii_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect::<String>()
        .split('-')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    if cleaned.is_empty() || cleaned.len() > 48 {
        None
    } else {
        Some(cleaned)
    }
}

pub fn validate_theme_def(t: &ThemeDefinition) -> Result<(), String> {
    if sanitize_theme_id(&t.id).is_none() {
        return Err("Theme id is empty or invalid".into());
    }
    if t.name.trim().is_empty() {
        return Err("Theme name cannot be empty".into());
    }
    let colors = [
        ("default_accent", &t.default_accent),
        ("bg_canvas", &t.bg_canvas),
        ("bg_rail", &t.bg_rail),
        ("bg_surface", &t.bg_surface),
        ("bg_elevated", &t.bg_elevated),
        ("bg_hover", &t.bg_hover),
        ("bg_popover", &t.bg_popover),
        ("bg_modal", &t.bg_modal),
        ("text_primary", &t.text_primary),
        ("text_secondary", &t.text_secondary),
        ("text_muted", &t.text_muted),
    ];
    for (field, val) in colors {
        if !validate_hex_color(val) {
            return Err(format!("Theme color `{field}` must be #RRGGBB (got `{val}`)"));
        }
    }
    Ok(())
}

pub fn builtin_themes() -> Vec<ThemeDefinition> {
    vec![
        ThemeDefinition {
            id: "true-dark".into(),
            name: "True Dark".into(),
            subtitle: "Windows 11 Charcoal".into(),
            author: "LivelyDreams".into(),
            is_dark: true,
            is_system_default: true,
            is_custom: false,
            default_accent: "#38BDF8".into(),
            bg_canvas: "#1C1C1C".into(),
            bg_rail: "#202020".into(),
            bg_surface: "#272727".into(),
            bg_elevated: "#313131".into(),
            bg_hover: "#3A3A3A".into(),
            bg_popover: "#2B2B2B".into(),
            bg_modal: "#242424".into(),
            text_primary: "#F5F5F5".into(),
            text_secondary: "#A3A3A3".into(),
            text_muted: "#7A7A7A".into(),
        },
        ThemeDefinition {
            id: "clean-light".into(),
            name: "Clean Light".into(),
            subtitle: "Windows 11 Light".into(),
            author: "LivelyDreams".into(),
            is_dark: false,
            is_system_default: true,
            is_custom: false,
            default_accent: "#0078D4".into(),
            bg_canvas: "#F3F3F3".into(),
            bg_rail: "#EBEBEB".into(),
            bg_surface: "#FFFFFF".into(),
            bg_elevated: "#F7F7F8".into(),
            bg_hover: "#E8E8EB".into(),
            bg_popover: "#FFFFFF".into(),
            bg_modal: "#FFFFFF".into(),
            text_primary: "#18181B".into(),
            text_secondary: "#52525B".into(),
            text_muted: "#71717A".into(),
        },
        ThemeDefinition {
            id: "midnight-blue".into(),
            name: "Midnight Blue".into(),
            subtitle: "Deep Navy Slate".into(),
            author: "LivelyDreams".into(),
            is_dark: true,
            is_system_default: false,
            is_custom: false,
            default_accent: "#38BDF8".into(),
            bg_canvas: "#0C101A".into(),
            bg_rail: "#111624".into(),
            bg_surface: "#161D2E".into(),
            bg_elevated: "#1E273C".into(),
            bg_hover: "#26324B".into(),
            bg_popover: "#192235".into(),
            bg_modal: "#151D2F".into(),
            text_primary: "#F1F5F9".into(),
            text_secondary: "#94A3B8".into(),
            text_muted: "#64748B".into(),
        },
        ThemeDefinition {
            id: "oled-black".into(),
            name: "OLED Pitch Black".into(),
            subtitle: "True Zero-Glow Black".into(),
            author: "LivelyDreams".into(),
            is_dark: true,
            is_system_default: false,
            is_custom: false,
            default_accent: "#38BDF8".into(),
            bg_canvas: "#000000".into(),
            bg_rail: "#070709".into(),
            bg_surface: "#0E0E12".into(),
            bg_elevated: "#16161C".into(),
            bg_hover: "#202028".into(),
            bg_popover: "#101014".into(),
            bg_modal: "#0D0D11".into(),
            text_primary: "#FAFAFA".into(),
            text_secondary: "#A1A1AA".into(),
            text_muted: "#71717A".into(),
        },
        ThemeDefinition {
            id: "nord-frost".into(),
            name: "Nord Frost".into(),
            subtitle: "Arctic Polar Night".into(),
            author: "LivelyDreams".into(),
            is_dark: true,
            is_system_default: false,
            is_custom: false,
            default_accent: "#88C0D0".into(),
            bg_canvas: "#242933".into(),
            bg_rail: "#2B303C".into(),
            bg_surface: "#323947".into(),
            bg_elevated: "#3B4252".into(),
            bg_hover: "#434C5E".into(),
            bg_popover: "#2E3440".into(),
            bg_modal: "#2E3440".into(),
            text_primary: "#ECEFF4".into(),
            text_secondary: "#B4BFD1".into(),
            text_muted: "#8391A8".into(),
        },
        ThemeDefinition {
            id: "synthwave-neon".into(),
            name: "Synthwave Neon".into(),
            subtitle: "Ultraviolet Retro".into(),
            author: "LivelyDreams".into(),
            is_dark: true,
            is_system_default: false,
            is_custom: false,
            default_accent: "#F472B6".into(),
            bg_canvas: "#110B1F".into(),
            bg_rail: "#170F2B".into(),
            bg_surface: "#1E1438".into(),
            bg_elevated: "#281B4A".into(),
            bg_hover: "#33225E".into(),
            bg_popover: "#1C1234".into(),
            bg_modal: "#1A1130".into(),
            text_primary: "#FAF5FF".into(),
            text_secondary: "#C4B5FD".into(),
            text_muted: "#9580C9".into(),
        },
        ThemeDefinition {
            id: "emerald-slate".into(),
            name: "Emerald Slate".into(),
            subtitle: "Deep Pine Focus".into(),
            author: "LivelyDreams".into(),
            is_dark: true,
            is_system_default: false,
            is_custom: false,
            default_accent: "#34D399".into(),
            bg_canvas: "#091411".into(),
            bg_rail: "#0D1B17".into(),
            bg_surface: "#12231E".into(),
            bg_elevated: "#182E27".into(),
            bg_hover: "#203C33".into(),
            bg_popover: "#10201B".into(),
            bg_modal: "#0F1E1A".into(),
            text_primary: "#ECFDF5".into(),
            text_secondary: "#99BEB0".into(),
            text_muted: "#688D7F".into(),
        },
    ]
}

pub fn theme_id_from_legacy(preset: AppThemePreset, dark_theme: bool) -> &'static str {
    match preset {
        AppThemePreset::Default => {
            if dark_theme {
                "true-dark"
            } else {
                "clean-light"
            }
        }
        AppThemePreset::MidnightBlue => "midnight-blue",
        AppThemePreset::OledBlack => "oled-black",
        AppThemePreset::NordFrost => "nord-frost",
        AppThemePreset::SynthwaveGlass => "synthwave-neon",
        AppThemePreset::EmeraldSlate => "emerald-slate",
    }
}

pub fn legacy_preset_from_theme_id(id: &str) -> (AppThemePreset, Option<bool>) {
    match id {
        "true-dark" => (AppThemePreset::Default, Some(true)),
        "clean-light" => (AppThemePreset::Default, Some(false)),
        "midnight-blue" => (AppThemePreset::MidnightBlue, Some(true)),
        "oled-black" => (AppThemePreset::OledBlack, Some(true)),
        "nord-frost" => (AppThemePreset::NordFrost, Some(true)),
        "synthwave-neon" | "synthwave-glass" => (AppThemePreset::SynthwaveGlass, Some(true)),
        "emerald-slate" => (AppThemePreset::EmeraldSlate, Some(true)),
        _ => (AppThemePreset::MidnightBlue, None),
    }
}

/// Loads all built-in themes plus any valid user/online-installed custom JSON themes in `<AppData>\Themes\`.
pub fn load_all_themes() -> Vec<ThemeDefinition> {
    let mut out = builtin_themes();
    let mut seen: HashSet<String> = out.iter().map(|t| t.id.clone()).collect();
    let dir = themes_dir();
    if dir.is_dir() {
        if let Ok(rd) = fs::read_dir(&dir) {
            let mut paths: Vec<PathBuf> = rd.filter_map(|e| e.ok().map(|e| e.path())).collect();
            paths.sort();
            for p in paths {
                let is_json = p
                    .extension()
                    .and_then(|x| x.to_str())
                    .map(|x| x.eq_ignore_ascii_case("json"))
                    .unwrap_or(false);
                if !is_json {
                    continue;
                }
                if let Ok(raw) = fs::read_to_string(&p) {
                    if let Ok(mut t) = serde_json::from_str::<ThemeDefinition>(raw.trim_start_matches('\u{feff}')) {
                        if let Some(clean_id) = sanitize_theme_id(&t.id) {
                            t.id = clean_id;
                            t.is_custom = true;
                            t.is_system_default = false;
                            if validate_theme_def(&t).is_ok() && seen.insert(t.id.clone()) {
                                out.push(t);
                            }
                        }
                    }
                }
            }
        }
    }
    out
}

pub fn resolve_active_theme(
    active_theme_id: &str,
    legacy_preset: AppThemePreset,
    dark_theme: bool,
) -> ThemeDefinition {
    let target_id = if active_theme_id.trim().is_empty() {
        theme_id_from_legacy(legacy_preset, dark_theme)
    } else {
        active_theme_id.trim()
    };
    let all = load_all_themes();
    all.into_iter()
        .find(|t| t.id.eq_ignore_ascii_case(target_id))
        .unwrap_or_else(|| {
            builtin_themes()
                .into_iter()
                .find(|t| {
                    if dark_theme {
                        t.id == "true-dark"
                    } else {
                        t.id == "clean-light"
                    }
                })
                .unwrap()
        })
}

pub fn install_theme_def(theme: &ThemeDefinition) -> Result<PathBuf, String> {
    let clean_id = sanitize_theme_id(&theme.id).ok_or_else(|| "Invalid theme id".to_string())?;
    if builtin_themes().iter().any(|b| b.id == clean_id) {
        return Err(format!("Theme `{clean_id}` conflicts with a built-in theme"));
    }
    let mut normalized = theme.clone();
    normalized.id = clean_id.clone();
    normalized.is_custom = true;
    normalized.is_system_default = false;
    validate_theme_def(&normalized)?;

    let dir = themes_dir();
    fs::create_dir_all(&dir).map_err(|e| format!("Failed creating Themes directory: {e}"))?;
    let path = dir.join(format!("{clean_id}.json"));
    let json = serde_json::to_string_pretty(&normalized)
        .map_err(|e| format!("Failed serializing theme JSON: {e}"))?;
    fs::write(&path, json).map_err(|e| format!("Failed writing theme file: {e}"))?;
    Ok(path)
}

pub fn delete_custom_theme(id: &str) -> Result<(), String> {
    let clean_id = sanitize_theme_id(id).ok_or_else(|| "Invalid theme id".to_string())?;
    if builtin_themes().iter().any(|b| b.id == clean_id) {
        return Err("Built-in themes cannot be removed".into());
    }
    let path = themes_dir().join(format!("{clean_id}.json"));
    if path.is_file() {
        fs::remove_file(&path).map_err(|e| format!("Failed removing theme file: {e}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_builtin_themes_and_hex_colors() {
        for t in builtin_themes() {
            validate_theme_def(&t).unwrap_or_else(|e| panic!("{} invalid: {e}", t.id));
        }
        assert!(validate_hex_color("#38BDF8"));
        assert!(!validate_hex_color("38BDF8"));
        assert!(!validate_hex_color("#12345"));
        assert!(!validate_hex_color("#GGGGGG"));
    }

    #[test]
    fn migrates_legacy_presets_cleanly() {
        assert_eq!(theme_id_from_legacy(AppThemePreset::Default, true), "true-dark");
        assert_eq!(theme_id_from_legacy(AppThemePreset::Default, false), "clean-light");
        assert_eq!(theme_id_from_legacy(AppThemePreset::MidnightBlue, true), "midnight-blue");
        assert_eq!(theme_id_from_legacy(AppThemePreset::NordFrost, true), "nord-frost");
        assert_eq!(theme_id_from_legacy(AppThemePreset::SynthwaveGlass, true), "synthwave-neon");
        assert_eq!(theme_id_from_legacy(AppThemePreset::EmeraldSlate, true), "emerald-slate");
    }

    #[test]
    fn installs_loads_and_deletes_custom_theme() {
        let _env_guard = crate::HOME_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut custom = builtin_themes().into_iter().find(|t| t.id == "nord-frost").unwrap();
        custom.id = "test-catppuccin-temp".into();
        custom.name = "Test Catppuccin".into();
        custom.default_accent = "#CBA6F7".into();

        let path = install_theme_def(&custom).expect("install custom theme");
        assert!(path.is_file());
        let all = load_all_themes();
        let found = all.iter().find(|t| t.id == "test-catppuccin-temp").expect("loaded custom theme");
        assert!(found.is_custom);
        assert!(!found.is_system_default);
        assert_eq!(found.default_accent, "#CBA6F7");

        delete_custom_theme("test-catppuccin-temp").expect("delete custom theme");
        assert!(!path.exists());
    }
}
