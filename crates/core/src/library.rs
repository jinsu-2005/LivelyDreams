use crate::{
    library_dir, thumb_cache_dir, video_cache_dir, web_cache_dir, LivelyPropDef, LivelyPropKind,
    PropValue, WallpaperCustomSettings, WallpaperEntry, WallpaperKind,
};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};
use zip::ZipArchive;

const VIDEO_EXTS: &[&str] = &["mp4", "webm", "mkv", "mov", "m4v"];
const IMAGE_EXTS: &[&str] = &["png", "jpg", "jpeg", "bmp", "webp", "gif"];
const HTML_EXTS: &[&str] = &["html", "htm"];

/// Parsed subset of Lively Wallpaper's `LivelyInfo.json` (used by web folders & ZIP archives).
#[derive(Debug, Clone, Default, Deserialize)]
pub struct LivelyInfoManifest {
    #[serde(rename = "Title", default)]
    pub title: Option<String>,
    #[serde(rename = "Desc", default)]
    pub desc: Option<String>,
    #[serde(rename = "FileName", default)]
    pub file_name: Option<String>,
    #[serde(rename = "Arguments", default)]
    pub arguments: Option<String>,
    #[serde(rename = "Thumbnail", default)]
    pub thumbnail: Option<String>,
    #[serde(rename = "Preview", default)]
    pub preview: Option<String>,
}

/// Managed wallpaper package manifest stored inside `<LibraryDir>\<id>\manifest.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManagedWallpaperManifest {
    pub id: String,
    pub name: String,
    pub kind: WallpaperKind,
    pub payload_file: String,
    pub codec_label: String,
    pub resolution: String,
    pub entry_file: Option<String>,
    pub thumb_file: Option<String>,
    pub preview_file: Option<String>,
    #[serde(default)]
    pub is_interactive: bool,
}

/// Fresh installs start clean without auto-connecting external folders; users import or connect folders manually.
pub fn discover_default_folders() -> Vec<String> {
    Vec::new()
}

