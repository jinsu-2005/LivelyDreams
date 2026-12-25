pub mod library;

use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{OnceLock, RwLock};

pub const APP_WORKING_NAME: &str = "LivelyDreams";
pub const APP_TAGLINE: &str = "Ultra-Lightweight Live Wallpapers for Windows";
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const DEFAULT_GITHUB_REPO: &str = "jinsu-2005/LivelyDreams";
pub const IPC_PIPE_NAME: &str = r"\\.\pipe\lively-dreams-engine-v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PerformanceProfile {
    UltraLightweight,
    Balanced,
    VisualExperience,
    Custom,
}

impl Default for PerformanceProfile {
    fn default() -> Self {
        Self::Balanced
    }
}

impl PerformanceProfile {
    pub fn target_fps(self) -> u32 {
        match self {
            Self::UltraLightweight => 15,
            Self::Balanced => 30,
            Self::VisualExperience => 60,
            Self::Custom => 30,
        }
    }

    pub fn allow_blur(self) -> bool {
        !matches!(self, Self::UltraLightweight)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::UltraLightweight => "Eco",
            Self::Balanced => "Balanced",
            Self::VisualExperience => "Quality",
            Self::Custom => "Custom",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum WallpaperKind {
    StaticImage,
    ProceduralShader,
    Video,
    AudioReactive,
    WebHelper,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FitMode {
    Fill,
    Fit,
    Stretch,
    Center,
}

impl Default for FitMode {
    fn default() -> Self {
        Self::Fill
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MonitorTopologyMode {
    Independent,
    SpanAll,
    Mirror,
}

impl Default for MonitorTopologyMode {
    fn default() -> Self {
        Self::Independent
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PauseAction {
    Pause,
    PauseMaximized,
    KeepRunning,
}

impl Default for PauseAction {
    fn default() -> Self {
        Self::Pause
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum VideoResolutionCap {
    MatchDisplay1080p,
    Eco720p,
    OriginalNative,
}

impl Default for VideoResolutionCap {
    fn default() -> Self {
        Self::MatchDisplay1080p
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum WebInputMode {
    MouseMove,
    Off,
}

impl Default for WebInputMode {
    fn default() -> Self {
        Self::MouseMove
    }
}

/// Typed property value compatible with postcard IPC, TOML, and JSON (`LivelyProperties.json`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum PropValue {
    Bool(bool),
    Number(f64),
    String(String),
}

impl PropValue {
    pub fn to_json_value(&self) -> serde_json::Value {
        match self {
            Self::Bool(b) => serde_json::Value::Bool(*b),
            Self::Number(n) => serde_json::json!(n),
            Self::String(s) => serde_json::Value::String(s.clone()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LivelyPropKind {
    Slider,
    Checkbox,
    Dropdown,
    FolderDropdown,
    Color,
    Label,
    TextInput,
    Button,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LivelyPropDef {
    pub key: String,
    pub label: String,
    pub kind: LivelyPropKind,
    pub value: PropValue,
    pub min: f64,
    pub max: f64,
    pub step: f64,
    pub options: Vec<String>,
    #[serde(default)]
    pub folder: String,
}

/// Isolated per-wallpaper customization (color grade, speed, fit, audio, and `LivelyProperties.json` overrides).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WallpaperCustomSettings {
    #[serde(default)]
    pub fit: FitMode,
    #[serde(default = "default_speed")]
    pub speed: f32,
    /// `0` means follow global FPS limit; otherwise `15`/`24`/`30`/`60`.
    #[serde(default)]
    pub fps_cap: u32,
    #[serde(default)]
    pub volume_percent: u8,
    #[serde(default = "default_true")]
    pub mute_audio: bool,
    #[serde(default = "default_100")]
    pub saturation_percent: u16,
    #[serde(default)]
    pub hue_degrees: i16,
    #[serde(default = "default_100")]
    pub brightness_percent: u16,
    #[serde(default = "default_100")]
    pub contrast_percent: u16,
    #[serde(default = "default_gamma")]
    pub gamma_percent: u16,
    #[serde(default)]
    pub dim_percent: u8,
    #[serde(default)]
    pub lively_overrides: HashMap<String, PropValue>,
}

impl Default for WallpaperCustomSettings {
    fn default() -> Self {
        Self {
            fit: FitMode::Fill,
            speed: 1.0,
            fps_cap: 0,
            volume_percent: 0,
            mute_audio: true,
            saturation_percent: 100,
            hue_degrees: 0,
            brightness_percent: 100,
            contrast_percent: 100,
            gamma_percent: 100,
            dim_percent: 0,
            lively_overrides: HashMap::new(),
        }
    }
}

fn default_speed() -> f32 {
    1.0
}

fn default_100() -> u16 {
    100
}

fn default_gamma() -> u16 {
    100
}

fn default_true() -> bool {
    true
}

fn default_30() -> u32 {
    30
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WallpaperEntry {
    pub id: String,
    pub name: String,
    pub kind: WallpaperKind,
    /// File path for local image/video/zip/dir, or shader identifier.
    pub source: String,
    pub codec_label: String,
    pub resolution: String,
    pub default_fps: u32,
    pub est_ram_mb: f32,
    pub favorite: bool,
    pub accent_hex: String,
    /// Optional explicit HTML entry file parsed from `LivelyInfo.json` (e.g. `jellyfish.html`).
    #[serde(default)]
    pub entry_file: Option<String>,
    /// Optional thumbnail filename parsed from `LivelyInfo.json` (e.g. `thumb.png` / `lively_t.jpg`).
    #[serde(default)]
    pub thumb_file: Option<String>,
    /// Optional animated preview filename parsed from `LivelyInfo.json` (e.g. `preview.gif`).
    #[serde(default)]
    pub preview_file: Option<String>,
    /// Whether this wallpaper lives inside the managed `Library/<id>/` directory.
    #[serde(default)]
    pub managed: bool,
    /// Whether this web wallpaper reacts to cursor, clicks, or audio (`Interactive` filter).
    #[serde(default)]
    pub is_interactive: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MonitorWallpaperConfig {
    pub monitor_index: u32,
    pub wallpaper_id: String,
    pub fit: FitMode,
    pub speed: f32,
    pub fps_cap: u32,
    pub dim_percent: u8,
    pub blur_px: u8,
    #[serde(default = "default_100")]
    pub saturation_percent: u16,
    #[serde(default)]
    pub hue_degrees: i16,
    #[serde(default = "default_100")]
    pub brightness_percent: u16,
    #[serde(default = "default_100")]
    pub contrast_percent: u16,
    #[serde(default = "default_gamma")]
    pub gamma_percent: u16,
    pub mute_audio: bool,
    pub auto_pause_fullscreen: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum OcclusionPolicy {
    GridCoverage95,
    MaximizedWindow,
    FullscreenOnly,
    Manual,
}

impl Default for OcclusionPolicy {
    fn default() -> Self {
        Self::FullscreenOnly
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum GraphicsBackend {
    D3d11Auto,
    WarpSoftware,
    D3d11Hardware,
}

impl Default for GraphicsBackend {
    fn default() -> Self {
        Self::D3d11Auto
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BatteryAction {
    PauseAndRelease,
    Throttle15Fps,
    KeepPlaying,
}

impl Default for BatteryAction {
    fn default() -> Self {
        Self::Throttle15Fps
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum StudioRendererMode {
    Adaptive,
    SoftwareZeroGpu,
    Hardware,
}

impl Default for StudioRendererMode {
    fn default() -> Self {
        Self::Adaptive
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppPauseRule {
    pub executable: String,
    pub release_memory: bool,
    pub fullscreen_only: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SuspensionConfig {
    pub occlusion: OcclusionPolicy,
    #[serde(default = "default_fullscreen_pause")]
    pub fullscreen_pause: PauseAction,
    #[serde(default = "default_focused_pause")]
    pub focused_app_pause: PauseAction,
    pub release_after_secs: u32,
    pub freeze_on_battery: bool,
    #[serde(default)]
    pub battery_action: BatteryAction,
    #[serde(default)]
    pub video_resolution_cap: VideoResolutionCap,
    #[serde(default = "default_30")]
    pub global_fps_limit: u32,
    #[serde(default = "default_true")]
    pub hardware_video_decode: bool,
    #[serde(default)]
    pub web_mouse_input: WebInputMode,
    #[serde(default)]
    pub web_disk_cache: bool,
    #[serde(default)]
    pub global_volume: u8,
    pub pause_on_session_lock: bool,
    pub backend: GraphicsBackend,
    pub per_app_rules: Vec<AppPauseRule>,
}

fn default_fullscreen_pause() -> PauseAction {
    PauseAction::Pause
}

fn default_focused_pause() -> PauseAction {
    PauseAction::PauseMaximized
}

impl Default for SuspensionConfig {
    fn default() -> Self {
        Self {
            occlusion: OcclusionPolicy::MaximizedWindow,
            fullscreen_pause: PauseAction::Pause,
            focused_app_pause: PauseAction::PauseMaximized,
            release_after_secs: 10,
            freeze_on_battery: false,
            battery_action: BatteryAction::Throttle15Fps,
            video_resolution_cap: VideoResolutionCap::MatchDisplay1080p,
            global_fps_limit: 30,
            hardware_video_decode: true,
            web_mouse_input: WebInputMode::MouseMove,
            web_disk_cache: false,
            global_volume: 0,
            pause_on_session_lock: true,
            backend: GraphicsBackend::D3d11Auto,
            per_app_rules: vec![
                AppPauseRule {
                    executable: "cyberpunk2077.exe".into(),
                    release_memory: true,
                    fullscreen_only: true,
                },
                AppPauseRule {
                    executable: "premiere.exe".into(),
                    release_memory: false,
                    fullscreen_only: false,
                },
                AppPauseRule {
                    executable: "blender.exe".into(),
                    release_memory: true,
                    fullscreen_only: false,
                },
            ],
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LayoutScene {
    pub id: String,
    pub name: String,
    pub profile: PerformanceProfile,
    pub primary_wallpaper_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdaterConfig {
    pub github_repo: String,
    pub include_prereleases: bool,
    pub check_on_studio_launch: bool,
}

impl Default for UpdaterConfig {
    fn default() -> Self {
        Self {
            github_repo: DEFAULT_GITHUB_REPO.into(),
            include_prereleases: false,
            check_on_studio_launch: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    pub dark_theme: bool,
    pub accent_hex: String,
    #[serde(default)]
    pub studio_renderer: StudioRendererMode,
    #[serde(default)]
    pub default_fit: FitMode,
    pub profile: PerformanceProfile,
    pub engine_paused: bool,
    pub start_engine_with_windows: bool,
    pub exit_studio_to_zero_mb: bool,
    #[serde(default = "default_true")]
    pub show_tray_icon: bool,
    pub monitor_mode: MonitorTopologyMode,
    pub active_layout_id: String,
    #[serde(default = "library::discover_default_folders")]
    pub wallpaper_folders: Vec<String>,
    pub wallpapers: Vec<WallpaperEntry>,
    /// Per-wallpaper isolated customization settings (keyed by wallpaper `id`).
    #[serde(default)]
    pub wallpaper_settings: HashMap<String, WallpaperCustomSettings>,
    pub monitors: Vec<MonitorWallpaperConfig>,
    #[serde(default = "default_layouts")]
    pub layouts: Vec<LayoutScene>,
    pub suspension: SuspensionConfig,
    pub updater: UpdaterConfig,
    /// Optional user-chosen directory for the Managed Library (default: `<InstallDir>\Library`).
    #[serde(default)]
    pub custom_library_dir: Option<String>,
}

impl Default for AppConfig {
    fn default() -> Self {
        let wallpaper_folders = library::discover_default_folders();
        let mut wallpapers = default_wallpapers();
        merge_scanned_wallpapers(&mut wallpapers, &wallpaper_folders);
        Self {
            dark_theme: true,
            accent_hex: "#38BDF8".into(),
            studio_renderer: StudioRendererMode::Adaptive,
            default_fit: FitMode::Fill,
            profile: PerformanceProfile::Balanced,
            engine_paused: false,
            start_engine_with_windows: false,
            exit_studio_to_zero_mb: true,
            show_tray_icon: true,
            monitor_mode: MonitorTopologyMode::Independent,
            active_layout_id: "obsidian-focus".into(),
            wallpaper_folders,
            wallpapers,
            wallpaper_settings: HashMap::new(),
            monitors: vec![MonitorWallpaperConfig {
                monitor_index: 0,
                wallpaper_id: "none".into(),
                fit: FitMode::Fill,
                speed: 1.0,
                fps_cap: 30,
                dim_percent: 0,
                blur_px: 0,
                saturation_percent: 100,
                hue_degrees: 0,
                brightness_percent: 100,
                contrast_percent: 100,
                gamma_percent: 100,
                mute_audio: true,
                auto_pause_fullscreen: true,
            }],
            layouts: default_layouts(),
            suspension: SuspensionConfig::default(),
            updater: UpdaterConfig::default(),
            custom_library_dir: None,
        }
    }
}

pub fn default_wallpapers() -> Vec<WallpaperEntry> {
    Vec::new()
}

pub fn default_layouts() -> Vec<LayoutScene> {
    vec![LayoutScene {
        id: "obsidian-focus".into(),
        name: "Default".into(),
        profile: PerformanceProfile::Balanced,
        primary_wallpaper_id: "none".into(),
    }]
}

static CUSTOM_LIB_DIR: OnceLock<RwLock<Option<PathBuf>>> = OnceLock::new();

fn custom_lib_cell() -> &'static RwLock<Option<PathBuf>> {
    CUSTOM_LIB_DIR.get_or_init(|| {
        let marker = app_data_dir().join("library_location.txt");
        let loaded = fs::read_to_string(marker)
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .map(PathBuf::from);
        RwLock::new(loaded)
    })
}

fn dir_is_writable(dir: &Path) -> bool {
    if !dir.is_dir() && fs::create_dir_all(dir).is_err() {
        return false;
    }
    let probe = dir.join(".ld_write_probe");
    if fs::write(&probe, b"ok").is_ok() {
        let _ = fs::remove_file(&probe);
        true
    } else {
        false
    }
}

/// Co-located application root directory: everything (`config.toml`, `Library\`, `Cache\`)
/// lives directly inside the folder where `LivelyDreams` is installed!
/// Can be overridden via `LIVELYDREAMS_HOME` for isolated testing.
pub fn app_data_dir() -> PathBuf {
    if let Some(custom) = std::env::var_os("LIVELYDREAMS_HOME") {
        let p = PathBuf::from(custom);
        if !p.as_os_str().is_empty() {
            return p;
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let is_cargo_test_deps = dir
                .file_name()
                .and_then(|n| n.to_str())
                .map(|n| n.eq_ignore_ascii_case("deps"))
                .unwrap_or(false);
            if is_cargo_test_deps {
                return std::env::temp_dir().join("LivelyDreamsCargoTest");
            }
            if dir_is_writable(dir) {
                return dir.to_path_buf();
            }
        }
    }
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("Programs").join("LivelyDreams")
}

pub fn config_path() -> PathBuf {
    app_data_dir().join("config.toml")
}

pub fn default_library_dir() -> PathBuf {
    app_data_dir().join("Library")
}

pub fn library_dir() -> PathBuf {
    if let Ok(guard) = custom_lib_cell().read() {
        if let Some(p) = guard.as_ref() {
            if !p.as_os_str().is_empty() {
                return p.clone();
            }
        }
    }
    default_library_dir()
}

pub fn set_active_library_dir_override(custom: Option<&str>) {
    let cleaned = custom
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);
    if let Ok(mut guard) = custom_lib_cell().write() {
        *guard = cleaned.clone();
    }
    let marker = app_data_dir().join("library_location.txt");
    match cleaned {
        Some(p) => {
            let _ = fs::create_dir_all(app_data_dir());
            let _ = fs::write(marker, p.display().to_string());
        }
        None => {
            let _ = fs::remove_file(marker);
        }
    }
}

pub fn cache_root_dir() -> PathBuf {
    app_data_dir().join("Cache")
}

pub fn web_cache_dir() -> PathBuf {
    cache_root_dir().join("WebCache")
}

pub fn video_cache_dir() -> PathBuf {
    cache_root_dir().join("VideoCache")
}

pub fn thumb_cache_dir() -> PathBuf {
    cache_root_dir().join("ThumbCache")
}

pub fn webview_data_dir() -> PathBuf {
    cache_root_dir().join("WebView2Data")
}

fn copy_path_recursive(src: &Path, dst: &Path) -> std::io::Result<()> {
    if src.is_dir() {
        fs::create_dir_all(dst)?;
        for entry in fs::read_dir(src)?.flatten() {
            let sp = entry.path();
            let dp = dst.join(entry.file_name());
            copy_path_recursive(&sp, &dp)?;
        }
    } else if src.is_file() {
        if let Some(p) = dst.parent() {
            fs::create_dir_all(p)?;
        }
        fs::copy(src, dst)?;
    }
    Ok(())
}

/// Moves the Managed Library directory (including cross-drive `C:` -> `D:` migration!)
/// and updates all managed `WallpaperEntry` paths seamlessly.
pub fn move_library_directory(
    cfg: &mut AppConfig,
    new_dir: Option<PathBuf>,
) -> Result<PathBuf, String> {
    let old_dir = library_dir();
    let default_dir = default_library_dir();
    let target_dir = match new_dir {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => default_dir.clone(),
    };

    fs::create_dir_all(&target_dir)
        .map_err(|e| format!("Failed creating target library folder: {e}"))?;

    let old_norm = old_dir
        .display()
        .to_string()
        .trim_end_matches(['\\', '/'])
        .to_ascii_lowercase();
    let new_norm = target_dir
        .display()
        .to_string()
        .trim_end_matches(['\\', '/'])
        .to_ascii_lowercase();

    if old_norm != new_norm && old_dir.is_dir() {
        if let Ok(rd) = fs::read_dir(&old_dir) {
            for entry in rd.flatten() {
                let sp = entry.path();
                let dp = target_dir.join(entry.file_name());
                if fs::rename(&sp, &dp).is_err() {
                    copy_path_recursive(&sp, &dp)
                        .map_err(|e| format!("Failed copying {}: {e}", sp.display()))?;
                    if sp.is_dir() {
                        let _ = fs::remove_dir_all(&sp);
                    } else {
                        let _ = fs::remove_file(&sp);
                    }
                }
            }
        }
    }

    let old_prefix = format!("{}\\", old_dir.display().to_string().trim_end_matches(['\\', '/']));
    let new_prefix = format!("{}\\", target_dir.display().to_string().trim_end_matches(['\\', '/']));
    for w in &mut cfg.wallpapers {
        if w.source.to_ascii_lowercase().starts_with(&old_prefix.to_ascii_lowercase()) {
            let tail = &w.source[old_prefix.len()..];
            w.source = format!("{new_prefix}{tail}");
        } else if w.source.eq_ignore_ascii_case(old_dir.display().to_string().trim_end_matches(['\\', '/'])) {
            w.source = target_dir.display().to_string();
        }
    }

    let is_default = new_norm
        == default_dir
            .display()
            .to_string()
            .trim_end_matches(['\\', '/'])
            .to_ascii_lowercase();
    if is_default {
        cfg.custom_library_dir = None;
        set_active_library_dir_override(None);
    } else {
        let s = target_dir.display().to_string();
        cfg.custom_library_dir = Some(s.clone());
        set_active_library_dir_override(Some(&s));
    }
    let _ = cfg.save();
    Ok(target_dir)
}

pub fn merge_scanned_wallpapers(existing: &mut Vec<WallpaperEntry>, folders: &[String]) {
    let favorites: HashSet<String> = existing
        .iter()
        .filter(|w| w.favorite)
        .map(|w| w.id.clone())
        .collect();
    let scanned = library::scan_wallpaper_folders(folders);
    let mut keep_ids: HashSet<String> = HashSet::new();

    // Keep manually imported managed items that still exist on disk.
    for w in existing.iter() {
        if !w.id.starts_with("wp-") {
            if w.managed && std::path::Path::new(&w.source).exists() {
                keep_ids.insert(w.id.clone());
            }
        }
    }
    existing.retain(|w| keep_ids.contains(&w.id));

    for mut item in scanned {
        if favorites.contains(&item.id) {
            item.favorite = true;
        }
        if !keep_ids.contains(&item.id) {
            keep_ids.insert(item.id.clone());
            existing.push(item);
        }
    }
}

impl AppConfig {
    pub fn load_or_default() -> Self {
        let path = config_path();
        if let Ok(raw) = fs::read_to_string(&path) {
            if let Ok(mut cfg) = toml::from_str::<AppConfig>(&raw) {
                set_active_library_dir_override(cfg.custom_library_dir.as_deref());
                if cfg.updater.github_repo == "owner/wallpaper-studio"
                    || cfg.updater.github_repo == "owner/LivelyDreams"
                {
                    cfg.updater.github_repo = DEFAULT_GITHUB_REPO.into();
                }
                merge_scanned_wallpapers(&mut cfg.wallpapers, &cfg.wallpaper_folders);
                for w in &cfg.wallpapers {
                    if !cfg.wallpaper_settings.contains_key(&w.id) {
                        if let Some(s) = library::load_wallpaper_settings_file(&w.id) {
                            cfg.wallpaper_settings.insert(w.id.clone(), s);
                        }
                    }
                }
                return cfg;
            }
        }
        set_active_library_dir_override(None);
        let cfg = Self::default();
        let _ = cfg.save();
        cfg
    }

    /// Returns the isolated custom settings for `wallpaper_id`, falling back to clean defaults
    /// (with default fit from `AppConfig::default_fit`) — NEVER bleeding another wallpaper's edits!
    pub fn settings_for(&self, wallpaper_id: &str) -> WallpaperCustomSettings {
        if let Some(s) = self.wallpaper_settings.get(wallpaper_id) {
            return s.clone();
        }
        WallpaperCustomSettings {
            fit: self.default_fit,
            ..WallpaperCustomSettings::default()
        }
    }

    /// Persists isolated settings for a single wallpaper into `AppConfig` AND `Library/<id>/settings.json`.
    pub fn set_settings_for(&mut self, wallpaper_id: &str, settings: WallpaperCustomSettings) {
        let _ = library::save_wallpaper_settings_file(wallpaper_id, &settings);
        self.wallpaper_settings
            .insert(wallpaper_id.to_string(), settings);
    }

    /// Resets ONLY Performance & Playback rules to clean Lively-style defaults.
    pub fn reset_performance_defaults(&mut self) {
        self.profile = PerformanceProfile::Balanced;
        self.suspension = SuspensionConfig::default();
        self.default_fit = FitMode::Fill;
    }

    pub fn rescan_library(&mut self) -> usize {
        merge_scanned_wallpapers(&mut self.wallpapers, &self.wallpaper_folders);
        let _ = self.save();
        self.wallpapers.len()
    }

    pub fn save(&self) -> std::io::Result<()> {
        set_active_library_dir_override(self.custom_library_dir.as_deref());
        let dir = app_data_dir();
        fs::create_dir_all(&dir)?;
        fs::create_dir_all(library_dir())?;
        let data = toml::to_string_pretty(self)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e))?;
        fs::write(config_path(), data)
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MonitorSnapshot {
    pub index: u32,
    pub name: String,
    #[serde(default)]
    pub x: i32,
    #[serde(default)]
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub refresh_hz: u32,
    pub dpi_percent: u32,
    pub primary: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ComponentUsage {
    pub name: String,
    pub ram_mb: f32,
    pub cpu_percent: f32,
    pub state: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TelemetrySnapshot {
    pub running: bool,
    pub paused: bool,
    pub suspended_reason: Option<String>,
    pub competing_app: Option<String>,
    pub private_working_set_mb: f32,
    pub working_set_mb: f32,
    pub committed_mb: f32,
    pub cpu_percent: f32,
    pub gpu_percent: f32,
    pub wakeups_per_sec: f32,
    pub thread_count: u32,
    pub system_cpu_percent: u8,
    pub system_ram_percent: u8,
    pub system_gpu_percent: u8,
    pub net_down_kbps: f32,
    pub net_up_kbps: f32,
    pub disk_free_gb: f32,
    pub disk_total_gb: f32,
    pub battery_percent: u8,
    pub on_ac_power: bool,
    pub desktop_host_mode: String,
    pub active_backend: String,
    pub monitors: Vec<MonitorSnapshot>,
    pub components: Vec<ComponentUsage>,
    pub ram_history: Vec<f32>,
    pub cpu_history: Vec<f32>,
    pub gpu_history: Vec<f32>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_roundtrip_toml() {
        let cfg = AppConfig::default();
        let s = toml::to_string_pretty(&cfg).expect("serialize");
        let parsed: AppConfig = toml::from_str(&s).expect("deserialize");
        assert_eq!(parsed.wallpapers.len(), cfg.wallpapers.len());
        assert_eq!(parsed.suspension.global_fps_limit, 30);
    }

    #[test]
    fn per_wallpaper_settings_are_strictly_isolated() {
        let mut cfg = AppConfig::default();
        let mut a = cfg.settings_for("wp-alpha");
        a.saturation_percent = 175;
        a.dim_percent = 35;
        a.hue_degrees = 45;
        a.lively_overrides
            .insert("glow".into(), PropValue::Bool(false));
        cfg.wallpaper_settings.insert("wp-alpha".into(), a);

        let b = cfg.settings_for("wp-beta");
        assert_eq!(b.saturation_percent, 100);
        assert_eq!(b.dim_percent, 0);
        assert_eq!(b.hue_degrees, 0);
        assert!(b.lively_overrides.is_empty());

        let a_read = cfg.settings_for("wp-alpha");
        assert_eq!(a_read.saturation_percent, 175);
        assert_eq!(a_read.dim_percent, 35);
        assert_eq!(a_read.hue_degrees, 45);
        assert_eq!(
            a_read.lively_overrides.get("glow"),
            Some(&PropValue::Bool(false))
        );
    }

    #[test]
    fn reset_performance_defaults_restores_clean_state() {
        let mut cfg = AppConfig::default();
        cfg.suspension.global_fps_limit = 60;
        cfg.suspension.hardware_video_decode = false;
        cfg.suspension.video_resolution_cap = VideoResolutionCap::OriginalNative;
        cfg.suspension.fullscreen_pause = PauseAction::KeepRunning;
        cfg.reset_performance_defaults();
        assert_eq!(cfg.suspension.global_fps_limit, 30);
        assert!(cfg.suspension.hardware_video_decode);
        assert_eq!(
            cfg.suspension.video_resolution_cap,
            VideoResolutionCap::MatchDisplay1080p
        );
        assert_eq!(cfg.suspension.fullscreen_pause, PauseAction::Pause);
    }
}
