#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod discover;
mod gif89a;
mod thumbnails;
mod transcode;
mod updater;
mod watcher;

use discover::{
    cached_preview_gif_path, cached_thumb_path, download_and_install_wallpaper, fetch_catalog,
    fetch_preview_gif_cached, fetch_thumb_cached, install_discover_theme, starter_catalog,
    DiscoverCatalog,
};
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
use std::time::{Duration, Instant};
use studio_core::library::{detect_web_has_audio, load_lively_properties, scan_directory_entries};
use studio_core::themes::{
    delete_custom_theme, legacy_preset_from_theme_id, load_all_themes, resolve_active_theme,
    ThemeDefinition,
};
use studio_core::{
    app_data_dir, default_library_dir, is_msix_packaged, library_dir,
    move_library_directory_with_progress, thumb_cache_dir, AppConfig, AppIconStyle,
    BatteryAction, FitMode, LivelyPropDef, LivelyPropKind, MonitorTopologyMode, PauseAction,
    PlaylistSource, PropValue, WallpaperCustomSettings, WallpaperEntry, WallpaperKind,
    WebInputMode, APP_USER_MODEL_ID, APP_VERSION, FPS_CAP_NATIVE, STORE_PRODUCT_ID,
    UPDATE_CHECK_INTERVAL_SECS,
};
use studio_ipc::pipe::send_command;
use studio_ipc::{EngineCommand, EngineResponse};
use thumbnails::{
    decode_wic_file_cover, decode_wic_gif_file_frames, extract_animated_preview,
    render_wallpaper_thumbnail, rgba_to_image, AnimatedPreview, PreviewGrade, ANIM_H, ANIM_W,
};
use transcode::{
    attach_file_drop_handler, import_any_path_batch, is_large_video_file, optimize_video_mf,
    pick_files_dialog, pick_folder_dialog, probe_video_has_audio, probe_video_info,
    validate_web_wallpaper_folder, OptimizePreset, OptimizeRequest,
};
use watcher::{open_and_select_in_explorer, LibraryWatcher};
use windows::core::{w, PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, BOOL, ERROR_ALREADY_EXISTS, HANDLE, HWND, LPARAM, WPARAM,
};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR,
    DWMWA_TEXT_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegSetValueExW, HKEY_CURRENT_USER, KEY_SET_VALUE,
    REG_SZ,
};
use windows::Win32::System::Threading::{
    CreateMutexW, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_FORMAT,
    PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Shell::{SetCurrentProcessExplicitAppUserModelID, ShellExecuteW};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, BringWindowToTop, EnumWindows, FindWindowW, GetSystemMetrics,
    GetWindowTextW, GetWindowThreadProcessId, IsIconic, LoadImageW, SendMessageW,
    SetForegroundWindow, ShowWindow, ICON_BIG, ICON_SMALL, IMAGE_ICON, LR_SHARED, SM_CXICON,
    SM_CXSMICON, SM_CYICON, SM_CYSMICON, SW_RESTORE, SW_SHOW, SW_SHOWNORMAL, WM_SETICON,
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

struct SingleInstanceGuard(HANDLE);

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() && !self.0.0.is_null() {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

unsafe extern "system" fn find_existing_studio_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let target = &mut *(lparam.0 as *mut Option<(HWND, u32)>);
    let mut title = [0u16; 64];
    let tlen = GetWindowTextW(hwnd, &mut title) as usize;
    if tlen == 0 || String::from_utf16_lossy(&title[..tlen]) != "LivelyDreams" {
        return BOOL(1);
    }
    let mut pid = 0u32;
    GetWindowThreadProcessId(hwnd, Some(&mut pid));
    if pid == 0 || pid == std::process::id() {
        return BOOL(1);
    }
    if let Ok(proc_h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
        let mut path_buf = [0u16; 260];
        let mut len = path_buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            proc_h,
            PROCESS_NAME_FORMAT(0),
            PWSTR(path_buf.as_mut_ptr()),
            &mut len,
        )
        .is_ok();
        let _ = CloseHandle(proc_h);
        if ok && len > 0 {
            let full = String::from_utf16_lossy(&path_buf[..len as usize]);
            let exe = full.rsplit('\\').next().unwrap_or("");
            if exe.eq_ignore_ascii_case("livelydreams.exe") || exe.eq_ignore_ascii_case("studio.exe")
            {
                *target = Some((hwnd, pid));
                return BOOL(0);
            }
        }
    }
    BOOL(1)
}

fn focus_existing_studio_window() -> bool {
    let mut found: Option<(HWND, u32)> = None;
    unsafe {
        let _ = EnumWindows(
            Some(find_existing_studio_cb),
            LPARAM(&mut found as *mut Option<(HWND, u32)> as isize),
        );
        if let Some((hwnd, pid)) = found {
            let _ = AllowSetForegroundWindow(pid);
            let cmd = if IsIconic(hwnd).as_bool() {
                SW_RESTORE
            } else {
                SW_SHOW
            };
            let _ = ShowWindow(hwnd, cmd);
            let _ = BringWindowToTop(hwnd);
            let _ = SetForegroundWindow(hwnd);
            return true;
        }
    }
    false
}

fn acquire_studio_single_instance() -> Option<SingleInstanceGuard> {
    unsafe {
        let handle = CreateMutexW(None, true, w!("Local\\LivelyDreamsStudioSingleton")).ok()?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            let _ = CloseHandle(handle);
            let _ = focus_existing_studio_window();
            return None;
        }
        Some(SingleInstanceGuard(handle))
    }
}

