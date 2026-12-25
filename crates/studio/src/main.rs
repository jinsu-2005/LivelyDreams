#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod gif89a;
mod thumbnails;
mod transcode;
mod updater;
mod watcher;

use slint::{
    Color, Image, Model, ModelRc, SharedString, Timer, TimerMode, VecModel,
};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;
use studio_core::library::{load_lively_properties, save_wallpaper_settings_file};
use studio_core::{
    app_data_dir, default_library_dir, is_msix_packaged, library_dir,
    move_library_directory_with_progress, thumb_cache_dir, AppConfig, AppIconStyle,
    AppThemePreset, BatteryAction, FitMode, LivelyPropDef, LivelyPropKind, MonitorTopologyMode,
    PauseAction, PropValue, StudioRendererMode, VideoResolutionCap, WallpaperCustomSettings,
    WallpaperEntry, WallpaperKind, WebInputMode, WindowBackdropMode, APP_USER_MODEL_ID,
    APP_VERSION, STORE_PRODUCT_ID,
};
use studio_ipc::pipe::send_command;
use studio_ipc::{EngineCommand, EngineResponse};
use thumbnails::{
    extract_animated_preview, render_wallpaper_thumbnail, rgba_to_image, AnimatedPreview,
    PreviewGrade, ANIM_H, ANIM_W,
};
use transcode::{
    attach_file_drop_handler, import_any_path_batch, pick_file_dialog, pick_folder_dialog,
    probe_video_info, validate_web_wallpaper_folder, OptimizePreset,
};
use watcher::{open_and_select_in_explorer, LibraryWatcher};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWINDOWATTRIBUTE, DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR,
    DWMWA_TEXT_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE,
};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegSetValueExW, HKEY_CURRENT_USER, KEY_SET_VALUE,
    REG_SZ,
};
use windows::Win32::UI::Shell::{SetCurrentProcessExplicitAppUserModelID, ShellExecuteW};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, GetSystemMetrics, IsIconic, LoadImageW, SendMessageW, ICON_BIG, ICON_SMALL,
    IMAGE_ICON, LR_SHARED, SM_CXICON, SM_CXSMICON, SM_CYICON, SM_CYSMICON, SW_SHOWNORMAL,
    WM_SETICON,
};

slint::include_modules!();

struct CachedAnim {
    images: Vec<Image>,
    frame_ms: u32,
}

/// Lean UI thumbnail cache:
/// - Static posters cached at 384x216 (disk-backed via `.poster` files)
/// - Animated hover previews capped to ONLY 2 wallpapers in RAM (0 MB at idle startup!)
struct StudioCache {
    thumbs: HashMap<String, Image>,
    anim_clips: HashMap<String, CachedAnim>,
    anim_order: VecDeque<String>,
    anim_inflight: HashSet<String>,
    anim_empty: HashSet<String>,
}

impl StudioCache {
    fn new() -> Self {
        Self {
            thumbs: HashMap::new(),
            anim_clips: HashMap::new(),
            anim_order: VecDeque::new(),
            anim_inflight: HashSet::new(),
            anim_empty: HashSet::new(),
        }
    }

    fn get_thumb(&mut self, wp: &WallpaperEntry) -> Image {
        if let Some(img) = self.thumbs.get(&wp.id) {
            return img.clone();
        }
        let img = render_wallpaper_thumbnail(wp, 384, 216, PreviewGrade::default());
        self.thumbs.insert(wp.id.clone(), img.clone());
        img
    }

    fn clear_all(&mut self) {
        self.thumbs.clear();
        self.anim_clips.clear();
        self.anim_order.clear();
        self.anim_inflight.clear();
        self.anim_empty.clear();
    }

    fn release_hover_memory(&mut self) {
        self.anim_inflight.clear();
        while self.anim_order.len() > 2 {
            if let Some(old) = self.anim_order.pop_front() {
                self.anim_clips.remove(&old);
            }
        }
    }

    fn insert_anim(&mut self, id: String, preview: Option<AnimatedPreview>) {
        self.anim_inflight.remove(&id);
        let Some(preview) = preview else {
            self.anim_empty.insert(id);
            return;
        };
        if preview.frames.len() < 2 {
            self.anim_empty.insert(id);
            return;
        }
        let images: Vec<Image> = preview
            .frames
            .iter()
            .map(|r| rgba_to_image(r, ANIM_W, ANIM_H))
            .collect();
        self.anim_clips.insert(
            id.clone(),
            CachedAnim {
                images,
                frame_ms: preview.frame_ms.clamp(45, 220),
            },
        );
        self.anim_order.retain(|x| x != &id);
        self.anim_order.push_back(id);
        while self.anim_order.len() > 2 {
            if let Some(old) = self.anim_order.pop_front() {
                self.anim_clips.remove(&old);
            }
        }
    }
}

/// Diff-cache for telemetry updates so Slint never redraws or reallocates models when idle/unchanged!
#[derive(Default)]
struct TelemetryUiCache {
    last_summary: String,
    last_monitors: Vec<(String, String, bool)>,
    last_components: Vec<(String, String, String, String)>,
}