/// Strips UTF-8 BOM, single-line `//` comments outside quotes, and trailing commas before `}` or `]`
/// so slightly relaxed community `LivelyProperties.json` / `LivelyInfo.json` files parse reliably.
pub fn sanitize_relaxed_json(raw: &str) -> String {
    let trimmed = raw.trim_start_matches('\u{feff}');
    // 1. Strip // line comments outside string literals
    let mut no_comments = String::with_capacity(trimmed.len());
    let chars: Vec<char> = trimmed.chars().collect();
    let mut i = 0;
    let mut in_str = false;
    let mut escaped = false;
    while i < chars.len() {
        let c = chars[i];
        if in_str {
            no_comments.push(c);
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        if c == '"' {
            in_str = true;
            no_comments.push(c);
            i += 1;
            continue;
        }
        if c == '/' && i + 1 < chars.len() && chars[i + 1] == '/' {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        no_comments.push(c);
        i += 1;
    }

    // 2. Strip trailing commas before '}' or ']' outside string literals
    let nc: Vec<char> = no_comments.chars().collect();
    let mut out = String::with_capacity(nc.len());
    in_str = false;
    escaped = false;
    let mut j = 0;
    while j < nc.len() {
        let c = nc[j];
        if in_str {
            out.push(c);
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_str = false;
            }
            j += 1;
            continue;
        }
        if c == '"' {
            in_str = true;
            out.push(c);
            j += 1;
            continue;
        }
        if c == ',' {
            let mut k = j + 1;
            while k < nc.len() && nc[k].is_whitespace() {
                k += 1;
            }
            if k < nc.len() && (nc[k] == '}' || nc[k] == ']') {
                j += 1;
                continue;
            }
        }
        out.push(c);
        j += 1;
    }
    out
}

fn strip_verbatim_prefix(path: &Path) -> String {
    let s = path.display().to_string();
    s.strip_prefix(r"\\?\").unwrap_or(&s).to_string()
}

/// Generates a deterministic, URL/filename-safe ID from a source path.
pub fn stable_id_for_path(path: &Path) -> String {
    let norm = strip_verbatim_prefix(path).to_lowercase();
    let mut hash: u64 = 0xcbf29ce484222325;
    for b in norm.as_bytes() {
        hash ^= *b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("wp-{hash:016x}")
}

/// Sanitizes a human-readable wallpaper title into a safe Windows folder name.
pub fn sanitize_folder_name(title: &str) -> String {
    let filtered: String = title
        .chars()
        .map(|c| {
            if matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || c.is_control() {
                ' '
            } else {
                c
            }
        })
        .collect();
    let collapsed = filtered.split_whitespace().collect::<Vec<_>>().join(" ");
    let trimmed = collapsed.trim_matches(|c: char| c == ' ' || c == '.');
    let mut safe: String = trimmed.chars().take(60).collect();
    safe = safe.trim_matches(|c: char| c == ' ' || c == '.').to_string();
    if safe.is_empty() {
        "Wallpaper".to_string()
    } else {
        safe
    }
}

fn slugify_folder_id(folder_name: &str) -> String {
    let slug: String = folder_name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect::<String>()
        .split('-')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    if slug.is_empty() {
        "wallpaper".to_string()
    } else {
        slug
    }
}

/// Generates a clean human-readable folder under `<LibraryDir>\<Title>\` (deduplicating with
/// ` (2)`, ` (3)`, etc. on collision) and returns `(clean_slug_id, dir_path)`.
pub fn create_managed_package_dir(title: &str) -> io::Result<(String, PathBuf)> {
    let lib = library_dir();
    fs::create_dir_all(&lib)?;
    let base = sanitize_folder_name(title);

    let mut chosen_name = base.clone();
    let mut suffix = 2u32;
    while lib.join(&chosen_name).exists() {
        chosen_name = format!("{base} ({suffix})");
        suffix += 1;
    }

    let id = slugify_folder_id(&chosen_name);
    let dir = lib.join(&chosen_name);
    fs::create_dir_all(&dir)?;
    Ok((id, dir))
}

/// Resolves the package folder containing `manifest.json` or `LivelyInfo.json` for a wallpaper `source`.
pub fn package_dir_for_source(source: &str) -> Option<PathBuf> {
    let p = Path::new(source);
    if p.is_dir() && (p.join("manifest.json").is_file() || p.join("LivelyInfo.json").is_file()) {
        return Some(p.to_path_buf());
    }
    if p.is_file() {
        if let Some(parent) = p.parent() {
            if parent.join("manifest.json").is_file() || parent.join("LivelyInfo.json").is_file() {
                return Some(parent.to_path_buf());
            }
        }
    }
    None
}

pub fn save_wallpaper_manifest(dir: &Path, manifest: &ManagedWallpaperManifest) -> io::Result<()> {
    let json = serde_json::to_string_pretty(manifest)
        .map_err(|e| io::Error::new(io::ErrorKind::Other, e))?;
    fs::write(dir.join("manifest.json"), json)
}

pub fn save_wallpaper_settings_at_dir(
    dir: &Path,
    settings: &WallpaperCustomSettings,
) -> io::Result<()> {
    if !dir.is_dir() {
        return Ok(());
    }
    let json = serde_json::to_string_pretty(settings)
        .map_err(|e| io::Error::new(io::ErrorKind::Other, e))?;
    fs::write(dir.join("settings.json"), json)
}

pub fn load_wallpaper_settings_at_dir(dir: &Path) -> Option<WallpaperCustomSettings> {
    let raw = fs::read_to_string(dir.join("settings.json")).ok()?;
    serde_json::from_str(&raw).ok()
}

/// Locates a managed package folder inside `library_dir()` by its wallpaper `id`
/// (supports both slug-named folders and linked external videos whose `source` lives outside `library_dir()`).
pub fn find_managed_package_dir_by_id(id: &str) -> Option<PathBuf> {
    let lib = library_dir();
    let direct = lib.join(id);
    if direct.join("manifest.json").is_file() {
        return Some(direct);
    }
    let rd = fs::read_dir(&lib).ok()?;
    for entry in rd.flatten() {
        let p = entry.path();
        if !p.is_dir() {
            continue;
        }
        let mp = p.join("manifest.json");
        if let Ok(raw) = fs::read_to_string(&mp) {
            if let Ok(m) = serde_json::from_str::<ManagedWallpaperManifest>(&raw) {
                if m.id == id {
                    return Some(p);
                }
            }
        }
    }
    None
}

pub fn wallpaper_settings_file_path(wallpaper_id: &str) -> PathBuf {
    find_managed_package_dir_by_id(wallpaper_id)
        .unwrap_or_else(|| library_dir().join(wallpaper_id))
        .join("settings.json")
}

pub fn save_wallpaper_settings_file(
    wallpaper_id: &str,
    settings: &WallpaperCustomSettings,
) -> io::Result<()> {
    let dir = find_managed_package_dir_by_id(wallpaper_id)
        .unwrap_or_else(|| library_dir().join(wallpaper_id));
    save_wallpaper_settings_at_dir(&dir, settings)
}

pub fn load_wallpaper_settings_file(wallpaper_id: &str) -> Option<WallpaperCustomSettings> {
    let dir = find_managed_package_dir_by_id(wallpaper_id)
        .unwrap_or_else(|| library_dir().join(wallpaper_id));
    load_wallpaper_settings_at_dir(&dir)
}

/// Removes a managed wallpaper package + all its caches (`WebCache`, `VideoCache`, `ThumbCache`).
/// For linked external videos (large movies), ONLY the tiny metadata folder inside `library_dir()`
/// is removed—the user's external video file is NEVER touched.
pub fn delete_managed_wallpaper(entry: &WallpaperEntry) {
    if entry.managed {
        let lib = library_dir();
        let lib_canon = fs::canonicalize(&lib).ok();
        let is_safe_child = |cand: &Path| -> bool {
            if !cand.is_dir() {
                return false;
            }
            match (&lib_canon, fs::canonicalize(cand).ok()) {
                (Some(lc), Some(cc)) => cc.parent() == Some(lc.as_path()),
                _ => false,
            }
        };
        let target = package_dir_for_source(&entry.source)
            .filter(|c| is_safe_child(c))
            .or_else(|| find_managed_package_dir_by_id(&entry.id).filter(|c| is_safe_child(c)))
            .or_else(|| {
                let fallback = lib.join(&entry.id);
                if is_safe_child(&fallback) {
                    Some(fallback)
                } else {
                    None
                }
            });
        if let Some(candidate) = target {
            let _ = fs::remove_dir_all(&candidate);
        }
    }
    let _ = fs::remove_dir_all(web_cache_dir().join(&entry.id));
    let _ = fs::remove_file(video_cache_dir().join(format!("{}.mp4", entry.id)));
    let _ = fs::remove_file(thumb_cache_dir().join(format!("{}.ldanim", entry.id)));
    let _ = fs::remove_file(thumb_cache_dir().join(format!("{}.lda2", entry.id)));
    let _ = fs::remove_file(thumb_cache_dir().join(format!("{}.poster", entry.id)));
}

/// Scans managed `%LOCALAPPDATA%\LivelyDreams\Library` packages PLUS watched wallpaper folders.
/// ZIP archives are classified using ONLY their central directory + `LivelyInfo.json` (no full extraction).
pub fn scan_wallpaper_folders(extra_folders: &[String]) -> Vec<WallpaperEntry> {
    let mut entries = Vec::new();
    let mut seen_ids = HashSet::new();

    // 1. Scan managed packages first (they take priority!)
    let lib = library_dir();
    if lib.is_dir() {
        if let Ok(rd) = fs::read_dir(&lib) {
            let mut items: Vec<PathBuf> = rd.filter_map(|e| e.ok().map(|e| e.path())).collect();
            items.sort();
            for path in items {
                let found = if path.is_dir() {
                    scan_directory_entries(&path, true)
                } else {
                    classify_file(&path, true).into_iter().collect()
                };
                for wp in found {
                    if seen_ids.insert(wp.id.clone()) {
                        entries.push(wp);
                    }
                }
            }
        }
    }

    // 2. Scan external watched folders
    for folder in extra_folders.iter().map(PathBuf::from) {
        if folder == lib {
            continue;
        }
        let Ok(read_dir) = fs::read_dir(&folder) else {
            continue;
        };
        let mut items: Vec<PathBuf> = read_dir
            .filter_map(|e| e.ok().map(|e| e.path()))
            .collect();
        items.sort();

        for path in items {
            let found = if path.is_dir() {
                scan_directory_entries(&path, false)
            } else {
                classify_file(&path, false).into_iter().collect()
            };
            for wp in found {
                if seen_ids.insert(wp.id.clone()) {
                    entries.push(wp);
                }
            }
        }
    }

    entries
}

fn classify_managed_package(dir: &Path) -> Option<WallpaperEntry> {
    let manifest_path = dir.join("manifest.json");
    if !manifest_path.is_file() {
        return None;
    }
    let raw = fs::read_to_string(&manifest_path).ok()?;
    let m: ManagedWallpaperManifest = serde_json::from_str(&raw).ok()?;
    let mut entry_file = m.entry_file;
    let payload_path = if m.kind == WallpaperKind::WebHelper {
        // Self-heal legacy web packages whose manifest mistakenly saved `payload_file: "index.html"`
        if entry_file.is_none() {
            let pl = m.payload_file.to_ascii_lowercase();
            if (pl.ends_with(".html") || pl.ends_with(".htm")) && dir.join(&m.payload_file).is_file() {
                entry_file = Some(m.payload_file.clone());
            }
        }
        dir.to_path_buf()
    } else if m.payload_file.is_empty() || m.payload_file == "." {
        dir.to_path_buf()
    } else {
        dir.join(&m.payload_file)
    };
    if !payload_path.exists() {
        return None;
    }
    let accent = match m.kind {
        WallpaperKind::WebHelper => "#FBBF24",
        WallpaperKind::StaticImage => "#34D399",
        _ => "#38BDF8",
    };
    let is_interactive = if m.kind == WallpaperKind::WebHelper {
        m.is_interactive || detect_web_interactivity(dir)
    } else {
        false
    };
    // When a large video is linked externally (outside `dir`), resolve relative `thumb.png` /
    // `preview.gif` to absolute paths inside `dir` so thumbnails & hover previews stay inside
    // the tiny managed package folder without touching the user's original Movies folder!
    let is_external_linked = m.kind == WallpaperKind::Video
        && payload_path.parent().map(|p| p != dir).unwrap_or(false);
    let resolve_pkg_asset = |rel: Option<String>| -> Option<String> {
        let r = rel?;
        if !is_external_linked {
            return Some(r);
        }
        let cand = dir.join(&r);
        if cand.is_file() {
            Some(strip_verbatim_prefix(&cand))
        } else {
            Some(r)
        }
    };
    Some(WallpaperEntry {
        id: m.id,
        name: m.name,
        kind: m.kind,
        source: strip_verbatim_prefix(&payload_path),
        codec_label: m.codec_label,
        resolution: m.resolution,
        default_fps: if m.kind == WallpaperKind::StaticImage { 0 } else { 30 },
        est_ram_mb: match m.kind {
            WallpaperKind::StaticImage => 0.0,
            WallpaperKind::WebHelper => 95.0,
            _ => 22.0,
        },
        favorite: false,
        accent_hex: accent.into(),
        entry_file,
        thumb_file: resolve_pkg_asset(m.thumb_file),
        preview_file: resolve_pkg_asset(m.preview_file),
        managed: true,
        is_interactive,
    })
}

fn parse_project_json_as_lively_info(raw: &str) -> Option<LivelyInfoManifest> {
    let clean = sanitize_relaxed_json(raw);
    let val: serde_json::Value = serde_json::from_str(&clean).ok()?;
    let obj = val.as_object()?;
    let title = obj.get("title").and_then(|v| v.as_str()).map(|s| s.to_string());
    let desc = obj
        .get("description")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    let file_name = obj.get("file").and_then(|v| v.as_str()).map(|s| s.to_string());
    let preview_field = obj
        .get("preview")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    let (thumbnail, preview) = match &preview_field {
        Some(p) if p.to_ascii_lowercase().ends_with(".gif") => (preview_field.clone(), preview_field),
        Some(_) => (preview_field, None),
        None => (None, None),
    };
    let arguments = if obj
        .get("general")
        .and_then(|g| g.get("supportsaudioprocessing"))
        .and_then(|b| b.as_bool())
        .unwrap_or(false)
    {
        Some("--audio".to_string())
    } else {
        None
    };
    Some(LivelyInfoManifest {
        title,
        desc,
        file_name,
        arguments,
        thumbnail,
        preview,
    })
}

fn parse_sucrose_info_as_lively_info(raw: &str) -> Option<LivelyInfoManifest> {
    let clean = sanitize_relaxed_json(raw);
    let val: serde_json::Value = serde_json::from_str(&clean).ok()?;
    let obj = val.as_object()?;
    let get_str = |keys: &[&str]| -> Option<String> {
        for k in keys {
            if let Some(s) = obj.get(*k).and_then(|v| v.as_str()) {
                if !s.trim().is_empty() {
                    return Some(s.trim().to_string());
                }
            }
        }
        None
    };
    let title = get_str(&["Title", "title"]);
    let desc = get_str(&["Description", "description"]);
    let file_name = get_str(&["Source", "source", "FileName", "fileName", "File", "file"]);
    let thumbnail = get_str(&["Thumbnail", "thumbnail"]);
    let preview = get_str(&["Preview", "preview"]);
    let arguments = get_str(&["Arguments", "arguments"]);
    Some(LivelyInfoManifest {
        title,
        desc,
        file_name,
        arguments,
        thumbnail,
        preview,
    })
}

fn read_lively_info_dir(dir: &Path) -> Option<LivelyInfoManifest> {
    if let Ok(raw) = fs::read_to_string(dir.join("LivelyInfo.json")) {
        let clean = sanitize_relaxed_json(&raw);
        if let Ok(info) = serde_json::from_str::<LivelyInfoManifest>(&clean) {
            return Some(info);
        }
    }
    if let Ok(raw) = fs::read_to_string(dir.join("SucroseInfo.json")) {
        if let Some(info) = parse_sucrose_info_as_lively_info(&raw) {
            return Some(info);
        }
    }
    if let Ok(raw) = fs::read_to_string(dir.join("project.json")) {
        return parse_project_json_as_lively_info(&raw);
    }
    None
}

fn read_lively_info_zip(archive: &mut ZipArchive<File>) -> Option<LivelyInfoManifest> {
    let mut lively_target: Option<String> = None;
    let mut sucrose_target: Option<String> = None;
    let mut we_target: Option<String> = None;
    for name in archive.file_names() {
        let lower = name.replace('\\', "/").to_ascii_lowercase();
        if lower == "livelyinfo.json" || lower.ends_with("/livelyinfo.json") {
            lively_target = Some(name.to_string());
            break;
        }
        if sucrose_target.is_none()
            && (lower == "sucroseinfo.json" || lower.ends_with("/sucroseinfo.json"))
        {
            sucrose_target = Some(name.to_string());
        }
        if we_target.is_none() && (lower == "project.json" || lower.ends_with("/project.json")) {
            we_target = Some(name.to_string());
        }
    }
    if let Some(target) = lively_target {
        if let Ok(mut item) = archive.by_name(&target) {
            let mut s = String::new();
            if item.read_to_string(&mut s).is_ok() {
                let clean = sanitize_relaxed_json(&s);
                if let Ok(info) = serde_json::from_str::<LivelyInfoManifest>(&clean) {
                    return Some(info);
                }
            }
        }
    }
    if let Some(target) = sucrose_target {
        if let Ok(mut item) = archive.by_name(&target) {
            let mut s = String::new();
            if item.read_to_string(&mut s).is_ok() {
                if let Some(info) = parse_sucrose_info_as_lively_info(&s) {
                    return Some(info);
                }
            }
        }
    }
    if let Some(target) = we_target {
        if let Ok(mut item) = archive.by_name(&target) {
            let mut s = String::new();
            if item.read_to_string(&mut s).is_ok() {
                return parse_project_json_as_lively_info(&s);
            }
        }
    }
    None
}

/// Accurately distinguishes cursor/click/audio-reactive Interactive web scenes from ambient Web shaders/canvases.
pub fn detect_web_interactivity(path: &Path) -> bool {
    let name_low = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if name_low.contains("interactive") {
        return true;
    }

    if path.is_dir() {
        if let Some(info) = read_lively_info_dir(path) {
            if let Some(args) = &info.arguments {
                if args.to_ascii_lowercase().contains("--audio") {
                    return true;
                }
            }
            if let Some(desc) = &info.desc {
                let dl = desc.to_ascii_lowercase();
                if dl.contains("cursor")
                    || dl.contains("mouse")
                    || dl.contains("interactive")
                    || dl.contains("visualizer")
                {
                    return true;
                }
            }
        }
        if let Ok(raw) = fs::read_to_string(path.join("LivelyProperties.json")) {
            let low = raw.to_ascii_lowercase();
            if low.contains("\"followmouse\"")
                || low.contains("\"mouse\"")
                || low.contains("\"splat\"")
                || low.contains("\"audioreact\"")
                || low.contains("\"react\"")
                || low.contains("\"parallax\"")
            {
                return true;
            }
        }
        return scan_dir_for_interaction(path);
    }

    if path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.eq_ignore_ascii_case("zip"))
        .unwrap_or(false)
    {
        if let Ok(file) = File::open(path) {
            if let Ok(mut archive) = ZipArchive::new(file) {
                if let Some(info) = read_lively_info_zip(&mut archive) {
                    if let Some(args) = &info.arguments {
                        if args.to_ascii_lowercase().contains("--audio") {
                            return true;
                        }
                    }
                    if let Some(desc) = &info.desc {
                        let dl = desc.to_ascii_lowercase();
                        if dl.contains("cursor")
                            || dl.contains("mouse")
                            || dl.contains("interactive")
                            || dl.contains("click")
                        {
                            return true;
                        }
                    }
                }
                for i in 0..archive.len() {
                    let Ok(mut item) = archive.by_index(i) else {
                        continue;
                    };
                    if item.is_dir() || item.size() > 600_000 {
                        continue;
                    }
                    let nm = item.name().replace('\\', "/").to_ascii_lowercase();
                    let fname = nm.rsplit('/').next().unwrap_or(&nm);
                    if is_vendor_script_name(fname) {
                        continue;
                    }
                    if fname.ends_with(".html")
                        || fname.ends_with(".js")
                        || fname.ends_with(".frag")
                        || fname == "livelyproperties.json"
                    {
                        let mut txt = String::new();
                        if item.read_to_string(&mut txt).is_ok()
                            && script_text_is_interactive(fname, &txt)
                        {
                            return true;
                        }
                    }
                }
            }
        }
        return false;
    }

    if path.is_file() {
        if let Ok(txt) = fs::read_to_string(path) {
            return script_text_is_interactive("index.html", &txt);
        }
    }
    false
}

fn is_vendor_script_name(fname: &str) -> bool {
    fname.starts_with("three")
        || fname.contains("glslcanvas")
        || fname.contains("dat.gui")
        || fname.contains("es-module-shims")
        || fname == "rx.min.js"
        || fname == "rxcss.min.js"
        || fname == "hammer.min.js"
        || fname == "stats.module.js"
        || fname == "color-thief.umd.js"
        || fname == "gltfloader.js"
        || fname == "rgbeloader.js"
        || fname == "data.js"
        || fname == "katana-data.js"
}

fn script_text_is_interactive(fname: &str, txt: &str) -> bool {
    if fname.ends_with(".frag") {
        // Only treat shaders as interactive if they actually read u_mouse in body (not just unused uniform decl).
        let uses = txt.matches("u_mouse").count();
        return uses >= 2 && !txt.contains("Protean clouds");
    }
    if fname == "livelyproperties.json" {
        let low = txt.to_ascii_lowercase();
        return low.contains("\"followmouse\"")
            || low.contains("\"mouse\"")
            || low.contains("\"splat\"")
            || low.contains("\"parallax\"");
    }
    if txt.contains("parallaxVal: 0, click: false") {
        return false;
    }
    txt.contains("pointermove")
        || txt.contains("'mousemove'")
        || txt.contains("\"mousemove\"")
        || txt.contains("onmousemove")
        || txt.contains("OrbitControls")
        || txt.contains("livelyAudioListener")
        || txt.contains("onRelease(")
        || txt.contains("fromEvent(document, 'mousemove')")
        || txt.contains("fromEvent(document,\"mousemove\")")
}

fn scan_dir_for_interaction(dir: &Path) -> bool {
    let mut stack = vec![dir.to_path_buf()];
    while let Some(cur) = stack.pop() {
        let Ok(rd) = fs::read_dir(&cur) else {
            continue;
        };
        for entry in rd.flatten() {
            let p = entry.path();
            if p.is_dir() {
                let dn = p
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if dn != "threejs" && dn != "lively_theme" {
                    stack.push(p);
                }
                continue;
            }
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if meta.len() > 600_000 {
                continue;
            }
            let fname = p
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if is_vendor_script_name(&fname) {
                continue;
            }
            if fname.ends_with(".html") || fname.ends_with(".js") || fname.ends_with(".frag") {
                if let Ok(txt) = fs::read_to_string(&p) {
                    if script_text_is_interactive(&fname, &txt) {
                        return true;
                    }
                }
            }
        }
    }
    false
}

fn clean_title(s: &str) -> String {
    s.replace(" [Customisable]", "")
        .replace(" [Customizable]", "")
        .trim()
        .to_string()
}

/// Scans a single directory entry into 0, 1, or many wallpapers (supports managed packages,
/// Lively/Wallpaper Engine video or web folders, single-video folders, and multi-video folders).
pub fn scan_directory_entries(dir: &Path, managed: bool) -> Vec<WallpaperEntry> {
    if let Some(wp) = classify_managed_package(dir) {
        return vec![wp];
    }
    if let Some(wp) = classify_directory(dir, managed) {
        return vec![wp];
    }
    let Ok(rd) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut videos: Vec<PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.extension()
                    .and_then(|e| e.to_str())
                    .map(|s| VIDEO_EXTS.contains(&s.to_ascii_lowercase().as_str()))
                    .unwrap_or(false)
        })
        .collect();
    videos.sort();
    if videos.is_empty() {
        return Vec::new();
    }
    if videos.len() == 1 {
        if let Some(mut wp) = classify_file(&videos[0], managed) {
            if let Some(stem) = dir.file_name().and_then(|s| s.to_str()) {
                let title = humanize_title(stem);
                if !title.is_empty() {
                    wp.name = title;
                }
            }
            if dir.join("thumb.png").is_file() {
                wp.thumb_file = Some("thumb.png".into());
            }
            if dir.join("preview.gif").is_file() {
                wp.preview_file = Some("preview.gif".into());
            }
            return vec![wp];
        }
    }
    videos
        .iter()
        .filter_map(|v| classify_file(v, managed))
        .collect()
}

/// Detects whether a web wallpaper actually produces audio output (`<audio>`, WebAudio synth,
/// unmuted `<video>`, or embedded audio assets). Audio *input* visualizers (`livelyAudioListener`)
/// do NOT count as audio output, so silent visualizers won't show a noisy "Mute Audio" toggle.
pub fn detect_web_has_audio(path: &Path) -> bool {
    const AUDIO_EXTS: &[&str] = &["mp3", "wav", "ogg", "flac", "m4a"];
    let check_file = |p: &Path| -> bool {
        let fname = p
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if is_vendor_script_name(&fname) {
            return false;
        }
        if let Ok(meta) = fs::metadata(p) {
            if meta.len() > 600_000 {
                return false;
            }
        }
        let Ok(txt) = fs::read_to_string(p) else {
            return false;
        };
        let low = txt.to_ascii_lowercase();
        if low.contains("<audio")
            || low.contains("new audio(")
            || low.contains("audiocontext")
            || low.contains("createoscillator")
            || low.contains(".mp3")
            || low.contains(".ogg")
            || low.contains(".wav")
            || low.contains(".flac")
            || low.contains(".m4a")
        {
            return true;
        }
        if let Some(mut idx) = low.find("<video") {
            let mut rest = &low[idx..];
            while let Some(end) = rest.find('>') {
                let tag = &rest[..end];
                if !tag.contains("muted") {
                    return true;
                }
                rest = &rest[end + 1..];
                if let Some(next) = rest.find("<video") {
                    idx += end + 1 + next;
                    rest = &rest[next..];
                    let _ = idx;
                } else {
                    break;
                }
            }
        }
        false
    };

    if path.is_file() {
        return check_file(path);
    }
    if !path.is_dir() {
        return false;
    }
    let mut stack = vec![path.to_path_buf()];
    while let Some(cur) = stack.pop() {
        let Ok(rd) = fs::read_dir(&cur) else {
            continue;
        };
        for entry in rd.flatten() {
            let p = entry.path();
            if p.is_dir() {
                let dn = p
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if dn != "threejs" && dn != "lively_theme" {
                    stack.push(p);
                }
                continue;
            }
            let ext = p
                .extension()
                .and_then(|e| e.to_str())
                .map(|s| s.to_ascii_lowercase())
                .unwrap_or_default();
            if AUDIO_EXTS.contains(&ext.as_str()) {
                return true;
            }
            if matches!(ext.as_str(), "html" | "htm" | "js") && check_file(&p) {
                return true;
            }
        }
    }
    false
}