fn main() -> Result<(), slint::PlatformError> {
    let Some(_single_instance) = acquire_studio_single_instance() else {
        return Ok(());
    };
    set_process_app_user_model_id();
    let initial_cfg = AppConfig::load_or_default();

    if std::env::var_os("SLINT_BACKEND").is_none() {
        // Default Studio to Slint's 0% GPU software renderer (pixel-identical 2D Fluent UI, ~45 MB lower RAM).
        std::env::set_var("SLINT_BACKEND", "winit-software");
    }

    ensure_engine_running();

    let cfg = Rc::new(RefCell::new(match send_command(&EngineCommand::GetConfig) {
        Ok(EngineResponse::Config(c)) => c,
        _ => initial_cfg,
    }));
    if cfg.borrow().start_engine_with_windows && !is_msix_packaged() {
        let _ = set_windows_autostart(true);
    }
    let cache = Rc::new(RefCell::new(StudioCache::new()));
    let telem_cache = Rc::new(RefCell::new(TelemetryUiCache::default()));
    let cust_lively_defs: Rc<RefCell<Vec<LivelyPropDef>>> = Rc::new(RefCell::new(Vec::new()));
    let lively_props_model: Rc<VecModel<UiLivelyProp>> = Rc::new(VecModel::default());
    let cust_save_timer = Rc::new(Timer::default());
    let cust_last_ipc = Rc::new(RefCell::new(Instant::now() - Duration::from_secs(1)));
    let pending_import_paths: Rc<RefCell<Vec<PathBuf>>> = Rc::new(RefCell::new(Vec::new()));
    let discover_catalog = Rc::new(RefCell::new(starter_catalog()));
    let discover_downloads: Rc<RefCell<HashMap<String, f32>>> = Rc::new(RefCell::new(HashMap::new()));
    let discover_thumbs: Rc<RefCell<HashMap<String, Image>>> = Rc::new(RefCell::new(HashMap::new()));
    let discover_hover_debounce = Rc::new(Timer::default());
    let discover_hover_anim = Rc::new(Timer::default());
    let discover_hover_gen = Arc::new(AtomicU64::new(0));
    let discover_hovered_id: Rc<RefCell<String>> = Rc::new(RefCell::new(String::new()));
    let discover_anim_frames: Rc<RefCell<Option<(String, Vec<Image>, u32)>>> =
        Rc::new(RefCell::new(None));
    let discover_hover_tick = Rc::new(RefCell::new(0usize));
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
    // Bind persistent VecModel ONCE so dragging sliders never replaces ModelRc or destroys TouchArea!
    ui.set_lively_props(ModelRc::from(lively_props_model.clone()));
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
    rebuild_discover_models(
        &ui,
        &cfg.borrow(),
        &mut cache.borrow_mut(),
        &discover_catalog.borrow(),
        &discover_downloads.borrow(),
        &mut discover_thumbs.borrow_mut(),
    );

    if let Some(t) = std::env::args().skip_while(|a| a != "--theme").nth(1) {
        match t.as_str() {
            "light" => {
                let th = resolve_active_theme("clean-light", cfg.borrow().theme_preset, false);
                apply_theme_to_ui(&ui, &th);
            }
            "dark" => {
                let th = resolve_active_theme("true-dark", cfg.borrow().theme_preset, true);
                apply_theme_to_ui(&ui, &th);
            }
            other => {
                let th = resolve_active_theme(other, cfg.borrow().theme_preset, true);
                apply_theme_to_ui(&ui, &th);
            }
        }
    }

    refresh_telemetry(&ui, &mut telem_cache.borrow_mut(), true);

    // Apply Win11 titlebar theme + custom app icon (WM_SETICON) + WM_DROPFILES
    let init_theme = {
        let c = cfg.borrow();
        resolve_active_theme(&c.active_theme_id, c.theme_preset, c.dark_theme)
    };
    let init_icon = cfg.borrow().app_icon;
    thread_local! {
        static DROP_PENDING_BRIDGE: RefCell<Option<Rc<RefCell<Vec<PathBuf>>>>> = const { RefCell::new(None) };
    }
    DROP_PENDING_BRIDGE.with(|slot| *slot.borrow_mut() = Some(pending_import_paths.clone()));
    let drop_ui_weak = ui.as_weak();
    let init_timer = Timer::default();
    init_timer.start(TimerMode::SingleShot, Duration::from_millis(80), move || {
        apply_win11_window_chrome(&init_theme, init_icon);
        let weak_cb = drop_ui_weak.clone();
        attach_file_drop_handler("LivelyDreams", move |path| {
            let w = weak_cb.clone();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = w.upgrade() {
                    let ok = populate_import_modal_from_path(&ui, &path);
                    DROP_PENDING_BRIDGE.with(|slot| {
                        if let Some(p) = slot.borrow().as_ref() {
                            if ok {
                                *p.borrow_mut() = vec![path];
                            } else {
                                p.borrow_mut().clear();
                            }
                        }
                    });
                    ui.set_import_modal_open(true);
                }
            });
        });
    });

    // Optional CLI --view launcher (0=Wallpapers, 1=Discover, 2=Settings, 3=Themes, 4=About)
    if let Some(view_arg) = std::env::args().skip_while(|a| a != "--view").nth(1) {
        match view_arg.as_str() {
            "wallpapers" => ui.set_active_nav(0),
            "discover" | "discover-wallpapers" => {
                ui.set_active_nav(1);
                ui.set_discover_tab(0);
            }
            "discover-themes" => {
                ui.set_active_nav(1);
                ui.set_discover_tab(1);
            }
            "settings" | "general" | "performance" => {
                ui.set_active_nav(2);
                ui.set_settings_expanded(true);
                ui.set_settings_tab(0);
            }
            "wallpaper-settings" | "playback" => {
                ui.set_active_nav(2);
                ui.set_settings_expanded(true);
                ui.set_settings_tab(1);
            }
            "automation" | "playlist" | "schedule" => {
                ui.set_active_nav(2);
                ui.set_settings_expanded(true);
                ui.set_settings_tab(2);
            }
            "display" | "library" | "storage" => {
                ui.set_active_nav(2);
                ui.set_settings_expanded(true);
                ui.set_settings_tab(3);
            }
            "themes" => {
                ui.set_active_nav(3);
            }
            "about" | "updates" => {
                ui.set_active_nav(4);
            }
            "dropdown" => {
                ui.set_active_nav(2);
                ui.set_settings_expanded(true);
                ui.set_settings_tab(0);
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
                    if pb.exists() && populate_import_modal_from_path(&ui, &pb) {
                        *pending_import_paths.borrow_mut() = vec![pb];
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
                    open_customize_for_wp(&ui, &cfg.borrow(), &wp, &cust_lively_defs, &lively_props_model);
                }
            }
            _ => {}
        }
    }

    // Calm 2-second diffed engine status & telemetry refresh (skips only when minimized so
    // Paused / Auto-Paused / Engine Active stays accurate even when Resource Stats are hidden!)
    let telem_timer = Timer::default();
    let telem_ui = ui.as_weak();
    let telem_cache_t = telem_cache.clone();
    let telem_cfg_t = cfg.clone();
    telem_timer.start(TimerMode::Repeated, Duration::from_secs(2), move || {
        if is_studio_window_minimized() {
            return;
        }
        if let Some(ui) = telem_ui.upgrade() {
            refresh_telemetry(&ui, &mut telem_cache_t.borrow_mut(), false);
            let manual_paused = ui.get_engine_paused();
            if telem_cfg_t.borrow().engine_paused != manual_paused {
                telem_cfg_t.borrow_mut().engine_paused = manual_paused;
            }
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
            let currently_paused = ui_weak
                .upgrade()
                .map(|u| u.get_engine_paused())
                .unwrap_or_else(|| cfg.borrow().engine_paused);
            let next = !currently_paused;
            {
                let mut c = cfg.borrow_mut();
                c.engine_paused = next;
                let _ = c.save();
            }
            let _ = send_command(&EngineCommand::SetPaused(next));
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_engine_paused(next);
                if next {
                    ui.set_engine_auto_paused(false);
                    ui.set_engine_pause_reason("".into());
                }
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

    // ==================== DATA-DRIVEN THEMES & ONLINE DISCOVER CALLBACKS ====================
    struct DiscoverBridge {
        ui: slint::Weak<AppWindow>,
        cfg: Rc<RefCell<AppConfig>>,
        cache: Rc<RefCell<StudioCache>>,
        catalog: Rc<RefCell<DiscoverCatalog>>,
        downloads: Rc<RefCell<HashMap<String, f32>>>,
        thumbs: Rc<RefCell<HashMap<String, Image>>>,
        toast_timer: Rc<Timer>,
        hover_gen: Arc<AtomicU64>,
        hovered_id: Rc<RefCell<String>>,
        hover_anim: Rc<Timer>,
        hover_tick: Rc<RefCell<usize>>,
        anim_frames: Rc<RefCell<Option<(String, Vec<Image>, u32)>>>,
    }
    thread_local! {
        static DISCOVER_BRIDGE: RefCell<Option<DiscoverBridge>> = const { RefCell::new(None) };
    }
    DISCOVER_BRIDGE.with(|b| {
        *b.borrow_mut() = Some(DiscoverBridge {
            ui: ui.as_weak(),
            cfg: cfg.clone(),
            cache: cache.clone(),
            catalog: discover_catalog.clone(),
            downloads: discover_downloads.clone(),
            thumbs: discover_thumbs.clone(),
            toast_timer: toast_timer.clone(),
            hover_gen: discover_hover_gen.clone(),
            hovered_id: discover_hovered_id.clone(),
            hover_anim: discover_hover_anim.clone(),
            hover_tick: discover_hover_tick.clone(),
            anim_frames: discover_anim_frames.clone(),
        });
    });

    {
        let cfg = cfg.clone();
        let cache = cache.clone();
        let catalog = discover_catalog.clone();
        let downloads = discover_downloads.clone();
        let thumbs = discover_thumbs.clone();
        let ui_weak = ui.as_weak();
        ui.on_toggle_theme(move || {
            let (theme, icon) = {
                let mut c = cfg.borrow_mut();
                let next_dark = !c.dark_theme;
                let next_id = if next_dark { "true-dark" } else { "clean-light" };
                let (lp, dk) = legacy_preset_from_theme_id(next_id);
                c.active_theme_id = next_id.into();
                c.theme_preset = lp;
                c.dark_theme = dk.unwrap_or(next_dark);
                let _ = c.save();
                let _ = send_command(&EngineCommand::ApplyFullConfig(c.clone()));
                (resolve_active_theme(&c.active_theme_id, c.theme_preset, c.dark_theme), c.app_icon)
            };
            apply_win11_window_chrome(&theme, icon);
            if let Some(ui) = ui_weak.upgrade() {
                apply_theme_to_ui(&ui, &theme);
                rebuild_themes_model(&ui, &cfg.borrow());
                rebuild_discover_models(&ui, &cfg.borrow(), &mut cache.borrow_mut(), &catalog.borrow(), &downloads.borrow(), &mut thumbs.borrow_mut());
            }
        });
    }

    {
        let cfg = cfg.clone();
        let cache = cache.clone();
        let catalog = discover_catalog.clone();
        let downloads = discover_downloads.clone();
        let thumbs = discover_thumbs.clone();
        let ui_weak = ui.as_weak();
        ui.on_select_theme_mode(move |dark| {
            let target_id = if dark { "true-dark" } else { "clean-light" };
            let (theme, icon) = {
                let mut c = cfg.borrow_mut();
                let (lp, dk) = legacy_preset_from_theme_id(target_id);
                c.active_theme_id = target_id.into();
                c.theme_preset = lp;
                c.dark_theme = dk.unwrap_or(dark);
                let _ = c.save();
                let _ = send_command(&EngineCommand::ApplyFullConfig(c.clone()));
                (resolve_active_theme(&c.active_theme_id, c.theme_preset, c.dark_theme), c.app_icon)
            };
            apply_win11_window_chrome(&theme, icon);
            if let Some(ui) = ui_weak.upgrade() {
                apply_theme_to_ui(&ui, &theme);
                rebuild_themes_model(&ui, &cfg.borrow());
                rebuild_discover_models(&ui, &cfg.borrow(), &mut cache.borrow_mut(), &catalog.borrow(), &downloads.borrow(), &mut thumbs.borrow_mut());
            }
        });
    }

    {
        let cfg = cfg.clone();
        let cache = cache.clone();
        let catalog = discover_catalog.clone();
        let downloads = discover_downloads.clone();
        let thumbs = discover_thumbs.clone();
        let ui_weak = ui.as_weak();
        ui.on_select_theme_id(move |id| {
            let id_str = id.to_string();
            let (theme, icon) = {
                let mut c = cfg.borrow_mut();
                let (lp, dk) = legacy_preset_from_theme_id(&id_str);
                c.active_theme_id = id_str.clone();
                c.theme_preset = lp;
                let resolved = resolve_active_theme(&id_str, lp, c.dark_theme);
                c.dark_theme = dk.unwrap_or(resolved.is_dark);
                let _ = c.save();
                let _ = send_command(&EngineCommand::ApplyFullConfig(c.clone()));
                (resolved, c.app_icon)
            };
            apply_win11_window_chrome(&theme, icon);
            if let Some(ui) = ui_weak.upgrade() {
                apply_theme_to_ui(&ui, &theme);
                rebuild_themes_model(&ui, &cfg.borrow());
                rebuild_discover_models(&ui, &cfg.borrow(), &mut cache.borrow_mut(), &catalog.borrow(), &downloads.borrow(), &mut thumbs.borrow_mut());
            }
        });
    }

    {
        let cfg = cfg.clone();
        let cache = cache.clone();
        let catalog = discover_catalog.clone();
        let downloads = discover_downloads.clone();
        let thumbs = discover_thumbs.clone();
        let toast_timer = toast_timer.clone();
        let ui_weak = ui.as_weak();
        ui.on_delete_custom_theme(move |id| {
            let id_str = id.to_string();
            if let Err(e) = delete_custom_theme(&id_str) {
                if let Some(ui) = ui_weak.upgrade() {
                    show_toast(&ui, &toast_timer, e, true);
                }
                return;
            }
            let fall_back_theme = {
                let mut c = cfg.borrow_mut();
                if c.active_theme_id.eq_ignore_ascii_case(&id_str) {
                    c.active_theme_id = "true-dark".into();
                    let (lp, _) = legacy_preset_from_theme_id("true-dark");
                    c.theme_preset = lp;
                    c.dark_theme = true;
                    let _ = c.save();
                    let _ = send_command(&EngineCommand::ApplyFullConfig(c.clone()));
                    Some((resolve_active_theme("true-dark", lp, true), c.app_icon))
                } else {
                    None
                }
            };
            if let Some(ui) = ui_weak.upgrade() {
                if let Some((th, icon)) = fall_back_theme {
                    apply_win11_window_chrome(&th, icon);
                    apply_theme_to_ui(&ui, &th);
                }
                rebuild_themes_model(&ui, &cfg.borrow());
                rebuild_discover_models(&ui, &cfg.borrow(), &mut cache.borrow_mut(), &catalog.borrow(), &downloads.borrow(), &mut thumbs.borrow_mut());
                show_toast(&ui, &toast_timer, "Custom theme removed", false);
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        ui.on_refresh_discover(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            if ui.get_discover_loading() {
                return;
            }
            ui.set_discover_loading(true);
            std::thread::Builder::new()
                .name("discover-sync".into())
                .spawn(move || {
                    let cat = fetch_catalog();
                    let thumb_jobs: Vec<(String, String)> = cat
                        .wallpapers
                        .iter()
                        .filter(|w| !w.thumb_url.trim().is_empty() && cached_thumb_path(&w.id).is_none())
                        .map(|w| (w.id.clone(), w.thumb_url.clone()))
                        .collect();
                    let _ = slint::invoke_from_event_loop(move || {
                        DISCOVER_BRIDGE.with(|b| {
                            let borrow = b.borrow();
                            let Some(br) = borrow.as_ref() else { return };
                            *br.catalog.borrow_mut() = cat;
                            if let Some(ui) = br.ui.upgrade() {
                                ui.set_discover_loading(false);
                                rebuild_discover_models(
                                    &ui,
                                    &br.cfg.borrow(),
                                    &mut br.cache.borrow_mut(),
                                    &br.catalog.borrow(),
                                    &br.downloads.borrow(),
                                    &mut br.thumbs.borrow_mut(),
                                );
                            }
                        });
                    });
                    if !thumb_jobs.is_empty() {
                        std::thread::Builder::new()
                            .name("discover-thumbs".into())
                            .spawn(move || {
                                let mut fetched = 0usize;
                                for (idx, (id, url)) in thumb_jobs.into_iter().enumerate() {
                                    if fetch_thumb_cached(&id, &url).is_some() {
                                        fetched += 1;
                                        if fetched % 4 == 0 {
                                            let _ = slint::invoke_from_event_loop(|| {
                                                DISCOVER_BRIDGE.with(|b| {
                                                    let borrow = b.borrow();
                                                    let Some(br) = borrow.as_ref() else { return };
                                                    if let Some(ui) = br.ui.upgrade() {
                                                        rebuild_discover_models(
                                                            &ui,
                                                            &br.cfg.borrow(),
                                                            &mut br.cache.borrow_mut(),
                                                            &br.catalog.borrow(),
                                                            &br.downloads.borrow(),
                                                            &mut br.thumbs.borrow_mut(),
                                                        );
                                                    }
                                                });
                                            });
                                        }
                                    }
                                    let _ = idx;
                                }
                                if fetched > 0 {
                                    let _ = slint::invoke_from_event_loop(|| {
                                        DISCOVER_BRIDGE.with(|b| {
                                            let borrow = b.borrow();
                                            let Some(br) = borrow.as_ref() else { return };
                                            if let Some(ui) = br.ui.upgrade() {
                                                rebuild_discover_models(
                                                    &ui,
                                                    &br.cfg.borrow(),
                                                    &mut br.cache.borrow_mut(),
                                                    &br.catalog.borrow(),
                                                    &br.downloads.borrow(),
                                                    &mut br.thumbs.borrow_mut(),
                                                );
                                            }
                                        });
                                    });
                                }
                            })
                            .ok();
                    }
                })
                .ok();
        });
    }

    {
        let cfg = cfg.clone();
        let cache = cache.clone();
        let catalog = discover_catalog.clone();
        let downloads = discover_downloads.clone();
        let thumbs = discover_thumbs.clone();
        let d_debounce = discover_hover_debounce.clone();
        let d_anim = discover_hover_anim.clone();
        let d_gen = discover_hover_gen.clone();
        let d_hovered = discover_hovered_id.clone();
        let d_frames = discover_anim_frames.clone();
        let ui_weak = ui.as_weak();
        ui.on_set_discover_tab(move |tab| {
            d_gen.fetch_add(1, Ordering::Relaxed);
            d_debounce.stop();
            d_anim.stop();
            d_hovered.borrow_mut().clear();
            *d_frames.borrow_mut() = None;
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_discover_tab(tab);
                rebuild_discover_models(&ui, &cfg.borrow(), &mut cache.borrow_mut(), &catalog.borrow(), &downloads.borrow(), &mut thumbs.borrow_mut());
            }
        });
    }

    {
        let cfg = cfg.clone();
        let cache = cache.clone();
        let catalog = discover_catalog.clone();
        let downloads = discover_downloads.clone();
        let thumbs = discover_thumbs.clone();
        let d_debounce = discover_hover_debounce.clone();
        let d_anim = discover_hover_anim.clone();
        let d_gen = discover_hover_gen.clone();
        let d_hovered = discover_hovered_id.clone();
        let d_frames = discover_anim_frames.clone();
        let ui_weak = ui.as_weak();
        ui.on_set_discover_filter(move |f| {
            d_gen.fetch_add(1, Ordering::Relaxed);
            d_debounce.stop();
            d_anim.stop();
            d_hovered.borrow_mut().clear();
            *d_frames.borrow_mut() = None;
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_discover_filter(f);
                rebuild_discover_models(&ui, &cfg.borrow(), &mut cache.borrow_mut(), &catalog.borrow(), &downloads.borrow(), &mut thumbs.borrow_mut());
            }
        });
    }

    {
        let cfg = cfg.clone();
        let cache = cache.clone();
        let catalog = discover_catalog.clone();
        let downloads = discover_downloads.clone();
        let thumbs = discover_thumbs.clone();
        let d_debounce = discover_hover_debounce.clone();
        let d_anim = discover_hover_anim.clone();
        let d_gen = discover_hover_gen.clone();
        let d_hovered = discover_hovered_id.clone();
        let d_frames = discover_anim_frames.clone();
        let ui_weak = ui.as_weak();
        ui.on_search_discover(move |q| {
            d_gen.fetch_add(1, Ordering::Relaxed);
            d_debounce.stop();
            d_anim.stop();
            d_hovered.borrow_mut().clear();
            *d_frames.borrow_mut() = None;
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_discover_search(q);
                rebuild_discover_models(&ui, &cfg.borrow(), &mut cache.borrow_mut(), &catalog.borrow(), &downloads.borrow(), &mut thumbs.borrow_mut());
            }
        });
    }

    // Lazy animated hover preview playback for Discover feed cards
    {
        let cfg = cfg.clone();
        let catalog = discover_catalog.clone();
        let thumbs = discover_thumbs.clone();
        let d_debounce = discover_hover_debounce.clone();
        let d_anim = discover_hover_anim.clone();
        let d_gen = discover_hover_gen.clone();
        let d_hovered = discover_hovered_id.clone();
        let d_frames = discover_anim_frames.clone();
        let d_tick = discover_hover_tick.clone();
        let ui_weak = ui.as_weak();
        ui.on_hover_discover_wallpaper(move |id| {
            let Some(ui) = ui_weak.upgrade() else { return };
            let next_id = id.to_string();
            let prev_id = d_hovered.borrow().clone();
            if !prev_id.is_empty() && prev_id != next_id {
                if let Some(static_img) = thumbs.borrow().get(&prev_id).cloned() {
                    update_discover_card_frame(&ui, &prev_id, static_img, false);
                } else {
                    clear_discover_card_preview_flag(&ui, &prev_id);
                }
            }
            let my_gen = d_gen.fetch_add(1, Ordering::Relaxed) + 1;
            d_debounce.stop();
            d_anim.stop();
            *d_hovered.borrow_mut() = next_id.clone();

            if next_id.is_empty() || ui.get_active_nav() != 1 || ui.get_discover_tab() != 0 {
                *d_frames.borrow_mut() = None;
                return;
            }

            let ui_w = ui.as_weak();
            let c_cfg = cfg.clone();
            let c_cat = catalog.clone();
            let c_gen = d_gen.clone();
            let c_hovered = d_hovered.clone();
            let c_anim = d_anim.clone();
            let c_frames = d_frames.clone();
            let c_tick = d_tick.clone();
            d_debounce.start(TimerMode::SingleShot, Duration::from_millis(180), move || {
                if c_gen.load(Ordering::Relaxed) != my_gen {
                    return;
                }
                let Some(ui) = ui_w.upgrade() else { return };
                if ui.get_active_nav() != 1 || ui.get_discover_tab() != 0 {
                    return;
                }
                if c_hovered.borrow().as_str() != next_id.as_str() {
                    return;
                }
                let item_opt = c_cat
                    .borrow()
                    .wallpapers
                    .iter()
                    .find(|w| w.id == next_id)
                    .cloned();
                let Some(item) = item_opt else { return };

                // Check local matching wallpaper's `preview.gif` first, else cached GIF, else remote `preview_url`.
                let local_gif = {
                    let hint = item.bundled_source_hint.as_deref().unwrap_or(&item.title);
                    c_cfg
                        .borrow()
                        .wallpapers
                        .iter()
                        .find(|local| {
                            local.id.eq_ignore_ascii_case(&item.id)
                                || local.name.eq_ignore_ascii_case(hint)
                        })
                        .and_then(|local| {
                            let base = Path::new(&local.source);
                            let dir = if base.is_dir() {
                                base.to_path_buf()
                            } else {
                                base.parent()?.to_path_buf()
                            };
                            local
                                .preview_file
                                .as_deref()
                                .map(|f| dir.join(f))
                                .filter(|p| p.is_file())
                                .or_else(|| {
                                    let p = dir.join("preview.gif");
                                    if p.is_file() { Some(p) } else { None }
                                })
                        })
                };
                let cached_gif = local_gif.or_else(|| cached_preview_gif_path(&item.id));
                let preview_url = item.preview_url.clone();
                if cached_gif.is_none() && preview_url.trim().is_empty() {
                    return;
                }

                // Already decoded?
                let already = c_frames
                    .borrow()
                    .as_ref()
                    .map(|(k, v, _)| k == &next_id && v.len() >= 2)
                    .unwrap_or(false);
                if already {
                    start_discover_anim_timer(&ui, &c_anim, &c_frames, &c_tick, &c_hovered, &next_id);
                    return;
                }

                let target_id = next_id.clone();
                let gen_bg = c_gen.clone();
                let _ = std::thread::Builder::new()
                    .name("discover-prev".into())
                    .spawn(move || {
                        let path = match cached_gif {
                            Some(p) => p,
                            None => {
                                let Some(p) = fetch_preview_gif_cached(&target_id, &preview_url) else {
                                    return;
                                };
                                p
                            }
                        };
                        if gen_bg.load(Ordering::Relaxed) != my_gen {
                            return;
                        }
                        let is_cancelled = || gen_bg.load(Ordering::Relaxed) != my_gen;
                        let Some(decoded) = decode_wic_gif_file_frames(
                            &path.display().to_string(),
                            384,
                            216,
                            18,
                            &is_cancelled,
                        ) else {
                            return;
                        };
                        if decoded.frames.len() < 2 || gen_bg.load(Ordering::Relaxed) != my_gen {
                            return;
                        }
                        let frame_ms = decoded.frame_ms.clamp(65, 180);
                        let raw_frames = decoded.frames;
                        let _ = slint::invoke_from_event_loop(move || {
                            DISCOVER_BRIDGE.with(|b| {
                                let borrow = b.borrow();
                                let Some(br) = borrow.as_ref() else { return };
                                if br.hover_gen.load(Ordering::Relaxed) != my_gen {
                                    return;
                                }
                                let Some(ui) = br.ui.upgrade() else { return };
                                if ui.get_active_nav() != 1
                                    || ui.get_discover_tab() != 0
                                    || br.hovered_id.borrow().as_str() != target_id.as_str()
                                {
                                    return;
                                }
                                let imgs: Vec<Image> = raw_frames
                                    .iter()
                                    .map(|f| rgba_to_image(f, 384, 216))
                                    .collect();
                                *br.anim_frames.borrow_mut() =
                                    Some((target_id.clone(), imgs, frame_ms));
                                start_discover_anim_timer(
                                    &ui,
                                    &br.hover_anim,
                                    &br.anim_frames,
                                    &br.hover_tick,
                                    &br.hovered_id,
                                    &target_id,
                                );
                            });
                        });
                    });
            });
        });
    }

    {
        let cfg = cfg.clone();
        let cache = cache.clone();
        let catalog = discover_catalog.clone();
        let downloads = discover_downloads.clone();
        let thumbs = discover_thumbs.clone();
        let toast_timer = toast_timer.clone();
        let ui_weak = ui.as_weak();
        ui.on_install_discover_theme(move |id| {
            let item = catalog
                .borrow()
                .themes
                .iter()
                .find(|t| t.id == id.as_str())
                .cloned();
            let Some(item) = item else { return };
            match install_discover_theme(&item) {
                Ok(installed) => {
                    let icon = {
                        let mut c = cfg.borrow_mut();
                        let (lp, _) = legacy_preset_from_theme_id(&installed.id);
                        c.active_theme_id = installed.id.clone();
                        c.theme_preset = lp;
                        c.dark_theme = installed.is_dark;
                        let _ = c.save();
                        let _ = send_command(&EngineCommand::ApplyFullConfig(c.clone()));
                        c.app_icon
                    };
                    apply_win11_window_chrome(&installed, icon);
                    if let Some(ui) = ui_weak.upgrade() {
                        apply_theme_to_ui(&ui, &installed);
                        rebuild_themes_model(&ui, &cfg.borrow());
                        rebuild_discover_models(&ui, &cfg.borrow(), &mut cache.borrow_mut(), &catalog.borrow(), &downloads.borrow(), &mut thumbs.borrow_mut());
                        show_toast(&ui, &toast_timer, format!("Installed & applied theme: {}", installed.name), false);
                    }
                }
                Err(e) => {
                    if let Some(ui) = ui_weak.upgrade() {
                        show_toast(&ui, &toast_timer, e, true);
                    }
                }
            }
        });
    }

    {
        let cfg = cfg.clone();
        let cache = cache.clone();
        let telem_cache = telem_cache.clone();
        let toast_timer = toast_timer.clone();
        let catalog = discover_catalog.clone();
        let ui_weak = ui.as_weak();
        ui.on_apply_bundled_discover_wallpaper(move |id| {
            let Some(ui) = ui_weak.upgrade() else { return };
            let target_title = catalog
                .borrow()
                .wallpapers
                .iter()
                .find(|w| w.id == id.as_str())
                .and_then(|w| w.bundled_source_hint.clone().or_else(|| Some(w.title.clone())))
                .unwrap_or_else(|| id.to_string());
            let found_idx = cfg.borrow().wallpapers.iter().position(|w| {
                w.id.eq_ignore_ascii_case(id.as_str())
                    || w.name.eq_ignore_ascii_case(&target_title)
            });
            if let Some(idx) = found_idx {
                ui.set_wp_filter(0);
                ui.set_wp_search("".into());
                let mon_idx = ui.get_active_monitor_index().max(0) as u32;
                apply_wallpaper_by_index(&ui, &cfg, &cache, &telem_cache, &toast_timer, idx as i32, mon_idx);
                ui.set_active_nav(0);
            } else {
                show_toast(&ui, &toast_timer, format!("{target_title} is not in your local library yet"), false);
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let catalog = discover_catalog.clone();
        let downloads = discover_downloads.clone();
        let cfg = cfg.clone();
        let cache = cache.clone();
        let thumbs = discover_thumbs.clone();
        let toast_timer = toast_timer.clone();
        ui.on_download_discover_wallpaper(move |id| {
            let item = catalog
                .borrow()
                .wallpapers
                .iter()
                .find(|w| w.id == id.as_str())
                .cloned();
            let Some(item) = item else { return };
            if downloads.borrow().contains_key(&item.id) {
                return;
            }
            downloads.borrow_mut().insert(item.id.clone(), 0.02);
            if let Some(ui) = ui_weak.upgrade() {
                rebuild_discover_models(&ui, &cfg.borrow(), &mut cache.borrow_mut(), &catalog.borrow(), &downloads.borrow(), &mut thumbs.borrow_mut());
                show_toast(&ui, &toast_timer, format!("Downloading {}...", item.title), false);
            }
            let item_id = item.id.clone();
            let item_id_prog = item.id.clone();
            std::thread::Builder::new()
                .name("discover-dl".into())
                .spawn(move || {
                    let res = download_and_install_wallpaper(&item, |frac, _msg| {
                        let pid = item_id_prog.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            DISCOVER_BRIDGE.with(|b| {
                                let borrow = b.borrow();
                                let Some(br) = borrow.as_ref() else { return };
                                br.downloads.borrow_mut().insert(pid, frac);
                                if let Some(ui) = br.ui.upgrade() {
                                    rebuild_discover_models(
                                        &ui,
                                        &br.cfg.borrow(),
                                        &mut br.cache.borrow_mut(),
                                        &br.catalog.borrow(),
                                        &br.downloads.borrow(),
                                        &mut br.thumbs.borrow_mut(),
                                    );
                                }
                            });
                        });
                    });
                    let _ = slint::invoke_from_event_loop(move || {
                        DISCOVER_BRIDGE.with(|b| {
                            let borrow = b.borrow();
                            let Some(br) = borrow.as_ref() else { return };
                            br.downloads.borrow_mut().remove(&item_id);
                            let Some(ui) = br.ui.upgrade() else { return };
                            match res {
                                Ok(entry) => {
                                    let mon_idx = ui.get_active_monitor_index().max(0) as u32;
                                    {
                                        let mut c = br.cfg.borrow_mut();
                                        c.wallpapers.retain(|w| w.id != entry.id);
                                        c.wallpapers.insert(0, entry.clone());
                                        c.engine_paused = false;
                                        if let Some(m) = c.monitors.first_mut() {
                                            m.wallpaper_id = entry.id.clone();
                                        }
                                        let _ = c.save();
                                    }
                                    let _ = send_command(&EngineCommand::ImportWallpaper(entry.clone()));
                                    let _ = send_command(&EngineCommand::ApplyWallpaper {
                                        monitor_index: mon_idx,
                                        wallpaper_id: entry.id.clone(),
                                    });
                                    sync_ui_from_config(&ui, &br.cfg.borrow(), &mut br.cache.borrow_mut());
                                    rebuild_discover_models(
                                        &ui,
                                        &br.cfg.borrow(),
                                        &mut br.cache.borrow_mut(),
                                        &br.catalog.borrow(),
                                        &br.downloads.borrow(),
                                        &mut br.thumbs.borrow_mut(),
                                    );
                                    show_toast(&ui, &br.toast_timer, format!("Downloaded & applied: {}", entry.name), false);
                                }
                                Err(e) => {
                                    rebuild_discover_models(
                                        &ui,
                                        &br.cfg.borrow(),
                                        &mut br.cache.borrow_mut(),
                                        &br.catalog.borrow(),
                                        &br.downloads.borrow(),
                                        &mut br.thumbs.borrow_mut(),
                                    );
                                    show_toast(&ui, &br.toast_timer, format!("Download failed: {e}"), true);
                                }
                            }
                        });
                    });
                })
                .ok();
        });
    }

    {
        let cfg = cfg.clone();
        let toast_timer = toast_timer.clone();
        let ui_weak = ui.as_weak();
        ui.on_select_app_icon(move |idx| {
            let style = AppIconStyle::from_index(idx);
            let theme = {
                let mut c = cfg.borrow_mut();
                c.app_icon = style;
                let _ = c.save();
                let _ = send_command(&EngineCommand::ApplyFullConfig(c.clone()));
                resolve_active_theme(&c.active_theme_id, c.theme_preset, c.dark_theme)
            };
            apply_win11_window_chrome(&theme, style);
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
        let props_model = lively_props_model.clone();
        let ui_weak = ui.as_weak();
        ui.on_open_customize(move |idx| {
            let Some(ui) = ui_weak.upgrade() else { return };
            let visible =
                filtered_wallpapers(&cfg.borrow(), ui.get_wp_filter(), ui.get_wp_search().as_str());
            if let Some(wp) = visible.get(idx as usize) {
                open_customize_for_wp(&ui, &cfg.borrow(), wp, &cust_defs, &props_model);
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
            let c_ref = cfg.borrow();
            ui.set_playlist_item_count(c_ref.playlist_candidate_count() as i32);
            ui.set_playlist_source_name(c_ref.playlist_source_label().into());
            rebuild_gallery_model(&ui, &c_ref, &mut cache.borrow_mut());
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
    thread_local! {
        static CUST_SAVE_CFG: RefCell<Option<Rc<RefCell<AppConfig>>>> = const { RefCell::new(None) };
    }
    CUST_SAVE_CFG.with(|slot| *slot.borrow_mut() = Some(cfg.clone()));

    {
        let cfg = cfg.clone();
        let save_timer = cust_save_timer.clone();
        let last_ipc = cust_last_ipc.clone();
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
                5 => FPS_CAP_NATIVE,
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
                s.speed = spd.clamp(0.25, 8.0);
                s.dim_percent = dim.clamp(0, 75) as u8;
                s.fit = fit;
                s.fps_cap = fps_cap;
                s.mute_audio = mute;
                c.set_settings_for(&wp_id, s.clone());
                s
            };
            let now = Instant::now();
            if now.duration_since(*last_ipc.borrow()) >= Duration::from_millis(35) {
                *last_ipc.borrow_mut() = now;
                let _ = send_command(&EngineCommand::UpdateWallpaperSettings {
                    wallpaper_id: wp_id,
                    settings,
                });
            }
            save_timer.start(TimerMode::SingleShot, Duration::from_millis(250), || {
                CUST_SAVE_CFG.with(|slot| {
                    if let Some(c) = slot.borrow().as_ref() {
                        let _ = c.borrow().save();
                    }
                });
            });
        });
    }

    {
        let cfg = cfg.clone();
        let save_timer = cust_save_timer.clone();
        let last_ipc = cust_last_ipc.clone();
        let ui_weak = ui.as_weak();
        ui.on_cust_slider_released(move || {
            save_timer.stop();
            let Some(ui) = ui_weak.upgrade() else { return };
            let wp_id = ui.get_cust_wp_id().to_string();
            let settings = {
                let c = cfg.borrow();
                let _ = c.save();
                if wp_id.is_empty() {
                    None
                } else {
                    Some(c.settings_for(&wp_id))
                }
            };
            if let Some(s) = settings {
                *last_ipc.borrow_mut() = Instant::now();
                let _ = send_command(&EngineCommand::UpdateWallpaperSettings {
                    wallpaper_id: wp_id,
                    settings: s,
                });
            }
        });
    }

    {
        let cfg = cfg.clone();
        let cust_defs = cust_lively_defs.clone();
        let props_model = lively_props_model.clone();
        let save_timer = cust_save_timer.clone();
        let toast_timer = toast_timer.clone();
        let ui_weak = ui.as_weak();
        ui.on_reset_cust_settings(move || {
            save_timer.stop();
            let Some(ui) = ui_weak.upgrade() else { return };
            let wp_id = ui.get_cust_wp_id().to_string();
            if wp_id.is_empty() {
                return;
            }
            let def = WallpaperCustomSettings::default();
            let wp_opt = {
                let mut c = cfg.borrow_mut();
                c.set_settings_for(&wp_id, def.clone());
                let _ = c.save();
                c.wallpapers.iter().find(|w| w.id == wp_id).cloned()
            };
            let _ = send_command(&EngineCommand::UpdateWallpaperSettings {
                wallpaper_id: wp_id,
                settings: def,
            });
            if let Some(wp) = wp_opt {
                open_customize_for_wp(&ui, &cfg.borrow(), &wp, &cust_defs, &props_model);
            }
            show_toast(&ui, &toast_timer, "Wallpaper settings reset", false);
        });
    }

    {
        let cfg = cfg.clone();
        let cust_defs = cust_lively_defs.clone();
        let props_model = lively_props_model.clone();
        let save_timer = cust_save_timer.clone();
        let last_ipc = cust_last_ipc.clone();
        let ui_weak = ui.as_weak();
        ui.on_update_lively_prop_num(move |key, val| {
            let Some(ui) = ui_weak.upgrade() else { return };
            apply_lively_prop_override(
                &ui,
                &cfg,
                &cust_defs,
                &props_model,
                &save_timer,
                &last_ipc,
                key.as_str(),
                PropValue::Number(val as f64),
            );
        });
    }

    {
        let cfg = cfg.clone();
        let cust_defs = cust_lively_defs.clone();
        let props_model = lively_props_model.clone();
        let save_timer = cust_save_timer.clone();
        let last_ipc = cust_last_ipc.clone();
        let ui_weak = ui.as_weak();
        ui.on_update_lively_prop_bool(move |key, val| {
            let Some(ui) = ui_weak.upgrade() else { return };
            apply_lively_prop_override(
                &ui,
                &cfg,
                &cust_defs,
                &props_model,
                &save_timer,
                &last_ipc,
                key.as_str(),
                PropValue::Bool(val),
            );
        });
    }

    {
        let cfg = cfg.clone();
        let cust_defs = cust_lively_defs.clone();
        let props_model = lively_props_model.clone();
        let save_timer = cust_save_timer.clone();
        let last_ipc = cust_last_ipc.clone();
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
                    &props_model,
                    &save_timer,
                    &last_ipc,
                    key.as_str(),
                    PropValue::String(normalized.to_ascii_uppercase()),
                );
            }
        });
    }

    {
        let cfg = cfg.clone();
        let cust_defs = cust_lively_defs.clone();
        let props_model = lively_props_model.clone();
        let save_timer = cust_save_timer.clone();
        let last_ipc = cust_last_ipc.clone();
        let ui_weak = ui.as_weak();
        ui.on_update_lively_prop_text(move |key, text| {
            let Some(ui) = ui_weak.upgrade() else { return };
            apply_lively_prop_override(
                &ui,
                &cfg,
                &cust_defs,
                &props_model,
                &save_timer,
                &last_ipc,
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

    // One-click 4K/1440p -> 1080p 30 FPS H.264 optimization inside Customize modal
    {
        let cfg = cfg.clone();
        let toast_timer = toast_timer.clone();
        let ui_weak = ui.as_weak();
        ui.on_optimize_cust_video_1080p(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            if ui.get_cust_optimizing_hd() {
                return;
            }
            let wp_id = ui.get_cust_wp_id().to_string();
            let wp_opt = cfg.borrow().wallpapers.iter().find(|w| w.id == wp_id).cloned();
            let Some(wp) = wp_opt else { return };
            if wp.kind != WallpaperKind::Video || !wp.managed {
                return;
            }
            let src = PathBuf::from(&wp.source);
            let Some(pkg_dir) = src.parent().map(|p| p.to_path_buf()) else { return };
            let tmp_out = pkg_dir.join("wallpaper_opt_tmp.mp4");
            let was_active = cfg
                .borrow()
                .monitors
                .first()
                .map(|m| m.wallpaper_id == wp_id)
                .unwrap_or(false);
            ui.set_cust_optimizing_hd(true);
            show_toast(&ui, &toast_timer, "Optimizing video to 1080p 30 FPS...", false);
            let _ = std::thread::Builder::new()
                .name("opt-1080p".into())
                .spawn(move || {
                    let req = OptimizeRequest {
                        source: src.clone(),
                        output: tmp_out.clone(),
                        preset: OptimizePreset::Hd1080p30,
                        trim_start_s: 0.0,
                        trim_end_s: 0.0,
                    };
                    let res = optimize_video_mf(&req, |_| {});
                    let _ = slint::invoke_from_event_loop(move || {
                        DISCOVER_BRIDGE.with(|b| {
                            let borrow = b.borrow();
                            let Some(br) = borrow.as_ref() else { return };
                            let Some(ui) = br.ui.upgrade() else { return };
                            ui.set_cust_optimizing_hd(false);
                            match res {
                                Ok(info) => {
                                    if was_active {
                                        let _ = send_command(&EngineCommand::SetPaused(true));
                                        std::thread::sleep(Duration::from_millis(180));
                                    }
                                    let _ = std::fs::remove_file(&src);
                                    if std::fs::rename(&tmp_out, &src).is_ok() {
                                        let res_lbl = format!("{}×{}", info.width, info.height);
                                        let fps_int = info.fps.round().clamp(1.0, 120.0) as u32;
                                        let codec_lbl = format!("MP4 · DXVA · {:.1} MB", info.size_mb);
                                        {
                                            let mut c = br.cfg.borrow_mut();
                                            if let Some(entry) =
                                                c.wallpapers.iter_mut().find(|w| w.id == wp_id)
                                            {
                                                entry.resolution = res_lbl.clone();
                                                entry.codec_label = codec_lbl.clone();
                                                entry.default_fps = fps_int;
                                                if let Ok(raw) =
                                                    std::fs::read_to_string(pkg_dir.join("manifest.json"))
                                                {
                                                    if let Ok(mut m) = serde_json::from_str::<
                                                        studio_core::library::ManagedWallpaperManifest,
                                                    >(&raw)
                                                    {
                                                        m.resolution = res_lbl.clone();
                                                        m.codec_label = codec_lbl.clone();
                                                        let _ =
                                                            studio_core::library::save_wallpaper_manifest(
                                                                &pkg_dir, &m,
                                                            );
                                                    }
                                                }
                                            }
                                            let _ = c.save();
                                            let _ = send_command(&EngineCommand::ApplyFullConfig(
                                                c.clone(),
                                            ));
                                        }
                                        if was_active {
                                            let _ = send_command(&EngineCommand::SetPaused(false));
                                        }
                                        ui.set_cust_can_optimize_hd(false);
                                        ui.set_cust_native_fps(fps_int as i32);
                                        ui.set_cust_wp_meta(
                                            format!("{codec_lbl} · {res_lbl} · {fps_int} FPS").into(),
                                        );
                                        rebuild_gallery_model(
                                            &ui,
                                            &br.cfg.borrow(),
                                            &mut br.cache.borrow_mut(),
                                        );
                                        show_toast(
                                            &ui,
                                            &br.toast_timer,
                                            format!("Optimized to {res_lbl} ({:.1} MB)!", info.size_mb),
                                            false,
                                        );
                                    } else {
                                        let _ = std::fs::remove_file(&tmp_out);
                                        show_toast(
                                            &ui,
                                            &br.toast_timer,
                                            "Could not replace video (file in use)",
                                            true,
                                        );
                                    }
                                }
                                Err(e) => {
                                    let _ = std::fs::remove_file(&tmp_out);
                                    show_toast(&ui, &br.toast_timer, format!("Optimize failed: {e}"), true);
                                }
                            }
                        });
                    });
                });
        });
    }

    // Day / Night Schedule Wallpaper Dropdown Picker
    {
        let cfg = cfg.clone();
        let ui_weak = ui.as_weak();
        ui.on_open_schedule_wp_picker(move |is_day, ax, ay, aw, ah| {
            let Some(ui) = ui_weak.upgrade() else { return };
            let target = if is_day {
                "schedule-day-wp"
            } else {
                "schedule-night-wp"
            };
            if ui.get_picker_open() && ui.get_picker_target().as_str() == target {
                ui.set_picker_open(false);
                return;
            }
            let c = cfg.borrow();
            let current_id = if is_day {
                c.schedule.day_wallpaper_id.as_str()
            } else {
                c.schedule.night_wallpaper_id.as_str()
            };
            let mut opts: Vec<SharedString> = Vec::with_capacity(c.wallpapers.len() + 1);
            opts.push("Keep Current".into());
            let mut sel = 0i32;
            for (i, w) in c.wallpapers.iter().enumerate() {
                if !current_id.is_empty() && w.id == current_id {
                    sel = (i + 1) as i32;
                }
                opts.push(w.name.clone().into());
            }
            ui.set_picker_target(target.into());
            ui.set_picker_title(if is_day { "Day Wallpaper" } else { "Night Wallpaper" }.into());
            ui.set_picker_options(ModelRc::new(VecModel::from(opts)));
            ui.set_picker_selected(sel);
            ui.set_picker_focused_idx(sel);
            ui.set_picker_anchor_x(ax);
            ui.set_picker_anchor_y(ay);
            ui.set_picker_anchor_w(aw);
            ui.set_picker_anchor_h(ah);
            ui.set_picker_open(true);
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
                    _ => {
                        if !def.option_values.is_empty() {
                            match &def.value {
                                PropValue::String(s) => def
                                    .option_values
                                    .iter()
                                    .position(|v| v == s)
                                    .unwrap_or(0) as i32,
                                PropValue::Number(n) => n.round().max(0.0) as i32,
                                _ => 0,
                            }
                        } else {
                            match def.value {
                                PropValue::Number(n) => n.round() as i32,
                                _ => 0,
                            }
                        }
                    }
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

    // ==================== STREAMLINED LOSSLESS IMPORT MODAL ====================
    {
        let pending = pending_import_paths.clone();
        let ui_weak = ui.as_weak();
        ui.on_open_import_modal(move || {
            pending.borrow_mut().clear();
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_import_source_path("".into());
                ui.set_import_source_name("".into());
                ui.set_import_source_meta("".into());
                ui.set_import_is_video(false);
                ui.set_import_is_large_video(false);
                ui.set_import_link_large(true);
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
        let pending = pending_import_paths.clone();
        let ui_weak = ui.as_weak();
        ui.on_browse_import_file(move || {
            let picked = pick_files_dialog(
                "Import Wallpaper(s) (Video, ZIP, HTML, GIF, Image)",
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
            if picked.is_empty() {
                return;
            }
            if let Some(ui) = ui_weak.upgrade() {
                if picked.len() == 1 {
                    let p = picked[0].clone();
                    if populate_import_modal_from_path(&ui, &p) {
                        *pending.borrow_mut() = vec![p];
                    } else {
                        pending.borrow_mut().clear();
                    }
                } else {
                    let first = picked[0].display().to_string();
                    let count = picked.len();
                    let has_large = picked.iter().any(|p| {
                        let ext = p
                            .extension()
                            .and_then(|e| e.to_str())
                            .unwrap_or("")
                            .to_ascii_lowercase();
                        matches!(ext.as_str(), "mp4" | "webm" | "mkv" | "mov" | "avi")
                            && is_large_video_file(p, None)
                    });
                    *pending.borrow_mut() = picked;
                    ui.set_import_source_path(first.into());
                    ui.set_import_source_name(format!("{count} files selected").into());
                    ui.set_import_source_meta(if has_large {
                        "Batch import · Large videos linked without cloning".into()
                    } else {
                        "Lossless batch import · Managed folders".into()
                    });
                    ui.set_import_is_video(false);
                    ui.set_import_is_large_video(has_large);
                    ui.set_import_link_large(true);
                    ui.set_import_duration_s(0.0);
                    ui.set_import_status("".into());
                    ui.set_import_progress(0.0);
                }
            }
        });
    }

    {
        let pending = pending_import_paths.clone();
        let toast_timer = toast_timer.clone();
        let ui_weak = ui.as_weak();
        ui.on_browse_import_web_folder(move || {
            if let (Some(dir), Some(ui)) = (
                pick_folder_dialog("Select Web or Video Wallpaper Folder"),
                ui_weak.upgrade(),
            ) {
                if populate_import_modal_from_path(&ui, &dir) {
                    *pending.borrow_mut() = vec![dir];
                } else {
                    pending.borrow_mut().clear();
                    let msg = ui.get_import_status().to_string();
                    if !msg.is_empty() {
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
        let pending = pending_import_paths.clone();
        let ui_weak = ui.as_weak();
        ui.on_start_import_or_optimize(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            let mut paths: Vec<PathBuf> = pending
                .borrow()
                .iter()
                .filter(|p| p.exists())
                .cloned()
                .collect();
            if paths.is_empty() {
                let src = PathBuf::from(ui.get_import_source_path().as_str());
                if src.exists() {
                    paths.push(src);
                }
            }
            if paths.is_empty() {
                ui.set_import_status("Please select valid file(s) or a folder.".into());
                return;
            }
            let link_large = ui.get_import_link_large();
            pending.borrow_mut().clear();
            ui.set_import_busy(true);
            ui.set_import_progress(0.02);
            ui.set_import_status(if link_large && ui.get_import_is_large_video() {
                "Linking original video...".into()
            } else {
                "Starting lossless import...".into()
            });
            let prog_ui = ui.as_weak();
            std::thread::spawn(move || {
                let total = paths.len().max(1) as f32;
                let mut all_entries: Vec<WallpaperEntry> = Vec::new();
                let mut first_err: Option<String> = None;
                for (i, src) in paths.iter().enumerate() {
                    let base = i as f32 / total;
                    let span = 1.0 / total;
                    let res = import_any_path_batch(
                        src,
                        OptimizePreset::KeepOriginal,
                        0.0,
                        0.0,
                        link_large,
                        |p, msg| {
                            let w = prog_ui.clone();
                            let status_s = msg.to_string();
                            let pct = base + p * span;
                            let _ = slint::invoke_from_event_loop(move || {
                                if let Some(ui) = w.upgrade() {
                                    ui.set_import_progress(pct);
                                    ui.set_import_status(status_s.into());
                                }
                            });
                        },
                    );
                    match res {
                        Ok(mut entries) => all_entries.append(&mut entries),
                        Err(e) => {
                            if first_err.is_none() {
                                first_err = Some(e);
                            }
                        }
                    }
                }
                let final_res = if !all_entries.is_empty() {
                    Ok(all_entries)
                } else {
                    Err(first_err.unwrap_or_else(|| "No valid wallpapers imported.".into()))
                };
                let _ = slint::invoke_from_event_loop(move || {
                    IMPORT_BRIDGE.with(|b| {
                        let borrow = b.borrow();
                        let Some(br) = borrow.as_ref() else { return };
                        let Some(ui) = br.ui.upgrade() else { return };
                        ui.set_import_busy(false);
                        match final_res {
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
        let telem_cache = telem_cache.clone();
        let ui_weak = ui.as_weak();
        ui.on_toggle_show_resource_stats(move |on| {
            {
                let mut c = cfg.borrow_mut();
                c.show_resource_stats = on;
                let _ = c.save();
                let _ = send_command(&EngineCommand::ApplyFullConfig(c.clone()));
            }
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_show_resource_stats(on);
                if on {
                    refresh_telemetry(&ui, &mut telem_cache.borrow_mut(), true);
                }
            }
        });
    }

    {
        let cfg = cfg.clone();
        ui.on_toggle_sidebar_collapsed(move |collapsed| {
            let mut c = cfg.borrow_mut();
            c.sidebar_collapsed = collapsed;
            let _ = c.save();
        });
    }

    {
        let cfg = cfg.clone();
        ui.on_toggle_audio_reactive(move |on| {
            let mut c = cfg.borrow_mut();
            c.suspension.audio_reactive_input = on;
            let _ = c.save();
            let _ = send_command(&EngineCommand::ApplyFullConfig(c.clone()));
        });
    }

    {
        let cfg = cfg.clone();
        let ui_weak = ui.as_weak();
        ui.on_toggle_playlist_enabled(move |on| {
            let (count, src_name) = {
                let mut c = cfg.borrow_mut();
                c.playlist.enabled = on;
                let _ = c.save();
                let _ = send_command(&EngineCommand::ApplyFullConfig(c.clone()));
                (c.playlist_candidate_count() as i32, c.playlist_source_label())
            };
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_playlist_enabled(on);
                ui.set_playlist_item_count(count);
                ui.set_playlist_source_name(src_name.into());
            }
        });
    }

    {
        let cfg = cfg.clone();
        ui.on_toggle_playlist_shuffle(move |on| {
            let mut c = cfg.borrow_mut();
            c.playlist.shuffle = on;
            let _ = c.save();
            let _ = send_command(&EngineCommand::ApplyFullConfig(c.clone()));
        });
    }

    {
        let cfg = cfg.clone();
        let cache = cache.clone();
        let toast_timer = toast_timer.clone();
        let ui_weak = ui.as_weak();
        ui.on_next_playlist_wallpaper(move || {
            let count = cfg.borrow().playlist_candidate_count();
            if count == 0 {
                if let Some(ui) = ui_weak.upgrade() {
                    let label = cfg.borrow().playlist_source_label();
                    show_toast(&ui, &toast_timer, format!("{label} playlist is empty"), true);
                }
                return;
            }
            let _ = send_command(&EngineCommand::NextPlaylistWallpaper);
            if let Ok(EngineResponse::Config(c)) = send_command(&EngineCommand::GetConfig) {
                *cfg.borrow_mut() = c;
            }
            if let Some(ui) = ui_weak.upgrade() {
                sync_ui_from_config(&ui, &cfg.borrow(), &mut cache.borrow_mut());
                show_toast(&ui, &toast_timer, "Switched to next wallpaper", false);
            }
        });
    }

    {
        let cfg = cfg.clone();
        ui.on_toggle_schedule_enabled(move |on| {
            let mut c = cfg.borrow_mut();
            c.schedule.enabled = on;
            let _ = c.save();
            let _ = send_command(&EngineCommand::ApplyFullConfig(c.clone()));
        });
    }

    {
        let cfg = cfg.clone();
        ui.on_toggle_schedule_switch_theme(move |on| {
            let mut c = cfg.borrow_mut();
            c.schedule.switch_app_theme = on;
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

    // Quiet monthly (30-day) background update check for standalone builds only;
    // Microsoft Store (MSIX) builds rely on native Microsoft Store automatic updates.
    if !is_msix_packaged() && cfg.borrow().updater.check_on_studio_launch {
        let now_unix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let last_checked = cfg.borrow().updater.last_checked_unix;
        if now_unix.saturating_sub(last_checked) >= UPDATE_CHECK_INTERVAL_SECS {
            let repo_str = cfg.borrow().updater.github_repo.clone();
            {
                let mut c = cfg.borrow_mut();
                c.updater.last_checked_unix = now_unix;
                let _ = c.save();
            }
            let w = ui.as_weak();
            std::thread::spawn(move || {
                if let Ok(info) = updater::check_github_release(&repo_str, false) {
                    let _ = slint::invoke_from_event_loop(move || {
                        let Some(ui) = w.upgrade() else { return };
                        if info.is_newer {
                            ui.set_update_available(true);
                            ui.set_update_url(info.html_url.into());
                            ui.set_update_status(
                                format!("Update {} available ({})", info.tag_name, info.published_date)
                                    .into(),
                            );
                            IMPORT_BRIDGE.with(|b| {
                                if let Some(br) = b.borrow().as_ref() {
                                    show_toast(
                                        &ui,
                                        &br.toast_timer,
                                        format!("Update {} available — open About to download", info.tag_name),
                                        false,
                                    );
                                }
                            });
                        } else {
                            ui.set_update_available(false);
                            ui.set_update_status(format!("Up to date (v{APP_VERSION})").into());
                        }
                    });
                }
            });
        }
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
            let now_unix = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            {
                let mut c = cfg.borrow_mut();
                c.updater.github_repo = repo_str.clone();
                c.updater.last_checked_unix = now_unix;
                let _ = c.save();
            }
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_update_checking(true);
                ui.set_update_status("Checking for updates...".into());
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
                            ui.set_update_url(if info.is_newer {
                                info.html_url.into()
                            } else {
                                "".into()
                            });
                            let msg = if info.is_newer {
                                format!("Update {} available ({})", info.tag_name, info.published_date)
                            } else {
                                format!("Up to date (v{APP_VERSION})")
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

    // ==================== UNIFIED FLUENT DROPDOWN PICKER HANDLER ====================
    {
        let cfg = cfg.clone();
        let cust_defs = cust_lively_defs.clone();
        let props_model = lively_props_model.clone();
        let save_timer = cust_save_timer.clone();
        let last_ipc = cust_last_ipc.clone();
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
                        } else if !def.option_values.is_empty() {
                            let val_s = def
                                .option_values
                                .get(idx.max(0) as usize)
                                .cloned()
                                .unwrap_or_default();
                            PropValue::String(val_s)
                        } else {
                            PropValue::Number(idx as f64)
                        }
                    } else {
                        PropValue::Number(idx as f64)
                    }
                };
                apply_lively_prop_override(
                    &ui,
                    &cfg,
                    &cust_defs,
                    &props_model,
                    &save_timer,
                    &last_ipc,
                    prop_key,
                    prop_val,
                );
                return;
            }

            match t {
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
                "global-fps" => {
                    ui.set_global_fps_index(idx);
                    let fps = match idx {
                        0 => 15,
                        1 => 24,
                        3 => 60,
                        4 => FPS_CAP_NATIVE,
                        _ => 30,
                    };
                    let mut c = cfg.borrow_mut();
                    c.suspension.global_fps_limit = fps;
                    c.sync_profile_from_fps();
                    let _ = c.save();
                    let _ = send_command(&EngineCommand::SetGlobalFps(fps));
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
                "playlist-source" => {
                    ui.set_playlist_source_index(idx);
                    let mut c = cfg.borrow_mut();
                    c.playlist.source = match idx {
                        1 => PlaylistSource::All,
                        2 => PlaylistSource::Video,
                        3 => PlaylistSource::Web,
                        _ => PlaylistSource::Favorites,
                    };
                    let _ = c.save();
                    let _ = send_command(&EngineCommand::ApplyFullConfig(c.clone()));
                    ui.set_playlist_item_count(c.playlist_candidate_count() as i32);
                    ui.set_playlist_source_name(c.playlist_source_label().into());
                }
                "playlist-interval" => {
                    ui.set_playlist_interval_index(idx);
                    let mins = match idx {
                        0 => 5,
                        1 => 15,
                        2 => 30,
                        3 => 60,
                        4 => 180,
                        _ => 1440,
                    };
                    let mut c = cfg.borrow_mut();
                    c.playlist.interval_minutes = mins;
                    let _ = c.save();
                    let _ = send_command(&EngineCommand::ApplyFullConfig(c.clone()));
                }
                "schedule-day-hour" => {
                    let clamped = idx.clamp(0, 6);
                    ui.set_schedule_day_hour_index(clamped);
                    let mut c = cfg.borrow_mut();
                    c.schedule.day_start_hour = (clamped + 5) as u8;
                    let _ = c.save();
                    let _ = send_command(&EngineCommand::ApplyFullConfig(c.clone()));
                }
                "schedule-night-hour" => {
                    let clamped = idx.clamp(0, 6);
                    ui.set_schedule_night_hour_index(clamped);
                    let mut c = cfg.borrow_mut();
                    c.schedule.night_start_hour = (clamped + 17) as u8;
                    let _ = c.save();
                    let _ = send_command(&EngineCommand::ApplyFullConfig(c.clone()));
                }
                "schedule-day-wp" => {
                    let mut c = cfg.borrow_mut();
                    if idx <= 0 {
                        c.schedule.day_wallpaper_id.clear();
                        ui.set_schedule_day_wp_label("Keep Current".into());
                    } else if let Some((wid, wname)) = c
                        .wallpapers
                        .get((idx - 1) as usize)
                        .map(|w| (w.id.clone(), w.name.clone()))
                    {
                        c.schedule.day_wallpaper_id = wid;
                        ui.set_schedule_day_wp_label(wname.into());
                    }
                    c.schedule.switch_app_theme = false;
                    let _ = c.save();
                    let _ = send_command(&EngineCommand::ApplyFullConfig(c.clone()));
                }
                "schedule-night-wp" => {
                    let mut c = cfg.borrow_mut();
                    if idx <= 0 {
                        c.schedule.night_wallpaper_id.clear();
                        ui.set_schedule_night_wp_label("Keep Current".into());
                    } else if let Some((wid, wname)) = c
                        .wallpapers
                        .get((idx - 1) as usize)
                        .map(|w| (w.id.clone(), w.name.clone()))
                    {
                        c.schedule.night_wallpaper_id = wid;
                        ui.set_schedule_night_wp_label(wname.into());
                    }
                    c.schedule.switch_app_theme = false;
                    let _ = c.save();
                    let _ = send_command(&EngineCommand::ApplyFullConfig(c.clone()));
                }
                "schedule-day-theme" => {
                    let (id, label) = match idx {
                        1 => ("true-dark", "True Dark"),
                        2 => ("midnight-blue", "Midnight Blue"),
                        3 => ("nord-frost", "Nord Frost"),
                        4 => ("emerald-slate", "Emerald Slate"),
                        _ => ("clean-light", "Clean Light"),
                    };
                    ui.set_schedule_day_theme_label(label.into());
                    let mut c = cfg.borrow_mut();
                    c.schedule.day_theme_id = id.into();
                    let _ = c.save();
                    let _ = send_command(&EngineCommand::ApplyFullConfig(c.clone()));
                }
                "schedule-night-theme" => {
                    let (id, label) = match idx {
                        1 => ("oled-black", "OLED Pitch Black"),
                        2 => ("midnight-blue", "Midnight Blue"),
                        3 => ("nord-frost", "Nord Frost"),
                        4 => ("synthwave-glass", "Synthwave Neon"),
                        5 => ("emerald-slate", "Emerald Slate"),
                        _ => ("true-dark", "True Dark"),
                    };
                    ui.set_schedule_night_theme_label(label.into());
                    let mut c = cfg.borrow_mut();
                    c.schedule.night_theme_id = id.into();
                    let _ = c.save();
                    let _ = send_command(&EngineCommand::ApplyFullConfig(c.clone()));
                }
                _ => {}
            }
        });
    }

    if ui.get_active_nav() == 1 {
        ui.invoke_refresh_discover();
    }

    ui.run()
}

// ==================== UI SYNCHRONIZATION HELPERS ====================

fn apply_theme_to_ui(ui: &AppWindow, theme: &ThemeDefinition) {
    ui.set_active_theme_id(theme.id.clone().into());
    ui.set_dark_theme(theme.is_dark);
    ui.set_is_system_default(theme.is_system_default);
    ui.set_theme_bg_canvas(parse_slint_color(&theme.bg_canvas));
    ui.set_theme_bg_rail(parse_slint_color(&theme.bg_rail));
    ui.set_theme_bg_surface(parse_slint_color(&theme.bg_surface));
    ui.set_theme_bg_elevated(parse_slint_color(&theme.bg_elevated));
    ui.set_theme_bg_hover(parse_slint_color(&theme.bg_hover));
    ui.set_theme_bg_popover(parse_slint_color(&theme.bg_popover));
    ui.set_theme_bg_modal(parse_slint_color(&theme.bg_modal));
    ui.set_theme_text_primary(parse_slint_color(&theme.text_primary));
    ui.set_theme_text_secondary(parse_slint_color(&theme.text_secondary));
    ui.set_theme_text_muted(parse_slint_color(&theme.text_muted));
}

fn rebuild_themes_model(ui: &AppWindow, cfg: &AppConfig) {
    let active_id = resolve_active_theme(&cfg.active_theme_id, cfg.theme_preset, cfg.dark_theme).id;
    let user_accent = parse_slint_color(&cfg.accent_hex);
    let extras: Vec<UiThemeCard> = load_all_themes()
        .into_iter()
        .filter(|t| !t.is_system_default)
        .map(|t| {
            let sw_accent = if t.id == active_id {
                user_accent
            } else {
                parse_slint_color(&t.default_accent)
            };
            UiThemeCard {
                id: t.id.clone().into(),
                name: t.name.into(),
                subtitle: t.subtitle.into(),
                author: t.author.into(),
                is_dark: t.is_dark,
                is_custom: t.is_custom,
                is_active: t.id == active_id,
                sw_canvas: parse_slint_color(&t.bg_canvas),
                sw_card: parse_slint_color(&t.bg_surface),
                sw_accent,
                sw_text: parse_slint_color(&t.text_primary),
            }
        })
        .collect();
    let empty = UiThemeCard::default();
    let mut rows = Vec::with_capacity((extras.len() + 3) / 4);
    for chunk in extras.chunks(4) {
        rows.push(UiThemeRow {
            has_0: !chunk.is_empty(),
            t_0: chunk.first().cloned().unwrap_or_else(|| empty.clone()),
            has_1: chunk.len() > 1,
            t_1: chunk.get(1).cloned().unwrap_or_else(|| empty.clone()),
            has_2: chunk.len() > 2,
            t_2: chunk.get(2).cloned().unwrap_or_else(|| empty.clone()),
            has_3: chunk.len() > 3,
            t_3: chunk.get(3).cloned().unwrap_or_else(|| empty.clone()),
        });
    }
    ui.set_extra_theme_rows(ModelRc::new(VecModel::from(rows)));
}

fn rebuild_discover_models(
    ui: &AppWindow,
    cfg: &AppConfig,
    cache: &mut StudioCache,
    catalog: &DiscoverCatalog,
    downloads: &HashMap<String, f32>,
    discover_thumbs: &mut HashMap<String, Image>,
) {
    ui.set_discover_live_synced(catalog.is_live_synced);
    let q = ui.get_discover_search().trim().to_ascii_lowercase();
    let d_filter = ui.get_discover_filter();
    let installed_themes: HashSet<String> = load_all_themes()
        .into_iter()
        .map(|t| t.id.to_ascii_lowercase())
        .collect();
    let active_theme_id = resolve_active_theme(&cfg.active_theme_id, cfg.theme_preset, cfg.dark_theme).id;

    let d_themes: Vec<UiDiscoverTheme> = catalog
        .themes
        .iter()
        .filter(|t| {
            q.is_empty()
                || t.name.to_ascii_lowercase().contains(&q)
                || t.subtitle.to_ascii_lowercase().contains(&q)
                || t.author.to_ascii_lowercase().contains(&q)
        })
        .map(|t| UiDiscoverTheme {
            id: t.id.clone().into(),
            name: t.name.clone().into(),
            subtitle: t.subtitle.clone().into(),
            author: t.author.clone().into(),
            license: t.license.clone().into(),
            is_installed: installed_themes.contains(&t.id.to_ascii_lowercase()),
            is_active: t.id.eq_ignore_ascii_case(&active_theme_id),
            sw_canvas: parse_slint_color(&t.theme.bg_canvas),
            sw_card: parse_slint_color(&t.theme.bg_surface),
            sw_accent: parse_slint_color(&t.theme.default_accent),
            sw_text: parse_slint_color(&t.theme.text_primary),
        })
        .collect();
    let empty_t = UiDiscoverTheme::default();
    let mut t_rows = Vec::with_capacity((d_themes.len() + 2) / 3);
    for chunk in d_themes.chunks(3) {
        t_rows.push(UiDiscoverThemeRow {
            has_0: !chunk.is_empty(),
            d_0: chunk.first().cloned().unwrap_or_else(|| empty_t.clone()),
            has_1: chunk.len() > 1,
            d_1: chunk.get(1).cloned().unwrap_or_else(|| empty_t.clone()),
            has_2: chunk.len() > 2,
            d_2: chunk.get(2).cloned().unwrap_or_else(|| empty_t.clone()),
        });
    }
    ui.set_discover_theme_rows(ModelRc::new(VecModel::from(t_rows)));

    let d_wps: Vec<UiDiscoverWallpaper> = catalog
        .wallpapers
        .iter()
        .filter(|w| {
            let matches_q = q.is_empty()
                || w.title.to_ascii_lowercase().contains(&q)
                || w.author.to_ascii_lowercase().contains(&q)
                || w.kind.to_ascii_lowercase().contains(&q)
                || w.tags.iter().any(|tag| tag.to_ascii_lowercase().contains(&q));
            let matches_cat = match d_filter {
                1 => w.tags.iter().any(|t| t.to_ascii_lowercase().contains("audio")),
                2 => w.tags.iter().any(|t| {
                    let tl = t.to_ascii_lowercase();
                    tl.contains("interactive") || tl.contains("fluid")
                }),
                3 => w.tags.iter().any(|t| {
                    let tl = t.to_ascii_lowercase();
                    tl.contains("shader")
                        || tl.contains("webgl")
                        || tl.contains("ocean")
                        || tl.contains("rain")
                        || tl.contains("cosmic")
                        || tl.contains("ambient")
                }),
                4 => w.tags.iter().any(|t| t.to_ascii_lowercase().contains("clock")),
                _ => true,
            };
            matches_q && matches_cat
        })
        .map(|w| {
            let hint = w.bundled_source_hint.as_deref().unwrap_or(&w.title);
            let local_match = cfg.wallpapers.iter().find(|local| {
                local.id.eq_ignore_ascii_case(&w.id) || local.name.eq_ignore_ascii_case(hint)
            });
            let is_installed = local_match.is_some();
            let prog = downloads.get(&w.id).copied();
            let resolved_thumb: Option<Image> = if let Some(img) = discover_thumbs.get(&w.id) {
                Some(img.clone())
            } else if let Some(p) = cached_thumb_path(&w.id) {
                decode_wic_file_cover(&p.display().to_string(), 384, 216).map(|rgba| {
                    let img = rgba_to_image(&rgba, 384, 216);
                    discover_thumbs.insert(w.id.clone(), img.clone());
                    img
                })
            } else {
                local_match.map(|local| cache.get_thumb(local))
            };
            let has_thumb = resolved_thumb.is_some();
            UiDiscoverWallpaper {
                id: w.id.clone().into(),
                title: w.title.clone().into(),
                author: w.author.clone().into(),
                kind_label: if w.kind.eq_ignore_ascii_case("video") { "Video".into() } else { "Web".into() },
                resolution: w.resolution.clone().into(),
                size_label: format!("{:.1} MB", w.size_mb).into(),
                license: w.license.clone().into(),
                is_installed,
                is_bundled: w.download_url.trim().is_empty(),
                is_downloading: prog.is_some(),
                is_previewing: false,
                has_preview: !w.preview_url.trim().is_empty(),
                progress: prog.unwrap_or(0.0),
                accent: parse_slint_color(&w.preview_accent),
                has_thumb,
                thumbnail: resolved_thumb.unwrap_or_default(),
            }
        })
        .collect();
    let empty_w = UiDiscoverWallpaper::default();
    let mut w_rows = Vec::with_capacity((d_wps.len() + 2) / 3);
    for chunk in d_wps.chunks(3) {
        w_rows.push(UiDiscoverWallpaperRow {
            has_0: !chunk.is_empty(),
            w_0: chunk.first().cloned().unwrap_or_else(|| empty_w.clone()),
            has_1: chunk.len() > 1,
            w_1: chunk.get(1).cloned().unwrap_or_else(|| empty_w.clone()),
            has_2: chunk.len() > 2,
            w_2: chunk.get(2).cloned().unwrap_or_else(|| empty_w.clone()),
        });
    }
    ui.set_discover_wallpaper_rows(ModelRc::new(VecModel::from(w_rows)));
}

fn sync_ui_from_config(ui: &AppWindow, cfg: &AppConfig, cache: &mut StudioCache) {
    let theme = resolve_active_theme(&cfg.active_theme_id, cfg.theme_preset, cfg.dark_theme);
    apply_theme_to_ui(ui, &theme);
    rebuild_themes_model(ui, cfg);
    ui.set_app_icon_index(cfg.app_icon.index());
    ui.set_accent_color(parse_slint_color(&cfg.accent_hex));
    ui.set_engine_paused(cfg.engine_paused);
    ui.set_start_with_windows(cfg.start_engine_with_windows);
    ui.set_show_resource_stats(cfg.show_resource_stats);
    ui.set_sidebar_collapsed(cfg.sidebar_collapsed);
    ui.set_audio_reactive_input(cfg.suspension.audio_reactive_input);
    ui.set_playlist_enabled(cfg.playlist.enabled);
    ui.set_playlist_source_index(match cfg.playlist.source {
        PlaylistSource::All => 1,
        PlaylistSource::Video => 2,
        PlaylistSource::Web => 3,
        PlaylistSource::Favorites => 0,
    });
    ui.set_playlist_item_count(cfg.playlist_candidate_count() as i32);
    ui.set_playlist_source_name(cfg.playlist_source_label().into());
    ui.set_playlist_interval_index(match cfg.playlist.interval_minutes {
        0..=10 => 0,
        11..=20 => 1,
        21..=45 => 2,
        46..=120 => 3,
        121..=360 => 4,
        _ => 5,
    });
    ui.set_playlist_shuffle(cfg.playlist.shuffle);
    ui.set_schedule_enabled(cfg.schedule.enabled);
    ui.set_schedule_day_hour_index((cfg.schedule.day_start_hour as i32 - 5).clamp(0, 6));
    ui.set_schedule_night_hour_index((cfg.schedule.night_start_hour as i32 - 17).clamp(0, 6));
    ui.set_schedule_day_wp_label(
        cfg.wallpapers
            .iter()
            .find(|w| !cfg.schedule.day_wallpaper_id.is_empty() && w.id == cfg.schedule.day_wallpaper_id)
            .map(|w| w.name.as_str())
            .unwrap_or("Keep Current")
            .into(),
    );
    ui.set_schedule_night_wp_label(
        cfg.wallpapers
            .iter()
            .find(|w| !cfg.schedule.night_wallpaper_id.is_empty() && w.id == cfg.schedule.night_wallpaper_id)
            .map(|w| w.name.as_str())
            .unwrap_or("Keep Current")
            .into(),
    );
    ui.set_schedule_switch_theme(false);
    ui.set_schedule_day_theme_label(match cfg.schedule.day_theme_id.as_str() {
        "true-dark" => "True Dark",
        "midnight-blue" => "Midnight Blue",
        "nord-frost" => "Nord Frost",
        "emerald-slate" => "Emerald Slate",
        _ => "Clean Light",
    }.into());
    ui.set_schedule_night_theme_label(match cfg.schedule.night_theme_id.as_str() {
        "oled-black" => "OLED Pitch Black",
        "midnight-blue" => "Midnight Blue",
        "nord-frost" => "Nord Frost",
        "synthwave-glass" => "Synthwave Neon",
        "emerald-slate" => "Emerald Slate",
        _ => "True Dark",
    }.into());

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
    ui.set_global_fps_index(match cfg.suspension.global_fps_limit {
        FPS_CAP_NATIVE => 4,
        0..=18 => 0,
        19..=26 => 1,
        27..=45 => 2,
        _ => 3,
    });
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
    ui.set_monitor_mode_index(match cfg.monitor_mode {
        MonitorTopologyMode::Independent => 0,
        MonitorTopologyMode::SpanAll => 1,
        MonitorTopologyMode::Mirror => 2,
    });
    ui.set_github_repo(cfg.updater.github_repo.clone().into());
    sync_library_path_ui(ui);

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
    props_model: &Rc<VecModel<UiLivelyProp>>,
) {
    let s = cfg.settings_for(&wp.id);
    ui.set_cust_is_web(wp.kind == WallpaperKind::WebHelper);
    ui.set_cust_wp_id(wp.id.clone().into());
    ui.set_cust_wp_name(wp.name.clone().into());
    let (meta_str, native_fps_i, probed_res_high) = if wp.kind == WallpaperKind::Video {
        if let Some(info) = probe_video_info(Path::new(&wp.source)) {
            let fps_i = info.fps.round().clamp(1.0, 120.0) as i32;
            let ext_tag = Path::new(&wp.source)
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.to_ascii_uppercase())
                .unwrap_or_else(|| "MP4".into());
            let meta = format!(
                "{ext_tag} · DXVA · {}×{} · {} FPS · {:.1} MB",
                info.width, info.height, fps_i, info.size_mb
            );
            (meta, fps_i, Some(info.width > 1920 || info.height > 1080))
        } else {
            let fallback_fps = if wp.default_fps > 0 { wp.default_fps as i32 } else { 30 };
            (
                format!("{} · {} · {} FPS", wp.codec_label, wp.resolution, fallback_fps),
                fallback_fps,
                None,
            )
        }
    } else {
        (format!("{} · {}", wp.codec_label, wp.resolution), 0, None)
    };
    ui.set_cust_wp_meta(meta_str.into());
    ui.set_cust_native_fps(native_fps_i);
    ui.set_cust_saturation(s.saturation_percent as i32);
    ui.set_cust_hue(s.hue_degrees as i32);
    ui.set_cust_brightness(s.brightness_percent as i32);
    ui.set_cust_contrast(s.contrast_percent as i32);
    ui.set_cust_gamma(s.gamma_percent as i32);
    ui.set_cust_speed(s.speed.clamp(0.25, 8.0));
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
        FPS_CAP_NATIVE => 5,
        _ => 0,
    });
    let has_audio = match wp.kind {
        WallpaperKind::Video => probe_video_has_audio(Path::new(&wp.source)),
        WallpaperKind::WebHelper => detect_web_has_audio(Path::new(&wp.source)),
        _ => false,
    };
    ui.set_cust_has_audio(has_audio);
    ui.set_cust_mute(s.mute_audio);
    let res_low = wp.resolution.to_ascii_lowercase();
    let can_opt = wp.kind == WallpaperKind::Video
        && wp.managed
        && probed_res_high.unwrap_or_else(|| {
            res_low.contains("3840")
                || res_low.contains("2160")
                || res_low.contains("4k")
                || res_low.contains("2560")
                || res_low.contains("1440")
        });
    ui.set_cust_can_optimize_hd(can_opt);
    ui.set_cust_optimizing_hd(false);

    let defs = if wp.kind == WallpaperKind::WebHelper {
        load_lively_properties(&wp.source, &s.lively_overrides)
    } else {
        Vec::new()
    };
    *cust_defs.borrow_mut() = defs.clone();
    sync_lively_props_ui(props_model, &defs);
    ui.set_customize_modal_open(true);
}

fn build_ui_lively_prop(d: &LivelyPropDef) -> UiLivelyProp {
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
            let idx = if !d.option_values.is_empty() {
                match &d.value {
                    PropValue::String(s) => d
                        .option_values
                        .iter()
                        .position(|v| v == s)
                        .unwrap_or(0),
                    PropValue::Number(v) => v.round().max(0.0) as usize,
                    _ => 0,
                }
            } else {
                match d.value {
                    PropValue::Number(v) => v.round().max(0.0) as usize,
                    _ => 0,
                }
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
}

fn sync_lively_props_ui(props_model: &Rc<VecModel<UiLivelyProp>>, defs: &[LivelyPropDef]) {
    let ui_props: Vec<UiLivelyProp> = defs.iter().map(build_ui_lively_prop).collect();
    props_model.set_vec(ui_props);
}

#[allow(clippy::too_many_arguments)]
fn apply_lively_prop_override(
    ui: &AppWindow,
    cfg: &Rc<RefCell<AppConfig>>,
    cust_defs: &Rc<RefCell<Vec<LivelyPropDef>>>,
    props_model: &Rc<VecModel<UiLivelyProp>>,
    save_timer: &Rc<Timer>,
    last_ipc: &Rc<RefCell<Instant>>,
    key: &str,
    val: PropValue,
) {
    let wp_id = ui.get_cust_wp_id().to_string();
    if wp_id.is_empty() {
        return;
    }
    let is_numeric = matches!(val, PropValue::Number(_));
    let settings = {
        let mut c = cfg.borrow_mut();
        let mut s = c.settings_for(&wp_id);
        s.lively_overrides.insert(key.to_string(), val.clone());
        c.set_settings_for(&wp_id, s.clone());
        if !is_numeric {
            let _ = c.save();
        }
        s
    };
    {
        let mut defs = cust_defs.borrow_mut();
        if let Some((pos, d)) = defs.iter_mut().enumerate().find(|(_, d)| d.key == key) {
            d.value = val;
            let row = build_ui_lively_prop(d);
            if pos < props_model.row_count() {
                props_model.set_row_data(pos, row);
            }
        }
    }
    if is_numeric {
        let now = Instant::now();
        if now.duration_since(*last_ipc.borrow()) >= Duration::from_millis(35) {
            *last_ipc.borrow_mut() = now;
            let _ = send_command(&EngineCommand::UpdateWallpaperSettings {
                wallpaper_id: wp_id,
                settings,
            });
        }
        let cfg_clone = cfg.clone();
        // Use a dedicated save timer callback without replacing ModelRc
        save_timer.start(TimerMode::SingleShot, Duration::from_millis(250), move || {
            let _ = cfg_clone.borrow().save();
        });
    } else {
        *last_ipc.borrow_mut() = Instant::now();
        let _ = send_command(&EngineCommand::UpdateWallpaperSettings {
            wallpaper_id: wp_id,
            settings,
        });
    }
}

fn populate_import_modal_from_path(ui: &AppWindow, path: &Path) -> bool {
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
    ui.set_import_is_large_video(false);
    ui.set_import_link_large(true);
    ui.set_import_trim_start(0.0);
    ui.set_import_trim_end(0.0);
    ui.set_import_status("".into());
    ui.set_import_progress(0.0);
    ui.set_import_preset_index(0);

    if is_video {
        if let Some(info) = probe_video_info(path) {
            let large = is_large_video_file(path, Some(info.duration_s));
            ui.set_import_is_large_video(large);
            ui.set_import_link_large(true);
            ui.set_import_duration_s(info.duration_s as f32);
            let sz_label = if info.size_mb >= 1024.0 {
                format!("{:.2} GB", info.size_mb / 1024.0)
            } else {
                format!("{:.1} MB", info.size_mb)
            };
            let dur_label = if info.duration_s >= 3600.0 {
                let hrs = (info.duration_s / 3600.0).floor() as u32;
                let mins = ((info.duration_s % 3600.0) / 60.0).floor() as u32;
                format!("{hrs}h {mins:02}m")
            } else if info.duration_s >= 60.0 {
                let mins = (info.duration_s / 60.0).floor() as u32;
                let secs = (info.duration_s % 60.0).floor() as u32;
                format!("{mins}m {secs:02}s")
            } else {
                format!("{:.1}s", info.duration_s)
            };
            ui.set_import_source_meta(
                format!(
                    "{}x{} · {:.0} FPS · {dur_label} · {sz_label} · {}",
                    info.width,
                    info.height,
                    info.fps,
                    if large { "Zero-Clone Link" } else { "Lossless Copy" }
                )
                .into(),
            );
        } else {
            let large = is_large_video_file(path, None);
            ui.set_import_is_large_video(large);
            ui.set_import_link_large(true);
            ui.set_import_duration_s(0.0);
            ui.set_import_source_meta(if large {
                "Large Video · Zero-Clone Link".into()
            } else {
                "Video file · Lossless Copy".into()
            });
        }
        true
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
        true
    } else if path.is_dir() {
        ui.set_import_duration_s(0.0);
        match validate_web_wallpaper_folder(path) {
            Ok((title, entry)) => {
                ui.set_import_source_name(title.into());
                ui.set_import_source_meta(format!("Web Wallpaper Folder · Entry: {entry}").into());
                true
            }
            Err(_) => {
                let found = scan_directory_entries(path, false);
                if !found.is_empty() {
                    ui.set_import_source_meta(
                        format!("Video Folder · {} wallpaper(s) · Lossless Copy", found.len()).into(),
                    );
                    true
                } else {
                    ui.set_import_source_path("".into());
                    ui.set_import_source_name("".into());
                    ui.set_import_source_meta("".into());
                    ui.set_import_status(
                        "Folder has no index.html, manifest, or supported video files.".into(),
                    );
                    false
                }
            }
        }
    } else {
        ui.set_import_source_meta(format!("{} File · Lossless Copy", ext.to_ascii_uppercase()).into());
        ui.set_import_duration_s(0.0);
        true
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
    if wp.kind == WallpaperKind::Video && !Path::new(&wp.source).is_file() {
        show_toast(
            ui,
            toast_timer,
            format!("Source video not found: {}", wp.name),
            true,
        );
        return;
    }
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

fn update_discover_card_frame(ui: &AppWindow, target_id: &str, img: Image, previewing: bool) {
    let rows = ui.get_discover_wallpaper_rows();
    for r in 0..rows.row_count() {
        let Some(mut row) = rows.row_data(r) else {
            continue;
        };
        let mut changed = false;
        if row.has_0 && row.w_0.id.as_str() == target_id {
            row.w_0.thumbnail = img.clone();
            row.w_0.has_thumb = true;
            row.w_0.is_previewing = previewing;
            changed = true;
        }
        if row.has_1 && row.w_1.id.as_str() == target_id {
            row.w_1.thumbnail = img.clone();
            row.w_1.has_thumb = true;
            row.w_1.is_previewing = previewing;
            changed = true;
        }
        if row.has_2 && row.w_2.id.as_str() == target_id {
            row.w_2.thumbnail = img.clone();
            row.w_2.has_thumb = true;
            row.w_2.is_previewing = previewing;
            changed = true;
        }
        if changed {
            rows.set_row_data(r, row);
            return;
        }
    }
}

fn clear_discover_card_preview_flag(ui: &AppWindow, target_id: &str) {
    let rows = ui.get_discover_wallpaper_rows();
    for r in 0..rows.row_count() {
        let Some(mut row) = rows.row_data(r) else {
            continue;
        };
        let mut changed = false;
        if row.has_0 && row.w_0.id.as_str() == target_id && row.w_0.is_previewing {
            row.w_0.is_previewing = false;
            changed = true;
        }
        if row.has_1 && row.w_1.id.as_str() == target_id && row.w_1.is_previewing {
            row.w_1.is_previewing = false;
            changed = true;
        }
        if row.has_2 && row.w_2.id.as_str() == target_id && row.w_2.is_previewing {
            row.w_2.is_previewing = false;
            changed = true;
        }
        if changed {
            rows.set_row_data(r, row);
            return;
        }
    }
}

fn start_discover_anim_timer(
    ui: &AppWindow,
    anim_timer: &Rc<Timer>,
    anim_frames: &Rc<RefCell<Option<(String, Vec<Image>, u32)>>>,
    tick: &Rc<RefCell<usize>>,
    hovered_id: &Rc<RefCell<String>>,
    target_id: &str,
) {
    let frame_ms = {
        let b = anim_frames.borrow();
        let Some((id, imgs, ms)) = b.as_ref() else { return };
        if id != target_id || imgs.is_empty() {
            return;
        }
        update_discover_card_frame(ui, target_id, imgs[0].clone(), true);
        *ms
    };
    *tick.borrow_mut() = 0;
    let ui_w = ui.as_weak();
    let c_frames = anim_frames.clone();
    let c_tick = tick.clone();
    let c_hov = hovered_id.clone();
    let tid = target_id.to_string();
    anim_timer.start(TimerMode::Repeated, Duration::from_millis(frame_ms as u64), move || {
        let Some(ui) = ui_w.upgrade() else { return };
        if ui.get_active_nav() != 1
            || ui.get_discover_tab() != 0
            || c_hov.borrow().as_str() != tid.as_str()
        {
            return;
        }
        let next = {
            let mut t = c_tick.borrow_mut();
            *t = t.wrapping_add(1);
            *t
        };
        if let Some((id, imgs, _)) = c_frames.borrow().as_ref() {
            if id == &tid && !imgs.is_empty() {
                update_discover_card_frame(&ui, &tid, imgs[next % imgs.len()].clone(), true);
            }
        }
    });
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

            let manual_paused = t.paused && t.suspended_reason.is_none();
            let auto_paused = t.paused && t.suspended_reason.is_some();
            let pause_reason = t.suspended_reason.clone().unwrap_or_default();

            let summary = format!(
                "{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}",
                t.running,
                manual_paused,
                auto_paused,
                pause_reason,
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
                ui.set_engine_paused(manual_paused);
                ui.set_engine_auto_paused(auto_paused);
                ui.set_engine_pause_reason(pause_reason.into());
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

            // Only update component rows when Settings -> General & Power monitor is actually visible!
            let perf_visible =
                ui.get_active_nav() == 2 && ui.get_settings_tab() == 0 && ui.get_perf_monitor_expanded();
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

fn hex_to_colorref(hex: &str, fallback: u32) -> u32 {
    let s = hex.trim().trim_start_matches('#');
    if s.len() == 6 {
        if let (Ok(r), Ok(g), Ok(b)) = (
            u32::from_str_radix(&s[0..2], 16),
            u32::from_str_radix(&s[2..4], 16),
            u32::from_str_radix(&s[4..6], 16),
        ) {
            return (b << 16) | (g << 8) | r;
        }
    }
    fallback
}

fn apply_win11_window_chrome(theme: &ThemeDefinition, icon_style: AppIconStyle) {
    let is_dark = theme.is_dark;
    let caption = hex_to_colorref(&theme.bg_canvas, if is_dark { 0x001C1C1C } else { 0x00F3F3F3 });
    let text = hex_to_colorref(&theme.text_primary, if is_dark { 0x00F5F5F5 } else { 0x001B1818 });
    let border: u32 = if is_dark { 0x00333333 } else { 0x00DCDCDC };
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