fn main() -> Result<(), slint::PlatformError> {
    set_process_app_user_model_id();
    let initial_cfg = AppConfig::load_or_default();

    if std::env::var_os("SLINT_BACKEND").is_none() {
        // Default Adaptive & Software modes to Slint's 0% GPU software renderer:
        // pixel-identical 2D Fluent UI with ~45 MB lower RAM (no OpenGL/Skia driver bloat!).
        let want_sw = initial_cfg.studio_renderer != StudioRendererMode::Hardware;
        if want_sw {
            std::env::set_var("SLINT_BACKEND", "winit-software");
        }
    }

    ensure_engine_running();

    let cfg = Rc::new(RefCell::new(match send_command(&EngineCommand::GetConfig) {
        Ok(EngineResponse::Config(c)) => c,
        _ => initial_cfg,
    }));
    let cache = Rc::new(RefCell::new(StudioCache::new()));
    let telem_cache = Rc::new(RefCell::new(TelemetryUiCache::default()));
    let cust_lively_defs: Rc<RefCell<Vec<LivelyPropDef>>> = Rc::new(RefCell::new(Vec::new()));
    let toast_timer = Rc::new(Timer::default());
    let watcher_holder: Rc<RefCell<Option<LibraryWatcher>>> = Rc::new(RefCell::new(None));

    // Event-driven hover timers:
    // - `hover_debounce_timer` (160ms single-shot) prevents decoding cards when sweeping mouse across gallery
    // - `hover_anim_timer` runs ONLY while actively hovering a card with decoded frames -> 0% idle CPU/GPU!
    let hover_debounce_timer = Rc::new(Timer::default());
    let hover_anim_timer = Rc::new(Timer::default());
    let hover_tick = Rc::new(RefCell::new(0usize));
    let hover_gen = Arc::new(AtomicU64::new(0));

    // Latest-request-only cancellable preview extractor (ZERO FIFO backlog, ZERO busy polling!)
    let preview_slot: Arc<(Mutex<Option<(u64, WallpaperEntry)>>, Condvar)> =
        Arc::new((Mutex::new(None), Condvar::new()));

    let ui = AppWindow::new()?;
    let store_build = is_msix_packaged();
    ui.set_app_version(format!("v{APP_VERSION}").into());
    ui.set_install_path(app_data_dir().display().to_string().into());
    ui.set_is_store_build(store_build);
    sync_library_path_ui(&ui);

    // Register zero-poll ReadDirectoryChangesW auto-sync bridge for library & watched folders
    struct WatcherBridge {
        ui: slint::Weak<AppWindow>,
        cfg: Rc<RefCell<AppConfig>>,
        cache: Rc<RefCell<StudioCache>>,
    }
    thread_local! {
        static WATCHER_BRIDGE: RefCell<Option<WatcherBridge>> = const { RefCell::new(None) };
    }
    WATCHER_BRIDGE.with(|b| {
        *b.borrow_mut() = Some(WatcherBridge {
            ui: ui.as_weak(),
            cfg: cfg.clone(),
            cache: cache.clone(),
        });
    });
    let watcher_notify: Arc<dyn Fn() + Send + Sync> = Arc::new(|| {
        let _ = slint::invoke_from_event_loop(|| {
            WATCHER_BRIDGE.with(|b| {
                let borrow = b.borrow();
                let Some(br) = borrow.as_ref() else { return };
                let Some(ui) = br.ui.upgrade() else { return };
                if ui.get_library_move_busy() || ui.get_import_busy() {
                    return;
                }
                let new_cfg = match send_command(&EngineCommand::RescanLibrary) {
                    Ok(EngineResponse::Config(c)) => c,
                    _ => {
                        let mut c = br.cfg.borrow_mut();
                        let _ = c.rescan_library();
                        c.clone()
                    }
                };
                *br.cfg.borrow_mut() = new_cfg;
                sync_ui_from_config(&ui, &br.cfg.borrow(), &mut br.cache.borrow_mut());
            });
        });
    });
    restart_library_watcher(&watcher_holder, &cfg.borrow(), &watcher_notify);

    // Spawn cancellable preview worker pushing decoded frames straight into Slint's event loop
    {
        let slot = preview_slot.clone();
        let gen_atom = hover_gen.clone();
        let ui_weak_worker = ui.as_weak();
        let cache_ptr = cache.clone();
        let cfg_ptr = cfg.clone();
        let anim_timer_ptr = hover_anim_timer.clone();
        let tick_ptr = hover_tick.clone();

        // Store UI-thread completion sink via thread-local so invoke_from_event_loop can access Rc state cleanly!
        struct PreviewReadyBridge {
            ui: slint::Weak<AppWindow>,
            cfg: Rc<RefCell<AppConfig>>,
            cache: Rc<RefCell<StudioCache>>,
            anim_timer: Rc<Timer>,
            tick: Rc<RefCell<usize>>,
            gen: Arc<AtomicU64>,
        }
        thread_local! {
            static PREVIEW_BRIDGE: RefCell<Option<PreviewReadyBridge>> = const { RefCell::new(None) };
        }
        PREVIEW_BRIDGE.with(|b| {
            *b.borrow_mut() = Some(PreviewReadyBridge {
                ui: ui_weak_worker,
                cfg: cfg_ptr,
                cache: cache_ptr,
                anim_timer: anim_timer_ptr,
                tick: tick_ptr,
                gen: gen_atom.clone(),
            });
        });

        std::thread::Builder::new()
            .name("anim-preview".into())
            .spawn(move || loop {
                let req = {
                    let (lock, cvar) = &*slot;
                    let mut guard = match lock.lock() {
                        Ok(g) => g,
                        Err(_) => return,
                    };
                    while guard.is_none() {
                        guard = match cvar.wait(guard) {
                            Ok(g) => g,
                            Err(_) => return,
                        };
                    }
                    guard.take()
                };
                let Some((req_gen, wp)) = req else { continue };
                if gen_atom.load(Ordering::Relaxed) != req_gen {
                    continue;
                }
                let cancel_fn = || gen_atom.load(Ordering::Relaxed) != req_gen;
                let decoded = extract_animated_preview(&wp, &cancel_fn);
                if cancel_fn() {
                    continue;
                }
                let wp_id = wp.id.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    PREVIEW_BRIDGE.with(|b| {
                        let borrow = b.borrow();
                        let Some(br) = borrow.as_ref() else { return };
                        let mut c = br.cache.borrow_mut();
                        c.insert_anim(wp_id.clone(), decoded);
                        drop(c);
                        if br.gen.load(Ordering::Relaxed) != req_gen {
                            return;
                        }
                        let Some(ui) = br.ui.upgrade() else { return };
                        if ui.get_preview_paused() || ui.get_active_nav() != 0 {
                            return;
                        }
                        let hov = ui.get_hovered_wp_idx();
                        if hov < 0 {
                            return;
                        }
                        let visible = filtered_wallpapers(
                            &br.cfg.borrow(),
                            ui.get_wp_filter(),
                            ui.get_wp_search().as_str(),
                        );
                        if visible.get(hov as usize).map(|w| w.id == wp_id).unwrap_or(false) {
                            start_hover_playback_timer(
                                &ui,
                                &br.cfg,
                                &br.cache,
                                &br.anim_timer,
                                &br.tick,
                                &wp_id,
                                hov as usize,
                            );
                        }
                    });
                });
            })
            .ok();
    }

    // CLI overrides for instant debugging & screenshot captures
    if let Some(filter_arg) = std::env::args().skip_while(|a| a != "--filter").nth(1) {
        let idx = match filter_arg.as_str() {
            "favorites" => 1,
            "video" => 2,
            "web" => 3,
            "interactive" => 4,
            _ => 0,
        };
        ui.set_wp_filter(idx);
    }

    sync_ui_from_config(&ui, &cfg.borrow(), &mut cache.borrow_mut());

    if let Some(t) = std::env::args().skip_while(|a| a != "--theme").nth(1) {
        match t.as_str() {
            "light" => ui.set_dark_theme(false),
            "dark" => ui.set_dark_theme(true),
            _ => {}
        }
    }

    refresh_telemetry(&ui, &mut telem_cache.borrow_mut(), true);

    // Apply Win11 titlebar theme + Mica/Acrylic glass + custom app icon (WM_SETICON) + WM_DROPFILES
    let init_dark = ui.get_dark_theme();
    let init_preset = cfg.borrow().theme_preset;
    let init_backdrop = cfg.borrow().backdrop_mode;
    let init_icon = cfg.borrow().app_icon;
    let drop_ui_weak = ui.as_weak();
    let init_timer = Timer::default();
    init_timer.start(TimerMode::SingleShot, Duration::from_millis(80), move || {
        apply_win11_window_chrome(init_preset, init_dark, init_backdrop, init_icon);
        let weak_cb = drop_ui_weak.clone();
        attach_file_drop_handler("LivelyDreams", move |path| {
            let w = weak_cb.clone();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = w.upgrade() {
                    populate_import_modal_from_path(&ui, &path);
                    ui.set_import_modal_open(true);
                }
            });
        });
    });

    // Optional CLI --view launcher (0 = Wallpapers, 1 = Settings, 2 = Themes, 3 = About)
    if let Some(view_arg) = std::env::args().skip_while(|a| a != "--view").nth(1) {
        match view_arg.as_str() {
            "wallpapers" => ui.set_active_nav(0),
            "settings" | "general" => {
                ui.set_active_nav(1);
                ui.set_settings_expanded(true);
                ui.set_settings_tab(0);
            }
            "performance" => {
                ui.set_active_nav(1);
                ui.set_settings_expanded(true);
                ui.set_settings_tab(1);
            }
            "wallpaper-settings" | "playback" => {
                ui.set_active_nav(1);
                ui.set_settings_expanded(true);
                ui.set_settings_tab(2);
            }
            "display" | "library" | "storage" => {
                ui.set_active_nav(1);
                ui.set_settings_expanded(true);
                ui.set_settings_tab(3);
            }
            "themes" => {
                ui.set_active_nav(2);
            }
            "about" | "updates" => {
                ui.set_active_nav(3);
            }
            "dropdown" => {
                ui.set_active_nav(1);
                ui.set_settings_expanded(true);
                ui.set_settings_tab(1);
                ui.set_picker_target("battery-action".into());
                ui.set_picker_title("On Battery Power".into());
                ui.set_picker_options(ModelRc::new(VecModel::from(vec![
                    SharedString::from("Pause & Release"),
                    SharedString::from("Throttle 15 FPS"),
                    SharedString::from("Keep Playing"),
                ])));
                ui.set_picker_selected(ui.get_battery_action_index());
                ui.set_picker_focused_idx(ui.get_battery_action_index());
                ui.set_picker_anchor_x(920.0);
                ui.set_picker_anchor_y(320.0);
                ui.set_picker_anchor_w(204.0);
                ui.set_picker_anchor_h(34.0);
                ui.set_picker_open(true);
            }
            "import" => {
                ui.set_active_nav(0);
                if let Some(p) = std::env::args().skip_while(|a| a != "--import-file").nth(1) {
                    let pb = PathBuf::from(p);
                    if pb.exists() {
                        populate_import_modal_from_path(&ui, &pb);
                    }
                }
                ui.set_import_modal_open(true);
            }
            "customize" => {
                ui.set_active_nav(0);
                let visible = filtered_wallpapers(
                    &cfg.borrow(),
                    ui.get_wp_filter(),
                    ui.get_wp_search().as_str(),
                );
                let match_name = std::env::args()
                    .skip_while(|a| a != "--customize-name")
                    .nth(1)
                    .map(|s| s.to_ascii_lowercase());
                let target = if let Some(q) = match_name {
                    visible
                        .iter()
                        .find(|w| {
                            w.name.to_ascii_lowercase().contains(&q)
                                || w.id.to_ascii_lowercase().contains(&q)
                        })
                        .cloned()
                } else {
                    visible
                        .iter()
                        .find(|w| w.kind == WallpaperKind::WebHelper)
                        .or_else(|| visible.first())
                        .cloned()
                };
                if let Some(wp) = target {
                    open_customize_for_wp(&ui, &cfg.borrow(), &wp, &cust_lively_defs);
                }
            }
            _ => {}
        }
    }

    // Calm 2-second diffed engine telemetry refresh (skips entirely when window is minimized!)
    let telem_timer = Timer::default();
    let telem_ui = ui.as_weak();
    let telem_cache_t = telem_cache.clone();
    telem_timer.start(TimerMode::Repeated, Duration::from_secs(2), move || {
        if is_studio_window_minimized() {
            return;
        }
        if let Some(ui) = telem_ui.upgrade() {
            refresh_telemetry(&ui, &mut telem_cache_t.borrow_mut(), false);
        }
    });

    // ==================== AUTO-DISMISSING TOAST & GLOBAL CALLBACKS ====================
    {
        let toast_timer = toast_timer.clone();
        let ui_weak = ui.as_weak();
        ui.on_dismiss_toast(move || {
            toast_timer.stop();
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_status_toast("".into());
                ui.set_toast_is_error(false);
            }
        });
    }

    {
        let toast_timer = toast_timer.clone();
        let ui_weak = ui.as_weak();
        ui.on_set_toast_hovered(move |hovered| {
            if hovered {
                toast_timer.stop();
            } else if let Some(ui) = ui_weak.upgrade() {
                if !ui.get_status_toast().is_empty() {
                    let w = ui.as_weak();
                    toast_timer.start(TimerMode::SingleShot, Duration::from_millis(1800), move || {
                        if let Some(u) = w.upgrade() {
                            if !u.get_toast_hovered() {
                                u.set_status_toast("".into());
                                u.set_toast_is_error(false);
                            }
                        }
                    });
                }
            }
        });
    }

    {
        let cfg = cfg.clone();
        let telem_cache = telem_cache.clone();
        let ui_weak = ui.as_weak();
        ui.on_toggle_pause(move || {
            let next = {
                let mut c = cfg.borrow_mut();
                c.engine_paused = !c.engine_paused;
                let _ = c.save();
                c.engine_paused
            };
            let _ = send_command(&EngineCommand::SetPaused(next));
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_engine_paused(next);
                refresh_telemetry(&ui, &mut telem_cache.borrow_mut(), true);
            }
        });
    }

    {
        let cfg = cfg.clone();
        let cache = cache.clone();
        let telem_cache = telem_cache.clone();
        let toast_timer = toast_timer.clone();
        let ui_weak = ui.as_weak();
        ui.on_stop_wallpaper(move || {
            let mon_idx = ui_weak
                .upgrade()
                .map(|u| u.get_active_monitor_index().max(0) as u32)
                .unwrap_or(0);
            {
                let mut c = cfg.borrow_mut();
                c.engine_paused = false;
                if let Some(m) = c.monitors.first_mut() {
                    m.wallpaper_id = "none".into();
                }
                let _ = c.save();
            }
            let _ = send_command(&EngineCommand::StopWallpaper {
                monitor_index: mon_idx,
            });
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_engine_paused(false);
                ui.set_has_active_live_wp(false);
                sync_ui_from_config(&ui, &cfg.borrow(), &mut cache.borrow_mut());
                show_toast(&ui, &toast_timer, "Wallpaper cleared (0% GPU)", false);
                refresh_telemetry(&ui, &mut telem_cache.borrow_mut(), true);
            }
        });
    }

    {
        let cfg = cfg.clone();
        let ui_weak = ui.as_weak();
        ui.on_toggle_theme(move || {
            let (preset, next, backdrop, icon) = {
                let mut c = cfg.borrow_mut();
                c.theme_preset = AppThemePreset::Default;
                c.dark_theme = !c.dark_theme;
                let _ = c.save();
                let _ = send_command(&EngineCommand::ApplyFullConfig(c.clone()));
                (c.theme_preset, c.dark_theme, c.backdrop_mode, c.app_icon)
            };
            apply_win11_window_chrome(preset, next, backdrop, icon);
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_theme_preset(0);
                ui.set_dark_theme(next);
            }
        });
    }

    {
        let cfg = cfg.clone();
        let ui_weak = ui.as_weak();
        ui.on_select_theme_mode(move |dark| {
            let (backdrop, icon) = {
                let mut c = cfg.borrow_mut();
                c.theme_preset = AppThemePreset::Default;
                c.dark_theme = dark;
                let _ = c.save();
                let _ = send_command(&EngineCommand::ApplyFullConfig(c.clone()));
                (c.backdrop_mode, c.app_icon)
            };
            apply_win11_window_chrome(AppThemePreset::Default, dark, backdrop, icon);
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_theme_preset(0);
                ui.set_dark_theme(dark);
            }
        });
    }

    {
        let cfg = cfg.clone();
        let ui_weak = ui.as_weak();
        ui.on_select_theme_preset(move |idx| {
            let preset = AppThemePreset::from_index(idx);
            let (dark, backdrop, icon) = {
                let mut c = cfg.borrow_mut();
                c.theme_preset = preset;
                let _ = c.save();
                let _ = send_command(&EngineCommand::ApplyFullConfig(c.clone()));
                (c.dark_theme, c.backdrop_mode, c.app_icon)
            };
            apply_win11_window_chrome(preset, dark, backdrop, icon);
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_theme_preset(preset.index());
            }
        });
    }

    {
        let cfg = cfg.clone();
        let ui_weak = ui.as_weak();
        ui.on_select_backdrop_mode(move |idx| {
            let mode = WindowBackdropMode::from_index(idx);
            let (preset, dark, icon) = {
                let mut c = cfg.borrow_mut();
                c.backdrop_mode = mode;
                let _ = c.save();
                (c.theme_preset, c.dark_theme, c.app_icon)
            };
            apply_win11_window_chrome(preset, dark, mode, icon);
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_backdrop_mode_index(mode.index());
            }
        });
    }

    {
        let cfg = cfg.clone();
        ui.on_update_surface_opacity(move |pct| {
            let clamped = pct.clamp(70, 100) as u8;
            let mut c = cfg.borrow_mut();
            c.surface_opacity = clamped;
            let _ = c.save();
        });
    }

    {
        let cfg = cfg.clone();
        let toast_timer = toast_timer.clone();
        let ui_weak = ui.as_weak();
        ui.on_select_app_icon(move |idx| {
            let style = AppIconStyle::from_index(idx);
            let (preset, dark, backdrop) = {
                let mut c = cfg.borrow_mut();
                c.app_icon = style;
                let _ = c.save();
                let _ = send_command(&EngineCommand::ApplyFullConfig(c.clone()));
                (c.theme_preset, c.dark_theme, c.backdrop_mode)
            };
            apply_win11_window_chrome(preset, dark, backdrop, style);
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_app_icon_index(style.index());
                show_toast(&ui, &toast_timer, "App icon updated across window & tray", false);
            }
        });
    }

    {
        let cfg = cfg.clone();
        let ui_weak = ui.as_weak();
        ui.on_select_accent(move |color| {
            let hex = format!("#{:02X}{:02X}{:02X}", color.red(), color.green(), color.blue());
            {
                let mut c = cfg.borrow_mut();
                c.accent_hex = hex;
                let _ = c.save();
                let _ = send_command(&EngineCommand::ApplyFullConfig(c.clone()));
            }
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_accent_color(color);
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        ui.on_cycle_active_monitor(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            let mons = ui.get_monitors();
            let count = mons.row_count();
            if count <= 1 {
                return;
            }
            let next = ((ui.get_active_monitor_index() + 1) as usize) % count;
            ui.set_active_monitor_index(next as i32);
            if let Some(m) = mons.row_data(next) {
                ui.set_active_monitor_label(m.name);
            }
        });
    }

    {
        let cfg = cfg.clone();
        let cache = cache.clone();
        let ui_weak = ui.as_weak();
        let hover_debounce = hover_debounce_timer.clone();
        let hover_anim = hover_anim_timer.clone();
        let hover_gen = hover_gen.clone();
        ui.on_set_wp_filter(move |f| {
            hover_gen.fetch_add(1, Ordering::Relaxed);
            hover_debounce.stop();
            hover_anim.stop();
            cache.borrow_mut().release_hover_memory();
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_wp_filter(f);
                ui.set_hovered_wp_idx(-1);
                rebuild_gallery_model(&ui, &cfg.borrow(), &mut cache.borrow_mut());
            }
        });
    }

    {
        let cfg = cfg.clone();
        let cache = cache.clone();
        let ui_weak = ui.as_weak();
        let hover_debounce = hover_debounce_timer.clone();
        let hover_anim = hover_anim_timer.clone();
        let hover_gen = hover_gen.clone();
        ui.on_search_wallpapers(move |q| {
            hover_gen.fetch_add(1, Ordering::Relaxed);
            hover_debounce.stop();
            hover_anim.stop();
            cache.borrow_mut().release_hover_memory();
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_wp_search(q);
                ui.set_hovered_wp_idx(-1);
                rebuild_gallery_model(&ui, &cfg.borrow(), &mut cache.borrow_mut());
            }
        });
    }

    // Debounced, cancellable, smooth real-time hover preview playback!
    {
        let cfg = cfg.clone();
        let cache = cache.clone();
        let ui_weak = ui.as_weak();
        let hover_debounce = hover_debounce_timer.clone();
        let hover_anim = hover_anim_timer.clone();
        let hover_tick = hover_tick.clone();
        let hover_gen = hover_gen.clone();
        let preview_slot = preview_slot.clone();
        ui.on_hover_wallpaper(move |idx| {
            let Some(ui) = ui_weak.upgrade() else { return };
            let prev = ui.get_hovered_wp_idx();
            // Always restore static poster cleanly on previously hovered card
            if prev >= 0 && prev != idx {
                let visible =
                    filtered_wallpapers(&cfg.borrow(), ui.get_wp_filter(), ui.get_wp_search().as_str());
                if let Some(old_wp) = visible.get(prev as usize) {
                    let poster = cache.borrow_mut().get_thumb(old_wp);
                    update_gallery_card_image(&ui, prev as usize, poster);
                }
            }

            // Bump generation immediately to abort any in-flight decode for an old card
            let next_gen = hover_gen.fetch_add(1, Ordering::Relaxed) + 1;
            hover_debounce.stop();
            hover_anim.stop();
            ui.set_hovered_wp_idx(idx);

            if idx < 0 {
                cache.borrow_mut().release_hover_memory();
                return;
            }
            if ui.get_preview_paused() {
                return;
            }

            // 160ms hover debounce: sweeping across cards stays instant & 0% CPU!
            let ui_w = ui.as_weak();
            let c_cfg = cfg.clone();
            let c_cache = cache.clone();
            let c_anim = hover_anim.clone();
            let c_tick = hover_tick.clone();
            let c_gen = hover_gen.clone();
            let c_slot = preview_slot.clone();
            hover_debounce.start(TimerMode::SingleShot, Duration::from_millis(160), move || {
                if c_gen.load(Ordering::Relaxed) != next_gen {
                    return;
                }
                let Some(ui) = ui_w.upgrade() else { return };
                if ui.get_preview_paused() || ui.get_active_nav() != 0 || ui.get_hovered_wp_idx() != idx {
                    return;
                }
                let visible =
                    filtered_wallpapers(&c_cfg.borrow(), ui.get_wp_filter(), ui.get_wp_search().as_str());
                let Some(wp) = visible.get(idx as usize).cloned() else { return };
                let has_cached = c_cache.borrow().anim_clips.contains_key(&wp.id);
                if has_cached {
                    start_hover_playback_timer(&ui, &c_cfg, &c_cache, &c_anim, &c_tick, &wp.id, idx as usize);
                } else if !c_cache.borrow().anim_empty.contains(&wp.id) {
                    c_cache.borrow_mut().anim_inflight.insert(wp.id.clone());
                    let (lock, cvar) = &*c_slot;
                    if let Ok(mut guard) = lock.lock() {
                        *guard = Some((next_gen, wp));
                        cvar.notify_one();
                    }
                }
            });
        });
    }

    {
        let cfg = cfg.clone();
        let cache = cache.clone();
        let toast_timer = toast_timer.clone();
        let ui_weak = ui.as_weak();
        let hover_debounce = hover_debounce_timer.clone();
        let hover_anim = hover_anim_timer.clone();
        let hover_gen = hover_gen.clone();
        ui.on_toggle_preview_paused(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            let next_paused = !ui.get_preview_paused();
            ui.set_preview_paused(next_paused);
            if next_paused {
                hover_gen.fetch_add(1, Ordering::Relaxed);
                hover_debounce.stop();
                hover_anim.stop();
                let hov = ui.get_hovered_wp_idx();
                if hov >= 0 {
                    let visible = filtered_wallpapers(
                        &cfg.borrow(),
                        ui.get_wp_filter(),
                        ui.get_wp_search().as_str(),
                    );
                    if let Some(wp) = visible.get(hov as usize) {
                        let poster = cache.borrow_mut().get_thumb(wp);
                        update_gallery_card_image(&ui, hov as usize, poster);
                    }
                }
                show_toast(&ui, &toast_timer, "Hover previews paused", false);
            } else {
                show_toast(&ui, &toast_timer, "Hover previews resumed", false);
                let hov = ui.get_hovered_wp_idx();
                if hov >= 0 {
                    ui.invoke_hover_wallpaper(hov);
                }
            }
        });
    }

    // Click-to-Apply directly onto live desktop
    {
        let cfg = cfg.clone();
        let cache = cache.clone();
        let telem_cache = telem_cache.clone();
        let toast_timer = toast_timer.clone();
        let ui_weak = ui.as_weak();
        ui.on_apply_wallpaper(move |idx| {
            let Some(ui) = ui_weak.upgrade() else { return };
            let mon_idx = ui.get_active_monitor_index().max(0) as u32;
            apply_wallpaper_by_index(&ui, &cfg, &cache, &telem_cache, &toast_timer, idx, mon_idx);
        });
    }

    {
        let cfg = cfg.clone();
        let cache = cache.clone();
        let telem_cache = telem_cache.clone();
        let toast_timer = toast_timer.clone();
        let ui_weak = ui.as_weak();
        ui.on_apply_wallpaper_to_display(move |idx, mon_idx| {
            let Some(ui) = ui_weak.upgrade() else { return };
            let target_mon = mon_idx.max(0) as u32;
            ui.set_active_monitor_index(target_mon as i32);
            let mons = ui.get_monitors();
            if let Some(m) = mons.row_data(target_mon as usize) {
                ui.set_active_monitor_label(m.name);
            }
            apply_wallpaper_by_index(&ui, &cfg, &cache, &telem_cache, &toast_timer, idx, target_mon);
        });
    }

    {
        let cfg = cfg.clone();
        let cust_defs = cust_lively_defs.clone();
        let ui_weak = ui.as_weak();
        ui.on_open_customize(move |idx| {
            let Some(ui) = ui_weak.upgrade() else { return };
            let visible =
                filtered_wallpapers(&cfg.borrow(), ui.get_wp_filter(), ui.get_wp_search().as_str());
            if let Some(wp) = visible.get(idx as usize) {
                open_customize_for_wp(&ui, &cfg.borrow(), wp, &cust_defs);
            }
        });
    }

    {
        let cfg = cfg.clone();
        let ui_weak = ui.as_weak();
        ui.on_open_optimize_for_card(move |idx| {
            let Some(ui) = ui_weak.upgrade() else { return };
            let visible =
                filtered_wallpapers(&cfg.borrow(), ui.get_wp_filter(), ui.get_wp_search().as_str());
            if let Some(wp) = visible.get(idx as usize) {
                let p = PathBuf::from(&wp.source);
                if p.exists() {
                    populate_import_modal_from_path(&ui, &p);
                    ui.set_import_modal_open(true);
                }
            }
        });
    }

    {
        let cfg = cfg.clone();
        let cache = cache.clone();
        let ui_weak = ui.as_weak();
        ui.on_toggle_favorite(move |idx| {
            let Some(ui) = ui_weak.upgrade() else { return };
            let visible =
                filtered_wallpapers(&cfg.borrow(), ui.get_wp_filter(), ui.get_wp_search().as_str());
            let Some(wp) = visible.get(idx as usize) else { return };
            {
                let mut c = cfg.borrow_mut();
                if let Some(target) = c.wallpapers.iter_mut().find(|w| w.id == wp.id) {
                    target.favorite = !target.favorite;
                }
                let _ = c.save();
                let _ = send_command(&EngineCommand::ApplyFullConfig(c.clone()));
            }
            rebuild_gallery_model(&ui, &cfg.borrow(), &mut cache.borrow_mut());
        });
    }

    {
        let cfg = cfg.clone();
        let toast_timer = toast_timer.clone();
        let ui_weak = ui.as_weak();
        ui.on_open_wallpaper_folder(move |idx| {
            let Some(ui) = ui_weak.upgrade() else { return };
            let visible =
                filtered_wallpapers(&cfg.borrow(), ui.get_wp_filter(), ui.get_wp_search().as_str());
            if let Some(wp) = visible.get(idx as usize) {
                let p = Path::new(&wp.source);
                if p.exists() {
                    open_and_select_in_explorer(p);
                } else if let Some(parent) = p.parent().filter(|d| d.exists()) {
                    open_and_select_in_explorer(parent);
                } else {
                    let lib = library_dir();
                    let _ = std::fs::create_dir_all(&lib);
                    open_and_select_in_explorer(&lib);
                    show_toast(&ui, &toast_timer, "Source file moved — opened Library folder", false);
                }
            }
        });
    }

    {
        let cfg = cfg.clone();
        let cache = cache.clone();
        let toast_timer = toast_timer.clone();
        let ui_weak = ui.as_weak();
        ui.on_delete_wallpaper(move |idx| {
            let Some(ui) = ui_weak.upgrade() else { return };
            let visible =
                filtered_wallpapers(&cfg.borrow(), ui.get_wp_filter(), ui.get_wp_search().as_str());
            let Some(wp) = visible.get(idx as usize).cloned() else { return };
            if wp.id == "static-system" {
                return;
            }
            {
                let mut c = cfg.borrow_mut();
                c.wallpapers.retain(|w| w.id != wp.id);
                c.wallpaper_settings.remove(&wp.id);
                if let Some(m) = c.monitors.first_mut() {
                    if m.wallpaper_id == wp.id {
                        m.wallpaper_id = "none".into();
                        c.engine_paused = false;
                    }
                }
                studio_core::library::delete_managed_wallpaper(&wp);
                let _ = c.save();
            }
            let _ = send_command(&EngineCommand::DeleteWallpaper(wp.id.clone()));
            cache.borrow_mut().thumbs.remove(&wp.id);
            sync_active_wallpaper_pill(&ui, &cfg.borrow());
            ui.set_engine_paused(cfg.borrow().engine_paused);
            rebuild_gallery_model(&ui, &cfg.borrow(), &mut cache.borrow_mut());
            show_toast(&ui, &toast_timer, format!("Removed: {}", wp.name), false);
        });
    }

    {
        let cfg = cfg.clone();
        let cache = cache.clone();
        let toast_timer = toast_timer.clone();
        let ui_weak = ui.as_weak();
        ui.on_rescan_library(move || {
            let new_cfg = match send_command(&EngineCommand::RescanLibrary) {
                Ok(EngineResponse::Config(c)) => c,
                _ => {
                    let mut c = cfg.borrow_mut();
                    let _ = c.rescan_library();
                    c.clone()
                }
            };
            *cfg.borrow_mut() = new_cfg;
            if let Some(ui) = ui_weak.upgrade() {
                sync_ui_from_config(&ui, &cfg.borrow(), &mut cache.borrow_mut());
                show_toast(&ui, &toast_timer, "Library refreshed", false);
            }
        });
    }

    // ==================== PER-WALLPAPER CUSTOMIZE & LIVELYPROPERTIES ====================
    {
        let cfg = cfg.clone();
        let ui_weak = ui.as_weak();
        ui.on_update_cust_settings(move |sat, hue, bri, con, gam, spd, dim, fit_i, fps_i, mute| {
            let Some(ui) = ui_weak.upgrade() else { return };
            let wp_id = ui.get_cust_wp_id().to_string();
            if wp_id.is_empty() {
                return;
            }
            let fit = match fit_i {
                1 => FitMode::Fit,
                2 => FitMode::Stretch,
                3 => FitMode::Center,
                _ => FitMode::Fill,
            };
            let fps_cap = match fps_i {
                1 => 15,
                2 => 24,
                3 => 30,
                4 => 60,
                _ => 0,
            };
            let settings = {
                let mut c = cfg.borrow_mut();
                let mut s = c.settings_for(&wp_id);
                s.saturation_percent = sat.clamp(0, 200) as u16;
                s.hue_degrees = hue.clamp(-180, 180) as i16;
                s.brightness_percent = bri.clamp(40, 180) as u16;
                s.contrast_percent = con.clamp(50, 180) as u16;
                s.gamma_percent = gam.clamp(50, 180) as u16;
                s.speed = spd.clamp(0.25, 2.5);
                s.dim_percent = dim.clamp(0, 75) as u8;
                s.fit = fit;
                s.fps_cap = fps_cap;
                s.mute_audio = mute;
                c.set_settings_for(&wp_id, s.clone());
                let _ = save_wallpaper_settings_file(&wp_id, &s);
                let _ = c.save();
                s
            };
            let _ = send_command(&EngineCommand::UpdateWallpaperSettings {
                wallpaper_id: wp_id,
                settings,
            });
        });
    }

    {
        let cfg = cfg.clone();
        let cust_defs = cust_lively_defs.clone();
        let toast_timer = toast_timer.clone();
        let ui_weak = ui.as_weak();
        ui.on_reset_cust_settings(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            let wp_id = ui.get_cust_wp_id().to_string();
            if wp_id.is_empty() {
                return;
            }
            let def = WallpaperCustomSettings::default();
            let wp_opt = {
                let mut c = cfg.borrow_mut();
                c.set_settings_for(&wp_id, def.clone());
                let _ = save_wallpaper_settings_file(&wp_id, &def);
                let _ = c.save();
                c.wallpapers.iter().find(|w| w.id == wp_id).cloned()
            };
            let _ = send_command(&EngineCommand::UpdateWallpaperSettings {
                wallpaper_id: wp_id,
                settings: def,
            });
            if let Some(wp) = wp_opt {
                open_customize_for_wp(&ui, &cfg.borrow(), &wp, &cust_defs);
            }
            show_toast(&ui, &toast_timer, "Wallpaper settings reset", false);
        });
    }

    {
        let cfg = cfg.clone();
        let cust_defs = cust_lively_defs.clone();
        let ui_weak = ui.as_weak();
        ui.on_update_lively_prop_num(move |key, val| {
            let Some(ui) = ui_weak.upgrade() else { return };
            apply_lively_prop_override(&ui, &cfg, &cust_defs, key.as_str(), PropValue::Number(val as f64));
        });
    }

    {
        let cfg = cfg.clone();
        let cust_defs = cust_lively_defs.clone();
        let ui_weak = ui.as_weak();
        ui.on_update_lively_prop_bool(move |key, val| {
            let Some(ui) = ui_weak.upgrade() else { return };
            apply_lively_prop_override(&ui, &cfg, &cust_defs, key.as_str(), PropValue::Bool(val));
        });
    }

    {
        let cfg = cfg.clone();
        let cust_defs = cust_lively_defs.clone();
        let ui_weak = ui.as_weak();
        ui.on_update_lively_prop_color(move |key, hex| {
            let Some(ui) = ui_weak.upgrade() else { return };
            let trimmed = hex.trim();
            let normalized = if trimmed.starts_with('#') {
                trimmed.to_string()
            } else {
                format!("#{trimmed}")
            };
            let body = normalized.trim_start_matches('#');
            if body.len() == 6 && body.chars().all(|c| c.is_ascii_hexdigit()) {
                apply_lively_prop_override(
                    &ui,
                    &cfg,
                    &cust_defs,
                    key.as_str(),
                    PropValue::String(normalized.to_ascii_uppercase()),
                );
            }
        });
    }

    {
        let cfg = cfg.clone();
        let cust_defs = cust_lively_defs.clone();
        let ui_weak = ui.as_weak();
        ui.on_update_lively_prop_text(move |key, text| {
            let Some(ui) = ui_weak.upgrade() else { return };
            apply_lively_prop_override(
                &ui,
                &cfg,
                &cust_defs,
                key.as_str(),
                PropValue::String(text.to_string()),
            );
        });
    }

    {
        let ui_weak = ui.as_weak();
        ui.on_trigger_lively_prop_button(move |key| {
            let Some(ui) = ui_weak.upgrade() else { return };
            let wp_id = ui.get_cust_wp_id().to_string();
            if wp_id.is_empty() {
                return;
            }
            let _ = send_command(&EngineCommand::TriggerLivelyButton {
                wallpaper_id: wp_id,
                key: key.to_string(),
            });
        });
    }

    {
        let cust_defs = cust_lively_defs.clone();
        let ui_weak = ui.as_weak();
        ui.on_open_lively_prop_dropdown(move |key, ax, ay, aw, ah| {
            let Some(ui) = ui_weak.upgrade() else { return };
            let target = format!("lively-prop:{key}");
            if ui.get_picker_open() && ui.get_picker_target().as_str() == target {
                ui.set_picker_open(false);
                return;
            }
            let defs = cust_defs.borrow();
            if let Some(def) = defs.iter().find(|d| d.key == key.as_str()) {
                let opts: Vec<SharedString> = def.options.iter().map(|s| s.clone().into()).collect();
                let cur = match def.kind {
                    LivelyPropKind::FolderDropdown => {
                        let cur_file = match &def.value {
                            PropValue::String(s) => s.rsplit(['/', '\\']).next().unwrap_or(s),
                            _ => "",
                        };
                        def.options
                            .iter()
                            .position(|o| o.eq_ignore_ascii_case(cur_file))
                            .unwrap_or(0) as i32
                    }
                    _ => match def.value {
                        PropValue::Number(n) => n.round() as i32,
                        _ => 0,
                    },
                };
                ui.set_picker_target(target.into());
                ui.set_picker_title(def.label.clone().into());
                ui.set_picker_options(ModelRc::new(VecModel::from(opts)));
                ui.set_picker_selected(cur);
                ui.set_picker_focused_idx(cur);
                ui.set_picker_anchor_x(ax);
                ui.set_picker_anchor_y(ay);
                ui.set_picker_anchor_w(aw);
                ui.set_picker_anchor_h(ah);
                ui.set_picker_open(true);
            }
        });
    }

    // ==================== IMPORT & NATIVE VIDEO OPTIMIZER WIZARD ====================
    {
        let ui_weak = ui.as_weak();
        ui.on_open_import_modal(move || {
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_import_source_path("".into());
                ui.set_import_source_name("".into());
                ui.set_import_source_meta("".into());
                ui.set_import_is_video(false);
                ui.set_import_duration_s(0.0);
                ui.set_import_trim_start(0.0);
                ui.set_import_trim_end(0.0);
                ui.set_import_status("".into());
                ui.set_import_progress(0.0);
                ui.set_import_modal_open(true);
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        ui.on_browse_import_file(move || {
            let picked = pick_file_dialog(
                "Import Wallpaper (Video, ZIP, HTML, GIF, Image)",
                &[
                    (
                        "All Wallpapers",
                        "*.mp4;*.webm;*.mkv;*.mov;*.zip;*.html;*.htm;*.gif;*.png;*.jpg;*.jpeg;*.webp",
                    ),
                    ("Videos", "*.mp4;*.webm;*.mkv;*.mov"),
                    ("Web / Lively Packages", "*.zip;*.html;*.htm"),
                    ("Images & GIFs", "*.gif;*.png;*.jpg;*.jpeg;*.webp"),
                ],
            );
            if let (Some(path), Some(ui)) = (picked, ui_weak.upgrade()) {
                populate_import_modal_from_path(&ui, &path);
            }
        });
    }

    {
        let toast_timer = toast_timer.clone();
        let ui_weak = ui.as_weak();
        ui.on_browse_import_web_folder(move || {
            if let (Some(dir), Some(ui)) = (
                pick_folder_dialog("Select Web Wallpaper Folder (index.html / project.json)"),
                ui_weak.upgrade(),
            ) {
                match validate_web_wallpaper_folder(&dir) {
                    Ok((title, entry)) => {
                        ui.set_import_source_path(dir.display().to_string().into());
                        ui.set_import_source_name(title.into());
                        ui.set_import_source_meta(format!("Web Wallpaper Folder · Entry: {entry}").into());
                        ui.set_import_is_video(false);
                        ui.set_import_duration_s(0.0);
                        ui.set_import_trim_start(0.0);
                        ui.set_import_trim_end(0.0);
                        ui.set_import_status("".into());
                        ui.set_import_progress(0.0);
                    }
                    Err(msg) => {
                        ui.set_import_source_path("".into());
                        ui.set_import_source_name("".into());
                        ui.set_import_source_meta("".into());
                        ui.set_import_is_video(false);
                        ui.set_import_status(msg.clone().into());
                        show_toast(&ui, &toast_timer, msg, true);
                    }
                }
            }
        });
    }

    // Thread-local UI handles for zero-polling invoke_from_event_loop import completion
    struct ImportFinishBridge {
        ui: slint::Weak<AppWindow>,
        cfg: Rc<RefCell<AppConfig>>,
        cache: Rc<RefCell<StudioCache>>,
        toast_timer: Rc<Timer>,
    }
    thread_local! {
        static IMPORT_BRIDGE: RefCell<Option<ImportFinishBridge>> = const { RefCell::new(None) };
    }
    IMPORT_BRIDGE.with(|b| {
        *b.borrow_mut() = Some(ImportFinishBridge {
            ui: ui.as_weak(),
            cfg: cfg.clone(),
            cache: cache.clone(),
            toast_timer: toast_timer.clone(),
        });
    });

    {
        let ui_weak = ui.as_weak();
        ui.on_start_import_or_optimize(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            let src = PathBuf::from(ui.get_import_source_path().as_str());
            if !src.exists() {
                ui.set_import_status("Please select a valid file or folder.".into());
                return;
            }
            let preset = OptimizePreset::from_index(ui.get_import_preset_index());
            let trim_s = ui.get_import_trim_start() as f64;
            let trim_e = ui.get_import_trim_end() as f64;
            ui.set_import_busy(true);
            ui.set_import_progress(0.02);
            ui.set_import_status("Starting import...".into());
            let prog_ui = ui.as_weak();
            std::thread::spawn(move || {
                let res = import_any_path_batch(&src, preset, trim_s, trim_e, |p, msg| {
                    let w = prog_ui.clone();
                    let status_s = msg.to_string();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = w.upgrade() {
                            ui.set_import_progress(p);
                            ui.set_import_status(status_s.into());
                        }
                    });
                });
                let _ = slint::invoke_from_event_loop(move || {
                    IMPORT_BRIDGE.with(|b| {
                        let borrow = b.borrow();
                        let Some(br) = borrow.as_ref() else { return };
                        let Some(ui) = br.ui.upgrade() else { return };
                        ui.set_import_busy(false);
                        match res {
                            Ok(entries) => {
                                let count = entries.len();
                                let mon_idx = ui.get_active_monitor_index().max(0) as u32;
                                let apply_first = count == 1;
                                let first_id = entries.first().map(|e| e.id.clone());
                                {
                                    let mut c = br.cfg.borrow_mut();
                                    for entry in entries.iter().rev() {
                                        c.wallpapers.retain(|w| w.id != entry.id);
                                        c.wallpapers.insert(0, entry.clone());
                                    }
                                    if apply_first {
                                        if let Some(wp_id) = &first_id {
                                            c.engine_paused = false;
                                            if let Some(m) = c.monitors.first_mut() {
                                                m.wallpaper_id = wp_id.clone();
                                            }
                                        }
                                    }
                                    let _ = c.save();
                                }
                                for entry in entries {
                                    let _ = send_command(&EngineCommand::ImportWallpaper(entry));
                                }
                                if apply_first {
                                    if let Some(wp_id) = first_id {
                                        let _ = send_command(&EngineCommand::ApplyWallpaper {
                                            monitor_index: mon_idx,
                                            wallpaper_id: wp_id,
                                        });
                                    }
                                }
                                sync_ui_from_config(
                                    &ui,
                                    &br.cfg.borrow(),
                                    &mut br.cache.borrow_mut(),
                                );
                                ui.set_import_modal_open(false);
                                let msg = if count == 1 {
                                    "Imported & applied!".to_string()
                                } else {
                                    format!("Imported {count} wallpapers to Library!")
                                };
                                show_toast(&ui, &br.toast_timer, msg, false);
                            }
                            Err(e) => {
                                ui.set_import_status(format!("Failed: {e}").into());
                            }
                        }
                    });
                });
            });
        });
    }

    // ==================== SETTINGS CALLBACKS ====================
    {
        let cfg = cfg.clone();
        ui.on_toggle_start_windows(move |on| {
            let _ = set_windows_autostart(on);
            let mut c = cfg.borrow_mut();
            c.start_engine_with_windows = on;
            let _ = c.save();
        });
    }

    {
        let cfg = cfg.clone();
        ui.on_toggle_tray_icon(move |on| {
            let mut c = cfg.borrow_mut();
            c.show_tray_icon = on;
            let _ = c.save();
            let _ = send_command(&EngineCommand::ApplyFullConfig(c.clone()));
        });
    }

    {
        let cfg = cfg.clone();
        ui.on_toggle_exit_zero_mb(move |on| {
            let mut c = cfg.borrow_mut();
            c.exit_studio_to_zero_mb = on;
            let _ = c.save();
        });
    }

    {
        let cfg = cfg.clone();
        ui.on_toggle_hw_decode(move |on| {
            let mut c = cfg.borrow_mut();
            c.suspension.hardware_video_decode = on;
            let _ = c.save();
            let _ = send_command(&EngineCommand::ApplyFullConfig(c.clone()));
        });
    }

    {
        let cfg = cfg.clone();
        ui.on_update_global_volume(move |vol| {
            let mut c = cfg.borrow_mut();
            c.suspension.global_volume = vol.clamp(0, 100) as u8;
            let _ = c.save();
            let _ = send_command(&EngineCommand::ApplyFullConfig(c.clone()));
        });
    }

    {
        let cfg = cfg.clone();
        ui.on_toggle_web_disk_cache(move |on| {
            let mut c = cfg.borrow_mut();
            c.suspension.web_disk_cache = on;
            let _ = c.save();
            let _ = send_command(&EngineCommand::ApplyFullConfig(c.clone()));
        });
    }

    {
        let cfg = cfg.clone();
        ui.on_toggle_pause_lock(move |on| {
            let mut c = cfg.borrow_mut();
            c.suspension.pause_on_session_lock = on;
            let _ = c.save();
            let _ = send_command(&EngineCommand::ApplyFullConfig(c.clone()));
        });
    }

    {
        let cfg = cfg.clone();
        let cache = cache.clone();
        let toast_timer = toast_timer.clone();
        let ui_weak = ui.as_weak();
        ui.on_reset_performance_defaults(move || {
            {
                let mut c = cfg.borrow_mut();
                c.reset_performance_defaults();
                let _ = c.save();
                let _ = send_command(&EngineCommand::ApplyFullConfig(c.clone()));
            }
            if let Some(ui) = ui_weak.upgrade() {
                sync_ui_from_config(&ui, &cfg.borrow(), &mut cache.borrow_mut());
                show_toast(&ui, &toast_timer, "Performance rules reset to defaults", false);
            }
        });
    }

    {
        let telem_cache = telem_cache.clone();
        let toast_timer = toast_timer.clone();
        let ui_weak = ui.as_weak();
        ui.on_trim_memory(move || {
            let _ = send_command(&EngineCommand::TrimMemory);
            if let Some(ui) = ui_weak.upgrade() {
                show_toast(&ui, &toast_timer, "Engine working set trimmed", false);
                refresh_telemetry(&ui, &mut telem_cache.borrow_mut(), true);
            }
        });
    }

    ui.on_open_library_folder(move || {
        let dir = library_dir();
        let _ = std::fs::create_dir_all(&dir);
        open_and_select_in_explorer(&dir);
    });

    // Zero-freeze Async Library Migration bridge (runs copy/verify/rollback on worker thread)
    struct LibraryMoveBridge {
        ui: slint::Weak<AppWindow>,
        cfg: Rc<RefCell<AppConfig>>,
        cache: Rc<RefCell<StudioCache>>,
        telem_cache: Rc<RefCell<TelemetryUiCache>>,
        toast_timer: Rc<Timer>,
        watcher: Rc<RefCell<Option<LibraryWatcher>>>,
        watcher_notify: Arc<dyn Fn() + Send + Sync>,
    }
    thread_local! {
        static LIB_MOVE_BRIDGE: RefCell<Option<LibraryMoveBridge>> = const { RefCell::new(None) };
    }
    LIB_MOVE_BRIDGE.with(|b| {
        *b.borrow_mut() = Some(LibraryMoveBridge {
            ui: ui.as_weak(),
            cfg: cfg.clone(),
            cache: cache.clone(),
            telem_cache: telem_cache.clone(),
            toast_timer: toast_timer.clone(),
            watcher: watcher_holder.clone(),
            watcher_notify: watcher_notify.clone(),
        });
    });

    fn spawn_async_library_move(target: Option<PathBuf>) {
        LIB_MOVE_BRIDGE.with(|b| {
            let borrow = b.borrow();
            let Some(br) = borrow.as_ref() else { return };
            let Some(ui) = br.ui.upgrade() else { return };
            if ui.get_library_move_busy() {
                return;
            }

            // Capture active wallpaper so we release file handles cleanly and resume seamlessly after move
            let prev_mon_idx = ui.get_active_monitor_index().max(0) as u32;
            let (prev_wp_id, was_paused, mut cfg_clone) = {
                let c = br.cfg.borrow();
                let active_id = c
                    .monitors
                    .first()
                    .map(|m| m.wallpaper_id.clone())
                    .filter(|id| !id.is_empty() && id != "none" && id != "static-system");
                (active_id, c.engine_paused, c.clone())
            };

            // Pause directory watcher & release open engine file handles inside the old folder
            *br.watcher.borrow_mut() = None;
            if prev_wp_id.is_some() {
                let _ = send_command(&EngineCommand::StopWallpaper {
                    monitor_index: prev_mon_idx,
                });
            }

            ui.set_library_move_busy(true);
            ui.set_library_move_progress(0.03);
            ui.set_library_move_status("Preparing wallpaper library migration...".into());

            let prog_ui = ui.as_weak();
            let _ = std::thread::Builder::new()
                .name("library-move".into())
                .spawn(move || {
                    if prev_wp_id.is_some() {
                        // Give DXVA / WebView2 a brief beat to finish releasing handles
                        std::thread::sleep(Duration::from_millis(220));
                    }
                    let is_reset = target.is_none();
                    let res = move_library_directory_with_progress(
                        &mut cfg_clone,
                        target,
                        |progress, msg| {
                            let w = prog_ui.clone();
                            let s = msg.to_string();
                            let _ = slint::invoke_from_event_loop(move || {
                                if let Some(u) = w.upgrade() {
                                    u.set_library_move_progress(progress);
                                    u.set_library_move_status(s.into());
                                }
                            });
                        },
                    );
                    if res.is_ok() {
                        let _ = cfg_clone.rescan_library();
                    }

                    let _ = slint::invoke_from_event_loop(move || {
                        LIB_MOVE_BRIDGE.with(|b| {
                            let borrow = b.borrow();
                            let Some(br) = borrow.as_ref() else { return };
                            let Some(ui) = br.ui.upgrade() else { return };
                            ui.set_library_move_busy(false);
                            ui.set_library_move_progress(0.0);
                            ui.set_library_move_status("".into());

                            match res {
                                Ok(new_path) => {
                                    *br.cfg.borrow_mut() = cfg_clone.clone();
                                    let _ = send_command(&EngineCommand::ApplyFullConfig(
                                        cfg_clone.clone(),
                                    ));
                                    if let Some(wp_id) = prev_wp_id {
                                        let _ = send_command(&EngineCommand::ApplyWallpaper {
                                            monitor_index: prev_mon_idx,
                                            wallpaper_id: wp_id,
                                        });
                                        if was_paused {
                                            let _ = send_command(&EngineCommand::SetPaused(true));
                                        }
                                    }
                                    br.cache.borrow_mut().clear_all();
                                    sync_library_path_ui(&ui);
                                    sync_ui_from_config(
                                        &ui,
                                        &br.cfg.borrow(),
                                        &mut br.cache.borrow_mut(),
                                    );
                                    restart_library_watcher(
                                        &br.watcher,
                                        &br.cfg.borrow(),
                                        &br.watcher_notify,
                                    );
                                    refresh_telemetry(
                                        &ui,
                                        &mut br.telem_cache.borrow_mut(),
                                        true,
                                    );
                                    let msg = if is_reset {
                                        "Library restored to default folder".to_string()
                                    } else {
                                        format!("Library moved to {}", new_path.display())
                                    };
                                    show_toast(&ui, &br.toast_timer, msg, false);
                                }
                                Err(e) => {
                                    if let Some(wp_id) = prev_wp_id {
                                        let _ = send_command(&EngineCommand::ApplyWallpaper {
                                            monitor_index: prev_mon_idx,
                                            wallpaper_id: wp_id,
                                        });
                                        if was_paused {
                                            let _ = send_command(&EngineCommand::SetPaused(true));
                                        }
                                    }
                                    restart_library_watcher(
                                        &br.watcher,
                                        &br.cfg.borrow(),
                                        &br.watcher_notify,
                                    );
                                    show_toast(
                                        &ui,
                                        &br.toast_timer,
                                        format!("Move failed: {e}"),
                                        true,
                                    );
                                }
                            }
                        });
                    });
                });
        });
    }

    ui.on_move_library_folder(move || {
        if let Some(new_dir) = pick_folder_dialog("Choose New Wallpaper Library Folder") {
            spawn_async_library_move(Some(new_dir));
        }
    });

    ui.on_reset_library_folder(move || {
        spawn_async_library_move(None);
    });

    {
        let cfg = cfg.clone();
        let cache = cache.clone();
        let toast_timer = toast_timer.clone();
        let watcher_holder = watcher_holder.clone();
        let watcher_notify = watcher_notify.clone();
        let ui_weak = ui.as_weak();
        ui.on_add_watched_folder(move || {
            if let Some(dir) = pick_folder_dialog("Add Wallpaper Watch Folder") {
                let s = dir.display().to_string();
                {
                    let mut c = cfg.borrow_mut();
                    if !c.wallpaper_folders.iter().any(|f| f.eq_ignore_ascii_case(&s)) {
                        c.wallpaper_folders.push(s);
                        let _ = c.rescan_library();
                        let _ = send_command(&EngineCommand::ApplyFullConfig(c.clone()));
                    }
                }
                restart_library_watcher(&watcher_holder, &cfg.borrow(), &watcher_notify);
                if let Some(ui) = ui_weak.upgrade() {
                    sync_ui_from_config(&ui, &cfg.borrow(), &mut cache.borrow_mut());
                    show_toast(&ui, &toast_timer, "Watched folder linked (auto-sync active)", false);
                }
            }
        });
    }

    {
        let cfg = cfg.clone();
        let cache = cache.clone();
        let watcher_holder = watcher_holder.clone();
        let watcher_notify = watcher_notify.clone();
        let ui_weak = ui.as_weak();
        ui.on_remove_watched_folder(move |idx| {
            {
                let mut c = cfg.borrow_mut();
                if (idx as usize) < c.wallpaper_folders.len() {
                    c.wallpaper_folders.remove(idx as usize);
                    let _ = c.rescan_library();
                    let _ = send_command(&EngineCommand::ApplyFullConfig(c.clone()));
                }
            }
            restart_library_watcher(&watcher_holder, &cfg.borrow(), &watcher_notify);
            if let Some(ui) = ui_weak.upgrade() {
                sync_ui_from_config(&ui, &cfg.borrow(), &mut cache.borrow_mut());
            }
        });
    }

    {
        let cfg = cfg.clone();
        let cache = cache.clone();
        let toast_timer = toast_timer.clone();
        let ui_weak = ui.as_weak();
        ui.on_clear_preview_cache(move || {
            let _ = std::fs::remove_dir_all(thumb_cache_dir());
            cache.borrow_mut().clear_all();
            if let Some(ui) = ui_weak.upgrade() {
                rebuild_gallery_model(&ui, &cfg.borrow(), &mut cache.borrow_mut());
                show_toast(&ui, &toast_timer, "Preview cache cleared", false);
            }
        });
    }

    {
        let cfg = cfg.clone();
        let toast_timer = toast_timer.clone();
        let ui_weak = ui.as_weak();
        ui.on_check_updates(move |repo| {
            // Microsoft Store builds never run background auto-checks; redirect straight to Store PDP
            if is_msix_packaged() {
                let store_uri = format!("ms-windows-store://pdp/?ProductId={STORE_PRODUCT_ID}");
                open_shell_path(&store_uri);
                if let Some(ui) = ui_weak.upgrade() {
                    show_toast(&ui, &toast_timer, "Opening Microsoft Store updates...", false);
                }
                return;
            }
            let repo_str = repo.to_string();
            {
                let mut c = cfg.borrow_mut();
                c.updater.github_repo = repo_str.clone();
                let _ = c.save();
            }
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_update_checking(true);
                ui.set_update_status("Checking GitHub releases...".into());
            }
            let w = ui_weak.clone();
            std::thread::spawn(move || {
                let res = updater::check_github_release(&repo_str, false);
                let _ = slint::invoke_from_event_loop(move || {
                    let Some(ui) = w.upgrade() else { return };
                    ui.set_update_checking(false);
                    match res {
                        Ok(info) => {
                            ui.set_update_available(info.is_newer);
                            ui.set_update_url(info.html_url.into());
                            ui.set_update_notes(info.body_summary.into());
                            let msg = if info.is_newer {
                                format!("Update {} available ({})", info.tag_name, info.published_date)
                            } else {
                                format!("Up to date ({})", info.tag_name)
                            };
                            ui.set_update_status(msg.into());
                        }
                        Err(e) => {
                            ui.set_update_available(false);
                            ui.set_update_status(e.into());
                        }
                    }
                });
            });
        });
    }

    ui.on_open_url(move |url| {
        open_shell_path(url.as_str());
    });

    {
        let toast_timer = toast_timer.clone();
        let ui_weak = ui.as_weak();
        ui.on_copy_diagnostics(move || {
            if let Some(ui) = ui_weak.upgrade() {
                let edition = if ui.get_is_store_build() {
                    "Microsoft Store (MSIX)"
                } else {
                    "Standalone Open Source (GPL-3.0)"
                };
                let diag = format!(
                    "LivelyDreams {} ({})\nDesktop: {}\nBackend: {}\nRAM: {} (WS: {})\nCPU: {}\nGPU: {} (Sys: {})\nThreads: {}",
                    ui.get_app_version(),
                    edition,
                    ui.get_desktop_mode_label(),
                    ui.get_backend_label(),
                    ui.get_ram_private_label(),
                    ui.get_ram_ws_label(),
                    ui.get_cpu_label(),
                    ui.get_gpu_label(),
                    ui.get_sys_gpu_label(),
                    ui.get_threads_label()
                );
                copy_to_clipboard(&diag);
                show_toast(&ui, &toast_timer, "Diagnostics copied to clipboard", false);
            }
        });
    }

    // ==================== UNIFIED FLUENT DROPDOWN PICKER HANDLER ====================
    {
        let cfg = cfg.clone();
        let cust_defs = cust_lively_defs.clone();
        let toast_timer = toast_timer.clone();
        let ui_weak = ui.as_weak();
        ui.on_picker_chosen(move |target, idx| {
            let Some(ui) = ui_weak.upgrade() else { return };
            let t = target.as_str();

            if let Some(prop_key) = t.strip_prefix("lively-prop:") {
                let prop_val = {
                    let defs = cust_defs.borrow();
                    if let Some(def) = defs.iter().find(|d| d.key == prop_key) {
                        if def.kind == LivelyPropKind::FolderDropdown {
                            let file = def
                                .options
                                .get(idx.max(0) as usize)
                                .cloned()
                                .unwrap_or_default();
                            let folder = def.folder.trim().trim_matches(['/', '\\']);
                            let full = if folder.is_empty() || file.contains('/') || file.contains('\\') {
                                file
                            } else {
                                format!("{folder}/{file}")
                            };
                            PropValue::String(full)
                        } else {
                            PropValue::Number(idx as f64)
                        }
                    } else {
                        PropValue::Number(idx as f64)
                    }
                };
                apply_lively_prop_override(&ui, &cfg, &cust_defs, prop_key, prop_val);
                return;
            }

            match t {
                "theme" => {
                    let dark = idx == 0;
                    let (backdrop, icon) = {
                        let mut c = cfg.borrow_mut();
                        c.theme_preset = AppThemePreset::Default;
                        c.dark_theme = dark;
                        let _ = c.save();
                        let _ = send_command(&EngineCommand::ApplyFullConfig(c.clone()));
                        (c.backdrop_mode, c.app_icon)
                    };
                    ui.set_theme_preset(0);
                    ui.set_dark_theme(dark);
                    apply_win11_window_chrome(AppThemePreset::Default, dark, backdrop, icon);
                }
                "backdrop-mode" => {
                    let mode = WindowBackdropMode::from_index(idx);
                    let (preset, dark, icon) = {
                        let mut c = cfg.borrow_mut();
                        c.backdrop_mode = mode;
                        let _ = c.save();
                        (c.theme_preset, c.dark_theme, c.app_icon)
                    };
                    ui.set_backdrop_mode_index(mode.index());
                    apply_win11_window_chrome(preset, dark, mode, icon);
                }
                "studio-renderer" => {
                    ui.set_studio_renderer_index(idx);
                    let mut c = cfg.borrow_mut();
                    c.studio_renderer = match idx {
                        1 => StudioRendererMode::SoftwareZeroGpu,
                        2 => StudioRendererMode::Hardware,
                        _ => StudioRendererMode::Adaptive,
                    };
                    let _ = c.save();
                    show_toast(&ui, &toast_timer, "Renderer change applies on next launch", false);
                }
                "fullscreen-action" => {
                    ui.set_fullscreen_action_index(idx);
                    let mut c = cfg.borrow_mut();
                    c.suspension.fullscreen_pause = if idx == 0 {
                        PauseAction::Pause
                    } else {
                        PauseAction::KeepRunning
                    };
                    let _ = c.save();
                    let _ = send_command(&EngineCommand::ApplyFullConfig(c.clone()));
                }
                "focused-action" => {
                    ui.set_focused_action_index(idx);
                    let mut c = cfg.borrow_mut();
                    c.suspension.focused_app_pause = match idx {
                        1 => PauseAction::PauseMaximized,
                        2 => PauseAction::Pause,
                        _ => PauseAction::KeepRunning,
                    };
                    let _ = c.save();
                    let _ = send_command(&EngineCommand::ApplyFullConfig(c.clone()));
                }
                "battery-action" => {
                    ui.set_battery_action_index(idx);
                    let mut c = cfg.borrow_mut();
                    c.suspension.battery_action = match idx {
                        0 => BatteryAction::PauseAndRelease,
                        2 => BatteryAction::KeepPlaying,
                        _ => BatteryAction::Throttle15Fps,
                    };
                    let _ = c.save();
                    let _ = send_command(&EngineCommand::ApplyFullConfig(c.clone()));
                }
                "video-res-cap" => {
                    ui.set_video_res_cap_index(idx);
                    let mut c = cfg.borrow_mut();
                    c.suspension.video_resolution_cap = match idx {
                        1 => VideoResolutionCap::Eco720p,
                        2 => VideoResolutionCap::OriginalNative,
                        _ => VideoResolutionCap::MatchDisplay1080p,
                    };
                    let _ = c.save();
                    let _ = send_command(&EngineCommand::ApplyFullConfig(c.clone()));
                }
                "global-fps" => {
                    ui.set_global_fps_index(idx);
                    let mut c = cfg.borrow_mut();
                    c.suspension.global_fps_limit = match idx {
                        0 => 15,
                        1 => 24,
                        3 => 60,
                        _ => 30,
                    };
                    let _ = c.save();
                    let _ = send_command(&EngineCommand::ApplyFullConfig(c.clone()));
                }
                "default-fit" => {
                    ui.set_default_fit_index(idx);
                    let mut c = cfg.borrow_mut();
                    c.default_fit = match idx {
                        1 => FitMode::Fit,
                        2 => FitMode::Stretch,
                        3 => FitMode::Center,
                        _ => FitMode::Fill,
                    };
                    let _ = c.save();
                    let _ = send_command(&EngineCommand::ApplyFullConfig(c.clone()));
                }
                "web-input" => {
                    ui.set_web_input_index(idx);
                    let mut c = cfg.borrow_mut();
                    c.suspension.web_mouse_input = if idx == 0 {
                        WebInputMode::MouseMove
                    } else {
                        WebInputMode::Off
                    };
                    let _ = c.save();
                    let _ = send_command(&EngineCommand::ApplyFullConfig(c.clone()));
                }
                "monitor-mode" => {
                    ui.set_monitor_mode_index(idx);
                    let mut c = cfg.borrow_mut();
                    c.monitor_mode = match idx {
                        1 => MonitorTopologyMode::SpanAll,
                        2 => MonitorTopologyMode::Mirror,
                        _ => MonitorTopologyMode::Independent,
                    };
                    let _ = c.save();
                    let _ = send_command(&EngineCommand::ApplyFullConfig(c.clone()));
                }
                "cust-fit" => {
                    ui.set_cust_fit_index(idx);
                    ui.invoke_update_cust_settings(
                        ui.get_cust_saturation(),
                        ui.get_cust_hue(),
                        ui.get_cust_brightness(),
                        ui.get_cust_contrast(),
                        ui.get_cust_gamma(),
                        ui.get_cust_speed(),
                        ui.get_cust_dim(),
                        idx,
                        ui.get_cust_fps_index(),
                        ui.get_cust_mute(),
                    );
                }
                "cust-fps" => {
                    ui.set_cust_fps_index(idx);
                    ui.invoke_update_cust_settings(
                        ui.get_cust_saturation(),
                        ui.get_cust_hue(),
                        ui.get_cust_brightness(),
                        ui.get_cust_contrast(),
                        ui.get_cust_gamma(),
                        ui.get_cust_speed(),
                        ui.get_cust_dim(),
                        ui.get_cust_fit_index(),
                        idx,
                        ui.get_cust_mute(),
                    );
                }
                _ => {}
            }
        });
    }

    ui.run()
}