fn classify_directory(dir: &Path, managed: bool) -> Option<WallpaperEntry> {
    let info = read_lively_info_dir(dir);
    // Respect video payloads declared in LivelyInfo.json / project.json!
    if let Some(ref fname) = info.as_ref().and_then(|i| i.file_name.as_deref()).map(|f| f.trim().trim_start_matches('/')) {
        let target = dir.join(fname);
        if target.is_file() {
            let ext = target
                .extension()
                .and_then(|e| e.to_str())
                .map(|s| s.to_ascii_lowercase())
                .unwrap_or_default();
            if VIDEO_EXTS.contains(&ext.as_str()) {
                let mut wp = classify_file(&target, managed)?;
                if let Some(title) = info
                    .as_ref()
                    .and_then(|i| i.title.as_deref())
                    .map(clean_title)
                    .filter(|t| !t.is_empty())
                {
                    wp.name = title;
                }
                wp.thumb_file = info
                    .as_ref()
                    .and_then(|i| i.thumbnail.clone())
                    .filter(|f| !f.is_empty() && dir.join(f).is_file());
                wp.preview_file = info
                    .as_ref()
                    .and_then(|i| i.preview.clone())
                    .filter(|f| !f.is_empty() && dir.join(f).is_file());
                return Some(wp);
            }
        }
    }
    let entry_file = info
        .as_ref()
        .and_then(|i| i.file_name.as_deref())
        .map(|f| f.trim().trim_start_matches('/').to_string())
        .filter(|f| !f.is_empty() && dir.join(f).is_file())
        .or_else(|| {
            if dir.join("index.html").is_file() {
                Some("index.html".into())
            } else if dir.join("index.htm").is_file() {
                Some("index.htm".into())
            } else {
                None
            }
        })?;

    let stem = dir.file_name()?.to_string_lossy();
    let name = info
        .as_ref()
        .and_then(|i| i.title.as_deref())
        .map(clean_title)
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| humanize_title(&stem));

    let thumb_file = info
        .as_ref()
        .and_then(|i| i.thumbnail.clone())
        .filter(|f| !f.is_empty() && dir.join(f).is_file())
        .or_else(|| {
            ["thumb.png", "thumbnail.png", "thumbnails.png", "thumbnail.jpg", "thumbnails.jpg", "preview.png", "preview.jpg"]
                .iter()
                .find(|n| dir.join(n).is_file())
                .map(|s| (*s).to_string())
        });
    let preview_file = info
        .as_ref()
        .and_then(|i| i.preview.clone())
        .filter(|f| !f.is_empty() && dir.join(f).is_file())
        .or_else(|| {
            ["preview.gif", "previews.gif", "lively_p.gif", "original-preview.gif"]
                .iter()
                .find(|n| dir.join(n).is_file())
                .map(|s| (*s).to_string())
        });

    let (size_bytes, has_3d) = dir_stats(dir);
    let size_mb = size_bytes as f32 / (1024.0 * 1024.0);
    let size_label = if size_mb < 0.2 {
        format!("{:.0} KB", size_bytes as f32 / 1024.0)
    } else {
        format!("{size_mb:.1} MB")
    };
    let is_interactive = detect_web_interactivity(dir);
    let tag = if has_3d { "WebGL 3D" } else { "HTML/WebGL" };
    Some(WallpaperEntry {
        id: stable_id_for_path(dir),
        name,
        kind: WallpaperKind::WebHelper,
        source: strip_verbatim_prefix(dir),
        codec_label: format!("{tag} · {size_label}"),
        resolution: if has_3d {
            "WebGL 3D".into()
        } else {
            "WebView2".into()
        },
        default_fps: 30,
        est_ram_mb: if has_3d { 150.0 } else { 85.0 },
        favorite: false,
        accent_hex: "#FBBF24".into(),
        entry_file: Some(entry_file),
        thumb_file,
        preview_file,
        managed,
        is_interactive,
    })
}

fn dir_stats(dir: &Path) -> (u64, bool) {
    let mut bytes = 0u64;
    let mut has_3d = false;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(cur) = stack.pop() {
        let Ok(rd) = fs::read_dir(&cur) else {
            continue;
        };
        for entry in rd.flatten() {
            let p = entry.path();
            if p.is_dir() {
                stack.push(p);
            } else {
                if let Ok(m) = entry.metadata() {
                    bytes += m.len();
                }
                if let Some(ext) = p.extension().and_then(|e| e.to_str()) {
                    if ext.eq_ignore_ascii_case("glb") || ext.eq_ignore_ascii_case("gltf") {
                        has_3d = true;
                    }
                }
            }
        }
    }
    (bytes, has_3d)
}

pub fn classify_any_file(path: &Path) -> Option<WallpaperEntry> {
    if path.is_dir() {
        classify_directory(path, false)
    } else {
        classify_file(path, false)
    }
}

fn classify_file(path: &Path, managed: bool) -> Option<WallpaperEntry> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())?;
    let stem = path.file_stem()?.to_string_lossy();
    let size_mb = fs::metadata(path)
        .map(|m| m.len() as f32 / (1024.0 * 1024.0))
        .unwrap_or(0.0);
    let src = strip_verbatim_prefix(path);
    let id = stable_id_for_path(path);

    if VIDEO_EXTS.contains(&ext.as_str()) {
        let (name, res) = parse_title_and_resolution(&stem);
        let fmt_label = ext.to_ascii_uppercase();
        return Some(WallpaperEntry {
            id,
            name,
            kind: WallpaperKind::Video,
            source: src,
            codec_label: format!("{fmt_label} · DXVA · {size_mb:.1} MB"),
            resolution: res,
            default_fps: 30,
            est_ram_mb: 22.0,
            favorite: false,
            accent_hex: "#38BDF8".into(),
            entry_file: None,
            thumb_file: None,
            preview_file: None,
            managed,
            is_interactive: false,
        });
    }

    if IMAGE_EXTS.contains(&ext.as_str()) {
        let (name, res) = parse_title_and_resolution(&stem);
        return Some(WallpaperEntry {
            id,
            name,
            kind: WallpaperKind::StaticImage,
            source: src,
            codec_label: format!("0% OS Static · {size_mb:.1} MB"),
            resolution: if res == "Local" { "Native".into() } else { res },
            default_fps: 0,
            est_ram_mb: 0.0,
            favorite: false,
            accent_hex: "#34D399".into(),
            entry_file: None,
            thumb_file: None,
            preview_file: None,
            managed,
            is_interactive: false,
        });
    }

    if HTML_EXTS.contains(&ext.as_str()) {
        let (name, _) = parse_title_and_resolution(&stem);
        let is_interactive = detect_web_interactivity(path);
        return Some(WallpaperEntry {
            id,
            name,
            kind: WallpaperKind::WebHelper,
            source: src,
            codec_label: "HTML/CSS · WebView2".into(),
            resolution: if is_interactive { "Interactive".into() } else { "WebView2".into() },
            default_fps: 30,
            est_ram_mb: 85.0,
            favorite: false,
            accent_hex: "#FBBF24".into(),
            entry_file: path
                .file_name()
                .map(|s| s.to_string_lossy().into_owned()),
            thumb_file: None,
            preview_file: None,
            managed,
            is_interactive,
        });
    }

    if ext == "zip" {
        return classify_zip(path, &id, &stem, size_mb, src, managed);
    }

    None
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ZipPayloadKind {
    Html {
        entry: String,
        interactive: bool,
        has_3d: bool,
        title: Option<String>,
        thumb: Option<String>,
        preview: Option<String>,
    },
    PreviewVideo {
        entry: String,
        thumb: Option<String>,
        preview: Option<String>,
    },
    Unsupported,
}

pub fn inspect_zip_central_dir(path: &Path) -> ZipPayloadKind {
    let Ok(file) = File::open(path) else {
        return ZipPayloadKind::Unsupported;
    };
    let Ok(mut archive) = ZipArchive::new(file) else {
        return ZipPayloadKind::Unsupported;
    };

    let info = read_lively_info_zip(&mut archive);
    let wanted_entry = info
        .as_ref()
        .and_then(|i| i.file_name.as_deref())
        .map(|s| s.replace('\\', "/").trim_start_matches('/').to_ascii_lowercase());

    let mut html_entry: Option<String> = None;
    let mut mp4_entry: Option<String> = None;
    let mut has_lively = false;
    let mut has_3d = false;

    for name in archive.file_names() {
        let norm = name.replace('\\', "/");
        let lower = norm.to_ascii_lowercase();
        let depth = norm.trim_matches('/').matches('/').count();

        if lower.ends_with("livelyproperties.json") {
            has_lively = true;
        }
        if lower.ends_with(".glb") || lower.ends_with(".gltf") {
            has_3d = true;
        }
        if let Some(ref want) = wanted_entry {
            if lower == *want || lower.ends_with(&format!("/{want}")) {
                if lower.ends_with(".html") || lower.ends_with(".htm") {
                    html_entry = Some(norm.clone());
                } else if lower.ends_with(".mp4")
                    || lower.ends_with(".webm")
                    || lower.ends_with(".mkv")
                    || lower.ends_with(".mov")
                {
                    mp4_entry = Some(norm.clone());
                }
                continue;
            }
        }
        if (lower == "index.html" || lower == "index.htm")
            || (depth == 1 && (lower.ends_with("/index.html") || lower.ends_with("/index.htm")))
        {
            if html_entry
                .as_ref()
                .map(|e| norm.len() < e.len())
                .unwrap_or(true)
            {
                html_entry = Some(norm.clone());
            }
        } else if (lower.ends_with(".mp4") || lower.ends_with(".webm")) && depth <= 1 {
            if mp4_entry.is_none() || lower.ends_with("preview.mp4") {
                mp4_entry = Some(norm.clone());
            }
        }
    }

    let thumb = info.as_ref().and_then(|i| i.thumbnail.clone());
    let preview = info.as_ref().and_then(|i| i.preview.clone());
    let title = info
        .as_ref()
        .and_then(|i| i.title.as_deref())
        .map(clean_title)
        .filter(|t| !t.is_empty());

    if let Some(entry) = html_entry {
        return ZipPayloadKind::Html {
            entry,
            interactive: has_lively,
            has_3d,
            title,
            thumb,
            preview,
        };
    }
    if let Some(entry) = mp4_entry {
        return ZipPayloadKind::PreviewVideo {
            entry,
            thumb,
            preview,
        };
    }
    ZipPayloadKind::Unsupported
}

fn classify_zip(
    path: &Path,
    id: &str,
    stem: &str,
    size_mb: f32,
    src: String,
    managed: bool,
) -> Option<WallpaperEntry> {
    let (fallback_name, _) = parse_title_and_resolution(stem);
    match inspect_zip_central_dir(path) {
        ZipPayloadKind::Html {
            entry,
            interactive,
            has_3d,
            title,
            thumb,
            preview,
        } => {
            let is_interactive = interactive || detect_web_interactivity(path);
            let est_ram = if has_3d { 150.0 } else { 85.0 };
            let tag = if has_3d {
                "WebGL 3D"
            } else if is_interactive {
                "Interactive"
            } else {
                "HTML/CSS"
            };
            Some(WallpaperEntry {
                id: id.into(),
                name: title.unwrap_or(fallback_name),
                kind: WallpaperKind::WebHelper,
                source: src,
                codec_label: format!("{tag} · ZIP · {size_mb:.1} MB"),
                resolution: if has_3d {
                    "WebGL 3D".into()
                } else {
                    "WebView2".into()
                },
                default_fps: 30,
                est_ram_mb: est_ram,
                favorite: false,
                accent_hex: "#FBBF24".into(),
                entry_file: Some(entry),
                thumb_file: thumb,
                preview_file: preview,
                managed,
                is_interactive,
            })
        }
        ZipPayloadKind::PreviewVideo {
            thumb, preview, ..
        } => Some(WallpaperEntry {
            id: id.into(),
            name: fallback_name,
            kind: WallpaperKind::Video,
            source: src,
            codec_label: format!("Preview MP4 · DXVA · {size_mb:.1} MB"),
            resolution: "Archive".into(),
            default_fps: 30,
            est_ram_mb: 22.0,
            favorite: false,
            accent_hex: "#38BDF8".into(),
            entry_file: None,
            thumb_file: thumb,
            preview_file: preview,
            managed,
            is_interactive: false,
        }),
        ZipPayloadKind::Unsupported => None,
    }
}

