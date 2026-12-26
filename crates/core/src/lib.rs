pub mod library;
pub mod themes;

use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{OnceLock, RwLock};

#[cfg(test)]
pub(crate) static HOME_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub const APP_WORKING_NAME: &str = "LivelyDreams";
pub const APP_TAGLINE: &str = "Ultra-Lightweight Live Wallpapers for Windows";
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const DEFAULT_GITHUB_REPO: &str = "jinsu-2005/LivelyDreams";
pub const IPC_PIPE_NAME: &str = r"\\.\pipe\lively-dreams-engine-v1";
pub const APP_USER_MODEL_ID: &str = "LivelyDreams.App";
pub const AUTHOR_NAME: &str = "Jinsu J";
pub const AUTHOR_GITHUB_URL: &str = "https://github.com/jinsu-2005";
pub const REPO_URL: &str = "https://github.com/jinsu-2005/LivelyDreams";
pub const ISSUES_URL: &str = "https://github.com/jinsu-2005/LivelyDreams/issues";
pub const DISCUSSIONS_URL: &str = "https://github.com/jinsu-2005/LivelyDreams/discussions";
pub const WEBSITE_URL: &str = "https://jinsu-2005.github.io/LivelyDreams";
pub const LICENSE_URL: &str = "https://github.com/jinsu-2005/LivelyDreams/blob/main/LICENSE";
pub const GALLERY_REPO_URL: &str = "https://github.com/jinsu-2005/LivelyDreams-Gallery";
pub const GALLERY_SUBMIT_URL: &str = "https://github.com/jinsu-2005/LivelyDreams-Gallery/issues/new/choose";
pub const GALLERY_CATALOG_URL: &str = "https://jinsu-2005.github.io/LivelyDreams-Gallery/catalog.json";
pub const GALLERY_THEMES_URL: &str = "https://jinsu-2005.github.io/LivelyDreams-Gallery/themes.json";
/// Replace with your reserved Microsoft Partner Center Store Product ID before Store submission.
pub const STORE_PRODUCT_ID: &str = "LIVELYDREAMS_STORE_ID";

/// Returns `true` when running inside a packaged MSIX / Microsoft Store container.
#[cfg(windows)]
pub fn is_msix_packaged() -> bool {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentPackageFullName(package_full_name_length: *mut u32, package_full_name: *mut u16) -> i32;
    }
    const APPMODEL_ERROR_NO_PACKAGE: i32 = 15700;
    const ERROR_INSUFFICIENT_BUFFER: i32 = 122;
    let mut len = 0u32;
    let rc = unsafe { GetCurrentPackageFullName(&mut len, std::ptr::null_mut()) };
    rc != APPMODEL_ERROR_NO_PACKAGE && (rc == 0 || rc == ERROR_INSUFFICIENT_BUFFER)
}

#[cfg(not(windows))]
pub fn is_msix_packaged() -> bool {
    false
}

/// Application theme preset. `Default` uses Light / True Windows 11 Dark via `dark_theme`;
/// the 5 additional curated themes override surfaces/accents and hide the Light/Dark switcher.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AppThemePreset {
    Default,
    MidnightBlue,
    OledBlack,
    NordFrost,
    SynthwaveGlass,
    EmeraldSlate,
}

impl Default for AppThemePreset {
    fn default() -> Self {
        Self::Default
    }
}

impl AppThemePreset {
    pub fn index(self) -> i32 {
        match self {
            Self::Default => 0,
            Self::MidnightBlue => 1,
            Self::OledBlack => 2,
            Self::NordFrost => 3,
            Self::SynthwaveGlass => 4,
            Self::EmeraldSlate => 5,
        }
    }

    pub fn from_index(idx: i32) -> Self {
        match idx {
            1 => Self::MidnightBlue,
            2 => Self::OledBlack,
            3 => Self::NordFrost,
            4 => Self::SynthwaveGlass,
            5 => Self::EmeraldSlate,
            _ => Self::Default,
        }
    }

    pub fn is_additional(self) -> bool {
        self != Self::Default
    }
}