// ==================== UI SYNCHRONIZATION HELPERS ====================

fn sync_ui_from_config(ui: &AppWindow, cfg: &AppConfig, cache: &mut StudioCache) {
    ui.set_dark_theme(cfg.dark_theme);
    ui.set_theme_preset(cfg.theme_preset.index());
    ui.set_backdrop_mode_index(cfg.backdrop_mode.index());
    let op = cfg.surface_opacity.clamp(70, 100);
    ui.set_surface_opacity_pct(op as i32);
    ui.set_surface_alpha(op as f32 / 100.0);
    ui.set_app_icon_index(cfg.app_icon.index());
    ui.set_accent_color(parse_slint_color(&cfg.accent_hex));
    ui.set_engine_paused(cfg.engine_paused);
    ui.set_start_with_windows(cfg.start_engine_with_windows);
    ui.set_show_tray_icon(cfg.show_tray_icon);
    ui.set_exit_zero_mb(cfg.exit_studio_to_zero_mb);
    ui.set_studio_renderer_index(match cfg.studio_renderer {
        StudioRendererMode::Adaptive => 0,
        StudioRendererMode::SoftwareZeroGpu => 1,
        StudioRendererMode::Hardware => 2,
    });

    ui.set_fullscreen_action_index(match cfg.suspension.fullscreen_pause {
        PauseAction::KeepRunning => 1,
        _ => 0,
    });
    ui.set_focused_action_index(match cfg.suspension.focused_app_pause {
        PauseAction::PauseMaximized => 1,
        PauseAction::Pause => 2,
        PauseAction::KeepRunning => 0,
    });
    ui.set_battery_action_index(match cfg.suspension.battery_action {
        BatteryAction::PauseAndRelease => 0,
        BatteryAction::Throttle15Fps => 1,
        BatteryAction::KeepPlaying => 2,
    });
    ui.set_video_res_cap_index(match cfg.suspension.video_resolution_cap {
        VideoResolutionCap::MatchDisplay1080p => 0,
        VideoResolutionCap::Eco720p => 1,
        VideoResolutionCap::OriginalNative => 2,
    });
    ui.set_global_fps_index(match cfg.suspension.global_fps_limit {
        0..=18 => 0,
        19..=26 => 1,
        27..=45 => 2,
        _ => 3,
    });
    ui.set_hardware_video_decode(cfg.suspension.hardware_video_decode);
    ui.set_default_fit_index(match cfg.default_fit {
        FitMode::Fill => 0,
        FitMode::Fit => 1,
        FitMode::Stretch => 2,
        FitMode::Center => 3,
    });
    ui.set_web_input_index(match cfg.suspension.web_mouse_input {
        WebInputMode::MouseMove => 0,
        WebInputMode::Off => 1,
    });
    ui.set_global_volume(cfg.suspension.global_volume as i32);
    ui.set_web_disk_cache(cfg.suspension.web_disk_cache);
    ui.set_pause_on_lock(cfg.suspension.pause_on_session_lock);
    ui.set_monitor_mode_index(match cfg.monitor_mode {
        MonitorTopologyMode::Independent => 0,
        MonitorTopologyMode::SpanAll => 1,
        MonitorTopologyMode::Mirror => 2,
    });
    ui.set_github_repo(cfg.updater.github_repo.clone().into());
    sync_library_path_ui(ui);

    let folders: Vec<SharedString> = cfg
        .wallpaper_folders
        .iter()
        .map(|s| s.clone().into())
        .collect();
    ui.set_watched_folders(ModelRc::new(VecModel::from(folders)));

    sync_active_wallpaper_pill(ui, cfg);
    rebuild_gallery_model(ui, cfg, cache);
}