/// Resolves a `WallpaperKind::WebHelper` source into `(folder_dir, entry_filename)`.
/// Supports `LivelyInfo.json` custom `FileName` (e.g., `jellyfish.html`), directories, loose `.html`, and `.zip`.
pub fn resolve_web_wallpaper(source: &str, id: &str) -> Result<(PathBuf, String), String> {
    let path = Path::new(source);
    if path.is_dir() {
        let info = read_lively_info_dir(path);
        let entry = info
            .and_then(|i| i.file_name)
            .map(|f| f.trim().trim_start_matches('/').to_string())
            .filter(|f| !f.is_empty() && path.join(f).is_file())
            .or_else(|| {
                if path.join("index.html").is_file() {
                    Some("index.html".into())
                } else if path.join("index.htm").is_file() {
                    Some("index.htm".into())
                } else {
                    None
                }
            })
            .ok_or_else(|| "No entry HTML found in wallpaper directory".to_string())?;
        return Ok((path.to_path_buf(), entry));
    }

    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();

    if HTML_EXTS.contains(&ext.as_str()) {
        let dir = path
            .parent()
            .ok_or_else(|| "HTML file has no parent directory".to_string())?;
        let file = path
            .file_name()
            .ok_or_else(|| "Invalid HTML filename".to_string())?
            .to_string_lossy()
            .into_owned();
        return Ok((dir.to_path_buf(), file));
    }

    if ext == "zip" {
        let cache_root = web_cache_dir().join(id);
        let ready = cache_root.join(".ready");
        if ready.is_file() {
            if let Ok(entry_rel) = fs::read_to_string(&ready) {
                let entry_rel = entry_rel.trim();
                let full_entry = cache_root.join(entry_rel);
                if full_entry.is_file() {
                    let dir = full_entry.parent().unwrap_or(&cache_root).to_path_buf();
                    let name = full_entry
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned();
                    return Ok((dir, name));
                }
            }
        }

        let ZipPayloadKind::Html { entry, .. } = inspect_zip_central_dir(path) else {
            return Err("ZIP does not contain an HTML web wallpaper".into());
        };

        extract_zip_to_dir(path, &cache_root)?;

        let entry_fs = entry.replace('/', std::path::MAIN_SEPARATOR_STR);
        let full_entry = cache_root.join(&entry_fs);
        if !full_entry.is_file() {
            return Err(format!("Extracted archive missing entry: {entry}"));
        }
        let _ = fs::write(&ready, &entry_fs);

        let dir = full_entry.parent().unwrap_or(&cache_root).to_path_buf();
        let name = full_entry
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        return Ok((dir, name));
    }

    Err(format!("Unsupported web wallpaper source: {source}"))
}

/// Safely extracts a `.zip` archive into `dest_dir` with zip-slip protection.
pub fn extract_zip_to_dir(zip_path: &Path, dest_dir: &Path) -> Result<(), String> {
    let _ = fs::remove_dir_all(dest_dir);
    fs::create_dir_all(dest_dir).map_err(|e| format!("Create dir failed: {e}"))?;

    let file = File::open(zip_path).map_err(|e| format!("Open ZIP failed: {e}"))?;
    let mut archive = ZipArchive::new(file).map_err(|e| format!("Read ZIP failed: {e}"))?;

    for i in 0..archive.len() {
        let mut item = archive
            .by_index(i)
            .map_err(|e| format!("ZIP entry error: {e}"))?;
        let Some(rel) = safe_zip_relpath(item.name()) else {
            continue;
        };
        let out_path = dest_dir.join(rel);
        if item.is_dir() {
            fs::create_dir_all(&out_path).map_err(|e| format!("mkdir failed: {e}"))?;
        } else {
            if let Some(parent) = out_path.parent() {
                fs::create_dir_all(parent).map_err(|e| format!("mkdir failed: {e}"))?;
            }
            let mut out =
                File::create(&out_path).map_err(|e| format!("create file failed: {e}"))?;
            io::copy(&mut item, &mut out).map_err(|e| format!("extract failed: {e}"))?;
        }
    }
    Ok(())
}

/// Loads customizable properties for a web wallpaper from:
/// 1. Lively Wallpaper `LivelyProperties.json`,
/// 2. Sucrose Wallpaper Engine `SucroseProperties.json`,
/// 3. Wallpaper Engine `project.json` (`general.properties`), or
/// 4. DesktopHut WebGL `wallpaper.js` (+ optional `engine.js` common Lens/Clock/Quality controls)
/// from a folder or ZIP archive without full extraction!
pub fn load_lively_properties(
    source: &str,
    overrides: &HashMap<String, PropValue>,
) -> Vec<LivelyPropDef> {
    let path = Path::new(source);
    if let Some(raw) = read_named_json_from_source(path, "livelyproperties.json") {
        let props = parse_lively_properties_json_with_source(&raw, Some(path), overrides);
        if !props.is_empty() {
            return props;
        }
    }
    if let Some(raw) = read_named_json_from_source(path, "sucroseproperties.json") {
        let unwrapped = {
            let clean = sanitize_relaxed_json(&raw);
            serde_json::from_str::<serde_json::Value>(&clean)
                .ok()
                .and_then(|v| {
                    v.get("PropertyList")
                        .or_else(|| v.get("propertyList"))
                        .and_then(|pl| serde_json::to_string(pl).ok())
                })
                .unwrap_or(raw)
        };
        let props = parse_lively_properties_json_with_source(&unwrapped, Some(path), overrides);
        if !props.is_empty() {
            return props;
        }
    }
    if let Some(raw) = read_named_json_from_source(path, "project.json") {
        let props = parse_wallpaper_engine_project_props(&raw, Some(path), overrides);
        if !props.is_empty() {
            return props;
        }
    }
    if let Some(wp_js) = read_named_json_from_source(path, "wallpaper.js") {
        let eng_js = read_named_json_from_source(path, "engine.js");
        let props = parse_desktophut_js_props(&wp_js, eng_js.as_deref(), overrides);
        if !props.is_empty() {
            return props;
        }
    }
    Vec::new()
}

/// Extracts a balanced delimited block (`{...}` or `[...]`) starting at the first `open`
/// character after `marker` (skipping single/double-quoted JS string literals).
fn extract_balanced_after(src: &str, marker_pos: usize, open: char, close: char) -> Option<&str> {
    let bytes = src.as_bytes();
    let mut start = None;
    let mut i = marker_pos;
    while i < bytes.len() {
        if bytes[i] == open as u8 {
            start = Some(i);
            break;
        }
        i += 1;
    }
    let start = start?;
    let mut depth = 0i32;
    let mut quote: Option<u8> = None;
    let mut escaped = false;
    let mut j = start;
    while j < bytes.len() {
        let b = bytes[j];
        if let Some(q) = quote {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == q {
                quote = None;
            }
            j += 1;
            continue;
        }
        if b == b'\'' || b == b'"' {
            quote = Some(b);
            j += 1;
            continue;
        }
        // Skip JS line comments // ...
        if b == b'/' && j + 1 < bytes.len() && bytes[j + 1] == b'/' {
            while j < bytes.len() && bytes[j] != b'\n' {
                j += 1;
            }
            continue;
        }
        // Skip JS block comments /* ... */
        if b == b'/' && j + 1 < bytes.len() && bytes[j + 1] == b'*' {
            j += 2;
            while j + 1 < bytes.len() && !(bytes[j] == b'*' && bytes[j + 1] == b'/') {
                j += 1;
            }
            j = (j + 2).min(bytes.len());
            continue;
        }
        if b == open as u8 {
            depth += 1;
        } else if b == close as u8 {
            depth -= 1;
            if depth == 0 {
                return src.get(start..=j);
            }
        }
        j += 1;
    }
    None
}

/// Converts a JS object/array literal snippet (single-quoted strings, unquoted keys,
/// trailing commas) into strict JSON suitable for `serde_json`.
fn js_literal_to_json(js: &str) -> String {
    let bytes = js.as_bytes();
    let mut out = String::with_capacity(js.len() + 32);
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        // Line comment
        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        // Block comment
        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
            continue;
        }
        // Single-quoted JS string -> double-quoted JSON string
        if b == b'\'' {
            out.push('"');
            i += 1;
            while i < bytes.len() {
                let c = bytes[i];
                if c == b'\\' && i + 1 < bytes.len() {
                    let next = bytes[i + 1];
                    if next == b'\'' {
                        out.push('\'');
                    } else {
                        out.push('\\');
                        out.push(next as char);
                    }
                    i += 2;
                    continue;
                }
                if c == b'"' {
                    out.push_str("\\\"");
                    i += 1;
                    continue;
                }
                if c == b'\'' {
                    i += 1;
                    break;
                }
                let ch = js[i..].chars().next().unwrap_or(' ');
                out.push(ch);
                i += ch.len_utf8();
            }
            out.push('"');
            continue;
        }
        // Double-quoted JSON string: copy verbatim
        if b == b'"' {
            out.push('"');
            i += 1;
            while i < bytes.len() {
                let c = bytes[i];
                if c == b'\\' && i + 1 < bytes.len() {
                    let ch = js[i + 1..].chars().next().unwrap_or(' ');
                    out.push('\\');
                    out.push(ch);
                    i += 1 + ch.len_utf8();
                    continue;
                }
                out.push(c as char);
                i += 1;
                if c == b'"' {
                    break;
                }
            }
            continue;
        }
        // Unquoted object key identifier immediately followed by ':'
        if b.is_ascii_alphabetic() || b == b'_' || b == b'$' {
            let prev = out.bytes().rev().find(|c| !c.is_ascii_whitespace());
            let start = i;
            while i < bytes.len()
                && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b'$')
            {
                i += 1;
            }
            let ident = &js[start..i];
            let mut k = i;
            while k < bytes.len() && bytes[k].is_ascii_whitespace() {
                k += 1;
            }
            let is_key = matches!(prev, Some(b'{') | Some(b','))
                && k < bytes.len()
                && bytes[k] == b':';
            if is_key {
                out.push('"');
                out.push_str(ident);
                out.push('"');
            } else {
                out.push_str(ident);
            }
            continue;
        }
        let ch = js[i..].chars().next().unwrap_or(' ');
        out.push(ch);
        i += ch.len_utf8();
    }
    sanitize_relaxed_json(&out)
}