/// Windows 11 DWM backdrop material (`DWMWA_SYSTEMBACKDROP_TYPE`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum WindowBackdropMode {
    Mica,
    Acrylic,
    Tabbed,
    Solid,
}

impl Default for WindowBackdropMode {
    fn default() -> Self {
        Self::Mica
    }
}

impl WindowBackdropMode {
    pub fn index(self) -> i32 {
        match self {
            Self::Mica => 0,
            Self::Acrylic => 1,
            Self::Tabbed => 2,
            Self::Solid => 3,
        }
    }

    pub fn from_index(idx: i32) -> Self {
        match idx {
            1 => Self::Acrylic,
            2 => Self::Tabbed,
            3 => Self::Solid,
            _ => Self::Mica,
        }
    }
}

/// Selectable colorful multi-resolution app icons embedded as Win32 resource IDs `1..=6`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AppIconStyle {
    Aurora,
    Ocean,
    Emerald,
    Sunset,
    Synthwave,
    Obsidian,
}

impl Default for AppIconStyle {
    fn default() -> Self {
        Self::Aurora
    }
}

impl AppIconStyle {
    pub fn index(self) -> i32 {
        match self {
            Self::Aurora => 0,
            Self::Ocean => 1,
            Self::Emerald => 2,
            Self::Sunset => 3,
            Self::Synthwave => 4,
            Self::Obsidian => 5,
        }
    }

    pub fn from_index(idx: i32) -> Self {
        match idx {
            1 => Self::Ocean,
            2 => Self::Emerald,
            3 => Self::Sunset,
            4 => Self::Synthwave,
            5 => Self::Obsidian,
            _ => Self::Aurora,
        }
    }

    /// Win32 embedded ICON resource identifier (`1..=6`).
    pub fn resource_id(self) -> usize {
        (self.index() + 1) as usize
    }
}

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
    /// Underlying raw string values for WE `combo` / DesktopHut `seg` options (empty = integer index).
    #[serde(default)]
    pub option_values: Vec<String>,
    #[serde(default)]
    pub folder: String,
}

/// Sentinel FPS cap value meaning "match the wallpaper's native/original frame rate"
/// (bypasses `global_fps_limit`, while still respecting battery throttle when unplugged).
pub const FPS_CAP_NATIVE: u32 = 255;

/// Isolated per-wallpaper customization (color grade, speed, fit, audio, and `LivelyProperties.json` overrides).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WallpaperCustomSettings {
    #[serde(default)]
    pub fit: FitMode,
    #[serde(default = "default_speed")]
    pub speed: f32,
    /// `0` = follow global FPS limit; `FPS_CAP_NATIVE` (255) = match original video FPS; otherwise `15`/`24`/`30`/`60`.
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PlaylistSource {
    Favorites,
    All,
    Video,
    Web,
}

impl Default for PlaylistSource {
    fn default() -> Self {
        Self::Favorites
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlaylistConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub source: PlaylistSource,
    #[serde(default = "default_30")]
    pub interval_minutes: u32,
    #[serde(default)]
    pub shuffle: bool,
    #[serde(default = "default_true")]
    pub pause_when_occluded: bool,
}

impl Default for PlaylistConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            source: PlaylistSource::Favorites,
            interval_minutes: 30,
            shuffle: false,
            pause_when_occluded: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScheduleConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_day_hour")]
    pub day_start_hour: u8,
    #[serde(default = "default_night_hour")]
    pub night_start_hour: u8,
    #[serde(default)]
    pub day_wallpaper_id: String,
    #[serde(default)]
    pub night_wallpaper_id: String,
    #[serde(default)]
    pub switch_app_theme: bool,
    #[serde(default = "default_day_theme")]
    pub day_theme_id: String,
    #[serde(default = "default_night_theme")]
    pub night_theme_id: String,
}

fn default_day_hour() -> u8 {
    7
}

fn default_night_hour() -> u8 {
    19
}

fn default_day_theme() -> String {
    "clean-light".into()
}

fn default_night_theme() -> String {
    "true-dark".into()
}