fn sync_active_wallpaper_pill(ui: &AppWindow, cfg: &AppConfig) {
    let active_wp = cfg
        .monitors
        .first()
        .and_then(|m| cfg.wallpapers.iter().find(|w| w.id == m.wallpaper_id));
    if let Some(wp) = active_wp {
        let is_live = wp.kind != WallpaperKind::StaticImage && wp.id != "none";
        ui.set_has_active_live_wp(is_live);
        ui.set_active_wp_label(if is_live { wp.name.clone().into() } else { "".into() });
    } else {
        ui.set_has_active_live_wp(false);
        ui.set_active_wp_label("".into());
    }
}

fn show_toast(ui: &AppWindow, timer: &Rc<Timer>, msg: impl Into<String>, is_error: bool) {
    timer.stop();
    ui.set_toast_is_error(is_error);
    ui.set_status_toast(msg.into().into());
    let w = ui.as_weak();
    let ms = if is_error { 5200 } else { 3600 };
    timer.start(TimerMode::SingleShot, Duration::from_millis(ms), move || {
        if let Some(u) = w.upgrade() {
            if !u.get_toast_hovered() {
                u.set_status_toast("".into());
                u.set_toast_is_error(false);
            }
        }
    });
}

fn restart_library_watcher(
    holder: &Rc<RefCell<Option<LibraryWatcher>>>,
    cfg: &AppConfig,
    notify: &Arc<dyn Fn() + Send + Sync>,
) {
    *holder.borrow_mut() = None;
    let mut dirs = vec![library_dir()];
    for f in &cfg.wallpaper_folders {
        let pb = PathBuf::from(f);
        if pb.is_dir() && !dirs.iter().any(|d| d.eq(&pb)) {
            dirs.push(pb);
        }
    }
    *holder.borrow_mut() = Some(LibraryWatcher::start(dirs, notify.clone()));
}