/// Parses DesktopHut WebGL `wallpaper.js` (`MOODS`, `defaults`, `ui`) + optional `engine.js`
/// common controls (`Lens`, `Clock`, `Audio & Quality`) into `LivelyPropDef`.
pub fn parse_desktophut_js_props(
    wallpaper_js: &str,
    engine_js: Option<&str>,
    overrides: &HashMap<String, PropValue>,
) -> Vec<LivelyPropDef> {
    if !wallpaper_js.contains("Wallpaper(") {
        return Vec::new();
    }

    // 1. Parse ordered MOODS: { key: { name: "Label", ... }, ... }
    let mut moods: Vec<(String, String)> = Vec::new();
    if let Some(mpos) = wallpaper_js.find("MOODS") {
        if let Some(block) = extract_balanced_after(wallpaper_js, mpos, '{', '}') {
            let json_str = js_literal_to_json(block);
            if let Ok(serde_json::Value::Object(map)) =
                serde_json::from_str::<serde_json::Value>(&json_str)
            {
                for (k, v) in map {
                    let name = v
                        .get("name")
                        .and_then(|n| n.as_str())
                        .unwrap_or(&k)
                        .to_string();
                    moods.push((k, name));
                }
            }
        }
    }

    // 2. Seed defaults with DesktopHut engine.js COMMON defaults, then overlay wallpaper.js defaults
    let mut defaults: HashMap<String, serde_json::Value> = HashMap::new();
    for (k, v) in [
        ("vignette", serde_json::json!(0.55)),
        ("grain", serde_json::json!(0.3)),
        ("clock", serde_json::json!(true)),
        ("clockPos", serde_json::json!("top")),
        ("h24", serde_json::json!(true)),
        ("seconds", serde_json::json!(false)),
        ("date", serde_json::json!(true)),
        ("clockSize", serde_json::json!(1.0)),
        ("glass", serde_json::json!("clear")),
        ("refract", serde_json::json!(1.0)),
        ("music", serde_json::json!(true)),
        ("quality", serde_json::json!("auto")),
        ("fps", serde_json::json!(60)),
    ] {
        defaults.insert(k.into(), v);
    }
    if let Some(wp_call) = wallpaper_js.find("Wallpaper(") {
        if let Some(d_rel) = wallpaper_js[wp_call..].find("defaults:") {
            if let Some(block) = extract_balanced_after(wallpaper_js, wp_call + d_rel + 9, '{', '}') {
                let json_str = js_literal_to_json(block);
                if let Ok(serde_json::Value::Object(map)) =
                    serde_json::from_str::<serde_json::Value>(&json_str)
                {
                    for (k, v) in map {
                        defaults.insert(k, v);
                    }
                }
            }
        }
    }

    let mut out = Vec::new();
    let mut seen_keys: HashSet<String> = HashSet::new();

    let push_section_label = |out: &mut Vec<LivelyPropDef>, title: &str| {
        if title.trim().is_empty() {
            return;
        }
        out.push(LivelyPropDef {
            key: format!("__sec_{}", title.to_ascii_lowercase().replace(' ', "_")),
            label: title.to_string(),
            kind: LivelyPropKind::Label,
            value: PropValue::String(String::new()),
            min: 0.0,
            max: 0.0,
            step: 0.0,
            options: Vec::new(),
            option_values: Vec::new(),
            folder: String::new(),
        });
    };

    // 3. Parse `ui: [ ... ]` handling spread `...[ ... ]` and `Object.entries(MOODS).map(...)`
    if let Some(wp_call) = wallpaper_js.find("Wallpaper(") {
        if let Some(u_rel) = wallpaper_js[wp_call..].find("ui:") {
            if let Some(ui_block) = extract_balanced_after(wallpaper_js, wp_call + u_rel + 3, '[', ']') {
                // Replace `Object.entries(MOODS).map(...)` with an inline JSON array of [key, name]
                let moods_arr_json = serde_json::to_string(
                    &moods
                        .iter()
                        .map(|(k, n)| serde_json::json!([k, n]))
                        .collect::<Vec<_>>(),
                )
                .unwrap_or_else(|_| "[]".into());
                let mut norm = String::with_capacity(ui_block.len() + moods_arr_json.len());
                let mut rest = ui_block;
                while let Some(pos) = rest.find("Object.entries(MOODS)") {
                    norm.push_str(&rest[..pos]);
                    let after = &rest[pos..];
                    // Consume through `.map(([k, m]) => [k, m.name])`
                    let consumed = if let Some(arrow) = after.find("=>") {
                        let tail = &after[arrow + 2..];
                        if let Some(br) = extract_balanced_after(tail, 0, '[', ']') {
                            let br_end = br.as_ptr() as usize - after.as_ptr() as usize + br.len();
                            let after_br = &after[br_end..];
                            if let Some(rp) = after_br.find(')') {
                                br_end + rp + 1
                            } else {
                                br_end
                            }
                        } else {
                            after.find(')').map(|p| p + 1).unwrap_or(after.len())
                        }
                    } else {
                        "Object.entries(MOODS)".len()
                    };
                    norm.push_str(&moods_arr_json);
                    rest = &after[consumed..];
                }
                norm.push_str(rest);

                // Extract each section `['Title', [ ... ]]` cleanly by scanning `...[`.
                let cleaned_spread = norm.replace("...[", ",");
                // Removing `...[` requires also balancing the matching closing `]` at the end:
                let mut balanced = String::with_capacity(cleaned_spread.len());
                if norm.contains("...[") {
                    let bytes = norm.as_bytes();
                    let mut depth = 0i32;
                    let mut spread_depths: Vec<i32> = Vec::new();
                    let mut quote: Option<u8> = None;
                    let mut escaped = false;
                    let mut i = 0;
                    while i < bytes.len() {
                        let b = bytes[i];
                        if let Some(q) = quote {
                            balanced.push(b as char);
                            if escaped {
                                escaped = false;
                            } else if b == b'\\' {
                                escaped = true;
                            } else if b == q {
                                quote = None;
                            }
                            i += 1;
                            continue;
                        }
                        if b == b'\'' || b == b'"' {
                            quote = Some(b);
                            balanced.push(b as char);
                            i += 1;
                            continue;
                        }
                        if b == b'.' && bytes[i..].starts_with(b"...[") {
                            spread_depths.push(depth + 1);
                            depth += 1;
                            i += 4;
                            continue;
                        }
                        if b == b'[' {
                            depth += 1;
                            balanced.push('[');
                            i += 1;
                            continue;
                        }
                        if b == b']' {
                            if spread_depths.last() == Some(&depth) {
                                spread_depths.pop();
                                depth -= 1;
                                i += 1;
                                continue;
                            }
                            depth -= 1;
                            balanced.push(']');
                            i += 1;
                            continue;
                        }
                        let ch = norm[i..].chars().next().unwrap_or(' ');
                        balanced.push(ch);
                        i += ch.len_utf8();
                    }
                } else {
                    balanced = norm;
                }

                let json_str = js_literal_to_json(&balanced);
                if let Ok(serde_json::Value::Array(sections)) =
                    serde_json::from_str::<serde_json::Value>(&json_str)
                {
                    for sec in sections {
                        let Some(sec_arr) = sec.as_array() else { continue };
                        if sec_arr.len() < 2 { continue }
                        let Some(sec_title) = sec_arr[0].as_str() else { continue };
                        let Some(rows) = sec_arr[1].as_array() else { continue };
                        let mut sec_header_added = false;
                        for row in rows {
                            let Some(r) = row.as_array() else { continue };
                            if r.len() < 3 { continue }
                            let Some(key) = r[0].as_str() else { continue };
                            let Some(rtype) = r[1].as_str() else { continue };
                            let Some(label) = r[2].as_str() else { continue };
                            if !seen_keys.insert(key.to_string()) {
                                continue;
                            }
                            if !sec_header_added {
                                push_section_label(&mut out, sec_title);
                                sec_header_added = true;
                            }
                            match rtype {
                                "range" => {
                                    let min = r.get(3).and_then(|v| v.as_f64()).unwrap_or(0.0);
                                    let max = r.get(4).and_then(|v| v.as_f64()).unwrap_or(2.0);
                                    let def = defaults
                                        .get(key)
                                        .and_then(|v| v.as_f64())
                                        .unwrap_or(1.0)
                                        .clamp(min, max);
                                    let value = overrides
                                        .get(key)
                                        .cloned()
                                        .unwrap_or(PropValue::Number(def));
                                    out.push(LivelyPropDef {
                                        key: key.into(),
                                        label: label.into(),
                                        kind: LivelyPropKind::Slider,
                                        value,
                                        min,
                                        max,
                                        step: 0.05,
                                        options: Vec::new(),
                                        option_values: Vec::new(),
                                        folder: String::new(),
                                    });
                                }
                                "toggle" => {
                                    let def = defaults
                                        .get(key)
                                        .and_then(|v| v.as_bool())
                                        .unwrap_or(false);
                                    let value = overrides
                                        .get(key)
                                        .cloned()
                                        .unwrap_or(PropValue::Bool(def));
                                    out.push(LivelyPropDef {
                                        key: key.into(),
                                        label: label.into(),
                                        kind: LivelyPropKind::Checkbox,
                                        value,
                                        min: 0.0,
                                        max: 1.0,
                                        step: 1.0,
                                        options: Vec::new(),
                                        option_values: Vec::new(),
                                        folder: String::new(),
                                    });
                                }
                                "seg" => {
                                    let mut options = Vec::new();
                                    let mut option_values = Vec::new();
                                    if let Some(pairs) = r.get(3).and_then(|v| v.as_array()) {
                                        for pair in pairs {
                                            if let Some(pa) = pair.as_array() {
                                                if pa.len() >= 2 {
                                                    let val_s = match &pa[0] {
                                                        serde_json::Value::String(s) => s.clone(),
                                                        other => other.to_string(),
                                                    };
                                                    let lbl_s = pa[1]
                                                        .as_str()
                                                        .unwrap_or(&val_s)
                                                        .to_string();
                                                    option_values.push(val_s);
                                                    options.push(lbl_s);
                                                }
                                            }
                                        }
                                    }
                                    if options.is_empty() && key == "mood" {
                                        for (k, n) in &moods {
                                            option_values.push(k.clone());
                                            options.push(n.clone());
                                        }
                                    }
                                    let def_val = defaults
                                        .get(key)
                                        .map(|v| match v {
                                            serde_json::Value::String(s) => s.clone(),
                                            other => other.to_string(),
                                        })
                                        .or_else(|| option_values.first().cloned())
                                        .unwrap_or_default();
                                    let value = overrides
                                        .get(key)
                                        .cloned()
                                        .unwrap_or(PropValue::String(def_val));
                                    out.push(LivelyPropDef {
                                        key: key.into(),
                                        label: label.into(),
                                        kind: LivelyPropKind::Dropdown,
                                        value,
                                        min: 0.0,
                                        max: options.len().saturating_sub(1) as f64,
                                        step: 1.0,
                                        options,
                                        option_values,
                                        folder: String::new(),
                                    });
                                }
                                _ => {}
                            }
                        }
                    }
                }
            }
        }
    }

    // 4. Append standard DesktopHut engine.js controls (Lens, Clock, Audio & Quality)
    if let Some(eng) = engine_js {
        if eng.contains("vignette") && eng.contains("clockPos") {
            let add_slider = |out: &mut Vec<LivelyPropDef>,
                              seen: &mut HashSet<String>,
                              key: &str,
                              label: &str,
                              min: f64,
                              max: f64| {
                if !seen.insert(key.into()) {
                    return;
                }
                let def = defaults.get(key).and_then(|v| v.as_f64()).unwrap_or(min);
                let value = overrides.get(key).cloned().unwrap_or(PropValue::Number(def));
                out.push(LivelyPropDef {
                    key: key.into(),
                    label: label.into(),
                    kind: LivelyPropKind::Slider,
                    value,
                    min,
                    max,
                    step: 0.05,
                    options: Vec::new(),
                    option_values: Vec::new(),
                    folder: String::new(),
                });
            };
            let add_toggle = |out: &mut Vec<LivelyPropDef>,
                              seen: &mut HashSet<String>,
                              key: &str,
                              label: &str| {
                if !seen.insert(key.into()) {
                    return;
                }
                let def = defaults.get(key).and_then(|v| v.as_bool()).unwrap_or(false);
                let value = overrides.get(key).cloned().unwrap_or(PropValue::Bool(def));
                out.push(LivelyPropDef {
                    key: key.into(),
                    label: label.into(),
                    kind: LivelyPropKind::Checkbox,
                    value,
                    min: 0.0,
                    max: 1.0,
                    step: 1.0,
                    options: Vec::new(),
                    option_values: Vec::new(),
                    folder: String::new(),
                });
            };
            let add_seg = |out: &mut Vec<LivelyPropDef>,
                           seen: &mut HashSet<String>,
                           key: &str,
                           label: &str,
                           pairs: &[(&str, &str)]| {
                if !seen.insert(key.into()) {
                    return;
                }
                let option_values: Vec<String> = pairs.iter().map(|(v, _)| (*v).into()).collect();
                let options: Vec<String> = pairs.iter().map(|(_, l)| (*l).into()).collect();
                let def = defaults
                    .get(key)
                    .map(|v| match v {
                        serde_json::Value::String(s) => s.clone(),
                        other => other.to_string(),
                    })
                    .or_else(|| option_values.first().cloned())
                    .unwrap_or_default();
                let value = overrides.get(key).cloned().unwrap_or(PropValue::String(def));
                out.push(LivelyPropDef {
                    key: key.into(),
                    label: label.into(),
                    kind: LivelyPropKind::Dropdown,
                    value,
                    min: 0.0,
                    max: options.len().saturating_sub(1) as f64,
                    step: 1.0,
                    options,
                    option_values,
                    folder: String::new(),
                });
            };

            push_section_label(&mut out, "Lens");
            add_slider(&mut out, &mut seen_keys, "vignette", "Vignette", 0.0, 1.0);
            add_slider(&mut out, &mut seen_keys, "grain", "Film grain", 0.0, 1.0);

            push_section_label(&mut out, "Clock");
            add_toggle(&mut out, &mut seen_keys, "clock", "Show clock");
            add_seg(
                &mut out,
                &mut seen_keys,
                "glass",
                "Glass",
                &[("clear", "Clear"), ("frosted", "Frosted"), ("tinted", "Tinted")],
            );
            add_seg(
                &mut out,
                &mut seen_keys,
                "clockPos",
                "Position",
                &[
                    ("top", "Top"),
                    ("topleft", "Top left"),
                    ("center", "Center"),
                    ("left", "Bottom left"),
                    ("right", "Bottom right"),
                ],
            );
            add_slider(&mut out, &mut seen_keys, "clockSize", "Size", 0.3, 1.5);
            add_slider(&mut out, &mut seen_keys, "refract", "Refraction", 0.0, 2.0);
            add_toggle(&mut out, &mut seen_keys, "h24", "24-hour time");
            add_toggle(&mut out, &mut seen_keys, "seconds", "Seconds");
            add_toggle(&mut out, &mut seen_keys, "date", "Date");

            push_section_label(&mut out, "Audio & Quality");
            add_seg(
                &mut out,
                &mut seen_keys,
                "quality",
                "Quality",
                &[
                    ("auto", "Auto"),
                    ("low", "Low"),
                    ("medium", "Medium"),
                    ("high", "High"),
                ],
            );
            add_toggle(&mut out, &mut seen_keys, "music", "React to music");
        }
    }

    out
}

fn read_named_json_from_source(path: &Path, filename_lower: &str) -> Option<String> {
    if path.is_dir() {
        if let Ok(rd) = fs::read_dir(path) {
            for e in rd.flatten() {
                if e.file_name()
                    .to_str()
                    .map(|n| n.eq_ignore_ascii_case(filename_lower))
                    .unwrap_or(false)
                {
                    if let Ok(s) = fs::read_to_string(e.path()) {
                        return Some(s);
                    }
                }
            }
        }
        return None;
    }
    if path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.eq_ignore_ascii_case("zip"))
        .unwrap_or(false)
    {
        let file = File::open(path).ok()?;
        let mut archive = ZipArchive::new(file).ok()?;
        let suffix = format!("/{filename_lower}");
        let mut target = None;
        for name in archive.file_names() {
            let low = name.replace('\\', "/").to_ascii_lowercase();
            if low == filename_lower || low.ends_with(&suffix) {
                target = Some(name.to_string());
                break;
            }
        }
        let target = target?;
        let mut item = archive.by_name(&target).ok()?;
        let mut s = String::new();
        item.read_to_string(&mut s).ok()?;
        return Some(s);
    }
    path.parent()
        .and_then(|p| read_named_json_from_source(p, filename_lower))
}

/// Converts Wallpaper Engine `"r g b"` (`0.0..=1.0` space-separated floats) to `#RRGGBB`.
pub fn we_color_to_hex(raw: &str) -> String {
    let t = raw.trim();
    if t.starts_with('#') && (t.len() == 7 || t.len() == 4) {
        return t.to_string();
    }
    let nums: Vec<f32> = t
        .split_whitespace()
        .filter_map(|p| p.parse::<f32>().ok())
        .collect();
    if nums.len() >= 3 {
        let r = (nums[0].clamp(0.0, 1.0) * 255.0).round() as u8;
        let g = (nums[1].clamp(0.0, 1.0) * 255.0).round() as u8;
        let b = (nums[2].clamp(0.0, 1.0) * 255.0).round() as u8;
        return format!("#{r:02X}{g:02X}{b:02X}");
    }
    "#38BDF8".to_string()
}