impl Default for ScheduleConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            day_start_hour: 7,
            night_start_hour: 19,
            day_wallpaper_id: String::new(),
            night_wallpaper_id: String::new(),
            switch_app_theme: false,
            day_theme_id: "clean-light".into(),
            night_theme_id: "true-dark".into(),
        }
    }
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
    #[serde(default = "default_true")]
    pub audio_reactive_input: bool,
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
            audio_reactive_input: true,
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

/// Monthly cadence (30 days) for silent background update checks on standalone builds.
pub const UPDATE_CHECK_INTERVAL_SECS: u64 = 30 * 24 * 3600;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdaterConfig {
    pub github_repo: String,
    pub include_prereleases: bool,
    pub check_on_studio_launch: bool,
    /// Unix timestamp (seconds) of the last automatic or manual update check.
    #[serde(default)]
    pub last_checked_unix: u64,
}

impl Default for UpdaterConfig {
    fn default() -> Self {
        Self {
            github_repo: DEFAULT_GITHUB_REPO.into(),
            include_prereleases: false,
            check_on_studio_launch: true,
            last_checked_unix: 0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    pub dark_theme: bool,
    pub accent_hex: String,
    #[serde(default)]
    pub active_theme_id: String,
    #[serde(default)]
    pub theme_preset: AppThemePreset,
    #[serde(default)]
    pub backdrop_mode: WindowBackdropMode,
    #[serde(default = "default_surface_opacity")]
    pub surface_opacity: u8,
    #[serde(default)]
    pub app_icon: AppIconStyle,
    #[serde(default)]
    pub studio_renderer: StudioRendererMode,
    #[serde(default)]
    pub default_fit: FitMode,
    pub profile: PerformanceProfile,
    pub engine_paused: bool,
    #[serde(default = "default_true")]
    pub start_engine_with_windows: bool,
    #[serde(default = "default_true")]
    pub exit_studio_to_zero_mb: bool,
    #[serde(default = "default_true")]
    pub show_tray_icon: bool,
    #[serde(default = "default_true")]
    pub show_resource_stats: bool,
    /// Condensed icon-only left sidebar rail toggle (persisted across launches).
    #[serde(default)]
    pub sidebar_collapsed: bool,
    pub monitor_mode: MonitorTopologyMode,
    pub active_layout_id: String,
    #[serde(default = "library::discover_default_folders")]
    pub wallpaper_folders: Vec<String>,
    #[serde(default)]
    pub wallpapers: Vec<WallpaperEntry>,
    /// Per-wallpaper isolated customization settings (keyed by wallpaper `id`).
    #[serde(default)]
    pub wallpaper_settings: HashMap<String, WallpaperCustomSettings>,
    pub monitors: Vec<MonitorWallpaperConfig>,
    #[serde(default = "default_layouts")]
    pub layouts: Vec<LayoutScene>,
    pub suspension: SuspensionConfig,
    pub updater: UpdaterConfig,
    #[serde(default)]
    pub playlist: PlaylistConfig,
    #[serde(default)]
    pub schedule: ScheduleConfig,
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
            active_theme_id: "true-dark".into(),
            theme_preset: AppThemePreset::Default,
            backdrop_mode: WindowBackdropMode::Solid,
            surface_opacity: 100,
            app_icon: AppIconStyle::Aurora,
            studio_renderer: StudioRendererMode::SoftwareZeroGpu,
            default_fit: FitMode::Fill,
            profile: PerformanceProfile::Balanced,
            engine_paused: false,
            start_engine_with_windows: true,
            exit_studio_to_zero_mb: true,
            show_tray_icon: true,
            show_resource_stats: true,
            sidebar_collapsed: false,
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
            playlist: PlaylistConfig::default(),
            schedule: ScheduleConfig::default(),
            custom_library_dir: None,
        }
    }
}