fn set_process_app_user_model_id() {
    let wide: Vec<u16> = APP_USER_MODEL_ID
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        let _ = SetCurrentProcessExplicitAppUserModelID(PCWSTR(wide.as_ptr()));
    }
}

fn sync_library_path_ui(ui: &AppWindow) {
    let cur = library_dir();
    let def = default_library_dir();
    let is_custom = !cur
        .display()
        .to_string()
        .trim_end_matches(['\\', '/'])
        .eq_ignore_ascii_case(def.display().to_string().trim_end_matches(['\\', '/']));
    ui.set_library_path(cur.display().to_string().into());
    ui.set_library_is_custom(is_custom);
}

fn filtered_wallpapers(
    cfg: &AppConfig,
    filter: i32,
    search: &str,
) -> Vec<WallpaperEntry> {
    let q = search.trim().to_ascii_lowercase();
    cfg.wallpapers
        .iter()
        .filter(|w| {
            let match_filter = match filter {
                1 => w.favorite,
                2 => w.kind == WallpaperKind::Video,
                3 => w.kind == WallpaperKind::WebHelper,
                4 => w.kind == WallpaperKind::WebHelper && w.is_interactive,
                _ => true,
            };
            let match_q = q.is_empty()
                || w.name.to_ascii_lowercase().contains(&q)
                || w.codec_label.to_ascii_lowercase().contains(&q);
            match_filter && match_q
        })
        .cloned()
        .collect()
}