/// Parses Wallpaper Engine `project.json` -> `general.properties` schema cleanly into `LivelyPropDef`.
pub fn parse_wallpaper_engine_project_props(
    raw: &str,
    source: Option<&Path>,
    overrides: &HashMap<String, PropValue>,
) -> Vec<LivelyPropDef> {
    let cleaned = sanitize_relaxed_json(raw);
    let Ok(root) = serde_json::from_str::<serde_json::Value>(&cleaned) else {
        return Vec::new();
    };
    let Some(props_map) = root
        .get("general")
        .and_then(|g| g.get("properties"))
        .and_then(|p| p.as_object())
    else {
        return Vec::new();
    };

    let mut ordered: Vec<(i64, usize, String, &serde_json::Map<String, serde_json::Value>)> =
        Vec::new();
    for (idx, (k, v)) in props_map.iter().enumerate() {
        let Some(obj) = v.as_object() else { continue };
        let order = obj.get("order").and_then(|o| o.as_i64()).unwrap_or(1000 + idx as i64);
        ordered.push((order, idx, k.clone(), obj));
    }
    ordered.sort_by_key(|(ord, idx, _, _)| (*ord, *idx));

    let mut out = Vec::new();
    for (_, _, key, obj) in ordered {
        if key.eq_ignore_ascii_case("schemecolor") && obj.get("text").and_then(|v| v.as_str()) == Some("ui_browse_properties_scheme_color") {
            // Friendly label for standard WE scheme color
        }
        let ptype = obj
            .get("type")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let raw_label = obj.get("text").and_then(|v| v.as_str()).unwrap_or(&key);
        let label = if raw_label == "ui_browse_properties_scheme_color" {
            "Scheme Color".to_string()
        } else {
            // Strip simple HTML tags some WE creators put in `text` (e.g. `<b>Header</b>`)
            strip_simple_html_tags(raw_label)
        };
        if label.trim().is_empty() {
            continue;
        }

        match ptype.as_str() {
            "bool" | "checkbox" => {
                let def_v = obj.get("value").and_then(|v| v.as_bool()).unwrap_or(false);
                let value = overrides.get(&key).cloned().unwrap_or(PropValue::Bool(def_v));
                out.push(LivelyPropDef {
                    key,
                    label,
                    kind: LivelyPropKind::Checkbox,
                    value,
                    min: 0.0,
                    max: 1.0,
                    step: 1.0,
                    options: Vec::new(),
                    option_values: Vec::new(),
                    folder: String::new(),
                });
            }
            "slider" => {
                let min = obj.get("min").and_then(|v| v.as_f64()).unwrap_or(0.0);
                let max = obj.get("max").and_then(|v| v.as_f64()).unwrap_or(100.0);
                let step = obj
                    .get("step")
                    .and_then(|v| v.as_f64())
                    .or_else(|| {
                        obj.get("precision").and_then(|p| p.as_u64()).map(|prec| {
                            if prec == 0 {
                                1.0
                            } else {
                                10f64.powi(-(prec as i32))
                            }
                        })
                    })
                    .unwrap_or(1.0);
                let def_v = obj.get("value").and_then(|v| v.as_f64()).unwrap_or(min);
                let value = overrides
                    .get(&key)
                    .cloned()
                    .unwrap_or(PropValue::Number(def_v));
                out.push(LivelyPropDef {
                    key,
                    label,
                    kind: LivelyPropKind::Slider,
                    value,
                    min,
                    max,
                    step,
                    options: Vec::new(),
                    option_values: Vec::new(),
                    folder: String::new(),
                });
            }
            "color" => {
                let raw_col = obj
                    .get("value")
                    .and_then(|v| v.as_str())
                    .unwrap_or("0.22 0.74 0.97");
                let def_hex = we_color_to_hex(raw_col);
                let value = match overrides.get(&key) {
                    Some(PropValue::String(s)) => PropValue::String(we_color_to_hex(s)),
                    Some(other) => other.clone(),
                    None => PropValue::String(def_hex),
                };
                out.push(LivelyPropDef {
                    key,
                    label,
                    kind: LivelyPropKind::Color,
                    value,
                    min: 0.0,
                    max: 0.0,
                    step: 0.0,
                    options: Vec::new(),
                    option_values: Vec::new(),
                    folder: String::new(),
                });
            }
            "combo" => {
                let mut options = Vec::new();
                let mut option_values = Vec::new();
                let mut raw_vals: Vec<serde_json::Value> = Vec::new();
                if let Some(arr) = obj.get("options").and_then(|v| v.as_array()) {
                    for opt in arr {
                        if let Some(lbl) = opt.get("label").and_then(|l| l.as_str()) {
                            let rv = opt.get("value").cloned().unwrap_or(serde_json::Value::Null);
                            let val_s = match &rv {
                                serde_json::Value::String(s) => s.clone(),
                                serde_json::Value::Number(n) => n.to_string(),
                                serde_json::Value::Bool(b) => b.to_string(),
                                _ => lbl.to_string(),
                            };
                            options.push(lbl.to_string());
                            option_values.push(val_s);
                            raw_vals.push(rv);
                        }
                    }
                }
                let def_idx = if let Some(v) = obj.get("value") {
                    raw_vals.iter().position(|rv| rv == v).unwrap_or(0)
                } else {
                    0
                };
                let def_val = option_values
                    .get(def_idx)
                    .cloned()
                    .map(PropValue::String)
                    .unwrap_or(PropValue::Number(def_idx as f64));
                let value = overrides.get(&key).cloned().unwrap_or(def_val);
                out.push(LivelyPropDef {
                    key,
                    label,
                    kind: LivelyPropKind::Dropdown,
                    value,
                    min: 0.0,
                    max: options.len().saturating_sub(1) as f64,
                    step: 1.0,
                    options,
                    option_values,
                    folder: String::new(),
                });
            }
            "textinput" | "textbox" => {
                let def_v = obj
                    .get("value")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let value = overrides
                    .get(&key)
                    .cloned()
                    .unwrap_or(PropValue::String(def_v));
                out.push(LivelyPropDef {
                    key,
                    label,
                    kind: LivelyPropKind::TextInput,
                    value,
                    min: 0.0,
                    max: 0.0,
                    step: 0.0,
                    options: Vec::new(),
                    option_values: Vec::new(),
                    folder: String::new(),
                });
            }
            "text" | "title" => {
                out.push(LivelyPropDef {
                    key,
                    label,
                    kind: LivelyPropKind::Label,
                    value: PropValue::String(String::new()),
                    min: 0.0,
                    max: 0.0,
                    step: 0.0,
                    options: Vec::new(),
                    option_values: Vec::new(),
                    folder: String::new(),
                });
            }
            "file" | "directory" => {
                let folder = obj
                    .get("folder")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let options = list_folder_dropdown_files(source, &folder);
                let def_v = obj
                    .get("value")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let value = overrides
                    .get(&key)
                    .cloned()
                    .unwrap_or(PropValue::String(def_v));
                out.push(LivelyPropDef {
                    key,
                    label,
                    kind: if options.is_empty() {
                        LivelyPropKind::TextInput
                    } else {
                        LivelyPropKind::FolderDropdown
                    },
                    value,
                    min: 0.0,
                    max: options.len().saturating_sub(1) as f64,
                    step: 1.0,
                    options,
                    option_values: Vec::new(),
                    folder,
                });
            }
            _ => {}
        }
    }
    out
}

fn strip_simple_html_tags(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    out.trim().to_string()
}

/// Copies any original/CC0 bundled starter wallpapers shipped alongside the app into the Managed
/// Library on first launch (only when not already present), giving new users an instant offline showcase.
pub fn seed_bundled_wallpapers_if_needed() -> usize {
    let marker = crate::app_data_dir().join(".bundled_seeded_v1");
    if marker.is_file() {
        return 0;
    }
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("bundled-wallpapers"));
            candidates.push(dir.join("assets").join("bundled-wallpapers"));
            if let Some(p1) = dir.parent().and_then(|p| p.parent()) {
                candidates.push(p1.join("assets").join("bundled-wallpapers"));
            }
        }
    }
    candidates.push(PathBuf::from("assets").join("bundled-wallpapers"));

    let Some(src_root) = candidates.into_iter().find(|p| p.is_dir()) else {
        return 0;
    };

    let lib = library_dir();
    if fs::create_dir_all(&lib).is_err() {
        return 0;
    }

    // Collect existing directory names plus manifest IDs/names so renaming e.g.
    // `bundled-aurora-silk` -> `Aurora Silk` never triggers duplicate re-seeding.
    let mut existing_keys: HashSet<String> = HashSet::new();
    if let Ok(rd) = fs::read_dir(&lib) {
        for e in rd.flatten() {
            let p = e.path();
            if !p.is_dir() {
                continue;
            }
            if let Some(dn) = e.file_name().to_str() {
                existing_keys.insert(dn.to_ascii_lowercase());
            }
            if let Ok(raw) = fs::read_to_string(p.join("manifest.json")) {
                if let Ok(m) = serde_json::from_str::<ManagedWallpaperManifest>(&raw) {
                    existing_keys.insert(m.id.to_ascii_lowercase());
                    existing_keys.insert(m.name.to_ascii_lowercase());
                }
            }
            if let Some(info) = read_lively_info_dir(&p) {
                if let Some(t) = info.title {
                    existing_keys.insert(clean_title(&t).to_ascii_lowercase());
                }
            }
        }
    }

    let mut seeded = 0usize;
    if let Ok(rd) = fs::read_dir(&src_root) {
        for e in rd.flatten() {
            let sp = e.path();
            if !sp.is_dir() {
                continue;
            }
            let src_name = e.file_name().to_string_lossy().to_ascii_lowercase();
            let mut already_present = existing_keys.contains(&src_name);
            if !already_present {
                if let Ok(raw) = fs::read_to_string(sp.join("manifest.json")) {
                    if let Ok(m) = serde_json::from_str::<ManagedWallpaperManifest>(&raw) {
                        if existing_keys.contains(&m.id.to_ascii_lowercase())
                            || existing_keys.contains(&m.name.to_ascii_lowercase())
                        {
                            already_present = true;
                        }
                    }
                }
            }
            if already_present {
                continue;
            }
            let dst = lib.join(e.file_name());
            if dst.exists() {
                continue;
            }
            if copy_dir_simple(&sp, &dst).is_ok() {
                seeded += 1;
            }
        }
    }
    let _ = fs::create_dir_all(crate::app_data_dir());
    let _ = fs::write(marker, "1");
    seeded
}

fn copy_dir_simple(src: &Path, dst: &Path) -> io::Result<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)?.flatten() {
        let sp = entry.path();
        let dp = dst.join(entry.file_name());
        if sp.is_dir() {
            copy_dir_simple(&sp, &dp)?;
        } else if sp.is_file() {
            fs::copy(&sp, &dp)?;
        }
    }
    Ok(())
}

fn list_folder_dropdown_files(source: Option<&Path>, folder: &str) -> Vec<String> {
    let Some(path) = source else {
        return Vec::new();
    };
    let clean_folder = folder.trim().trim_matches(['/', '\\']);
    if clean_folder.is_empty() {
        return Vec::new();
    }

    let mut out = Vec::new();
    if path.is_dir() {
        let sub = path.join(clean_folder);
        if let Ok(rd) = fs::read_dir(&sub) {
            for e in rd.flatten() {
                if e.path().is_file() {
                    if let Some(name) = e.file_name().to_str() {
                        if !name.starts_with('.') {
                            out.push(name.to_string());
                        }
                    }
                }
            }
        }
    } else if path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.eq_ignore_ascii_case("zip"))
        .unwrap_or(false)
    {
        if let Ok(file) = File::open(path) {
            if let Ok(archive) = ZipArchive::new(file) {
                let prefix = format!("{}/", clean_folder.to_ascii_lowercase());
                for name in archive.file_names() {
                    let norm = name.replace('\\', "/");
                    let low = norm.to_ascii_lowercase();
                    if low.ends_with('/') {
                        continue;
                    }
                    if let Some(pos) = low.find(&prefix) {
                        let rest = &norm[pos + prefix.len()..];
                        if !rest.is_empty() && !rest.contains('/') {
                            out.push(rest.to_string());
                        }
                    }
                }
            }
        }
    } else if let Some(parent) = path.parent() {
        return list_folder_dropdown_files(Some(parent), clean_folder);
    }
    out.sort_by_key(|s| s.to_ascii_lowercase());
    out.dedup();
    out
}

pub fn normalize_folder_dropdown_value(folder: &str, raw_val: &str) -> String {
    let v = raw_val.trim().replace('\\', "/");
    let f = folder.trim().trim_matches(['/', '\\']);
    if f.is_empty() || v.is_empty() {
        return v;
    }
    let prefix = format!("{f}/");
    if v.to_ascii_lowercase().starts_with(&prefix.to_ascii_lowercase()) {
        v
    } else {
        format!("{f}/{}", v.trim_start_matches('/'))
    }
}

pub fn parse_lively_properties_json(
    raw: &str,
    overrides: &HashMap<String, PropValue>,
) -> Vec<LivelyPropDef> {
    parse_lively_properties_json_with_source(raw, None, overrides)
}

pub fn parse_lively_properties_json_with_source(
    raw: &str,
    source: Option<&Path>,
    overrides: &HashMap<String, PropValue>,
) -> Vec<LivelyPropDef> {
    let cleaned = sanitize_relaxed_json(raw);
    let Ok(serde_json::Value::Object(map)) = serde_json::from_str::<serde_json::Value>(&cleaned) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (key, val) in map {
        let Some(obj) = val.as_object() else {
            continue;
        };
        let ptype = obj
            .get("type")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let label = obj
            .get("text")
            .and_then(|v| v.as_str())
            .unwrap_or(&key)
            .to_string();

        match ptype.as_str() {
            "label" => {
                let text = obj
                    .get("value")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or(&label)
                    .to_string();
                out.push(LivelyPropDef {
                    key,
                    label: text,
                    kind: LivelyPropKind::Label,
                    value: PropValue::String(String::new()),
                    min: 0.0,
                    max: 0.0,
                    step: 0.0,
                    options: Vec::new(),
                    option_values: Vec::new(),
                    folder: String::new(),
                });
            }
            "slider" => {
                let min = obj.get("min").and_then(|v| v.as_f64()).unwrap_or(0.0);
                let max = obj.get("max").and_then(|v| v.as_f64()).unwrap_or(100.0);
                let step = obj.get("step").and_then(|v| v.as_f64()).unwrap_or(1.0);
                let def_v = obj.get("value").and_then(|v| v.as_f64()).unwrap_or(min);
                let value = overrides
                    .get(&key)
                    .cloned()
                    .unwrap_or(PropValue::Number(def_v));
                out.push(LivelyPropDef {
                    key,
                    label,
                    kind: LivelyPropKind::Slider,
                    value,
                    min,
                    max,
                    step,
                    options: Vec::new(),
                    option_values: Vec::new(),
                    folder: String::new(),
                });
            }
            "checkbox" => {
                let def_v = obj.get("value").and_then(|v| v.as_bool()).unwrap_or(false);
                let value = overrides
                    .get(&key)
                    .cloned()
                    .unwrap_or(PropValue::Bool(def_v));
                out.push(LivelyPropDef {
                    key,
                    label,
                    kind: LivelyPropKind::Checkbox,
                    value,
                    min: 0.0,
                    max: 1.0,
                    step: 1.0,
                    options: Vec::new(),
                    option_values: Vec::new(),
                    folder: String::new(),
                });
            }
            "dropdown" => {
                let options: Vec<String> = obj
                    .get("items")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|i| i.as_str().map(|s| s.to_string()))
                            .collect()
                    })
                    .unwrap_or_default();
                let def_v = obj.get("value").and_then(|v| v.as_f64()).unwrap_or(0.0);
                let value = overrides
                    .get(&key)
                    .cloned()
                    .unwrap_or(PropValue::Number(def_v));
                out.push(LivelyPropDef {
                    key,
                    label,
                    kind: LivelyPropKind::Dropdown,
                    value,
                    min: 0.0,
                    max: options.len().saturating_sub(1) as f64,
                    step: 1.0,
                    options,
                    option_values: Vec::new(),
                    folder: String::new(),
                });
            }
            "folderdropdown" => {
                let folder = obj
                    .get("folder")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .trim_matches(['/', '\\'])
                    .to_string();
                let mut options = list_folder_dropdown_files(source, &folder);
                let raw_def = obj
                    .get("value")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                let def_file = raw_def.rsplit(['/', '\\']).next().unwrap_or(&raw_def).to_string();
                if !def_file.is_empty() && !options.iter().any(|o| o.eq_ignore_ascii_case(&def_file)) {
                    options.insert(0, def_file.clone());
                }
                let fallback_file = if !def_file.is_empty() {
                    def_file
                } else {
                    options.first().cloned().unwrap_or_default()
                };
                let full_def = normalize_folder_dropdown_value(&folder, &fallback_file);
                let value = match overrides.get(&key) {
                    Some(PropValue::String(s)) => {
                        PropValue::String(normalize_folder_dropdown_value(&folder, s))
                    }
                    Some(other) => other.clone(),
                    None => PropValue::String(full_def),
                };
                out.push(LivelyPropDef {
                    key,
                    label,
                    kind: LivelyPropKind::FolderDropdown,
                    value,
                    min: 0.0,
                    max: options.len().saturating_sub(1) as f64,
                    step: 1.0,
                    options,
                    option_values: Vec::new(),
                    folder,
                });
            }
            "color" => {
                let def_v = obj
                    .get("value")
                    .and_then(|v| v.as_str())
                    .unwrap_or("#000000")
                    .to_string();
                let value = overrides
                    .get(&key)
                    .cloned()
                    .unwrap_or(PropValue::String(def_v));
                out.push(LivelyPropDef {
                    key,
                    label,
                    kind: LivelyPropKind::Color,
                    value,
                    min: 0.0,
                    max: 0.0,
                    step: 0.0,
                    options: Vec::new(),
                    option_values: Vec::new(),
                    folder: String::new(),
                });
            }
            "textinput" | "textbox" => {
                let def_v = obj
                    .get("value")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let value = overrides
                    .get(&key)
                    .cloned()
                    .unwrap_or(PropValue::String(def_v));
                out.push(LivelyPropDef {
                    key,
                    label,
                    kind: LivelyPropKind::TextInput,
                    value,
                    min: 0.0,
                    max: 0.0,
                    step: 0.0,
                    options: Vec::new(),
                    option_values: Vec::new(),
                    folder: String::new(),
                });
            }
            "button" => {
                let btn_val = obj
                    .get("value")
                    .and_then(|v| v.as_str())
                    .unwrap_or(&label)
                    .to_string();
                out.push(LivelyPropDef {
                    key,
                    label,
                    kind: LivelyPropKind::Button,
                    value: PropValue::String(btn_val),
                    min: 0.0,
                    max: 0.0,
                    step: 0.0,
                    options: Vec::new(),
                    option_values: Vec::new(),
                    folder: String::new(),
                });
            }
            _ => {}
        }
    }
    out
}

