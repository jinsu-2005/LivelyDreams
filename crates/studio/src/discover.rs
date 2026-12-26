//! Online Discover Gallery client (Wallpapers + Installable JSON App Themes).
//!
//! Zero-bloat WinHTTP HTTPS client with:
//! - HTTP `ETag` (`If-None-Match`) conditional caching (`304 Not Modified` = 0 KB downloaded!)
//! - Local offline cache in `<AppData>\Cache\Discover\`
//! - Pure-Rust RFC 6234 SHA-256 verification on downloaded wallpaper packages
//! - Curated offline starter catalog (6 installable community themes + official CC0 starter wallpapers)
//!   so Discover works cleanly even offline or before `LivelyDreams-Gallery` Pages is live.

use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use studio_core::themes::{install_theme_def, ThemeDefinition};
use studio_core::{
    discover_cache_dir, WallpaperEntry, GALLERY_CATALOG_URL, GALLERY_THEMES_URL,
};
use windows::core::{w, PCWSTR};
use windows::Win32::Networking::WinHttp::{
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryDataAvailable,
    WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest,
    WinHttpSetOption, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE,
    WINHTTP_OPTION_REDIRECT_POLICY, WINHTTP_OPTION_REDIRECT_POLICY_ALWAYS,
    WINHTTP_QUERY_CUSTOM, WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoverWallpaper {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub author_url: String,
    /// `"video"` or `"web"`
    #[serde(default = "default_kind_web")]
    pub kind: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub license: String,
    #[serde(default)]
    pub size_mb: f32,
    #[serde(default)]
    pub resolution: String,
    #[serde(default)]
    pub thumb_url: String,
    #[serde(default)]
    pub preview_url: String,
    #[serde(default)]
    pub download_url: String,
    #[serde(default)]
    pub sha256: String,
    #[serde(default = "default_accent")]
    pub preview_accent: String,
    #[serde(default)]
    pub bundled_source_hint: Option<String>,
}

fn default_kind_web() -> String {
    "web".into()
}

fn default_accent() -> String {
    "#38BDF8".into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoverTheme {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub subtitle: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub license: String,
    #[serde(default)]
    pub tags: Vec<String>,
    pub theme: ThemeDefinition,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DiscoverCatalog {
    #[serde(default)]
    pub version: u32,
    #[serde(default)]
    pub wallpapers: Vec<DiscoverWallpaper>,
    #[serde(default)]
    pub themes: Vec<DiscoverTheme>,
    #[serde(skip)]
    pub is_live_synced: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct RemoteWallpapersEnvelope {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    wallpapers: Vec<DiscoverWallpaper>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct RemoteThemesEnvelope {
    #[serde(default)]
    themes: Vec<DiscoverTheme>,
}

/// Curated offline starter catalog (6 installable community themes + 5 official CC0 starter wallpapers).
pub fn starter_catalog() -> DiscoverCatalog {
    DiscoverCatalog {
        version: 1,
        is_live_synced: false,
        themes: vec![
            DiscoverTheme {
                id: "catppuccin-mocha".into(),
                name: "Catppuccin Mocha".into(),
                subtitle: "Soothing Pastel Dark".into(),
                author: "Catppuccin / Gallery".into(),
                license: "MIT".into(),
                tags: vec!["Dark".into(), "Pastel".into()],
                theme: ThemeDefinition {
                    id: "catppuccin-mocha".into(),
                    name: "Catppuccin Mocha".into(),
                    subtitle: "Soothing Pastel Dark".into(),
                    author: "Catppuccin".into(),
                    is_dark: true,
                    is_system_default: false,
                    is_custom: true,
                    default_accent: "#CBA6F7".into(),
                    bg_canvas: "#1E1E2E".into(),
                    bg_rail: "#181825".into(),
                    bg_surface: "#26263A".into(),
                    bg_elevated: "#313244".into(),
                    bg_hover: "#3E4056".into(),
                    bg_popover: "#232334".into(),
                    bg_modal: "#1E1E2E".into(),
                    text_primary: "#CDD6F4".into(),
                    text_secondary: "#A6ADC8".into(),
                    text_muted: "#7F849C".into(),
                },
            },
            DiscoverTheme {
                id: "tokyo-night".into(),
                name: "Tokyo Night".into(),
                subtitle: "Neon Dusk Indigo".into(),
                author: "Community / Gallery".into(),
                license: "MIT".into(),
                tags: vec!["Dark".into(), "Indigo".into()],
                theme: ThemeDefinition {
                    id: "tokyo-night".into(),
                    name: "Tokyo Night".into(),
                    subtitle: "Neon Dusk Indigo".into(),
                    author: "Community".into(),
                    is_dark: true,
                    is_system_default: false,
                    is_custom: true,
                    default_accent: "#7AA2F7".into(),
                    bg_canvas: "#1A1B26".into(),
                    bg_rail: "#16161E".into(),
                    bg_surface: "#24283B".into(),
                    bg_elevated: "#292E42".into(),
                    bg_hover: "#333A52".into(),
                    bg_popover: "#1F2335".into(),
                    bg_modal: "#1A1B26".into(),
                    text_primary: "#C0CAF5".into(),
                    text_secondary: "#9AA5CE".into(),
                    text_muted: "#6B749A".into(),
                },
            },
            DiscoverTheme {
                id: "rose-pine".into(),
                name: "Rose Pine".into(),
                subtitle: "Velvet Soho Warmth".into(),
                author: "Community / Gallery".into(),
                license: "MIT".into(),
                tags: vec!["Dark".into(), "Warm".into()],
                theme: ThemeDefinition {
                    id: "rose-pine".into(),
                    name: "Rose Pine".into(),
                    subtitle: "Velvet Soho Warmth".into(),
                    author: "Community".into(),
                    is_dark: true,
                    is_system_default: false,
                    is_custom: true,
                    default_accent: "#EBBCBA".into(),
                    bg_canvas: "#191724".into(),
                    bg_rail: "#1F1D2E".into(),
                    bg_surface: "#26233A".into(),
                    bg_elevated: "#302D47".into(),
                    bg_hover: "#3A3656".into(),
                    bg_popover: "#211E33".into(),
                    bg_modal: "#191724".into(),
                    text_primary: "#E0DEF4".into(),
                    text_secondary: "#908CAA".into(),
                    text_muted: "#6E6A86".into(),
                },
            },
            DiscoverTheme {
                id: "gruvbox-charcoal".into(),
                name: "Gruvbox Charcoal".into(),
                subtitle: "Retro Warm Studio".into(),
                author: "Community / Gallery".into(),
                license: "MIT".into(),
                tags: vec!["Dark".into(), "Retro".into()],
                theme: ThemeDefinition {
                    id: "gruvbox-charcoal".into(),
                    name: "Gruvbox Charcoal".into(),
                    subtitle: "Retro Warm Studio".into(),
                    author: "Community".into(),
                    is_dark: true,
                    is_system_default: false,
                    is_custom: true,
                    default_accent: "#FABD2F".into(),
                    bg_canvas: "#1D2021".into(),
                    bg_rail: "#282828".into(),
                    bg_surface: "#32302F".into(),
                    bg_elevated: "#3C3836".into(),
                    bg_hover: "#504945".into(),
                    bg_popover: "#282828".into(),
                    bg_modal: "#1D2021".into(),
                    text_primary: "#EBDBB2".into(),
                    text_secondary: "#BDAE93".into(),
                    text_muted: "#928374".into(),
                },
            },
            DiscoverTheme {
                id: "solarized-dawn".into(),
                name: "Solarized Dawn".into(),
                subtitle: "Soft Warm Paper Light".into(),
                author: "Community / Gallery".into(),
                license: "MIT".into(),
                tags: vec!["Light".into(), "Warm".into()],
                theme: ThemeDefinition {
                    id: "solarized-dawn".into(),
                    name: "Solarized Dawn".into(),
                    subtitle: "Soft Warm Paper Light".into(),
                    author: "Community".into(),
                    is_dark: false,
                    is_system_default: false,
                    is_custom: true,
                    default_accent: "#268BD2".into(),
                    bg_canvas: "#FDF6E3".into(),
                    bg_rail: "#EEE8D5".into(),
                    bg_surface: "#FAF3DE".into(),
                    bg_elevated: "#E6DFCB".into(),
                    bg_hover: "#DDD6C1".into(),
                    bg_popover: "#FDF6E3".into(),
                    bg_modal: "#FDF6E3".into(),
                    text_primary: "#2C3539".into(),
                    text_secondary: "#586E75".into(),
                    text_muted: "#839496".into(),
                },
            },
            DiscoverTheme {
                id: "cyber-amber".into(),
                name: "Cyber Amber".into(),
                subtitle: "Warm Graphite & Gold".into(),
                author: "Jinsu J".into(),
                license: "GPL-3.0".into(),
                tags: vec!["Dark".into(), "Gold".into()],
                theme: ThemeDefinition {
                    id: "cyber-amber".into(),
                    name: "Cyber Amber".into(),
                    subtitle: "Warm Graphite & Gold".into(),
                    author: "Jinsu J".into(),
                    is_dark: true,
                    is_system_default: false,
                    is_custom: true,
                    default_accent: "#F59E0B".into(),
                    bg_canvas: "#141210".into(),
                    bg_rail: "#191613".into(),
                    bg_surface: "#221E19".into(),
                    bg_elevated: "#2C261F".into(),
                    bg_hover: "#383026".into(),
                    bg_popover: "#1F1B16".into(),
                    bg_modal: "#181512".into(),
                    text_primary: "#FAF3E8".into(),
                    text_secondary: "#C4B7A6".into(),
                    text_muted: "#8D8070".into(),
                },
            },
        ],
        wallpapers: vec![
            DiscoverWallpaper {
                id: "aurora-silk".into(),
                title: "Aurora Silk".into(),
                author: "Jinsu J".into(),
                author_url: "https://github.com/jinsu-2005".into(),
                kind: "web".into(),
                tags: vec!["WebGL".into(), "Ambient".into()],
                license: "CC0-1.0".into(),
                size_mb: 0.2,
                resolution: "Responsive Web".into(),
                thumb_url: String::new(),
                preview_url: String::new(),
                download_url: String::new(),
                sha256: String::new(),
                preview_accent: "#38BDF8".into(),
                bundled_source_hint: Some("Aurora Silk".into()),
            },
            DiscoverWallpaper {
                id: "cyber-horizon".into(),
                title: "Cyber Horizon".into(),
                author: "Jinsu J".into(),
                author_url: "https://github.com/jinsu-2005".into(),
                kind: "web".into(),
                tags: vec!["Synthwave".into(), "Interactive".into()],
                license: "CC0-1.0".into(),
                size_mb: 0.2,
                resolution: "Responsive Web".into(),
                thumb_url: String::new(),
                preview_url: String::new(),
                download_url: String::new(),
                sha256: String::new(),
                preview_accent: "#F472B6".into(),
                bundled_source_hint: Some("Cyber Horizon".into()),
            },
            DiscoverWallpaper {
                id: "fluid-velvet".into(),
                title: "Fluid Velvet".into(),
                author: "Jinsu J".into(),
                author_url: "https://github.com/jinsu-2005".into(),
                kind: "web".into(),
                tags: vec!["Interactive".into(), "Fluid".into()],
                license: "CC0-1.0".into(),
                size_mb: 0.2,
                resolution: "Responsive Web".into(),
                thumb_url: String::new(),
                preview_url: String::new(),
                download_url: String::new(),
                sha256: String::new(),
                preview_accent: "#A78BFA".into(),
                bundled_source_hint: Some("Fluid Velvet".into()),
            },
            DiscoverWallpaper {
                id: "midnight-rain".into(),
                title: "Midnight Rain".into(),
                author: "Jinsu J".into(),
                author_url: "https://github.com/jinsu-2005".into(),
                kind: "web".into(),
                tags: vec!["Rain".into(), "Calm".into()],
                license: "CC0-1.0".into(),
                size_mb: 0.2,
                resolution: "Responsive Web".into(),
                thumb_url: String::new(),
                preview_url: String::new(),
                download_url: String::new(),
                sha256: String::new(),
                preview_accent: "#34D399".into(),
                bundled_source_hint: Some("Midnight Rain".into()),
            },
            DiscoverWallpaper {
                id: "minimal-glass-clock".into(),
                title: "Minimal Glass Clock".into(),
                author: "Jinsu J".into(),
                author_url: "https://github.com/jinsu-2005".into(),
                kind: "web".into(),
                tags: vec!["Clock".into(), "Minimal".into()],
                license: "CC0-1.0".into(),
                size_mb: 0.2,
                resolution: "Responsive Web".into(),
                thumb_url: String::new(),
                preview_url: String::new(),
                download_url: String::new(),
                sha256: String::new(),
                preview_accent: "#818CF8".into(),
                bundled_source_hint: Some("Minimal Glass Clock".into()),
            },
        ],
    }
}

/// Fetches remote `LivelyDreams-Gallery` catalogs with HTTP `ETag` caching (`304 Not Modified`)
/// and merges gracefully with the embedded starter catalog so Discover never shows a dead error screen.
pub fn fetch_catalog() -> DiscoverCatalog {
    let mut catalog = starter_catalog();
    let cache_dir = discover_cache_dir();
    let _ = fs::create_dir_all(&cache_dir);

    let mut live_any = false;
    if let Ok(raw_wp) = fetch_url_with_etag(GALLERY_CATALOG_URL, &cache_dir, "catalog") {
        if let Ok(env) = serde_json::from_str::<RemoteWallpapersEnvelope>(raw_wp.trim_start_matches('\u{feff}')) {
            if !env.wallpapers.is_empty() {
                live_any = true;
                catalog.version = env.version.max(catalog.version);
                for item in env.wallpapers {
                    if let Some(pos) = catalog.wallpapers.iter().position(|w| w.id == item.id) {
                        catalog.wallpapers[pos] = item;
                    } else {
                        catalog.wallpapers.push(item);
                    }
                }
            }
        }
    }

    if let Ok(raw_th) = fetch_url_with_etag(GALLERY_THEMES_URL, &cache_dir, "themes") {
        if let Ok(env) = serde_json::from_str::<RemoteThemesEnvelope>(raw_th.trim_start_matches('\u{feff}')) {
            if !env.themes.is_empty() {
                live_any = true;
                for item in env.themes {
                    if let Some(pos) = catalog.themes.iter().position(|t| t.id == item.id) {
                        catalog.themes[pos] = item;
                    } else {
                        catalog.themes.push(item);
                    }
                }
            }
        }
    }

    catalog.is_live_synced = live_any;
    catalog
}

pub fn install_discover_theme(item: &DiscoverTheme) -> Result<ThemeDefinition, String> {
    install_theme_def(&item.theme)?;
    Ok(item.theme.clone())
}

/// Streams a remote wallpaper package (`.mp4` or `.zip`), verifies its SHA-256 digest when provided,
/// and imports it cleanly into the user's managed library folder.
pub fn download_and_install_wallpaper(
    item: &DiscoverWallpaper,
    mut on_progress: impl FnMut(f32, &str),
) -> Result<WallpaperEntry, String> {
    if item.download_url.trim().is_empty() {
        return Err("This starter wallpaper is already bundled offline with LivelyDreams.".into());
    }
    let ext = if item.download_url.to_ascii_lowercase().contains(".zip")
        || item.kind.eq_ignore_ascii_case("web")
    {
        "zip"
    } else {
        "mp4"
    };
    let tmp_dir = discover_cache_dir().join("downloads");
    fs::create_dir_all(&tmp_dir).map_err(|e| format!("Create download cache failed: {e}"))?;
    let safe_id: String = item
        .id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    let part_path = tmp_dir.join(format!("{safe_id}.{ext}"));
    let _ = fs::remove_file(&part_path);

    on_progress(0.05, &format!("Downloading {}...", item.title));
    let digest = winhttp_download_to_file(&item.download_url, &part_path, |frac| {
        on_progress(0.05 + frac * 0.72, &format!("Downloading {}...", item.title));
    })?;

    if !item.sha256.trim().is_empty() {
        let expected = item.sha256.trim().to_ascii_lowercase();
        if digest != expected {
            let _ = fs::remove_file(&part_path);
            return Err("SHA-256 checksum mismatch — download rejected for safety.".into());
        }
    }

    on_progress(0.82, "Importing into wallpaper library...");
    let res = crate::transcode::import_into_managed_library(
        &part_path,
        crate::transcode::OptimizePreset::KeepOriginal,
        0.0,
        0.0,
        false,
        |p, msg| on_progress(0.82 + p * 0.18, msg),
    );
    let _ = fs::remove_file(&part_path);
    res
}

fn parse_https_url(url: &str) -> Result<(String, u16, String), String> {
    let rest = url
        .trim()
        .strip_prefix("https://")
        .ok_or_else(|| "Only https:// URLs are allowed".to_string())?;
    let (host_port, path) = match rest.split_once('/') {
        Some((hp, p)) => (hp, format!("/{p}")),
        None => (rest, "/".to_string()),
    };
    let (host, port) = match host_port.split_once(':') {
        Some((h, p)) => (h.to_string(), p.parse::<u16>().unwrap_or(443)),
        None => (host_port.to_string(), 443),
    };
    if host.is_empty() {
        return Err("Empty URL host".into());
    }
    Ok((host, port, path))
}

/// Downloads & caches a Discover thumbnail image into `<AppData>/Cache/Discover/thumbs/`.
pub fn fetch_thumb_cached(id: &str, url: &str) -> Option<PathBuf> {
    let trimmed = url.trim();
    if trimmed.is_empty() || !trimmed.starts_with("https://") {
        return None;
    }
    let dir = discover_cache_dir().join("thumbs");
    let _ = fs::create_dir_all(&dir);
    let safe_id: String = id
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect();
    let ext = if trimmed.to_ascii_lowercase().ends_with(".jpg")
        || trimmed.to_ascii_lowercase().ends_with(".jpeg")
    {
        "jpg"
    } else if trimmed.to_ascii_lowercase().ends_with(".webp") {
        "webp"
    } else {
        "png"
    };
    let dst = dir.join(format!("{safe_id}.{ext}"));
    if dst.is_file() && fs::metadata(&dst).map(|m| m.len() > 256).unwrap_or(false) {
        return Some(dst);
    }
    let tmp = dir.join(format!("{safe_id}.part"));
    match winhttp_download_to_file(trimmed, &tmp, |_| {}) {
        Ok(_) => {
            let _ = fs::remove_file(&dst);
            if fs::rename(&tmp, &dst).is_ok() {
                Some(dst)
            } else {
                let _ = fs::remove_file(&tmp);
                None
            }
        }
        Err(_) => {
            let _ = fs::remove_file(&tmp);
            None
        }
    }
}

pub fn cached_thumb_path(id: &str) -> Option<PathBuf> {
    let dir = discover_cache_dir().join("thumbs");
    let safe_id: String = id
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect();
    for ext in ["png", "jpg", "webp"] {
        let p = dir.join(format!("{safe_id}.{ext}"));
        if p.is_file() && fs::metadata(&p).map(|m| m.len() > 256).unwrap_or(false) {
            return Some(p);
        }
    }
    None
}

/// Returns local cached path for a Discover wallpaper's animated `preview.gif` if already fetched.
pub fn cached_preview_gif_path(id: &str) -> Option<PathBuf> {
    let dir = discover_cache_dir().join("previews");
    let safe_id: String = id
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect();
    let p = dir.join(format!("{safe_id}.gif"));
    if p.is_file() && fs::metadata(&p).map(|m| m.len() > 1024).unwrap_or(false) {
        Some(p)
    } else {
        None
    }
}

/// Lazily downloads & caches a Discover wallpaper's animated `preview.gif` into `<AppData>/Cache/Discover/previews/`.
pub fn fetch_preview_gif_cached(id: &str, url: &str) -> Option<PathBuf> {
    let trimmed = url.trim();
    if trimmed.is_empty() || !trimmed.starts_with("https://") {
        return None;
    }
    if let Some(p) = cached_preview_gif_path(id) {
        return Some(p);
    }
    let dir = discover_cache_dir().join("previews");
    let _ = fs::create_dir_all(&dir);
    let safe_id: String = id
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect();
    let dst = dir.join(format!("{safe_id}.gif"));
    let tmp = dir.join(format!("{safe_id}.gif.part"));
    match winhttp_download_to_file(trimmed, &tmp, |_| {}) {
        Ok(_) => {
            let _ = fs::remove_file(&dst);
            if fs::rename(&tmp, &dst).is_ok() {
                Some(dst)
            } else {
                let _ = fs::remove_file(&tmp);
                None
            }
        }
        Err(_) => {
            let _ = fs::remove_file(&tmp);
            None
        }
    }
}

fn fetch_url_with_etag(url: &str, cache_dir: &Path, key: &str) -> Result<String, String> {
    let data_path = cache_dir.join(format!("{key}.json"));
    let etag_path = cache_dir.join(format!("{key}.etag"));
    let cached_etag = fs::read_to_string(&etag_path)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    match winhttp_get_text(url, cached_etag.as_deref()) {
        Ok((304, _, _)) => fs::read_to_string(&data_path).map_err(|e| e.to_string()),
        Ok((200, body, new_etag)) => {
            let _ = fs::write(&data_path, &body);
            if let Some(et) = new_etag {
                let _ = fs::write(&etag_path, et);
            }
            Ok(body)
        }
        Ok((status, _, _)) => {
            if let Ok(cached) = fs::read_to_string(&data_path) {
                Ok(cached)
            } else {
                Err(format!("HTTP {status}"))
            }
        }
        Err(e) => {
            if let Ok(cached) = fs::read_to_string(&data_path) {
                Ok(cached)
            } else {
                Err(e)
            }
        }
    }
}

fn winhttp_get_text(
    url: &str,
    if_none_match: Option<&str>,
) -> Result<(u32, String, Option<String>), String> {
    let (host, port, path) = parse_https_url(url)?;
    let host_w: Vec<u16> = host.encode_utf16().chain(std::iter::once(0)).collect();
    let path_w: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
    let mut headers = String::from("Accept: application/json\r\n");
    if let Some(etag) = if_none_match {
        headers.push_str(&format!("If-None-Match: {etag}\r\n"));
    }
    let headers_w: Vec<u16> = headers.encode_utf16().chain(std::iter::once(0)).collect();

    unsafe {
        let session = WinHttpOpen(
            w!("LivelyDreams-Discover/0.4"),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        );
        if session.is_null() {
            return Err("WinHttpOpen failed".into());
        }
        let redirect_policy: u32 = WINHTTP_OPTION_REDIRECT_POLICY_ALWAYS;
        let _ = WinHttpSetOption(
            Some(session),
            WINHTTP_OPTION_REDIRECT_POLICY,
            Some(&redirect_policy.to_le_bytes()),
        );
        let connect = WinHttpConnect(session, PCWSTR(host_w.as_ptr()), port, 0);
        if connect.is_null() {
            let _ = WinHttpCloseHandle(session);
            return Err("WinHttpConnect failed".into());
        }
        let req = WinHttpOpenRequest(
            connect,
            w!("GET"),
            PCWSTR(path_w.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        );
        if req.is_null() {
            let _ = WinHttpCloseHandle(connect);
            let _ = WinHttpCloseHandle(session);
            return Err("WinHttpOpenRequest failed".into());
        }

        let res = (|| -> Result<(u32, String, Option<String>), String> {
            WinHttpSendRequest(
                req,
                Some(&headers_w[..headers_w.len() - 1]),
                None,
                0,
                0,
                0,
            )
            .map_err(|e| format!("Network request failed: {e}"))?;
            WinHttpReceiveResponse(req, std::ptr::null_mut())
                .map_err(|e| format!("Receive response failed: {e}"))?;

            let mut status: u32 = 0;
            let mut status_len = std::mem::size_of::<u32>() as u32;
            let _ = WinHttpQueryHeaders(
                req,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                PCWSTR::null(),
                Some(&mut status as *mut u32 as *mut _),
                &mut status_len,
                std::ptr::null_mut(),
            );

            let mut etag_buf = [0u16; 128];
            let mut etag_len = (etag_buf.len() * 2) as u32;
            let etag = if WinHttpQueryHeaders(
                req,
                WINHTTP_QUERY_CUSTOM,
                w!("ETag"),
                Some(etag_buf.as_mut_ptr() as *mut _),
                &mut etag_len,
                std::ptr::null_mut(),
            )
            .is_ok()
            {
                let chars = (etag_len as usize) / 2;
                let s = String::from_utf16_lossy(&etag_buf[..chars.min(etag_buf.len())])
                    .trim_matches('\0')
                    .trim()
                    .to_string();
                if s.is_empty() { None } else { Some(s) }
            } else {
                None
            };

            if status == 304 {
                return Ok((304, String::new(), etag));
            }

            let mut bytes = Vec::new();
            loop {
                let mut avail = 0u32;
                WinHttpQueryDataAvailable(req, &mut avail)
                    .map_err(|e| format!("QueryDataAvailable failed: {e}"))?;
                if avail == 0 {
                    break;
                }
                let mut chunk = vec![0u8; avail as usize];
                let mut read = 0u32;
                WinHttpReadData(req, chunk.as_mut_ptr() as *mut _, avail, &mut read)
                    .map_err(|e| format!("ReadData failed: {e}"))?;
                if read == 0 {
                    break;
                }
                bytes.extend_from_slice(&chunk[..read as usize]);
                if bytes.len() > 2 * 1024 * 1024 {
                    break;
                }
            }
            Ok((status, String::from_utf8_lossy(&bytes).into_owned(), etag))
        })();

        let _ = WinHttpCloseHandle(req);
        let _ = WinHttpCloseHandle(connect);
        let _ = WinHttpCloseHandle(session);
        res
    }
}

fn winhttp_download_to_file(
    url: &str,
    dst: &Path,
    mut on_progress: impl FnMut(f32),
) -> Result<String, String> {
    let (host, port, path) = parse_https_url(url)?;
    let host_w: Vec<u16> = host.encode_utf16().chain(std::iter::once(0)).collect();
    let path_w: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();

    unsafe {
        let session = WinHttpOpen(
            w!("LivelyDreams-Discover/0.4"),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        );
        if session.is_null() {
            return Err("WinHttpOpen failed".into());
        }
        let redirect_policy: u32 = WINHTTP_OPTION_REDIRECT_POLICY_ALWAYS;
        let _ = WinHttpSetOption(
            Some(session),
            WINHTTP_OPTION_REDIRECT_POLICY,
            Some(&redirect_policy.to_le_bytes()),
        );
        let connect = WinHttpConnect(session, PCWSTR(host_w.as_ptr()), port, 0);
        if connect.is_null() {
            let _ = WinHttpCloseHandle(session);
            return Err("WinHttpConnect failed".into());
        }
        let req = WinHttpOpenRequest(
            connect,
            w!("GET"),
            PCWSTR(path_w.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        );
        if req.is_null() {
            let _ = WinHttpCloseHandle(connect);
            let _ = WinHttpCloseHandle(session);
            return Err("WinHttpOpenRequest failed".into());
        }

        let res = (|| -> Result<String, String> {
            WinHttpSendRequest(req, None, None, 0, 0, 0)
                .map_err(|e| format!("Download send failed: {e}"))?;
            WinHttpReceiveResponse(req, std::ptr::null_mut())
                .map_err(|e| format!("Download response failed: {e}"))?;

            let mut status: u32 = 0;
            let mut status_len = std::mem::size_of::<u32>() as u32;
            let _ = WinHttpQueryHeaders(
                req,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                PCWSTR::null(),
                Some(&mut status as *mut u32 as *mut _),
                &mut status_len,
                std::ptr::null_mut(),
            );
            if status != 200 {
                return Err(format!("Download returned HTTP {status}"));
            }

            let mut total_bytes: u64 = 0;
            let mut cl_buf = [0u16; 64];
            let mut cl_len = (cl_buf.len() * 2) as u32;
            if WinHttpQueryHeaders(
                req,
                WINHTTP_QUERY_CUSTOM,
                w!("Content-Length"),
                Some(cl_buf.as_mut_ptr() as *mut _),
                &mut cl_len,
                std::ptr::null_mut(),
            )
            .is_ok()
            {
                let chars = (cl_len as usize) / 2;
                let s = String::from_utf16_lossy(&cl_buf[..chars.min(cl_buf.len())]);
                total_bytes = s.trim_matches('\0').trim().parse::<u64>().unwrap_or(0);
            }

            let mut file = File::create(dst).map_err(|e| format!("Create temp file failed: {e}"))?;
            let mut hasher = Sha256Hasher::new();
            let mut received: u64 = 0;
            const MAX_DOWNLOAD_BYTES: u64 = 512 * 1024 * 1024;
            loop {
                let mut avail = 0u32;
                WinHttpQueryDataAvailable(req, &mut avail)
                    .map_err(|e| format!("QueryDataAvailable failed: {e}"))?;
                if avail == 0 {
                    break;
                }
                let mut chunk = vec![0u8; (avail as usize).min(256 * 1024)];
                let mut read = 0u32;
                WinHttpReadData(
                    req,
                    chunk.as_mut_ptr() as *mut _,
                    chunk.len() as u32,
                    &mut read,
                )
                .map_err(|e| format!("ReadData failed: {e}"))?;
                if read == 0 {
                    break;
                }
                let slice = &chunk[..read as usize];
                file.write_all(slice)
                    .map_err(|e| format!("Write temp file failed: {e}"))?;
                hasher.update(slice);
                received = received.saturating_add(slice.len() as u64);
                if received > MAX_DOWNLOAD_BYTES {
                    return Err("Downloaded file exceeds 512 MB safety limit".into());
                }
                if total_bytes > 0 {
                    on_progress((received as f32 / total_bytes as f32).clamp(0.0, 1.0));
                }
            }
            file.flush().map_err(|e| format!("Flush failed: {e}"))?;
            Ok(hasher.finish_hex())
        })();

        let _ = WinHttpCloseHandle(req);
        let _ = WinHttpCloseHandle(connect);
        let _ = WinHttpCloseHandle(session);
        res
    }
}

// ==================== PURE-RUST RFC 6234 SHA-256 ====================

const SHA256_K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

pub struct Sha256Hasher {
    h: [u32; 8],
    buf: [u8; 64],
    buf_len: usize,
    total_len: u64,
}

impl Sha256Hasher {
    pub fn new() -> Self {
        Self {
            h: [
                0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
                0x5be0cd19,
            ],
            buf: [0u8; 64],
            buf_len: 0,
            total_len: 0,
        }
    }

    pub fn update(&mut self, mut data: &[u8]) {
        self.total_len = self.total_len.wrapping_add(data.len() as u64);
        while !data.is_empty() {
            let take = (64 - self.buf_len).min(data.len());
            self.buf[self.buf_len..self.buf_len + take].copy_from_slice(&data[..take]);
            self.buf_len += take;
            data = &data[take..];
            if self.buf_len == 64 {
                let block = self.buf;
                self.compress(&block);
                self.buf_len = 0;
            }
        }
    }

    fn compress(&mut self, block: &[u8; 64]) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                block[i * 4],
                block[i * 4 + 1],
                block[i * 4 + 2],
                block[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = self.h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(SHA256_K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        self.h[0] = self.h[0].wrapping_add(a);
        self.h[1] = self.h[1].wrapping_add(b);
        self.h[2] = self.h[2].wrapping_add(c);
        self.h[3] = self.h[3].wrapping_add(d);
        self.h[4] = self.h[4].wrapping_add(e);
        self.h[5] = self.h[5].wrapping_add(f);
        self.h[6] = self.h[6].wrapping_add(g);
        self.h[7] = self.h[7].wrapping_add(h);
    }

    pub fn finish_hex(mut self) -> String {
        let bit_len = self.total_len.wrapping_mul(8);
        self.buf[self.buf_len] = 0x80;
        self.buf_len += 1;
        if self.buf_len > 56 {
            for b in &mut self.buf[self.buf_len..64] {
                *b = 0;
            }
            let block = self.buf;
            self.compress(&block);
            self.buf_len = 0;
        }
        for b in &mut self.buf[self.buf_len..56] {
            *b = 0;
        }
        self.buf[56..64].copy_from_slice(&bit_len.to_be_bytes());
        let block = self.buf;
        self.compress(&block);
        let mut out = String::with_capacity(64);
        for word in self.h {
            use std::fmt::Write;
            let _ = write!(&mut out, "{word:08x}");
        }
        out
    }
}

#[allow(dead_code)]
pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut h = Sha256Hasher::new();
    h.update(bytes);
    h.finish_hex()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_matches_rfc6234_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn starter_catalog_has_valid_themes() {
        let cat = starter_catalog();
        assert_eq!(cat.themes.len(), 6);
        for item in &cat.themes {
            studio_core::themes::validate_theme_def(&item.theme)
                .unwrap_or_else(|e| panic!("Starter theme {} invalid: {e}", item.id));
        }
    }
}