fn rebuild_gallery_model(ui: &AppWindow, cfg: &AppConfig, cache: &mut StudioCache) {
    let active_id = cfg
        .monitors
        .first()
        .map(|m| m.wallpaper_id.as_str())
        .unwrap_or("");
    let visible = filtered_wallpapers(cfg, ui.get_wp_filter(), ui.get_wp_search().as_str());
    ui.set_wp_total_count(cfg.wallpapers.len() as i32);

    let items: Vec<UiWallpaper> = visible
        .iter()
        .map(|w| {
            let kind_label = match w.kind {
                WallpaperKind::Video => "Video",
                WallpaperKind::WebHelper => {
                    if w.is_interactive {
                        "Interactive"
                    } else {
                        "Web"
                    }
                }
                WallpaperKind::ProceduralShader | WallpaperKind::AudioReactive => "Shader",
                WallpaperKind::StaticImage => "Image",
            };
            let is_anim = w.kind != WallpaperKind::StaticImage
                || w.source.to_ascii_lowercase().ends_with(".gif");
            UiWallpaper {
                id: w.id.clone().into(),
                name: w.name.clone().into(),
                kind_label: kind_label.into(),
                codec: w.codec_label.clone().into(),
                resolution: w.resolution.clone().into(),
                is_video: w.kind == WallpaperKind::Video,
                is_web: w.kind == WallpaperKind::WebHelper,
                is_animated: is_anim,
                is_active: w.id == active_id,
                managed: w.managed,
                favorite: w.favorite,
                thumbnail: cache.get_thumb(w),
            }
        })
        .collect();

    let empty_wp = UiWallpaper::default();
    let mut rows = Vec::with_capacity((items.len() + 2) / 3);
    for (row_idx, chunk) in items.chunks(3).enumerate() {
        let base = (row_idx * 3) as i32;
        rows.push(UiWallpaperRow {
            has_0: !chunk.is_empty(),
            idx_0: base,
            wp_0: chunk.first().cloned().unwrap_or_else(|| empty_wp.clone()),
            has_1: chunk.len() > 1,
            idx_1: base + 1,
            wp_1: chunk.get(1).cloned().unwrap_or_else(|| empty_wp.clone()),
            has_2: chunk.len() > 2,
            idx_2: base + 2,
            wp_2: chunk.get(2).cloned().unwrap_or_else(|| empty_wp.clone()),
        });
    }
    ui.set_wallpaper_rows(ModelRc::new(VecModel::from(rows)));
}