/// Builds a JSON string mapping every `LivelyProperties.json` key to its active value (default + overrides)
/// so `LivelyDreamsWebHelper.exe` can push it directly to `window.livelyPropertyListener(key, val)`.
/// Skips `Label` headers and `Button` triggers so they don't fire erroneously on page load!
pub fn build_effective_lively_props_json(
    source: &str,
    overrides: &HashMap<String, PropValue>,
) -> String {
    let props = load_lively_properties(source, overrides);
    let mut map = serde_json::Map::new();
    for p in props {
        if matches!(p.kind, LivelyPropKind::Label | LivelyPropKind::Button) {
            continue;
        }
        map.insert(p.key, p.value.to_json_value());
    }
    for (k, v) in overrides {
        map.insert(k.clone(), v.to_json_value());
    }
    serde_json::Value::Object(map).to_string()
}

/// Resolves a `WallpaperKind::Video` source into a local video file path.
pub fn resolve_video_wallpaper(source: &str, id: &str) -> Result<PathBuf, String> {
    let path = Path::new(source);
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();

    if VIDEO_EXTS.contains(&ext.as_str()) {
        if path.is_file() {
            return Ok(path.to_path_buf());
        }
        return Err(format!("Video file not found: {source}"));
    }

    if ext == "zip" {
        let out_dir = video_cache_dir();
        let cached = out_dir.join(format!("{id}.mp4"));
        if cached.is_file() {
            return Ok(cached);
        }
        let ZipPayloadKind::PreviewVideo { entry, .. } = inspect_zip_central_dir(path) else {
            return Err("ZIP contains no preview.mp4 video".into());
        };
        fs::create_dir_all(&out_dir).map_err(|e| format!("Create VideoCache failed: {e}"))?;
        let file = File::open(path).map_err(|e| format!("Open ZIP failed: {e}"))?;
        let mut archive = ZipArchive::new(file).map_err(|e| format!("Read ZIP failed: {e}"))?;
        let mut item = archive
            .by_name(&entry)
            .map_err(|e| format!("Missing video entry {entry}: {e}"))?;
        let mut out =
            File::create(&cached).map_err(|e| format!("Create cache mp4 failed: {e}"))?;
        io::copy(&mut item, &mut out).map_err(|e| format!("Extract mp4 failed: {e}"))?;
        return Ok(cached);
    }

    Err(format!("Unsupported video wallpaper source: {source}"))
}

/// Extracts a poster preview image from a wallpaper `.zip` archive into memory without extracting the full archive.
pub fn extract_zip_preview_bytes(zip_path: &Path) -> Option<Vec<u8>> {
    let file = File::open(zip_path).ok()?;
    let mut archive = ZipArchive::new(file).ok()?;
    let info = read_lively_info_zip(&mut archive);
    let wanted_thumb = info
        .as_ref()
        .and_then(|i| i.thumbnail.as_deref())
        .map(|s| s.replace('\\', "/").to_ascii_lowercase());

    let mut best_name: Option<String> = None;
    let mut best_score: i32 = -1;

    for i in 0..archive.len() {
        let Ok(entry) = archive.by_index(i) else {
            continue;
        };
        if entry.is_dir() || entry.size() == 0 || entry.size() > 16 * 1024 * 1024 {
            continue;
        }
        let norm = entry.name().replace('\\', "/");
        let lower = norm.to_ascii_lowercase();
        let file_name = lower.rsplit('/').next().unwrap_or(&lower);

        let is_img = file_name.ends_with(".jpg")
            || file_name.ends_with(".jpeg")
            || file_name.ends_with(".png")
            || file_name.ends_with(".webp")
            || file_name.ends_with(".gif");
        if !is_img {
            continue;
        }

        let is_root = !norm.contains('/');
        let score = if wanted_thumb.as_deref() == Some(file_name) || wanted_thumb.as_deref() == Some(lower.as_str()) {
            120
        } else if file_name == "preview.jpg" || file_name == "preview.png" {
            100
        } else if file_name == "thumbnail.jpg"
            || file_name == "thumbnails.jpg"
            || file_name == "thumbnail.png"
            || file_name == "thumbnails.png"
            || file_name == "lively_t.jpg"
        {
            96
        } else if is_root
            && (file_name == "preview.gif"
                || file_name == "previews.gif"
                || file_name == "original-preview.gif"
                || file_name == "lively_p.gif")
        {
            92
        } else if is_root && (file_name == "thumb.png" || file_name == "thumb.jpg") {
            90
        } else if file_name == "thumbnail_small.jpg" || file_name == "preview.webp" {
            84
        } else if file_name == "thumb.png" || file_name == "thumb.jpg" {
            78
        } else if file_name == "preview.gif" || file_name == "original-preview.gif" {
            70
        } else if file_name.contains("thumb") || file_name.contains("preview") {
            60
        } else if is_root {
            30
        } else {
            10
        };

        if score > best_score {
            best_score = score;
            best_name = Some(entry.name().to_string());
        }
    }

    let target = best_name?;
    let mut item = archive.by_name(&target).ok()?;
    let mut bytes = Vec::with_capacity(item.size().min(4 * 1024 * 1024) as usize);
    item.read_to_end(&mut bytes).ok()?;
    if bytes.is_empty() {
        None
    } else {
        Some(bytes)
    }
}

/// Extracts an animated `.gif` preview (`lively_p.gif`, `preview.gif`, `original-preview.gif`) from a `.zip`.
pub fn extract_zip_animated_gif_bytes(zip_path: &Path) -> Option<Vec<u8>> {
    let file = File::open(zip_path).ok()?;
    let mut archive = ZipArchive::new(file).ok()?;
    let info = read_lively_info_zip(&mut archive);
    let wanted_preview = info
        .as_ref()
        .and_then(|i| i.preview.as_deref())
        .map(|s| s.replace('\\', "/").to_ascii_lowercase());

    let mut best_name: Option<String> = None;
    let mut best_score: i32 = -1;

    for i in 0..archive.len() {
        let Ok(entry) = archive.by_index(i) else {
            continue;
        };
        if entry.is_dir() || entry.size() == 0 || entry.size() > 14 * 1024 * 1024 {
            continue;
        }
        let norm = entry.name().replace('\\', "/");
        let lower = norm.to_ascii_lowercase();
        let file_name = lower.rsplit('/').next().unwrap_or(&lower);
        if !file_name.ends_with(".gif") {
            continue;
        }
        let is_root = !norm.contains('/');
        let score = if wanted_preview.as_deref() == Some(file_name) || wanted_preview.as_deref() == Some(lower.as_str()) {
            120
        } else if is_root
            && (file_name == "preview.gif"
                || file_name == "previews.gif"
                || file_name == "lively_p.gif")
        {
            100
        } else if is_root && file_name == "original-preview.gif" {
            95
        } else if file_name == "preview.gif"
            || file_name == "previews.gif"
            || file_name == "lively_p.gif"
        {
            85
        } else if file_name.contains("preview") || file_name.contains("thumb") {
            70
        } else {
            40
        };
        if score > best_score {
            best_score = score;
            best_name = Some(entry.name().to_string());
        }
    }

    let target = best_name?;
    let mut item = archive.by_name(&target).ok()?;
    let mut bytes = Vec::with_capacity(item.size().min(6 * 1024 * 1024) as usize);
    item.read_to_end(&mut bytes).ok()?;
    if bytes.is_empty() {
        None
    } else {
        Some(bytes)
    }
}