fn default_surface_opacity() -> u8 {
    92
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

pub fn discover_cache_dir() -> PathBuf {
    cache_root_dir().join("Discover")
}

#[cfg(windows)]
fn free_disk_bytes_for_path(path: &Path) -> Option<u64> {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetDiskFreeSpaceExW(
            lp_directory_name: *const u16,
            lp_free_bytes_available_to_caller: *mut u64,
            lp_total_number_of_bytes: *mut u64,
            lp_total_number_of_free_bytes: *mut u64,
        ) -> i32;
    }
    let mut probe = path.to_path_buf();
    while !probe.exists() {
        if !probe.pop() {
            break;
        }
    }
    let wide: Vec<u16> = probe
        .display()
        .to_string()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mut free_avail = 0u64;
    let mut total = 0u64;
    let mut total_free = 0u64;
    let ok = unsafe {
        GetDiskFreeSpaceExW(wide.as_ptr(), &mut free_avail, &mut total, &mut total_free)
    };
    if ok != 0 {
        Some(free_avail)
    } else {
        None
    }
}

#[cfg(not(windows))]
fn free_disk_bytes_for_path(_path: &Path) -> Option<u64> {
    None
}

fn measure_tree_bytes_and_files(path: &Path) -> (u64, usize) {
    if path.is_file() {
        let sz = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
        return (sz, 1);
    }
    let mut bytes = 0u64;
    let mut files = 0usize;
    if let Ok(rd) = fs::read_dir(path) {
        for e in rd.flatten() {
            let (b, f) = measure_tree_bytes_and_files(&e.path());
            bytes = bytes.saturating_add(b);
            files = files.saturating_add(f);
        }
    }
    (bytes, files)
}

fn copy_verified_recursive(
    src: &Path,
    dst: &Path,
    copied_bytes: &mut u64,
    total_bytes: u64,
    on_progress: &mut impl FnMut(f32, &str),
) -> std::io::Result<()> {
    if src.is_dir() {
        fs::create_dir_all(dst)?;
        for entry in fs::read_dir(src)?.flatten() {
            let sp = entry.path();
            let dp = dst.join(entry.file_name());
            copy_verified_recursive(&sp, &dp, copied_bytes, total_bytes, on_progress)?;
        }
    } else if src.is_file() {
        if let Some(p) = dst.parent() {
            fs::create_dir_all(p)?;
        }
        let expected = fs::metadata(src)?.len();
        let written = fs::copy(src, dst)?;
        if written != expected {
            let _ = fs::remove_file(dst);
            return Err(std::io::Error::new(
                std::io::ErrorKind::WriteZero,
                format!(
                    "Size mismatch copying {} ({written} != {expected})",
                    src.display()
                ),
            ));
        }
        *copied_bytes = copied_bytes.saturating_add(written);
        let frac = if total_bytes > 0 {
            (*copied_bytes as f32 / total_bytes as f32).clamp(0.05, 0.92)
        } else {
            0.5
        };
        let fname = src
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("file");
        on_progress(frac, &format!("Moving {fname}..."));
    }
    Ok(())
}