fn update_gallery_card_image(ui: &AppWindow, card_idx: usize, img: Image) {
    let model = ui.get_wallpaper_rows();
    let row_i = card_idx / 3;
    let col = card_idx % 3;
    if let Some(mut row) = model.row_data(row_i) {
        match col {
            0 if row.has_0 => row.wp_0.thumbnail = img,
            1 if row.has_1 => row.wp_1.thumbnail = img,
            2 if row.has_2 => row.wp_2.thumbnail = img,
            _ => return,
        }
        model.set_row_data(row_i, row);
    }
}

fn open_customize_for_wp(
    ui: &AppWindow,
    cfg: &AppConfig,
    wp: &WallpaperEntry,
    cust_defs: &Rc<RefCell<Vec<LivelyPropDef>>>,
) {
    let s = cfg.settings_for(&wp.id);
    ui.set_cust_is_web(wp.kind == WallpaperKind::WebHelper);
    ui.set_cust_wp_id(wp.id.clone().into());
    ui.set_cust_wp_name(wp.name.clone().into());
    ui.set_cust_wp_meta(format!("{} · {}", wp.codec_label, wp.resolution).into());
    ui.set_cust_saturation(s.saturation_percent as i32);
    ui.set_cust_hue(s.hue_degrees as i32);
    ui.set_cust_brightness(s.brightness_percent as i32);
    ui.set_cust_contrast(s.contrast_percent as i32);
    ui.set_cust_gamma(s.gamma_percent as i32);
    ui.set_cust_speed(s.speed);
    ui.set_cust_dim(s.dim_percent as i32);
    ui.set_cust_fit_index(match s.fit {
        FitMode::Fill => 0,
        FitMode::Fit => 1,
        FitMode::Stretch => 2,
        FitMode::Center => 3,
    });
    ui.set_cust_fps_index(match s.fps_cap {
        15 => 1,
        24 => 2,
        30 => 3,
        60 => 4,
        _ => 0,
    });
    ui.set_cust_mute(s.mute_audio);

    let defs = if wp.kind == WallpaperKind::WebHelper {
        load_lively_properties(&wp.source, &s.lively_overrides)
    } else {
        Vec::new()
    };
    *cust_defs.borrow_mut() = defs.clone();
    sync_lively_props_ui(ui, &defs);
    ui.set_customize_modal_open(true);
}

fn sync_lively_props_ui(ui: &AppWindow, defs: &[LivelyPropDef]) {
    let ui_props: Vec<UiLivelyProp> = defs
        .iter()
        .map(|d| {
            let (kind, num_val, bool_val, text_val, opt_label, swatch) = match d.kind {
                LivelyPropKind::Slider => {
                    let n = match d.value {
                        PropValue::Number(v) => v as f32,
                        _ => d.min as f32,
                    };
                    (0, n, false, String::new(), String::new(), Color::from_rgb_u8(56, 189, 248))
                }
                LivelyPropKind::Checkbox => {
                    let b = match d.value {
                        PropValue::Bool(v) => v,
                        _ => false,
                    };
                    (1, 0.0, b, String::new(), String::new(), Color::from_rgb_u8(56, 189, 248))
                }
                LivelyPropKind::Dropdown => {
                    let idx = match d.value {
                        PropValue::Number(v) => v.round().max(0.0) as usize,
                        _ => 0,
                    };
                    let lbl = d
                        .options
                        .get(idx)
                        .cloned()
                        .unwrap_or_else(|| format!("Option {}", idx + 1));
                    (2, idx as f32, false, String::new(), lbl, Color::from_rgb_u8(56, 189, 248))
                }
                LivelyPropKind::FolderDropdown => {
                    let raw = match &d.value {
                        PropValue::String(s) => s.clone(),
                        _ => String::new(),
                    };
                    let lbl = raw
                        .rsplit(['/', '\\'])
                        .next()
                        .filter(|s| !s.is_empty())
                        .map(|s| s.to_string())
                        .or_else(|| d.options.first().cloned())
                        .unwrap_or_else(|| "Select file".into());
                    (2, 0.0, false, raw, lbl, Color::from_rgb_u8(56, 189, 248))
                }
                LivelyPropKind::Color => {
                    let hex = match &d.value {
                        PropValue::String(s) => s.clone(),
                        _ => "#000000".into(),
                    };
                    let col = parse_slint_color(&hex);
                    (3, 0.0, false, hex, String::new(), col)
                }
                LivelyPropKind::Label => {
                    (4, 0.0, false, String::new(), String::new(), Color::from_rgb_u8(56, 189, 248))
                }
                LivelyPropKind::TextInput => {
                    let txt = match &d.value {
                        PropValue::String(s) => s.clone(),
                        _ => String::new(),
                    };
                    (5, 0.0, false, txt, String::new(), Color::from_rgb_u8(56, 189, 248))
                }
                LivelyPropKind::Button => {
                    (6, 0.0, false, String::new(), String::new(), Color::from_rgb_u8(56, 189, 248))
                }
            };
            UiLivelyProp {
                key: d.key.clone().into(),
                label: d.label.clone().into(),
                kind,
                num_val,
                min_val: d.min as f32,
                max_val: d.max.max(d.min + 0.01) as f32,
                step_val: d.step as f32,
                bool_val,
                text_val: text_val.into(),
                option_label: opt_label.into(),
                swatch_color: swatch,
            }
        })
        .collect();
    ui.set_lively_props(ModelRc::new(VecModel::from(ui_props)));
}

fn apply_lively_prop_override(
    ui: &AppWindow,
    cfg: &Rc<RefCell<AppConfig>>,
    cust_defs: &Rc<RefCell<Vec<LivelyPropDef>>>,
    key: &str,
    val: PropValue,
) {
    let wp_id = ui.get_cust_wp_id().to_string();
    if wp_id.is_empty() {
        return;
    }
    let settings = {
        let mut c = cfg.borrow_mut();
        let mut s = c.settings_for(&wp_id);
        s.lively_overrides.insert(key.to_string(), val.clone());
        c.set_settings_for(&wp_id, s.clone());
        let _ = save_wallpaper_settings_file(&wp_id, &s);
        let _ = c.save();
        s
    };
    {
        let mut defs = cust_defs.borrow_mut();
        if let Some(d) = defs.iter_mut().find(|d| d.key == key) {
            d.value = val;
        }
        sync_lively_props_ui(ui, &defs);
    }
    let _ = send_command(&EngineCommand::UpdateWallpaperSettings {
        wallpaper_id: wp_id,
        settings,
    });
}

fn populate_import_modal_from_path(ui: &AppWindow, path: &Path) {
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("Wallpaper")
        .to_string();
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let is_video = matches!(ext.as_str(), "mp4" | "webm" | "mkv" | "mov" | "avi");

    ui.set_import_source_path(path.display().to_string().into());
    ui.set_import_source_name(name.into());
    ui.set_import_is_video(is_video);
    ui.set_import_trim_start(0.0);
    ui.set_import_trim_end(0.0);
    ui.set_import_status("".into());
    ui.set_import_progress(0.0);

    if is_video {
        if let Some(info) = probe_video_info(path) {
            ui.set_import_duration_s(info.duration_s as f32);
            ui.set_import_source_meta(
                format!(
                    "{}x{} · {:.0} FPS · {:.1}s · {:.1} MB",
                    info.width, info.height, info.fps, info.duration_s, info.size_mb
                )
                .into(),
            );
            // Recommend 1080p optimization automatically for >1080p 4K clips!
            ui.set_import_preset_index(if info.width > 1920 || info.height > 1080 { 1 } else { 0 });
        } else {
            ui.set_import_duration_s(0.0);
            ui.set_import_source_meta("Video file".into());
            ui.set_import_preset_index(1);
        }
    } else if ext == "zip" {
        let payload = studio_core::library::inspect_zip_central_dir(path);
        let meta = match payload {
            studio_core::library::ZipPayloadKind::Html { entry, .. } => {
                format!("Interactive Web Package ({entry})")
            }
            studio_core::library::ZipPayloadKind::PreviewVideo { entry, .. } => {
                ui.set_import_is_video(true);
                format!("Video Package ({entry})")
            }
            studio_core::library::ZipPayloadKind::Unsupported => "ZIP Archive".into(),
        };
        ui.set_import_source_meta(meta.into());
        ui.set_import_duration_s(0.0);
    } else if path.is_dir() {
        match validate_web_wallpaper_folder(path) {
            Ok((title, entry)) => {
                ui.set_import_source_name(title.into());
                ui.set_import_source_meta(format!("Web Wallpaper Folder · Entry: {entry}").into());
            }
            Err(msg) => {
                ui.set_import_source_path("".into());
                ui.set_import_source_name("".into());
                ui.set_import_source_meta("".into());
                ui.set_import_status(msg.into());
            }
        }
        ui.set_import_duration_s(0.0);
    } else {
        ui.set_import_source_meta(format!("{} File", ext.to_ascii_uppercase()).into());
        ui.set_import_duration_s(0.0);
    }
}

fn apply_wallpaper_by_index(
    ui: &AppWindow,
    cfg: &Rc<RefCell<AppConfig>>,
    cache: &Rc<RefCell<StudioCache>>,
    telem_cache: &Rc<RefCell<TelemetryUiCache>>,
    toast_timer: &Rc<Timer>,
    idx: i32,
    mon_idx: u32,
) {
    let visible = filtered_wallpapers(&cfg.borrow(), ui.get_wp_filter(), ui.get_wp_search().as_str());
    let Some(wp) = visible.get(idx as usize).cloned() else { return };
    {
        let mut c = cfg.borrow_mut();
        c.engine_paused = false;
        if let Some(m) = c.monitors.first_mut() {
            m.monitor_index = mon_idx;
            m.wallpaper_id = wp.id.clone();
        }
        let _ = c.save();
    }
    let _ = send_command(&EngineCommand::ApplyWallpaper {
        monitor_index: mon_idx,
        wallpaper_id: wp.id.clone(),
    });
    ui.set_engine_paused(false);
    sync_active_wallpaper_pill(ui, &cfg.borrow());
    rebuild_gallery_model(ui, &cfg.borrow(), &mut cache.borrow_mut());
    show_toast(ui, toast_timer, format!("Applied: {}", wp.name), false);
    refresh_telemetry(ui, &mut telem_cache.borrow_mut(), true);
}