/// Blocks zip-slip / absolute / parent-dir traversal entries when extracting archives.
fn safe_zip_relpath(raw: &str) -> Option<PathBuf> {
    let cleaned = raw.replace('\\', "/");
    let p = Path::new(&cleaned);
    let mut out = PathBuf::new();
    for comp in p.components() {
        match comp {
            Component::Normal(c) => out.push(c),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    if out.as_os_str().is_empty() {
        None
    } else {
        Some(out)
    }
}

pub fn parse_title_and_resolution(raw_stem: &str) -> (String, String) {
    let mut res = "Local".to_string();
    let lower = raw_stem.to_ascii_lowercase();
    if lower.contains("3840x2160") || lower.contains("-4k") || lower.contains("_4k") {
        res = "3840×2160".into();
    } else if lower.contains("2560x1440") {
        res = "2560×1440".into();
    } else if lower.contains("1920x1080") {
        res = "1920×1080".into();
    }
    (humanize_title(raw_stem), res)
}

pub fn humanize_title(raw: &str) -> String {
    let mut s = raw.to_string();
    if let Some((prefix, rest)) = s.split_once(['-', '_']) {
        let mixed_id = prefix.len() >= 8
            && prefix.len() <= 18
            && prefix.chars().all(|c| c.is_ascii_alphanumeric())
            && prefix.chars().any(|c| c.is_ascii_uppercase())
            && (prefix.chars().any(|c| c.is_ascii_digit())
                || prefix.chars().any(|c| c.is_ascii_lowercase()));
        if mixed_id && !rest.is_empty() {
            s = rest.to_string();
        }
    }

    let drop_tokens = [
        "3840x2160",
        "2560x1440",
        "1920x1080",
        "moewalls",
        "com",
        "live",
        "wallpaper",
        "wallpape",
        "interactive",
    ];
    let mut words = Vec::new();
    for tok in s.split(['-', '_', '.', ' ']) {
        if tok.is_empty() {
            continue;
        }
        let low = tok.to_ascii_lowercase();
        if drop_tokens.contains(&low.as_str()) {
            continue;
        }
        if tok.len() >= 5 && tok.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        let mut chars = tok.chars();
        if let Some(first) = chars.next() {
            let cap = if low == "4k" || low == "bmw" || low == "f36" {
                tok.to_ascii_uppercase()
            } else {
                format!("{}{}", first.to_ascii_uppercase(), chars.as_str())
            };
            words.push(cap);
        }
    }
    if words.is_empty() {
        raw.to_string()
    } else {
        words.join(" ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_zip_slip_paths() {
        assert!(safe_zip_relpath("../evil.exe").is_none());
        assert!(safe_zip_relpath("a/../../evil.exe").is_none());
        assert!(safe_zip_relpath("/etc/passwd").is_none());
        assert!(safe_zip_relpath(r"C:\Windows\System32\cmd.exe").is_none());
        assert_eq!(
            safe_zip_relpath("assets/head.png"),
            Some(PathBuf::from("assets").join("head.png"))
        );
    }

    #[test]
    fn humanizes_wallpaper_filenames() {
        assert_eq!(
            humanize_title("j85zBVaMCZ-yor-forger-broken-mirror-interactive-live-wallpaper"),
            "Yor Forger Broken Mirror"
        );
        let (title, res) = parse_title_and_resolution("anime-girl-rain.3840x2160");
        assert_eq!(title, "Anime Girl Rain");
        assert_eq!(res, "3840×2160");
    }

    #[test]
    fn parses_lively_properties_order_relaxed_json_and_folder_dropdown() {
        let json = r##"{
            "lbl1": { "type": "label", "value": "Fluid Settings" },
            "zebra": { "type": "slider", "text": "Zebra", "min": 0, "max": 10, "step": 0.5, "value": 2.5 },
            "alpha": { "type": "checkbox", "text": "Alpha", "value": true },
            "bgImg": { "type": "folderDropdown", "text": "Image", "folder": "wallpapers", "value": "fog.jpg" },
            "bgCol": { "type": "color", "text": "BG Color", "value": "#000000" },
            "splat": { "type": "button", "text": "Random Splats", "value": "Trigger", },
        }"##;
        let mut overrides = HashMap::new();
        overrides.insert("alpha".into(), PropValue::Bool(false));
        let props = parse_lively_properties_json(json, &overrides);
        assert_eq!(props.len(), 6);
        // Verify exact insertion order preserved (not alphabetized!)
        assert_eq!(props[0].key, "lbl1");
        assert_eq!(props[0].kind, LivelyPropKind::Label);
        assert_eq!(props[1].key, "zebra");
        assert_eq!(props[2].key, "alpha");
        assert_eq!(props[2].value, PropValue::Bool(false));
        assert_eq!(props[3].key, "bgImg");
        assert_eq!(props[3].kind, LivelyPropKind::FolderDropdown);
        assert_eq!(props[3].value, PropValue::String("wallpapers/fog.jpg".into()));
        assert_eq!(props[4].key, "bgCol");
        assert_eq!(props[4].value, PropValue::String("#000000".into()));
        assert_eq!(props[5].key, "splat");
        assert_eq!(props[5].kind, LivelyPropKind::Button);
        assert!(discover_default_folders().is_empty());
    }

    #[test]
    fn parses_wallpaper_engine_project_json_schema() {
        let json = r#"{
            "title": "Cyber Wave",
            "file": "index.html",
            "type": "web",
            "general": {
                "supportsaudioprocessing": true,
                "properties": {
                    "speed": { "order": 2, "text": "<b>Wave Speed</b>", "type": "slider", "min": 1, "max": 10, "value": 4 },
                    "schemecolor": { "order": 0, "text": "ui_browse_properties_scheme_color", "type": "color", "value": "1 0.5 0" },
                    "glow": { "order": 1, "text": "Enable Glow", "type": "bool", "value": true },
                    "style": { "order": 3, "text": "Style", "type": "combo", "value": "neon", "options": [
                        { "label": "Classic", "value": "classic" },
                        { "label": "Neon", "value": "neon" }
                    ]}
                }
            }
        }"#;
        let props = parse_wallpaper_engine_project_props(json, None, &HashMap::new());
        assert_eq!(props.len(), 4);
        assert_eq!(props[0].key, "schemecolor");
        assert_eq!(props[0].label, "Scheme Color");
        assert_eq!(props[0].value, PropValue::String("#FF8000".into()));
        assert_eq!(props[1].key, "glow");
        assert_eq!(props[1].kind, LivelyPropKind::Checkbox);
        assert_eq!(props[2].key, "speed");
        assert_eq!(props[2].label, "Wave Speed");
        assert_eq!(props[3].key, "style");
        assert_eq!(props[3].options, vec!["Classic".to_string(), "Neon".to_string()]);
        assert_eq!(props[3].option_values, vec!["classic".to_string(), "neon".to_string()]);
        assert_eq!(props[3].value, PropValue::String("neon".into()));
    }

    #[test]
    fn parses_desktophut_wallpaper_js_and_engine_js_controls() {
        let wp_js = r#"
/* Spider Man — DesktopHut */
const MOODS = {"ice": {"name": "Ice", "hue": 0}, "symbiote": {"name": "Symbiote", "hue": 1.2}};
Wallpaper({
  key: 'dh8.spidey.v1',
  defaults: {"mood": "symbiote", "a1": 1.2, "parallax": 0.8},
  ui: [['Mood', [['mood', 'seg', 'Mood', Object.entries(MOODS).map(([k, m]) => [k, m.name])]]], ...[["Rig", [["a1", "range", "Web energy", 0, 2]]], ["Effects", [["parallax", "range", "Depth parallax", 0, 1.5]]]]],
});
"#;
        let eng_js = "const COMMON = { vignette: 0.55, grain: 0.3, clockPos: 'top' };";
        let props = parse_desktophut_js_props(wp_js, Some(eng_js), &HashMap::new());
        let mood = props.iter().find(|p| p.key == "mood").expect("mood prop");
        assert_eq!(mood.kind, LivelyPropKind::Dropdown);
        assert_eq!(mood.options, vec!["Ice".to_string(), "Symbiote".to_string()]);
        assert_eq!(mood.option_values, vec!["ice".to_string(), "symbiote".to_string()]);
        assert_eq!(mood.value, PropValue::String("symbiote".into()));
        let a1 = props.iter().find(|p| p.key == "a1").expect("a1 prop");
        assert_eq!(a1.label, "Web energy");
        assert_eq!(a1.value, PropValue::Number(1.2));
        assert!(props.iter().any(|p| p.key == "vignette"));
        assert!(props.iter().any(|p| p.key == "clock"));
        assert!(props.iter().any(|p| p.key == "clockPos"));
        assert!(props.iter().any(|p| p.key == "music"));
    }

    #[test]
    fn parses_all_sample_desktophut_and_we_zips_when_present() {
        let dir = PathBuf::from(
            r"D:\WallpaperEngine\anlayse and learn form these and fix new users import zip or web packages libraryies",
        );
        if !dir.is_dir() {
            return;
        }
        let mut zip_count = 0usize;
        for e in fs::read_dir(&dir).unwrap().flatten() {
            let p = e.path();
            if p.extension().and_then(|s| s.to_str()).map(|s| s.eq_ignore_ascii_case("zip")).unwrap_or(false) {
                zip_count += 1;
                let fname = p.file_name().unwrap().to_string_lossy();
                let props = load_lively_properties(&p.display().to_string(), &HashMap::new());
                // White Oak genuinely has no properties schema; every DesktopHut & WE zip must parse props!
                if !fname.to_ascii_lowercase().contains("white-oak") {
                    assert!(!props.is_empty(), "Expected parsed properties for {fname}");
                }
            }
        }
        assert!(zip_count > 0);
    }

    #[test]
    fn scans_local_live_wallpapers_and_classifies_interactivity() {
        let folder = PathBuf::from(r"d:\WallpaperEngine\Live Wallpaers");
        if !folder.is_dir() {
            return;
        }
        let found = scan_wallpaper_folders(&[folder.display().to_string()]);
        assert!(!found.is_empty());
        // Verify Medusae & Fluids are interactive while Rain / Clouds / Ocean are ambient Web
        if let Some(fluids) = found.iter().find(|w| w.name.eq_ignore_ascii_case("Fluids")) {
            assert!(fluids.is_interactive, "Fluids must be classified Interactive");
        }
        if let Some(clouds) = found.iter().find(|w| w.name.eq_ignore_ascii_case("Clouds")) {
            assert!(!clouds.is_interactive, "Clouds must be classified ambient Web");
        }
        // Verify Hinata Hyuga (whether unpacked folder or scene.pkg+preview.mp4 ZIP) is classified as Video
        let hinata = found
            .iter()
            .find(|w| w.name.to_ascii_lowercase().contains("hinata"));
        assert!(hinata.is_some());
        assert_eq!(hinata.unwrap().kind, WallpaperKind::Video);
    }

    #[test]
    fn creates_clean_deduplicated_package_dirs_and_self_heals_web_manifest() {
        let _env_guard = crate::HOME_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let tmp = std::env::temp_dir().join("ld_core_pkg_naming_test");
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        let prev_home = std::env::var_os("LIVELYDREAMS_HOME");
        std::env::set_var("LIVELYDREAMS_HOME", &tmp);
        crate::set_active_library_dir_override(None);

        let (id1, dir1) = create_managed_package_dir("White Oak: 4K?").unwrap();
        let (id2, dir2) = create_managed_package_dir("White Oak: 4K?").unwrap();
        assert_eq!(dir1.file_name().unwrap().to_str().unwrap(), "White Oak 4K");
        assert_eq!(dir2.file_name().unwrap().to_str().unwrap(), "White Oak 4K (2)");
        assert_eq!(id1, "white-oak-4k");
        assert_eq!(id2, "white-oak-4k-2");

        fs::write(dir1.join("index.html"), "<html></html>").unwrap();
        let legacy_manifest = ManagedWallpaperManifest {
            id: id1.clone(),
            name: "White Oak 4K".into(),
            kind: WallpaperKind::WebHelper,
            payload_file: "index.html".into(),
            codec_label: "HTML / WebGL".into(),
            resolution: "WebView2".into(),
            entry_file: None,
            thumb_file: None,
            preview_file: None,
            is_interactive: false,
        };
        save_wallpaper_manifest(&dir1, &legacy_manifest).unwrap();
        let wp = classify_managed_package(&dir1).expect("should self-heal legacy web manifest");
        assert_eq!(PathBuf::from(&wp.source), dir1);
        assert_eq!(wp.entry_file.as_deref(), Some("index.html"));

        let mut custom = WallpaperCustomSettings::default();
        custom.speed = 1.5;
        save_wallpaper_settings_at_dir(&dir1, &custom).unwrap();
        let loaded = load_wallpaper_settings_at_dir(&dir1).expect("load settings from named dir");
        assert!((loaded.speed - 1.5).abs() < 0.001);

        if let Some(p) = prev_home {
            std::env::set_var("LIVELYDREAMS_HOME", p);
        } else {
            std::env::remove_var("LIVELYDREAMS_HOME");
        }
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn scans_single_and_multi_video_folders_and_detects_web_audio() {
        let tmp = std::env::temp_dir().join("ld_core_multi_vid_test");
        let _ = fs::remove_dir_all(&tmp);
        let single_dir = tmp.join("Cool Ocean Clip");
        let multi_dir = tmp.join("My Videos");
        let web_silent = tmp.join("Silent Viz");
        let web_loud = tmp.join("Loud Web");
        fs::create_dir_all(&single_dir).unwrap();
        fs::create_dir_all(&multi_dir).unwrap();
        fs::create_dir_all(&web_silent).unwrap();
        fs::create_dir_all(&web_loud).unwrap();

        fs::write(single_dir.join("clip.mp4"), b"00").unwrap();
        fs::write(single_dir.join("thumb.png"), b"00").unwrap();
        let single = scan_directory_entries(&single_dir, true);
        assert_eq!(single.len(), 1);
        assert_eq!(single[0].kind, WallpaperKind::Video);
        assert_eq!(single[0].name, "Cool Ocean Clip");
        assert_eq!(single[0].thumb_file.as_deref(), Some("thumb.png"));

        fs::write(multi_dir.join("alpha.mp4"), b"00").unwrap();
        fs::write(multi_dir.join("beta.webm"), b"00").unwrap();
        let multi = scan_directory_entries(&multi_dir, false);
        assert_eq!(multi.len(), 2);
        assert!(multi.iter().all(|w| w.kind == WallpaperKind::Video));

        fs::write(
            web_silent.join("index.html"),
            "<script>window.livelyAudioListener=function(a){};</script>",
        )
        .unwrap();
        assert!(!detect_web_has_audio(&web_silent));

        fs::write(web_loud.join("index.html"), "<audio src='bgm.mp3'></audio>").unwrap();
        assert!(detect_web_has_audio(&web_loud));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn parses_sucrose_info_and_properties_schema() {
        let tmp = std::env::temp_dir().join("ld_core_sucrose_test");
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        fs::write(tmp.join("index.html"), "<html><body></body></html>").unwrap();
        fs::write(
            tmp.join("SucroseInfo.json"),
            r#"{ "Title": "Sucrose Neon Grid", "Source": "index.html", "Thumbnail": "thumb.png" }"#,
        )
        .unwrap();
        fs::write(
            tmp.join("SucroseProperties.json"),
            r##"{ "PropertyList": { "speed": { "type": "slider", "text": "Grid Speed", "min": 1, "max": 10, "step": 1, "value": 4 }, "tint": { "type": "color", "text": "Accent", "value": "#34D399" } } }"##,
        )
        .unwrap();

        let info = read_lively_info_dir(&tmp).expect("parse SucroseInfo.json");
        assert_eq!(info.title.as_deref(), Some("Sucrose Neon Grid"));
        assert_eq!(info.file_name.as_deref(), Some("index.html"));

        let props = load_lively_properties(&tmp.to_string_lossy(), &HashMap::new());
        assert_eq!(props.len(), 2);
        assert_eq!(props[0].key, "speed");
        assert_eq!(props[1].key, "tint");

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn linked_external_video_manifest_and_safe_delete() {
        let _guard = crate::HOME_ENV_LOCK.lock().unwrap();
        let tmp_home = std::env::temp_dir().join("ld_core_linked_movie_home");
        let tmp_movies = std::env::temp_dir().join("ld_core_linked_movie_ext");
        let _ = fs::remove_dir_all(&tmp_home);
        let _ = fs::remove_dir_all(&tmp_movies);
        fs::create_dir_all(&tmp_home).unwrap();
        fs::create_dir_all(&tmp_movies).unwrap();

        let prev_home = std::env::var("LIVELYDREAMS_HOME").ok();
        std::env::set_var("LIVELYDREAMS_HOME", &tmp_home);
        crate::set_active_library_dir_override(None);

        let ext_movie = tmp_movies.join("Epic Movie.mp4");
        fs::write(&ext_movie, b"fake-movie-bytes").unwrap();

        let (pkg_id, pkg_dir) = create_managed_package_dir("Epic Movie").unwrap();
        fs::write(pkg_dir.join("thumb.png"), b"png").unwrap();
        fs::write(pkg_dir.join("preview.gif"), b"gif").unwrap();
        save_wallpaper_manifest(
            &pkg_dir,
            &ManagedWallpaperManifest {
                id: pkg_id.clone(),
                name: "Epic Movie".into(),
                kind: WallpaperKind::Video,
                payload_file: ext_movie.display().to_string(),
                entry_file: None,
                thumb_file: Some("thumb.png".into()),
                preview_file: Some("preview.gif".into()),
                codec_label: "MP4 · Linked".into(),
                resolution: "1920x1080 · 2.1 GB".into(),
                is_interactive: false,
            },
        )
        .unwrap();

        let entry = classify_managed_package(&pkg_dir).expect("classify linked movie");
        assert_eq!(PathBuf::from(&entry.source), ext_movie);
        assert_eq!(
            PathBuf::from(entry.thumb_file.as_deref().unwrap()),
            pkg_dir.join("thumb.png")
        );
        assert_eq!(
            PathBuf::from(entry.preview_file.as_deref().unwrap()),
            pkg_dir.join("preview.gif")
        );

        // Deleting from library MUST remove ONLY the metadata folder, NEVER the external movie!
        delete_managed_wallpaper(&entry);
        assert!(!pkg_dir.exists(), "metadata folder should be deleted");
        assert!(ext_movie.is_file(), "external movie MUST survive delete!");

        match prev_home {
            Some(v) => std::env::set_var("LIVELYDREAMS_HOME", v),
            None => std::env::remove_var("LIVELYDREAMS_HOME"),
        }
        let _ = fs::remove_dir_all(&tmp_home);
        let _ = fs::remove_dir_all(&tmp_movies);
    }
}