fn norm_win_dir(p: &Path) -> String {
    let s = p.display().to_string();
    let stripped = s.strip_prefix(r"\\?\").unwrap_or(&s);
    stripped
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_ascii_lowercase()
}

/// Safe, pre-flight-validated Managed Library migration (supports cross-drive `C:` -> `D:`,
/// progress streaming, copy-verify-cleanup, and automatic rollback if any file fails).
pub fn move_library_directory_with_progress(
    cfg: &mut AppConfig,
    new_dir: Option<PathBuf>,
    mut on_progress: impl FnMut(f32, &str),
) -> Result<PathBuf, String> {
    let old_dir = library_dir();
    let default_dir = default_library_dir();
    let target_dir = match new_dir {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => default_dir.clone(),
    };

    let old_norm = norm_win_dir(&old_dir);
    let new_norm = norm_win_dir(&target_dir);

    if old_norm == new_norm {
        return Ok(target_dir);
    }
    if new_norm.starts_with(&format!("{old_norm}\\")) {
        return Err("Target folder cannot be inside the current library folder.".into());
    }
    if old_norm.starts_with(&format!("{new_norm}\\")) {
        return Err("Target folder cannot be a parent of the current library folder.".into());
    }

    on_progress(0.03, "Checking target permissions & disk space...");
    if !dir_is_writable(&target_dir) {
        return Err(format!(
            "Target folder is not writable: {}",
            target_dir.display()
        ));
    }

    let entries: Vec<PathBuf> = if old_dir.is_dir() {
        fs::read_dir(&old_dir)
            .map_err(|e| format!("Cannot read current library folder: {e}"))?
            .flatten()
            .map(|e| e.path())
            .collect()
    } else {
        Vec::new()
    };

    let (total_bytes, total_files) = if old_dir.is_dir() {
        measure_tree_bytes_and_files(&old_dir)
    } else {
        (0, 0)
    };

    // Require free space >= total_bytes + 32 MB buffer when moving across different drives
    let same_drive = old_norm.get(0..2) == new_norm.get(0..2) && old_norm.as_bytes().get(1) == Some(&b':');
    if !same_drive && total_bytes > 0 {
        if let Some(free) = free_disk_bytes_for_path(&target_dir) {
            let needed = total_bytes.saturating_add(32 * 1024 * 1024);
            if free < needed {
                return Err(format!(
                    "Not enough free space on target drive ({:.1} MB needed, {:.1} MB available).",
                    needed as f64 / (1024.0 * 1024.0),
                    free as f64 / (1024.0 * 1024.0)
                ));
            }
        }
    }

    on_progress(
        0.06,
        &format!("Transferring {total_files} files ({:.1} MB)...", total_bytes as f64 / (1024.0 * 1024.0)),
    );

    // Phase 1: Rename (same volume) or Copy+Verify (cross-volume) while tracking every item for rollback
    let mut copied_pairs: Vec<(PathBuf, PathBuf)> = Vec::new();
    let mut renamed_pairs: Vec<(PathBuf, PathBuf)> = Vec::new();
    let mut copied_bytes = 0u64;
    let total_items = entries.len().max(1);

    for (idx, sp) in entries.iter().enumerate() {
        let Some(fname) = sp.file_name() else {
            continue;
        };
        let dp = target_dir.join(fname);
        if dp.exists() {
            // Skip overwriting an identical pre-existing item only if safe; clean stale partial target
            if dp.is_dir() {
                let _ = fs::remove_dir_all(&dp);
            } else {
                let _ = fs::remove_file(&dp);
            }
        }

        if same_drive && fs::rename(sp, &dp).is_ok() {
            renamed_pairs.push((sp.clone(), dp));
            let frac = 0.08 + 0.84 * ((idx + 1) as f32 / total_items as f32);
            on_progress(frac, &format!("Moved {}", fname.to_string_lossy()));
        } else {
            if let Err(e) = copy_verified_recursive(
                sp,
                &dp,
                &mut copied_bytes,
                total_bytes,
                &mut on_progress,
            ) {
                // Rollback EVERY partial copy & rename so old library stays 100% intact!
                on_progress(0.95, "Transfer failed — rolling back safely...");
                for (_, dst) in copied_pairs.iter().rev() {
                    if dst.is_dir() {
                        let _ = fs::remove_dir_all(dst);
                    } else {
                        let _ = fs::remove_file(dst);
                    }
                }
                if dp.is_dir() {
                    let _ = fs::remove_dir_all(&dp);
                } else {
                    let _ = fs::remove_file(&dp);
                }
                for (orig, moved) in renamed_pairs.iter().rev() {
                    let _ = fs::rename(moved, orig);
                }
                return Err(format!("Failed moving {}: {e}", sp.display()));
            }
            copied_pairs.push((sp.clone(), dp));
        }
    }

    // Phase 2: All copies verified! Remove copied source items cleanly.
    on_progress(0.94, "Finalizing & cleaning up old location...");
    for (src, _) in &copied_pairs {
        if src.is_dir() {
            let _ = fs::remove_dir_all(src);
        } else {
            let _ = fs::remove_file(src);
        }
    }

    let old_prefix = format!(
        "{}\\",
        old_dir.display().to_string().trim_end_matches(['\\', '/'])
    );
    let new_prefix = format!(
        "{}\\",
        target_dir
            .display()
            .to_string()
            .trim_end_matches(['\\', '/'])
    );
    for w in &mut cfg.wallpapers {
        if w.source
            .to_ascii_lowercase()
            .starts_with(&old_prefix.to_ascii_lowercase())
        {
            let tail = &w.source[old_prefix.len()..];
            w.source = format!("{new_prefix}{tail}");
        } else if w
            .source
            .eq_ignore_ascii_case(old_dir.display().to_string().trim_end_matches(['\\', '/']))
        {
            w.source = target_dir.display().to_string();
        }
    }

    let is_default = new_norm == norm_win_dir(&default_dir);
    if is_default {
        cfg.custom_library_dir = None;
        set_active_library_dir_override(None);
    } else {
        let s = target_dir.display().to_string();
        cfg.custom_library_dir = Some(s.clone());
        set_active_library_dir_override(Some(&s));
    }
    let _ = cfg.save();
    on_progress(1.0, "Library moved cleanly");
    Ok(target_dir)
}

/// Synchronous wrapper for tests and CLI helpers.
pub fn move_library_directory(
    cfg: &mut AppConfig,
    new_dir: Option<PathBuf>,
) -> Result<PathBuf, String> {
    move_library_directory_with_progress(cfg, new_dir, |_, _| {})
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
    /// Keeps legacy `profile` field synchronized with `global_fps_limit` (single source of truth).
    pub fn sync_profile_from_fps(&mut self) {
        self.profile = match self.suspension.global_fps_limit {
            0..=18 => PerformanceProfile::UltraLightweight,
            19..=36 => PerformanceProfile::Balanced,
            _ => PerformanceProfile::VisualExperience,
        };
    }

    pub fn load_or_default() -> Self {
        let _ = library::seed_bundled_wallpapers_if_needed();
        let path = config_path();
        if let Ok(raw) = fs::read_to_string(&path) {
            if let Ok(mut cfg) = toml::from_str::<AppConfig>(&raw) {
                set_active_library_dir_override(cfg.custom_library_dir.as_deref());
                if cfg.updater.github_repo == "owner/wallpaper-studio"
                    || cfg.updater.github_repo == "owner/LivelyDreams"
                {
                    cfg.updater.github_repo = DEFAULT_GITHUB_REPO.into();
                }
                if cfg.active_theme_id.trim().is_empty() {
                    cfg.active_theme_id =
                        themes::theme_id_from_legacy(cfg.theme_preset, cfg.dark_theme).to_string();
                }
                // Enforce safe non-placebo invariants across upgraded configs
                cfg.show_tray_icon = true;
                cfg.exit_studio_to_zero_mb = true;
                cfg.suspension.hardware_video_decode = true;
                cfg.suspension.pause_on_session_lock = true;
                cfg.suspension.web_disk_cache = false;
                cfg.studio_renderer = StudioRendererMode::SoftwareZeroGpu;
                cfg.backdrop_mode = WindowBackdropMode::Solid;
                cfg.surface_opacity = 100;
                cfg.sync_profile_from_fps();

                merge_scanned_wallpapers(&mut cfg.wallpapers, &cfg.wallpaper_folders);
                cfg.prune_wallpaper_settings();
                for w in &cfg.wallpapers {
                    if !cfg.wallpaper_settings.contains_key(&w.id) {
                        let loaded = library::package_dir_for_source(&w.source)
                            .and_then(|d| library::load_wallpaper_settings_at_dir(&d))
                            .or_else(|| library::load_wallpaper_settings_file(&w.id));
                        if let Some(s) = loaded {
                            if s != WallpaperCustomSettings::default() || !s.lively_overrides.is_empty() {
                                cfg.wallpaper_settings.insert(w.id.clone(), s);
                            }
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

    /// Number of wallpapers currently matching the active Auto-Cycling Playlist source.
    pub fn playlist_candidate_count(&self) -> usize {
        let src = self.playlist.source;
        self.wallpapers
            .iter()
            .filter(|w| match src {
                PlaylistSource::Favorites => w.favorite,
                PlaylistSource::All => true,
                PlaylistSource::Video => w.kind == WallpaperKind::Video,
                PlaylistSource::Web => w.kind == WallpaperKind::WebHelper,
            })
            .count()
    }

    /// Human-readable label for the selected Auto-Cycling Playlist source.
    pub fn playlist_source_label(&self) -> &'static str {
        match self.playlist.source {
            PlaylistSource::Favorites => "Favorites",
            PlaylistSource::All => "All Wallpapers",
            PlaylistSource::Video => "Videos",
            PlaylistSource::Web => "Web",
        }
    }

    /// Persists isolated settings for a single wallpaper into `AppConfig` AND its package `settings.json`.
    pub fn set_settings_for(&mut self, wallpaper_id: &str, settings: WallpaperCustomSettings) {
        if let Some(pkg_dir) = library::find_managed_package_dir_by_id(wallpaper_id) {
            let _ = library::save_wallpaper_settings_at_dir(&pkg_dir, &settings);
        } else if let Some(wp) = self.wallpapers.iter().find(|w| w.id == wallpaper_id) {
            if let Some(pkg_dir) = library::package_dir_for_source(&wp.source) {
                let _ = library::save_wallpaper_settings_at_dir(&pkg_dir, &settings);
            } else {
                let _ = library::save_wallpaper_settings_file(wallpaper_id, &settings);
            }
        } else {
            let _ = library::save_wallpaper_settings_file(wallpaper_id, &settings);
        }
        self.wallpaper_settings
            .insert(wallpaper_id.to_string(), settings);
    }

    /// Resets ONLY Performance & Playback rules to clean Lively-style defaults.
    pub fn reset_performance_defaults(&mut self) {
        self.profile = PerformanceProfile::Balanced;
        self.suspension = SuspensionConfig::default();
        self.default_fit = FitMode::Fill;
        self.sync_profile_from_fps();
    }

    /// Prunes orphaned or default-only entries from `wallpaper_settings` so `config.toml` stays tiny.
    pub fn prune_wallpaper_settings(&mut self) {
        let valid_ids: HashSet<String> = self.wallpapers.iter().map(|w| w.id.clone()).collect();
        let def = WallpaperCustomSettings::default();
        self.wallpaper_settings.retain(|k, v| {
            valid_ids.contains(k) && (v != &def || !v.lively_overrides.is_empty())
        });
    }

    pub fn rescan_library(&mut self) -> usize {
        set_active_library_dir_override(self.custom_library_dir.as_deref());
        merge_scanned_wallpapers(&mut self.wallpapers, &self.wallpaper_folders);
        self.prune_wallpaper_settings();
        let _ = self.save();
        self.wallpapers.len()
    }

    pub fn save(&self) -> std::io::Result<()> {
        set_active_library_dir_override(self.custom_library_dir.as_deref());
        let dir = app_data_dir();
        fs::create_dir_all(&dir)?;
        fs::create_dir_all(library_dir())?;
        let mut slim = self.clone();
        slim.prune_wallpaper_settings();
        let data = toml::to_string_pretty(&slim)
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
        assert_eq!(cfg.suspension.focused_app_pause, PauseAction::PauseMaximized);
    }

    #[test]
    fn prunes_default_and_orphaned_wallpaper_settings() {
        let mut cfg = AppConfig::default();
        cfg.wallpapers.push(WallpaperEntry {
            id: "vid-test".into(),
            name: "Test".into(),
            kind: WallpaperKind::Video,
            source: "test.mp4".into(),
            codec_label: "MP4".into(),
            resolution: "1080p".into(),
            default_fps: 30,
            est_ram_mb: 20.0,
            favorite: false,
            accent_hex: "#38BDF8".into(),
            entry_file: None,
            thumb_file: None,
            preview_file: None,
            managed: true,
            is_interactive: false,
        });
        cfg.wallpaper_settings
            .insert("orphan".into(), WallpaperCustomSettings::default());
        cfg.wallpaper_settings
            .insert("vid-test".into(), WallpaperCustomSettings::default());
        cfg.prune_wallpaper_settings();
        assert!(cfg.wallpaper_settings.is_empty());

        let mut custom = WallpaperCustomSettings::default();
        custom.speed = 4.0;
        cfg.wallpaper_settings.insert("vid-test".into(), custom);
        cfg.prune_wallpaper_settings();
        assert_eq!(cfg.wallpaper_settings.len(), 1);
    }
}