fn start_hover_playback_timer(
    ui: &AppWindow,
    cfg: &Rc<RefCell<AppConfig>>,
    cache: &Rc<RefCell<StudioCache>>,
    anim_timer: &Rc<Timer>,
    hover_tick: &Rc<RefCell<usize>>,
    wp_id: &str,
    card_idx: usize,
) {
    let frame_ms = {
        let c = cache.borrow();
        let Some(clip) = c.anim_clips.get(wp_id) else {
            return;
        };
        if clip.images.is_empty() {
            return;
        }
        update_gallery_card_image(ui, card_idx, clip.images[0].clone());
        clip.frame_ms
    };
    *hover_tick.borrow_mut() = 0;

    let ui_w = ui.as_weak();
    let c_cfg = cfg.clone();
    let c_cache = cache.clone();
    let c_tick = hover_tick.clone();
    let target_id = wp_id.to_string();
    anim_timer.start(TimerMode::Repeated, Duration::from_millis(frame_ms as u64), move || {
        let Some(ui) = ui_w.upgrade() else { return };
        if ui.get_preview_paused() || ui.get_active_nav() != 0 {
            return;
        }
        let hov = ui.get_hovered_wp_idx();
        if hov < 0 || hov as usize != card_idx {
            return;
        }
        let visible =
            filtered_wallpapers(&c_cfg.borrow(), ui.get_wp_filter(), ui.get_wp_search().as_str());
        if visible.get(card_idx).map(|w| w.id != target_id).unwrap_or(true) {
            return;
        }
        let tick = {
            let mut t = c_tick.borrow_mut();
            *t = t.wrapping_add(1);
            *t
        };
        if let Some(clip) = c_cache.borrow().anim_clips.get(&target_id) {
            if !clip.images.is_empty() {
                update_gallery_card_image(&ui, card_idx, clip.images[tick % clip.images.len()].clone());
            }
        }
    });
}

fn refresh_telemetry(ui: &AppWindow, prev: &mut TelemetryUiCache, force: bool) {
    match send_command(&EngineCommand::GetTelemetry) {
        Ok(EngineResponse::Telemetry(t)) => {
            let ram_priv = format!("{:.1} MB", t.private_working_set_mb);
            let ram_ws = format!("{:.1} MB", t.working_set_mb);
            let cpu = format!("{:.1}%", t.cpu_percent);
            let gpu = format!("{:.1}%", t.gpu_percent);
            let sys_gpu = format!("{}%", t.system_gpu_percent);
            let threads = format!("{}", t.thread_count);
            let comp_app = t.competing_app.unwrap_or_default();

            let summary = format!(
                "{}|{}|{}|{}|{}|{}|{}|{}|{}|{}",
                t.running,
                t.paused,
                comp_app,
                ram_priv,
                cpu,
                gpu,
                sys_gpu,
                threads,
                t.active_backend,
                t.desktop_host_mode
            );
            if force || prev.last_summary != summary {
                prev.last_summary = summary;
                ui.set_engine_running(t.running);
                ui.set_engine_paused(t.paused);
                ui.set_competing_app(comp_app.into());
                ui.set_ram_private_label(ram_priv.into());
                ui.set_ram_ws_label(ram_ws.into());
                ui.set_cpu_label(cpu.into());
                ui.set_gpu_label(gpu.into());
                ui.set_sys_gpu_label(sys_gpu.into());
                ui.set_threads_label(threads.into());
                ui.set_backend_label(t.active_backend.into());
                ui.set_desktop_mode_label(t.desktop_host_mode.into());
            }

            let mon_sig: Vec<(String, String, bool)> = t
                .monitors
                .iter()
                .map(|m| {
                    (
                        m.name.clone(),
                        format!(
                            "{}x{} @ {}Hz · {}% DPI{}",
                            m.width,
                            m.height,
                            m.refresh_hz,
                            m.dpi_percent,
                            if m.primary { " · Primary" } else { "" }
                        ),
                        m.primary,
                    )
                })
                .collect();
            if force || prev.last_monitors != mon_sig {
                prev.last_monitors = mon_sig.clone();
                let mon_rows: Vec<UiMonitorRow> = mon_sig
                    .iter()
                    .map(|(name, spec, primary)| UiMonitorRow {
                        name: name.clone().into(),
                        spec: spec.clone().into(),
                        primary: *primary,
                    })
                    .collect();
                let active_i = ui.get_active_monitor_index().max(0) as usize;
                if let Some(m) = t.monitors.get(active_i).or_else(|| t.monitors.first()) {
                    ui.set_active_monitor_label(format!("{} · {}x{}", m.name, m.width, m.height).into());
                }
                ui.set_monitors(ModelRc::new(VecModel::from(mon_rows)));
            }

            // Only update component rows when Settings -> Performance Monitor is actually visible!
            let perf_visible =
                ui.get_active_nav() == 1 && ui.get_settings_tab() == 1 && ui.get_perf_monitor_expanded();
            if force || perf_visible {
                let comp_sig: Vec<(String, String, String, String)> = t
                    .components
                    .iter()
                    .map(|c| {
                        (
                            c.name.clone(),
                            format!("{:.1} MB", c.ram_mb),
                            format!("{:.1}%", c.cpu_percent),
                            c.state.clone(),
                        )
                    })
                    .collect();
                if force || prev.last_components != comp_sig {
                    prev.last_components = comp_sig.clone();
                    let comp_rows: Vec<UiComponentRow> = comp_sig
                        .into_iter()
                        .map(|(name, ram, cpu, state)| UiComponentRow {
                            name: name.into(),
                            ram: ram.into(),
                            cpu: cpu.into(),
                            state: state.into(),
                        })
                        .collect();
                    ui.set_component_rows(ModelRc::new(VecModel::from(comp_rows)));
                }
            }
        }
        _ => {
            if prev.last_summary != "OFFLINE" {
                prev.last_summary = "OFFLINE".into();
                ui.set_engine_running(false);
            }
        }
    }
}

fn is_studio_window_minimized() -> bool {
    unsafe {
        if let Ok(hwnd) = FindWindowW(PCWSTR::null(), w!("LivelyDreams")) {
            if !hwnd.0.is_null() {
                return IsIconic(hwnd).as_bool();
            }
        }
        false
    }
}

fn ensure_engine_running() {
    if send_command(&EngineCommand::Ping).is_ok() {
        return;
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            for name in ["LivelyDreamsEngine.exe", "studio-engine.exe"] {
                let engine = dir.join(name);
                if engine.is_file() {
                    let _ = Command::new(engine).spawn();
                    for _ in 0..15 {
                        std::thread::sleep(Duration::from_millis(80));
                        if send_command(&EngineCommand::Ping).is_ok() {
                            return;
                        }
                    }
                }
            }
        }
    }
}

fn parse_slint_color(hex: &str) -> Color {
    let s = hex.trim().trim_start_matches('#');
    if s.len() == 6 {
        if let (Ok(r), Ok(g), Ok(b)) = (
            u8::from_str_radix(&s[0..2], 16),
            u8::from_str_radix(&s[2..4], 16),
            u8::from_str_radix(&s[4..6], 16),
        ) {
            return Color::from_rgb_u8(r, g, b);
        }
    }
    Color::from_rgb_u8(56, 189, 248)
}

fn apply_win11_window_chrome(
    preset: AppThemePreset,
    dark: bool,
    backdrop: WindowBackdropMode,
    icon_style: AppIconStyle,
) {
    let is_dark = preset.is_additional() || dark;
    // BGR COLORREF matching Theme.bg-canvas, text-primary, and border across all 7 themes
    let (caption, text, border): (u32, u32, u32) = match preset {
        AppThemePreset::MidnightBlue => (0x001A100C, 0x00F9F5F1, 0x003B2A1E),
        AppThemePreset::OledBlack => (0x00000000, 0x00FAFAFA, 0x00262626),
        AppThemePreset::NordFrost => (0x00332924, 0x00F4EFEC, 0x0052423B),
        AppThemePreset::SynthwaveGlass => (0x001F0B11, 0x00FFF5FA, 0x004A1B28),
        AppThemePreset::EmeraldSlate => (0x00111409, 0x00F5FDEC, 0x00272E18),
        AppThemePreset::Default if dark => (0x001C1C1C, 0x00F5F5F5, 0x00333333),
        AppThemePreset::Default => (0x00F3F3F3, 0x001B1818, 0x00DCDCDC),
    };
    let backdrop_val: i32 = match backdrop {
        WindowBackdropMode::Mica => 2,
        WindowBackdropMode::Acrylic => 3,
        WindowBackdropMode::Tabbed => 4,
        WindowBackdropMode::Solid => 1,
    };
    let icon_res_id = icon_style.resource_id();

    unsafe {
        if let Ok(hwnd) = FindWindowW(PCWSTR::null(), w!("LivelyDreams")) {
            if !hwnd.0.is_null() {
                let val: i32 = if is_dark { 1 } else { 0 };
                let _ = DwmSetWindowAttribute(
                    hwnd,
                    DWMWA_USE_IMMERSIVE_DARK_MODE,
                    &val as *const i32 as *const c_void,
                    4,
                );
                // Windows 11 22H2+ DWMWA_SYSTEMBACKDROP_TYPE (38): Mica / Acrylic / Mica Alt / Solid
                let _ = DwmSetWindowAttribute(
                    hwnd,
                    DWMWINDOWATTRIBUTE(38),
                    &backdrop_val as *const i32 as *const c_void,
                    4,
                );
                let _ = DwmSetWindowAttribute(
                    hwnd,
                    DWMWA_CAPTION_COLOR,
                    &caption as *const u32 as *const c_void,
                    4,
                );
                let _ = DwmSetWindowAttribute(
                    hwnd,
                    DWMWA_TEXT_COLOR,
                    &text as *const u32 as *const c_void,
                    4,
                );
                let _ = DwmSetWindowAttribute(
                    hwnd,
                    DWMWA_BORDER_COLOR,
                    &border as *const u32 as *const c_void,
                    4,
                );

                // Apply active custom colorful multi-res .ico (resource ID 1..=6) to title bar & taskbar!
                if let Ok(hinst) = GetModuleHandleW(None) {
                    let sm_w = GetSystemMetrics(SM_CXSMICON).max(16);
                    let sm_h = GetSystemMetrics(SM_CYSMICON).max(16);
                    let bg_w = GetSystemMetrics(SM_CXICON).max(32);
                    let bg_h = GetSystemMetrics(SM_CYICON).max(32);
                    if let Ok(h_sm) = LoadImageW(
                        hinst,
                        PCWSTR(icon_res_id as *const u16),
                        IMAGE_ICON,
                        sm_w,
                        sm_h,
                        LR_SHARED,
                    ) {
                        if !h_sm.0.is_null() {
                            let _ = SendMessageW(
                                hwnd,
                                WM_SETICON,
                                WPARAM(ICON_SMALL as usize),
                                LPARAM(h_sm.0 as isize),
                            );
                        }
                    }
                    if let Ok(h_bg) = LoadImageW(
                        hinst,
                        PCWSTR(icon_res_id as *const u16),
                        IMAGE_ICON,
                        bg_w,
                        bg_h,
                        LR_SHARED,
                    ) {
                        if !h_bg.0.is_null() {
                            let _ = SendMessageW(
                                hwnd,
                                WM_SETICON,
                                WPARAM(ICON_BIG as usize),
                                LPARAM(h_bg.0 as isize),
                            );
                        }
                    }
                }
            }
        }
    }
}

fn open_shell_path(target: &str) {
    let wide: Vec<u16> = target.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let _ = ShellExecuteW(
            HWND::default(),
            w!("open"),
            PCWSTR(wide.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
}

fn set_windows_autostart(enable: bool) -> Result<(), String> {
    unsafe {
        let mut hkey = windows::Win32::System::Registry::HKEY::default();
        let res = RegOpenKeyExW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run"),
            0,
            KEY_SET_VALUE,
            &mut hkey,
        );
        if res.is_err() {
            return Err("Failed to open HKCU Run registry key".into());
        }
        if enable {
            let exe = std::env::current_exe()
                .ok()
                .and_then(|p| p.parent().map(|d| d.join("LivelyDreamsEngine.exe")))
                .unwrap_or_else(|| PathBuf::from("LivelyDreamsEngine.exe"));
            let val = format!("\"{}\"", exe.display());
            let wide: Vec<u16> = val.encode_utf16().chain(std::iter::once(0)).collect();
            let bytes = std::slice::from_raw_parts(wide.as_ptr() as *const u8, wide.len() * 2);
            let _ = RegSetValueExW(hkey, w!("LivelyDreamsEngine"), 0, REG_SZ, Some(bytes));
        } else {
            let _ = RegDeleteValueW(hkey, w!("LivelyDreamsEngine"));
        }
        let _ = RegCloseKey(hkey);
        Ok(())
    }
}

fn copy_to_clipboard(text: &str) {
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let bytes_len = wide.len() * 2;
    unsafe {
        if OpenClipboard(HWND::default()).is_ok() {
            let _ = EmptyClipboard();
            if let Ok(hmem) = GlobalAlloc(GMEM_MOVEABLE, bytes_len) {
                let ptr = GlobalLock(hmem) as *mut u16;
                if !ptr.is_null() {
                    std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr, wide.len());
                    let _ = GlobalUnlock(hmem);
                    let _ = SetClipboardData(13, windows::Win32::Foundation::HANDLE(hmem.0));
                }
            }
            let _ = CloseClipboard();
        }
    }
}
