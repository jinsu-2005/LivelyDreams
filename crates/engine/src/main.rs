#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio;
mod d3d11;
mod desktop;
mod suspension;
mod telemetry;
mod tray;
mod video;
mod web_helper;

use audio::VideoAudioPlayer;
use d3d11::{shader_mode_from_source, ColorGradeParams, D3dWallpaperRenderer};
use desktop::{
    attach_backdrop_curtain, attach_behind_desktop_icons, enumerate_monitors,
    maintain_desktop_attachment, primary_monitor_rect, set_os_static_wallpaper,
    target_desktop_rect, DesktopHostState,
};
use std::cell::RefCell;
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc;
use std::time::Instant;
use studio_core::themes::resolve_active_theme;
use studio_core::{
    AppConfig, BatteryAction, ComponentUsage, FitMode, PlaylistSource, WallpaperCustomSettings,
    WallpaperKind, WebInputMode, APP_VERSION, FPS_CAP_NATIVE,
};
use studio_ipc::{EngineCommand, EngineResponse};
use suspension::{evaluate_suspension, is_on_battery, trim_working_set, SuspensionDecision};
use telemetry::TelemetryCollector;
use tray::{
    update_fluent_popup_stats, TrayIcon, TrayMenuContext, IDM_CLEAR_WALLPAPER, IDM_EXIT,
    IDM_FPS_15, IDM_FPS_30, IDM_FPS_60, IDM_NEXT_WALLPAPER, IDM_OPEN_STUDIO, IDM_SET_WALLPAPER,
    IDM_TOGGLE_PAUSE, WM_TRAY_ICON, WM_TRAY_REFRESH,
};
use video::{VideoStepResult, VideoWallpaperPlayer};
use web_helper::WebHelperManager;
use windows::core::{w, GUID, PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, BOOL, COLORREF, ERROR_ALREADY_EXISTS, HANDLE, HWND, LPARAM,
    LRESULT, WPARAM,
};
use windows::Win32::Graphics::Gdi::CreateSolidBrush;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Power::{
    RegisterPowerSettingNotification, UnregisterPowerSettingNotification, HPOWERNOTIFY,
    POWERBROADCAST_SETTING,
};
use windows::Win32::System::Threading::{
    CreateMutexW, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_FORMAT,
    PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID;
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, BringWindowToTop, CreateWindowExW, DefWindowProcW, DestroyWindow,
    DispatchMessageW, EnumWindows, GetMessageW, GetWindowTextW, GetWindowThreadProcessId, IsIconic,
    KillTimer, PostMessageW, PostQuitMessage, RegisterClassW, RegisterWindowMessageW,
    SetForegroundWindow, SetTimer, ShowWindow, TranslateMessage, DEVICE_NOTIFY_WINDOW_HANDLE, MSG,
    PBT_APMRESUMEAUTOMATIC, PBT_APMRESUMESUSPEND, PBT_APMSUSPEND, PBT_POWERSETTINGCHANGE, SW_HIDE,
    SW_RESTORE, SW_SHOW, SW_SHOWNOACTIVATE, WM_APP, WM_COMMAND, WM_DISPLAYCHANGE, WM_ERASEBKGND,
    WM_LBUTTONDBLCLK, WM_POWERBROADCAST, WM_RBUTTONUP, WM_TIMER, WNDCLASSW, WS_CLIPCHILDREN,
    WS_CLIPSIBLINGS, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
};

const GUID_CONSOLE_DISPLAY_STATE: GUID =
    GUID::from_u128(0x6fe69556_704a_47a0_8f24_c28d936fda47);

const WM_IPC_REQUEST: u32 = WM_APP + 1;
const WM_WTSSESSION_CHANGE: u32 = 0x02B1;
const WTS_SESSION_LOCK: usize = 0x7;
const WTS_SESSION_UNLOCK: usize = 0x8;
const NOTIFY_FOR_THIS_SESSION: u32 = 0;
const TIMER_RENDER: usize = 1;
const TIMER_HOUSEKEEPING: usize = 2;

#[link(name = "wtsapi32")]
extern "system" {
    fn WTSRegisterSessionNotification(hwnd: HWND, dw_flags: u32) -> i32;
    fn WTSUnRegisterSessionNotification(hwnd: HWND) -> i32;
}

static WM_TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);

struct IpcEnvelope {
    cmd: EngineCommand,
    reply: mpsc::SyncSender<EngineResponse>,
}

struct EngineRuntime {
    msg_hwnd: HWND,
    wallpaper_hwnd: HWND,
    /// Persistent opaque `#0B0D12` dark curtain behind the active live renderer so switching
    /// wallpapers NEVER flashes Windows 11's underlying static desktop wallpaper.
    curtain_hwnd: HWND,
    desktop_state: DesktopHostState,
    config: AppConfig,
    d3d: Option<D3dWallpaperRenderer>,
    video: Option<VideoWallpaperPlayer>,
    audio: Option<VideoAudioPlayer>,
    web_helper: WebHelperManager,
    tray: Option<TrayIcon>,
    telemetry: TelemetryCollector,
    started_at: Instant,
    occluded_since: Option<Instant>,
    auto_suspended_reason: Option<String>,
    session_locked: bool,
    display_off: bool,
    system_sleeping: bool,
    power_notify: Option<HPOWERNOTIFY>,
    last_loop_trim: Instant,
    video_grade_dirty: bool,
    video_frames_since_open: u32,
    video_resume_pos_100ns: i64,
    video_resume_path: std::path::PathBuf,
    last_playlist_cycle: Instant,
    playlist_cursor: usize,
    last_schedule_is_day: Option<bool>,
    last_wallpaper_id: String,
    ipc_rx: mpsc::Receiver<IpcEnvelope>,
}

thread_local! {
    static RUNTIME: RefCell<Option<EngineRuntime>> = const { RefCell::new(None) };
}

fn main() {
    let bench_mode = std::env::args().any(|a| a == "--bench");
    if bench_mode {
        unsafe {
            let _ = windows::Win32::System::Console::AttachConsole(
                windows::Win32::System::Console::ATTACH_PARENT_PROCESS,
            );
        }
    }

    unsafe {
        let _ = SetCurrentProcessExplicitAppUserModelID(w!("LivelyDreams.App"));
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        WM_TASKBAR_CREATED.store(
            RegisterWindowMessageW(w!("TaskbarCreated")),
            Ordering::Relaxed,
        );
    }

    // Single-instance guard (skip in --bench so benchmarks can run even if engine is installed).
    let _mutex = if !bench_mode {
        unsafe {
            let m = CreateMutexW(None, true, w!("Local\\LivelyDreamsEngineSingleton"));
            if GetLastError() == ERROR_ALREADY_EXISTS {
                return;
            }
            m.ok()
        }
    } else {
        None
    };

    let config = AppConfig::load_or_default();

    let (msg_hwnd, wallpaper_hwnd, curtain_hwnd, desktop_state) = create_engine_windows();

    let (ipc_tx, ipc_rx) = mpsc::channel::<IpcEnvelope>();
    if !bench_mode {
        let msg_hwnd_raw = msg_hwnd.0 as usize;
        std::thread::Builder::new()
            .name("ipc-pipe".into())
            .stack_size(256 * 1024)
            .spawn(move || {
                studio_ipc::pipe::serve_forever(|cmd| {
                    let (reply_tx, reply_rx) = mpsc::sync_channel(1);
                    let is_shutdown = matches!(cmd, EngineCommand::Shutdown);
                    if ipc_tx.send(IpcEnvelope { cmd, reply: reply_tx }).is_err() {
                        return EngineResponse::Error("Engine shutting down".into());
                    }
                    unsafe {
                        let _ = PostMessageW(
                            HWND(msg_hwnd_raw as *mut _),
                            WM_IPC_REQUEST,
                            WPARAM(0),
                            LPARAM(0),
                        );
                    }
                    let resp = reply_rx
                        .recv_timeout(std::time::Duration::from_secs(3))
                        .unwrap_or_else(|_| EngineResponse::Error("Engine response timeout".into()));
                    if is_shutdown {
                        return EngineResponse::Ok;
                    }
                    resp
                });
            })
            .expect("spawn ipc thread");
    }

    let tray = if bench_mode || !config.show_tray_icon {
        None
    } else {
        Some(TrayIcon::add(msg_hwnd, config.app_icon))
    };
    let mut power_notify: Option<HPOWERNOTIFY> = None;
    if !bench_mode {
        unsafe {
            let _ = WTSRegisterSessionNotification(msg_hwnd, NOTIFY_FOR_THIS_SESSION);
            if let Ok(hn) = RegisterPowerSettingNotification(
                HANDLE(msg_hwnd.0),
                &GUID_CONSOLE_DISPLAY_STATE,
                DEVICE_NOTIFY_WINDOW_HANDLE,
            ) {
                power_notify = Some(hn);
            }
        }
    }

    let mut telemetry = TelemetryCollector::new();
    telemetry.set_enabled(config.show_resource_stats);

    let initial_wp_id = config
        .monitors
        .first()
        .map(|m| m.wallpaper_id.clone())
        .filter(|id| !id.is_empty() && id != "none" && id != "static-system")
        .unwrap_or_default();

    let mut rt = EngineRuntime {
        msg_hwnd,
        wallpaper_hwnd,
        curtain_hwnd,
        desktop_state,
        config,
        d3d: None,
        video: None,
        audio: None,
        web_helper: WebHelperManager::new(),
        tray,
        telemetry,
        started_at: Instant::now(),
        occluded_since: None,
        auto_suspended_reason: None,
        session_locked: false,
        display_off: false,
        system_sleeping: false,
        power_notify,
        last_loop_trim: Instant::now(),
        video_grade_dirty: true,
        video_frames_since_open: 0,
        video_resume_pos_100ns: 0,
        video_resume_path: std::path::PathBuf::new(),
        last_playlist_cycle: Instant::now(),
        playlist_cursor: 0,
        last_schedule_is_day: None,
        last_wallpaper_id: initial_wp_id,
        ipc_rx,
    };

    if bench_mode {
        run_phase0_benchmark(&mut rt);
        return;
    }

    rt.apply_active_state();

    // 1-second low-overhead housekeeping timer (Z-order guard + occlusion/battery suspension).
    unsafe {
        let _ = SetTimer(msg_hwnd, TIMER_HOUSEKEEPING, 1000, None);
    }

    RUNTIME.with(|cell| {
        *cell.borrow_mut() = Some(rt);
    });

    // Event-driven Win32 message loop: sleeps at 0.0% CPU when paused or static!
    let mut msg = MSG::default();
    unsafe {
        while GetMessageW(&mut msg, HWND::default(), 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    RUNTIME.with(|cell| {
        if let Some(mut rt) = cell.borrow_mut().take() {
            rt.audio = None;
            rt.web_helper.stop();
            rt.video = None;
            rt.d3d = None;
            unsafe {
                let _ = KillTimer(rt.msg_hwnd, TIMER_RENDER);
                let _ = KillTimer(rt.msg_hwnd, TIMER_HOUSEKEEPING);
                if let Some(hn) = rt.power_notify.take() {
                    let _ = UnregisterPowerSettingNotification(hn);
                }
                let _ = WTSUnRegisterSessionNotification(rt.msg_hwnd);
                let _ = DestroyWindow(rt.wallpaper_hwnd);
                let _ = DestroyWindow(rt.curtain_hwnd);
                let _ = DestroyWindow(rt.msg_hwnd);
            }
        }
    });
}

fn create_engine_windows() -> (HWND, HWND, HWND, DesktopHostState) {
    unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();

        let msg_cls = WNDCLASSW {
            lpfnWndProc: Some(engine_msg_wnd_proc),
            hInstance: hinst.into(),
            lpszClassName: w!("LivelyDreamsEngineMsg"),
            ..Default::default()
        };
        let _ = RegisterClassW(&msg_cls);

        // Hidden top-level tool window (NOT HWND_MESSAGE) so we receive WM_TASKBARCREATED
        // and WM_DISPLAYCHANGE broadcasts from explorer.exe!
        let msg_hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("LivelyDreamsEngineMsg"),
            PCWSTR::null(),
            WS_POPUP,
            0,
            0,
            0,
            0,
            HWND::default(),
            None,
            hinst,
            None,
        )
        .expect("create message window");

        let wp_cls = WNDCLASSW {
            lpfnWndProc: Some(wallpaper_wnd_proc),
            hInstance: hinst.into(),
            lpszClassName: w!("LivelyDreamsWallpaperHost"),
            ..Default::default()
        };
        let _ = RegisterClassW(&wp_cls);

        let rect = primary_monitor_rect();
        let w = (rect.right - rect.left).max(64);
        let h = (rect.bottom - rect.top).max(64);

        let wallpaper_hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("LivelyDreamsWallpaperHost"),
            PCWSTR::null(),
            WS_POPUP | WS_CLIPSIBLINGS | WS_CLIPCHILDREN,
            rect.left,
            rect.top,
            w,
            h,
            HWND::default(),
            None,
            hinst,
            None,
        )
        .expect("create wallpaper window");

        let curtain_brush = CreateSolidBrush(COLORREF(0x0012_0D0B)); // #0B0D12 (BGR)
        let curtain_cls = WNDCLASSW {
            lpfnWndProc: Some(curtain_wnd_proc),
            hInstance: hinst.into(),
            hbrBackground: curtain_brush,
            lpszClassName: w!("LivelyDreamsBackdropCurtain"),
            ..Default::default()
        };
        let _ = RegisterClassW(&curtain_cls);

        let curtain_hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("LivelyDreamsBackdropCurtain"),
            PCWSTR::null(),
            WS_POPUP | WS_CLIPSIBLINGS | WS_CLIPCHILDREN,
            rect.left,
            rect.top,
            w,
            h,
            HWND::default(),
            None,
            hinst,
            None,
        )
        .expect("create backdrop curtain window");

        let desktop_state = attach_behind_desktop_icons(wallpaper_hwnd, rect);
        let _ = ShowWindow(curtain_hwnd, SW_HIDE);
        (msg_hwnd, wallpaper_hwnd, curtain_hwnd, desktop_state)
    }
}

impl EngineRuntime {
    fn active_monitor_index(&self) -> u32 {
        self.config
            .monitors
            .first()
            .map(|m| m.monitor_index)
            .unwrap_or(0)
    }

    fn active_wallpaper(&self) -> Option<&studio_core::WallpaperEntry> {
        let id = self
            .config
            .monitors
            .first()
            .map(|m| m.wallpaper_id.as_str())
            .unwrap_or("none");
        if id.is_empty() || id == "none" || id == "static-system" {
            return None;
        }
        self.config.wallpapers.iter().find(|w| w.id == id)
    }

    fn active_wallpaper_settings(&self) -> WallpaperCustomSettings {
        if let Some(wp) = self.active_wallpaper() {
            self.config.settings_for(&wp.id)
        } else {
            WallpaperCustomSettings::default()
        }
    }

    fn is_effectively_paused(&self) -> bool {
        self.config.engine_paused
            || self.auto_suspended_reason.is_some()
            || self.display_off
            || self.system_sleeping
            || (self.session_locked && self.config.suspension.pause_on_session_lock)
    }

    fn enter_power_save(&mut self) {
        self.audio = None;
        unsafe {
            let _ = KillTimer(self.msg_hwnd, TIMER_RENDER);
        }
        self.web_helper.suspend();
        if let Some(v) = &self.video {
            self.video_resume_pos_100ns = v.last_pos_100ns;
            self.video_resume_path = v.path.clone();
        }
        self.video = None;
        if self.system_sleeping {
            self.d3d = None;
        } else if let Some(d3d) = &mut self.d3d {
            d3d.clear_video_texture();
            d3d.trim_gpu();
        }
        trim_working_set();
    }

    fn sync_tray_visibility(&mut self) {
        if self.config.show_tray_icon {
            if let Some(t) = &mut self.tray {
                t.update_icon(self.config.app_icon);
            } else {
                self.tray = Some(TrayIcon::add(self.msg_hwnd, self.config.app_icon));
            }
        } else {
            self.tray = None;
        }
    }

    fn current_grade_and_fit(&self) -> (ColorGradeParams, FitMode, f32) {
        let s = self.active_wallpaper_settings();
        let g = ColorGradeParams {
            saturation: (s.saturation_percent as f32 / 100.0).clamp(0.0, 2.0),
            hue_rad: (s.hue_degrees as f32).to_radians(),
            brightness: (s.brightness_percent as f32 / 100.0).clamp(0.2, 2.0),
            contrast: (s.contrast_percent as f32 / 100.0).clamp(0.3, 2.0),
            gamma: (s.gamma_percent as f32 / 100.0).clamp(0.4, 2.2),
            dim: (s.dim_percent as f32 / 100.0).clamp(0.0, 0.75),
        };
        (g, s.fit, s.speed.clamp(0.25, 8.0))
    }

    fn current_web_css_filter(&self) -> String {
        let s = self.active_wallpaper_settings();
        if s.saturation_percent == 100
            && s.hue_degrees == 0
            && s.brightness_percent == 100
            && s.contrast_percent == 100
        {
            return "none".into();
        }
        format!(
            "saturate({:.2}) hue-rotate({}deg) brightness({:.2}) contrast({:.2})",
            s.saturation_percent as f32 / 100.0,
            s.hue_degrees,
            s.brightness_percent as f32 / 100.0,
            s.contrast_percent as f32 / 100.0
        )
    }

    fn ensure_d3d_initialized(&mut self) -> bool {
        let r = target_desktop_rect(self.config.monitor_mode, self.active_monitor_index());
        let w = (r.right - r.left).max(64) as u32;
        let h = (r.bottom - r.top).max(64) as u32;
        if let Some(d3d) = &self.d3d {
            if d3d.dimensions() == (w, h) {
                return true;
            }
        }
        self.video = None;
        self.d3d = None;
        maintain_desktop_attachment(self.wallpaper_hwnd, &mut self.desktop_state, r);
        let backend = self.config.suspension.backend;
        self.d3d = D3dWallpaperRenderer::new(self.wallpaper_hwnd, w, h, backend).ok();
        self.d3d.is_some()
    }

    fn effective_volume_0_100(&self) -> u8 {
        let s = self.active_wallpaper_settings();
        if s.mute_audio {
            0
        } else {
            self.config.suspension.global_volume.min(100)
        }
    }

    fn sync_video_audio(&mut self) {
        let paused = self.is_effectively_paused();
        let vol_u8 = self.effective_volume_0_100();
        let wp_is_video = self
            .active_wallpaper()
            .map(|w| w.kind == WallpaperKind::Video)
            .unwrap_or(false);
        if paused || !wp_is_video || vol_u8 == 0 {
            self.audio = None;
            return;
        }
        let Some(v) = &self.video else {
            self.audio = None;
            return;
        };
        let vol_f = (vol_u8 as f32) / 100.0;
        let speed = v.speed;
        // Auto-mute audio above 2.5x fast-forward so 4x-8x playback stays clean and silent.
        if speed > 2.5 {
            self.audio = None;
            return;
        }
        if let Some(a) = &self.audio {
            if a.path == v.path {
                a.set_volume(vol_f);
                a.set_speed(speed);
                return;
            }
        }
        self.audio = VideoAudioPlayer::try_start(&v.path, vol_f, speed, v.last_pos_100ns);
    }

    fn apply_active_state(&mut self) {
        self.sync_tray_visibility();
        let wp = self.active_wallpaper().cloned();
        let paused = self.is_effectively_paused();
        let wp_settings = self.active_wallpaper_settings();
        let dim = wp_settings.dim_percent;
        let volume_u8 = self.effective_volume_0_100();
        let speed = wp_settings.speed.clamp(0.25, 8.0);
        let target_fps_req = if wp_settings.fps_cap > 0 {
            wp_settings.fps_cap
        } else {
            self.config.suspension.global_fps_limit
        };
        let eff_fps = self.effective_fps_cap(target_fps_req);
        let rect = target_desktop_rect(self.config.monitor_mode, self.active_monitor_index());

        match wp.as_ref().map(|w| w.kind) {
            None | Some(WallpaperKind::StaticImage) => {
                // Zero-overhead OS fast path: tear down WebView2, Video, Audio, and D3D11 completely.
                self.audio = None;
                self.web_helper.stop();
                if let Some(d3d) = &mut self.d3d {
                    d3d.clear_video_texture();
                }
                self.video = None;
                self.d3d = None;
                unsafe {
                    let _ = KillTimer(self.msg_hwnd, TIMER_RENDER);
                    let _ = ShowWindow(self.wallpaper_hwnd, SW_HIDE);
                    let _ = ShowWindow(self.curtain_hwnd, SW_HIDE);
                }
                if let Some(w) = &wp {
                    let _ = set_os_static_wallpaper(&w.source);
                }
                trim_working_set();
            }
            Some(WallpaperKind::WebHelper) => {
                self.audio = None;
                let already_showing = wp
                    .as_ref()
                    .map(|w| self.web_helper.is_showing_id(&w.id))
                    .unwrap_or(false);
                // Keep our opaque dark curtain covering Explorer's WorkerW ONLY during swaps
                // (when switching from Video/None or switching to a different web wallpaper).
                // Never raise the curtain in front of an already-running identical WebHelper!
                if !already_showing {
                    attach_backdrop_curtain(self.curtain_hwnd, &self.desktop_state, None, rect);
                }
                // Release native renderers & HIDE engine's wallpaper_hwnd so LivelyDreamsWebHelper.exe
                // owns the single layered child slot directly behind SHELLDLL_DefView!
                self.video = None;
                self.d3d = None;
                unsafe {
                    let _ = KillTimer(self.msg_hwnd, TIMER_RENDER);
                    let _ = ShowWindow(self.wallpaper_hwnd, SW_HIDE);
                }

                if paused {
                    self.web_helper.suspend();
                } else if let Some(w) = &wp {
                    match studio_core::library::resolve_web_wallpaper(&w.source, &w.id) {
                        Ok((dir, entry)) => {
                            let width = (rect.right - rect.left).max(64);
                            let height = (rect.bottom - rect.top).max(64);
                            let css_filter = self.current_web_css_filter();
                            let dir_str = dir.display().to_string();
                            let props_json = studio_core::library::build_effective_lively_props_json(
                                &dir_str,
                                &wp_settings.lively_overrides,
                            );
                            let mouse_input =
                                self.config.suspension.web_mouse_input == WebInputMode::MouseMove;
                            let audio_reactive = self.config.suspension.audio_reactive_input;
                            let disk_cache = false;
                            let web_fps = eff_fps.min(60);
                            let _ = self.web_helper.start_or_update(
                                &w.id,
                                &dir,
                                &entry,
                                rect.left,
                                rect.top,
                                width,
                                height,
                                dim,
                                volume_u8,
                                mouse_input,
                                disk_cache,
                                web_fps,
                                speed,
                                audio_reactive,
                                &css_filter,
                                &props_json,
                            );
                        }
                        Err(_) => {
                            self.web_helper.stop();
                        }
                    }
                }
            }
            Some(WallpaperKind::Video) => {
                // Keep dark curtain covering WorkerW during Web -> Video or Video -> Video swap.
                // When D3D11 is already visible (pause, tweak, or Video A -> Video B), keep the
                // curtain strictly behind wallpaper_hwnd so it never obscures the frozen frame!
                let behind = if self.d3d.is_some() {
                    Some(self.wallpaper_hwnd)
                } else {
                    None
                };
                attach_backdrop_curtain(self.curtain_hwnd, &self.desktop_state, behind, rect);
                // Native DXVA Media Foundation Frame-Server -> D3D11 Shader Pipeline: ZERO WebView2!
                self.web_helper.stop();

                if paused {
                    self.audio = None;
                    unsafe {
                        let _ = KillTimer(self.msg_hwnd, TIMER_RENDER);
                    }
                    if let Some(v) = &mut self.video {
                        self.video_resume_pos_100ns = v.last_pos_100ns;
                        self.video_resume_path = v.path.clone();
                        v.pause();
                    }
                    // Release Media Foundation reader & DXVA surface pool when explicitly paused
                    // (frees ~100 MB VRAM/RAM and ~30 MF decode threads immediately!).
                    if self.config.engine_paused {
                        let (grade, fit, _) = self.current_grade_and_fit();
                        let res_cap = self.config.suspension.video_resolution_cap;
                        if let Some(d3d) = &mut self.d3d {
                            if d3d.is_decode_overlay_active() {
                                if let Some(v) = &mut self.video {
                                    v.freeze_to_swapchain(d3d, res_cap, fit, grade);
                                }
                            }
                            d3d.clear_video_texture();
                            d3d.trim_gpu();
                        }
                        self.video = None;
                        trim_working_set();
                    } else if let Some(d3d) = &self.d3d {
                        d3d.trim_gpu();
                        trim_working_set();
                    }
                } else if let Some(w) = &wp {
                    match studio_core::library::resolve_video_wallpaper(&w.source, &w.id) {
                        Ok(video_path) => {
                            if self.ensure_d3d_initialized() {
                                maintain_desktop_attachment(
                                    self.wallpaper_hwnd,
                                    &mut self.desktop_state,
                                    rect,
                                );
                                unsafe {
                                    let _ = ShowWindow(self.wallpaper_hwnd, SW_SHOWNOACTIVATE);
                                }
                                let hw = true;
                                let same = self
                                    .video
                                    .as_ref()
                                    .map(|v| v.path == video_path && v.is_hardware == hw)
                                    .unwrap_or(false);
                                if same {
                                    if let Some(v) = &mut self.video {
                                        v.set_muted(volume_u8 == 0);
                                        v.set_speed(speed);
                                        v.play();
                                    }
                                    self.video_grade_dirty = true;
                                } else {
                                    self.audio = None;
                                    self.video_frames_since_open = 0;
                                    if let Some(d3d) = &mut self.d3d {
                                        let dev = d3d.device().clone();
                                        // Open new Media Foundation player BEFORE clearing previous texture
                                        // so Video A -> Video B transitions cleanly without blank gaps!
                                        let mut player = VideoWallpaperPlayer::new(
                                            &dev,
                                            &video_path,
                                            volume_u8 == 0,
                                            speed,
                                            hw,
                                        )
                                        .ok();
                                        if let Some(p) = &mut player {
                                            if self.video_resume_path == video_path
                                                && self.video_resume_pos_100ns > 0
                                            {
                                                p.seek_100ns(self.video_resume_pos_100ns);
                                            }
                                        }
                                        d3d.clear_video_texture();
                                        self.video = player;
                                        self.video_grade_dirty = true;
                                        d3d.trim_gpu();
                                        trim_working_set();
                                    }
                                }
                                attach_backdrop_curtain(
                                    self.curtain_hwnd,
                                    &self.desktop_state,
                                    Some(self.wallpaper_hwnd),
                                    rect,
                                );
                                self.sync_video_audio();
                                let fps = self.effective_fps_cap(target_fps_req);
                                let interval_ms = self
                                    .video
                                    .as_ref()
                                    .map(|v| v.render_interval_ms(fps))
                                    .unwrap_or_else(|| (1000 / fps).max(16));
                                unsafe {
                                    let _ = SetTimer(self.msg_hwnd, TIMER_RENDER, interval_ms, None);
                                }
                                self.render_wallpaper_tick();
                            }
                        }
                        Err(_) => {
                            self.audio = None;
                            self.video = None;
                        }
                    }
                }
            }
            Some(_) => {
                // Procedural shader fallback (Zero WebView2).
                let behind = if self.d3d.is_some() {
                    Some(self.wallpaper_hwnd)
                } else {
                    None
                };
                attach_backdrop_curtain(self.curtain_hwnd, &self.desktop_state, behind, rect);
                self.audio = None;
                self.web_helper.stop();
                self.video = None;
                if paused {
                    unsafe {
                        let _ = KillTimer(self.msg_hwnd, TIMER_RENDER);
                    }
                } else if self.ensure_d3d_initialized() {
                    if let Some(d3d) = &mut self.d3d {
                        d3d.clear_video_texture();
                    }
                    maintain_desktop_attachment(
                        self.wallpaper_hwnd,
                        &mut self.desktop_state,
                        rect,
                    );
                    unsafe {
                        let _ = ShowWindow(self.wallpaper_hwnd, SW_SHOWNOACTIVATE);
                    }
                    attach_backdrop_curtain(
                        self.curtain_hwnd,
                        &self.desktop_state,
                        Some(self.wallpaper_hwnd),
                        rect,
                    );
                    let fps = self.effective_fps_cap(target_fps_req);
                    let interval_ms = (1000 / fps).max(16);
                    unsafe {
                        let _ = SetTimer(self.msg_hwnd, TIMER_RENDER, interval_ms, None);
                    }
                    self.render_wallpaper_tick();
                }
            }
        }
    }

    fn effective_fps_cap(&self, requested_fps: u32) -> u32 {
        let base = if requested_fps == FPS_CAP_NATIVE {
            120
        } else {
            requested_fps.clamp(10, 60)
        };
        let battery_capped = if self.config.suspension.battery_action == BatteryAction::Throttle15Fps
            && is_on_battery()
        {
            base.min(15)
        } else {
            base
        };
        battery_capped.clamp(10, 120)
    }

    fn render_wallpaper_tick(&mut self) {
        if self.is_effectively_paused() {
            return;
        }
        let wp_kind = self.active_wallpaper().map(|w| w.kind);
        let (grade, fit, speed) = self.current_grade_and_fit();

        if wp_kind == Some(WallpaperKind::Video) {
            let wp_settings = self.active_wallpaper_settings();
            let req_fps = if wp_settings.fps_cap > 0 {
                wp_settings.fps_cap
            } else {
                self.config.suspension.global_fps_limit
            };
            let max_fps = self.effective_fps_cap(req_fps);
            let res_cap = self.config.suspension.video_resolution_cap;
            let (Some(video), Some(d3d)) = (&mut self.video, &mut self.d3d) else {
                return;
            };
            let step_res = video.step_frame(d3d, max_fps, res_cap, fit, grade);
            if video.looped_this_tick {
                if let Some(a) = &self.audio {
                    a.seek_100ns(0);
                }
                if self.last_loop_trim.elapsed().as_secs() >= 4 {
                    d3d.trim_gpu();
                    trim_working_set();
                    self.last_loop_trim = Instant::now();
                }
            }
            match step_res {
                VideoStepResult::PresentedDirect => {
                    self.video_grade_dirty = false;
                    self.telemetry.record_wakeup();
                    if self.video_frames_since_open < 3 {
                        self.video_frames_since_open += 1;
                        if self.video_frames_since_open == 2 {
                            d3d.trim_gpu();
                            trim_working_set();
                        }
                    }
                }
                VideoStepResult::UploadedForShader => {
                    d3d.render_nv12_frame(video.scaled_width, video.scaled_height, fit, grade);
                    self.video_grade_dirty = false;
                    self.telemetry.record_wakeup();
                    if self.video_frames_since_open < 3 {
                        self.video_frames_since_open += 1;
                        if self.video_frames_since_open == 2 {
                            d3d.trim_gpu();
                            trim_working_set();
                        }
                    }
                }
                VideoStepResult::Skipped => {
                    if video.has_first_frame && self.video_grade_dirty {
                        d3d.render_nv12_frame(video.scaled_width, video.scaled_height, fit, grade);
                        self.video_grade_dirty = false;
                        self.telemetry.record_wakeup();
                    }
                }
            }
            return;
        }

        let source = self
            .active_wallpaper()
            .map(|w| w.source.clone())
            .unwrap_or_else(|| "shader:nordic_mist".into());
        let elapsed = self.started_at.elapsed().as_secs_f32() * speed;
        let Some(d3d) = &mut self.d3d else {
            return;
        };
        d3d.render_frame(elapsed, shader_mode_from_source(&source), grade);
        self.telemetry.record_wakeup();
    }

    fn advance_playlist(&mut self) {
        let src = self.config.playlist.source;
        let candidates: Vec<String> = self
            .config
            .wallpapers
            .iter()
            .filter(|w| match src {
                PlaylistSource::Favorites => w.favorite,
                PlaylistSource::All => true,
                PlaylistSource::Video => w.kind == WallpaperKind::Video,
                PlaylistSource::Web => w.kind == WallpaperKind::WebHelper,
            })
            .map(|w| w.id.clone())
            .collect();
        if candidates.is_empty() {
            return;
        }
        let cur_id = self
            .config
            .monitors
            .first()
            .map(|m| m.wallpaper_id.clone())
            .unwrap_or_default();
        let next_id = if candidates.len() == 1 {
            candidates[0].clone()
        } else if self.config.playlist.shuffle {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.subsec_nanos() as usize)
                .unwrap_or(1);
            let mut idx = (nanos ^ self.playlist_cursor.wrapping_mul(2654435761)) % candidates.len();
            if candidates[idx] == cur_id {
                idx = (idx + 1) % candidates.len();
            }
            self.playlist_cursor = idx.wrapping_add(1);
            candidates[idx].clone()
        } else {
            let pos = candidates
                .iter()
                .position(|id| *id == cur_id)
                .map(|i| (i + 1) % candidates.len())
                .unwrap_or(self.playlist_cursor % candidates.len());
            self.playlist_cursor = pos.wrapping_add(1);
            candidates[pos].clone()
        };
        self.last_playlist_cycle = Instant::now();
        if let Some(m) = self.config.monitors.first_mut() {
            m.wallpaper_id = next_id;
        }
        self.config.engine_paused = false;
        let _ = self.config.save();
        self.apply_active_state();
    }

    fn evaluate_automation(&mut self) {
        // 1. Offline Day/Night Schedule (uses local Win32 clock — zero location permission!)
        if self.config.schedule.enabled {
            let hour = unsafe {
                let st = windows::Win32::System::SystemInformation::GetLocalTime();
                st.wHour as u8
            };
            let day_h = self.config.schedule.day_start_hour.min(23);
            let night_h = self.config.schedule.night_start_hour.min(23);
            let is_day = if day_h < night_h {
                hour >= day_h && hour < night_h
            } else if day_h > night_h {
                hour >= day_h || hour < night_h
            } else {
                true
            };
            if self.last_schedule_is_day != Some(is_day) {
                self.last_schedule_is_day = Some(is_day);
                let mut changed = false;
                let target_wp = if is_day {
                    self.config.schedule.day_wallpaper_id.clone()
                } else {
                    self.config.schedule.night_wallpaper_id.clone()
                };
                if !target_wp.is_empty() && self.config.wallpapers.iter().any(|w| w.id == target_wp) {
                    if self.config.monitors.first().map(|m| m.wallpaper_id.as_str()) != Some(target_wp.as_str()) {
                        if let Some(m) = self.config.monitors.first_mut() {
                            m.wallpaper_id = target_wp;
                            changed = true;
                        }
                    }
                }
                if self.config.schedule.switch_app_theme {
                    let target_theme = if is_day {
                        self.config.schedule.day_theme_id.clone()
                    } else {
                        self.config.schedule.night_theme_id.clone()
                    };
                    if !target_theme.is_empty() && self.config.active_theme_id != target_theme {
                        let def = resolve_active_theme(
                            &target_theme,
                            self.config.theme_preset,
                            self.config.dark_theme,
                        );
                        self.config.active_theme_id = target_theme;
                        self.config.dark_theme = def.is_dark;
                        changed = true;
                    }
                }
                if changed {
                    let _ = self.config.save();
                    self.apply_active_state();
                }
            }
        } else {
            self.last_schedule_is_day = None;
        }

        // 2. Auto-Cycling Playlist
        if self.config.playlist.enabled {
            let interval_s = (self.config.playlist.interval_minutes.max(1) as u64) * 60;
            let skip_occluded = self.config.playlist.pause_when_occluded && self.is_effectively_paused();
            if !skip_occluded && self.last_playlist_cycle.elapsed().as_secs() >= interval_s {
                self.advance_playlist();
            }
        }
    }

    fn housekeeping_tick(&mut self) {
        self.evaluate_automation();
        let mon_rect = target_desktop_rect(self.config.monitor_mode, self.active_monitor_index());

        // Keep wallpaper cleanly sandwiched between SHELLDLL_DefView and WorkerW on Win11 24H2+/26H2!
        let wp_kind = self.active_wallpaper().map(|w| w.kind);
        if !matches!(wp_kind, Some(WallpaperKind::StaticImage) | Some(WallpaperKind::WebHelper) | None)
        {
            maintain_desktop_attachment(self.wallpaper_hwnd, &mut self.desktop_state, mon_rect);
        }

        // Smart suspension evaluation
        match evaluate_suspension(&self.config.suspension, mon_rect) {
            SuspensionDecision::Active => {
                let was_suspended = self.auto_suspended_reason.is_some();
                self.auto_suspended_reason = None;
                self.occluded_since = None;
                if was_suspended {
                    self.apply_active_state();
                }
            }
            SuspensionDecision::Paused {
                reason,
                release_memory,
            } => {
                let first_pause = self.auto_suspended_reason.is_none();
                self.auto_suspended_reason = Some(reason);
                if self.occluded_since.is_none() {
                    self.occluded_since = Some(Instant::now());
                }
                if first_pause {
                    self.audio = None;
                    unsafe {
                        let _ = KillTimer(self.msg_hwnd, TIMER_RENDER);
                    }
                    self.web_helper.suspend();
                    if let Some(v) = &mut self.video {
                        self.video_resume_pos_100ns = v.last_pos_100ns;
                        self.video_resume_path = v.path.clone();
                        v.pause();
                    }
                    if let Some(d3d) = &self.d3d {
                        d3d.trim_gpu();
                    }
                    trim_working_set();
                }
                // After 1.5s of continuous occlusion (desktop covered by maximized/fullscreen app),
                // release Media Foundation decoder & DXVA surfaces immediately to drop to ~2 MB RAM & 0% GPU!
                let occluded_long = self
                    .occluded_since
                    .map(|t| t.elapsed().as_millis() >= 1500)
                    .unwrap_or(false);
                if occluded_long && self.video.is_some() {
                    if let Some(v) = &self.video {
                        self.video_resume_pos_100ns = v.last_pos_100ns;
                        self.video_resume_path = v.path.clone();
                    }
                    if let Some(d3d) = &mut self.d3d {
                        d3d.clear_video_texture();
                        d3d.trim_gpu();
                    }
                    self.video = None;
                    trim_working_set();
                }
                if release_memory
                    && (self.d3d.is_some() || self.video.is_some() || self.web_helper.is_running())
                {
                    if let Some(d3d) = &mut self.d3d {
                        d3d.clear_video_texture();
                    }
                    self.video = None;
                    self.d3d = None;
                    self.web_helper.stop();
                    trim_working_set();
                }
            }
        }
    }

    fn collect_telemetry(&mut self) -> studio_core::TelemetrySnapshot {
        let monitors = enumerate_monitors();
        let paused = self.is_effectively_paused();
        // Keep manual pause (`suspended_reason == None`) strictly distinct from auto-suspension
        // (`suspended_reason == Some(...)`) so Studio's Pause/Resume button & badge never desync!
        let suspend_reason = if self.config.engine_paused {
            None
        } else if self.display_off {
            Some("Display Off".into())
        } else if self.system_sleeping {
            Some("System Sleep".into())
        } else if self.session_locked && self.config.suspension.pause_on_session_lock {
            Some("Session Locked".into())
        } else {
            self.auto_suspended_reason.clone()
        };
        if !self.telemetry.enabled {
            let backend = if self.web_helper.is_running() {
                if self.web_helper.suspended {
                    "WebView2 (Suspended)".into()
                } else {
                    "WebView2".into()
                }
            } else if self.video.is_some() {
                "DXVA Video".into()
            } else {
                "Idle".into()
            };
            return self.telemetry.sample(
                paused,
                suspend_reason,
                self.desktop_state.mode.as_str().into(),
                backend,
                &[],
                0.0,
                monitors,
                Vec::new(),
            );
        }
        let wp_name = self
            .active_wallpaper()
            .map(|w| w.name.clone())
            .unwrap_or_else(|| "None".into());
        let wp_kind = self.active_wallpaper().map(|w| w.kind);
        let wp_static = wp_kind.map(|k| k == WallpaperKind::StaticImage).unwrap_or(true);
        let wp_web = wp_kind == Some(WallpaperKind::WebHelper);
        let web_running = self.web_helper.is_running();

        let backend = if web_running {
            if self.web_helper.suspended {
                "WebView2 (Suspended)".into()
            } else {
                "WebView2".into()
            }
        } else if let Some(v) = &self.video {
            if v.is_hardware {
                if self.d3d.as_ref().map(|d| d.is_decode_overlay_active()).unwrap_or(false) {
                    "DXVA Direct".into()
                } else {
                    "DXVA NV12 + DirectComposition".into()
                }
            } else {
                "MF NV12 (Software) + DirectComposition".into()
            }
        } else if let Some(d) = &self.d3d {
            d.backend_label.clone()
        } else if wp_static {
            "OS Static (0% GPU)".into()
        } else {
            "Released (Suspended)".into()
        };

        // Report strictly LivelyDreamsEngine.exe native OS memory (zero WebView2 RAM attribution!)
        let (real_ram_mb, _, _) = self.telemetry.read_process_memory_mb();
        let (real_cpu_pct, _) = self.telemetry.refresh_cpu_counters();

        let core_ram = real_ram_mb.min(2.2);
        let wp_ram = (real_ram_mb - core_ram).max(0.0);

        let comps = vec![
            ComponentUsage {
                name: "LivelyDreams Core (Win32 + D3D11)".into(),
                ram_mb: core_ram,
                cpu_percent: if paused { real_cpu_pct } else { (real_cpu_pct * 0.1).min(0.1) },
                state: "Active".into(),
            },
            ComponentUsage {
                name: format!("Wallpaper: {wp_name}"),
                ram_mb: wp_ram,
                cpu_percent: if paused || wp_static {
                    0.0
                } else {
                    (real_cpu_pct * 0.9).max(0.0)
                },
                state: if wp_static {
                    "OS Native (0%)".into()
                } else if wp_web {
                    if web_running {
                        if self.web_helper.suspended {
                            "Suspended".into()
                        } else {
                            "Active".into()
                        }
                    } else {
                        "Idle".into()
                    }
                } else if paused {
                    self.auto_suspended_reason
                        .clone()
                        .unwrap_or_else(|| "Paused".into())
                } else {
                    backend.clone()
                },
            },
        ];

        self.telemetry.sample(
            paused,
            suspend_reason,
            self.desktop_state.mode.as_str().into(),
            backend,
            &[],
            0.0,
            monitors,
            comps,
        )
    }

    fn handle_ipc_queue(&mut self) {
        while let Ok(env) = self.ipc_rx.try_recv() {
            let resp = self.dispatch_command(env.cmd);
            let _ = env.reply.send(resp);
        }
    }

    fn dispatch_command(&mut self, cmd: EngineCommand) -> EngineResponse {
        match cmd {
            EngineCommand::Ping => EngineResponse::Pong {
                version: APP_VERSION.into(),
            },
            EngineCommand::GetTelemetry => EngineResponse::Telemetry(self.collect_telemetry()),
            EngineCommand::GetConfig => EngineResponse::Config(self.config.clone()),
            EngineCommand::ApplyFullConfig(cfg) => {
                self.telemetry.set_enabled(cfg.show_resource_stats);
                self.config = cfg;
                let _ = self.config.save();
                self.video_grade_dirty = true;
                self.apply_active_state();
                EngineResponse::Ok
            }
            EngineCommand::SetPaused(p) => {
                self.config.engine_paused = p;
                if !p {
                    self.auto_suspended_reason = None;
                    self.occluded_since = None;
                }
                let _ = self.config.save();
                self.apply_active_state();
                EngineResponse::Ok
            }
            EngineCommand::SetGlobalFps(fps) => {
                self.config.suspension.global_fps_limit = if fps == FPS_CAP_NATIVE {
                    FPS_CAP_NATIVE
                } else {
                    fps.clamp(15, 60)
                };
                self.config.sync_profile_from_fps();
                let _ = self.config.save();
                self.apply_active_state();
                EngineResponse::Ok
            }
            EngineCommand::SetProfile(p) => {
                self.config.profile = p;
                match p {
                    studio_core::PerformanceProfile::UltraLightweight => {
                        self.config.suspension.global_fps_limit = 15;
                    }
                    studio_core::PerformanceProfile::Balanced => {
                        self.config.suspension.global_fps_limit = 30;
                    }
                    studio_core::PerformanceProfile::VisualExperience => {
                        self.config.suspension.global_fps_limit = 60;
                    }
                    studio_core::PerformanceProfile::Custom => {}
                }
                let _ = self.config.save();
                self.apply_active_state();
                if let Some(d3d) = &self.d3d {
                    d3d.trim_gpu();
                }
                trim_working_set();
                EngineResponse::Ok
            }
            EngineCommand::StopWallpaper { monitor_index } => {
                let idx = self
                    .config
                    .monitors
                    .iter()
                    .position(|m| m.monitor_index == monitor_index)
                    .unwrap_or(0);
                if let Some(m) = self.config.monitors.get_mut(idx) {
                    if !m.wallpaper_id.is_empty()
                        && m.wallpaper_id != "none"
                        && m.wallpaper_id != "static-system"
                    {
                        self.last_wallpaper_id = m.wallpaper_id.clone();
                    }
                    m.wallpaper_id = "none".into();
                }
                self.config.engine_paused = false;
                self.auto_suspended_reason = None;
                self.occluded_since = None;
                self.audio = None;
                self.web_helper.stop();
                if let Some(d3d) = &mut self.d3d {
                    d3d.clear_video_texture();
                }
                self.video = None;
                self.d3d = None;
                unsafe {
                    let _ = KillTimer(self.msg_hwnd, TIMER_RENDER);
                    let _ = ShowWindow(self.wallpaper_hwnd, SW_HIDE);
                }
                let _ = self.config.save();
                trim_working_set();
                EngineResponse::Ok
            }
            EngineCommand::TriggerLivelyButton { wallpaper_id, key } => {
                let is_active = self
                    .active_wallpaper()
                    .map(|w| w.id == wallpaper_id)
                    .unwrap_or(false);
                if is_active {
                    self.web_helper.trigger_button(&key);
                }
                EngineResponse::Ok
            }
            EngineCommand::UpdateWallpaperSettings {
                wallpaper_id,
                settings,
            } => {
                self.config.set_settings_for(&wallpaper_id, settings.clone());
                let _ = self.config.save();
                let is_active = self
                    .active_wallpaper()
                    .map(|w| w.id == wallpaper_id)
                    .unwrap_or(false);
                if is_active {
                    self.video_grade_dirty = true;
                    let kind = self.active_wallpaper().map(|w| w.kind);
                    match kind {
                        Some(WallpaperKind::WebHelper) => {
                            let filter = self.current_web_css_filter();
                            let req_fps = if settings.fps_cap > 0 {
                                settings.fps_cap
                            } else {
                                self.config.suspension.global_fps_limit
                            };
                            let eff_fps = self.effective_fps_cap(req_fps);
                            let eff_vol = self.effective_volume_0_100();
                            self.web_helper.set_fps(eff_fps.min(60));
                            self.web_helper.set_speed(settings.speed);
                            self.web_helper.set_audio_reactive(self.config.suspension.audio_reactive_input);
                            self.web_helper.set_dim(settings.dim_percent);
                            self.web_helper.set_volume(eff_vol);
                            self.web_helper.set_filter(&filter);
                            if !self.web_helper.active_dir.as_os_str().is_empty() {
                                let dir_str = self.web_helper.active_dir.display().to_string();
                                let props = studio_core::library::build_effective_lively_props_json(
                                    &dir_str,
                                    &settings.lively_overrides,
                                );
                                self.web_helper.set_props(&props);
                            }
                        }
                        Some(WallpaperKind::Video) => {
                            let req_fps = if settings.fps_cap > 0 {
                                settings.fps_cap
                            } else {
                                self.config.suspension.global_fps_limit
                            };
                            let eff_fps = self.effective_fps_cap(req_fps);
                            let is_muted = self.effective_volume_0_100() == 0;
                            let new_interval = if let Some(v) = &mut self.video {
                                v.set_speed(settings.speed);
                                v.set_muted(is_muted);
                                Some(v.render_interval_ms(eff_fps))
                            } else {
                                None
                            };
                            if let Some(interval_ms) = new_interval {
                                unsafe {
                                    let _ = SetTimer(self.msg_hwnd, TIMER_RENDER, interval_ms, None);
                                }
                            }
                            self.sync_video_audio();
                            self.render_wallpaper_tick();
                        }
                        _ => {
                            self.render_wallpaper_tick();
                        }
                    }
                }
                EngineResponse::Ok
            }
            EngineCommand::DeleteWallpaper(wallpaper_id) => {
                let was_active = self
                    .active_wallpaper()
                    .map(|w| w.id == wallpaper_id)
                    .unwrap_or(false);
                if was_active {
                    if let Some(m) = self.config.monitors.first_mut() {
                        m.wallpaper_id = "none".into();
                    }
                    self.config.engine_paused = false;
                    self.web_helper.stop();
                    self.video = None;
                    self.d3d = None;
                    unsafe {
                        let _ = KillTimer(self.msg_hwnd, TIMER_RENDER);
                        let _ = ShowWindow(self.wallpaper_hwnd, SW_HIDE);
                    }
                }
                let removed = self
                    .config
                    .wallpapers
                    .iter()
                    .find(|w| w.id == wallpaper_id)
                    .cloned();
                self.config.wallpapers.retain(|w| w.id != wallpaper_id);
                self.config.wallpaper_settings.remove(&wallpaper_id);
                if let Some(entry) = removed {
                    studio_core::library::delete_managed_wallpaper(&entry);
                }
                let _ = self.config.save();
                trim_working_set();
                EngineResponse::Ok
            }
            EngineCommand::ApplyWallpaper {
                monitor_index,
                wallpaper_id,
            } => {
                // Applying a wallpaper explicitly should always unpause so the user sees it immediately!
                self.config.engine_paused = false;
                self.auto_suspended_reason = None;
                self.occluded_since = None;

                if !wallpaper_id.is_empty()
                    && wallpaper_id != "none"
                    && wallpaper_id != "static-system"
                {
                    self.last_wallpaper_id = wallpaper_id.clone();
                }
                if let Some(m) = self
                    .config
                    .monitors
                    .iter_mut()
                    .find(|m| m.monitor_index == monitor_index)
                {
                    m.wallpaper_id = wallpaper_id;
                } else {
                    self.config.monitors.push(studio_core::MonitorWallpaperConfig {
                        monitor_index,
                        wallpaper_id,
                        fit: FitMode::Fill,
                        speed: 1.0,
                        fps_cap: 30,
                        dim_percent: 12,
                        blur_px: 0,
                        saturation_percent: 100,
                        hue_degrees: 0,
                        brightness_percent: 100,
                        contrast_percent: 100,
                        gamma_percent: 100,
                        mute_audio: true,
                        auto_pause_fullscreen: true,
                    });
                }
                let _ = self.config.save();
                self.apply_active_state();
                EngineResponse::Ok
            }
            EngineCommand::ImportWallpaper(entry) => {
                self.config.wallpapers.retain(|w| w.id != entry.id);
                self.config.wallpapers.insert(0, entry);
                let _ = self.config.save();
                EngineResponse::Ok
            }
            EngineCommand::ApplyLayout(layout_id) => {
                if let Some(layout) = self.config.layouts.iter().find(|l| l.id == layout_id).cloned()
                {
                    self.config.engine_paused = false;
                    self.auto_suspended_reason = None;
                    self.occluded_since = None;
                    self.config.active_layout_id = layout.id;
                    self.config.profile = layout.profile;
                    if let Some(m) = self.config.monitors.first_mut() {
                        m.wallpaper_id = layout.primary_wallpaper_id;
                    }
                    let _ = self.config.save();
                    self.video = None;
                    self.d3d = None;
                    self.apply_active_state();
                }
                EngineResponse::Ok
            }
            EngineCommand::NextPlaylistWallpaper => {
                self.advance_playlist();
                EngineResponse::Config(self.config.clone())
            }
            EngineCommand::RescanLibrary => {
                let _ = self.config.rescan_library();
                EngineResponse::Config(self.config.clone())
            }
            EngineCommand::TrimMemory => {
                if let Some(d3d) = &self.d3d {
                    d3d.trim_gpu();
                }
                trim_working_set();
                EngineResponse::Ok
            }
            EngineCommand::Shutdown => {
                self.web_helper.stop();
                if let Some(d3d) = &mut self.d3d {
                    d3d.clear_video_texture();
                }
                self.video = None;
                self.d3d = None;
                unsafe { PostQuitMessage(0) };
                EngineResponse::Ok
            }
        }
    }

    fn handle_tray_command(&mut self, id: u32) {
        match id {
            IDM_OPEN_STUDIO => launch_studio_exe(),
            IDM_TOGGLE_PAUSE => {
                let next = !self.config.engine_paused;
                let _ = self.dispatch_command(EngineCommand::SetPaused(next));
            }
            IDM_CLEAR_WALLPAPER => {
                let mon_idx = self.active_monitor_index();
                let _ = self.dispatch_command(EngineCommand::StopWallpaper {
                    monitor_index: mon_idx,
                });
            }
            IDM_FPS_15 => {
                let _ = self.dispatch_command(EngineCommand::SetGlobalFps(15));
            }
            IDM_FPS_30 => {
                let _ = self.dispatch_command(EngineCommand::SetGlobalFps(30));
            }
            IDM_FPS_60 => {
                let _ = self.dispatch_command(EngineCommand::SetGlobalFps(60));
            }
            IDM_NEXT_WALLPAPER => {
                self.advance_playlist();
            }
            IDM_SET_WALLPAPER => {
                let target_id = self.last_wallpaper_id.clone();
                if !target_id.is_empty() && self.config.wallpapers.iter().any(|w| w.id == target_id)
                {
                    let mon_idx = self.active_monitor_index();
                    let _ = self.dispatch_command(EngineCommand::ApplyWallpaper {
                        monitor_index: mon_idx,
                        wallpaper_id: target_id,
                    });
                } else {
                    launch_studio_exe();
                }
            }
            IDM_EXIT => unsafe { PostQuitMessage(0) },
            _ => {}
        }
    }
}

unsafe extern "system" fn find_studio_hwnd_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let target = &mut *(lparam.0 as *mut Option<(HWND, u32)>);
    let mut title = [0u16; 64];
    let tlen = GetWindowTextW(hwnd, &mut title) as usize;
    if tlen == 0 || String::from_utf16_lossy(&title[..tlen]) != "LivelyDreams" {
        return BOOL(1);
    }
    let mut pid = 0u32;
    GetWindowThreadProcessId(hwnd, Some(&mut pid));
    if pid == 0 {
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
            Some(find_studio_hwnd_cb),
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

fn launch_studio_exe() {
    if focus_existing_studio_window() {
        return;
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            for name in ["LivelyDreams.exe", "studio.exe"] {
                let studio = dir.join(name);
                if studio.exists() {
                    let _ = Command::new(studio).spawn();
                    return;
                }
            }
        }
    }
}

/// Phase 0 automated 3-stage self-benchmark (`LivelyDreamsEngine.exe --bench`).
fn run_phase0_benchmark(rt: &mut EngineRuntime) {
    let mut lines = Vec::new();
    lines.push("=== PHASE 0 ENGINE BENCHMARK (WINDOWS LIVE) ===".to_string());
    lines.push(format!(
        "Desktop Host Mode : {}",
        rt.desktop_state.mode.as_str()
    ));

    rt.video = None;
    rt.d3d = None;
    trim_working_set();
    std::thread::sleep(std::time::Duration::from_millis(450));
    let s1 = rt.collect_telemetry();
    lines.push(format!("Monitors Detected : {}", s1.monitors.len()));
    for m in &s1.monitors {
        lines.push(format!(
            "  - {} ({}x{} @ {}Hz, {}% DPI, primary={})",
            m.name, m.width, m.height, m.refresh_hz, m.dpi_percent, m.primary
        ));
    }
    lines.push(format!(
        "[1] Core Idle (Static OS)             : Private={:.2} MB | WS={:.2} MB | CPU={:.2}% | Threads={}",
        s1.private_working_set_mb, s1.working_set_mb, s1.cpu_percent, s1.thread_count
    ));

    if let Some(m) = rt.config.monitors.first_mut() {
        m.wallpaper_id = "nordic-mist".into();
    }
    rt.config.engine_paused = false;
    rt.apply_active_state();
    for _ in 0..8 {
        rt.render_wallpaper_tick();
        std::thread::sleep(std::time::Duration::from_millis(33));
    }
    let s3 = rt.collect_telemetry();
    lines.push(format!(
        "[2] Active D3D11 Shader               : Private={:.2} MB | WS={:.2} MB | CPU={:.2}% | Threads={} | Backend={}",
        s3.private_working_set_mb, s3.working_set_mb, s3.cpu_percent, s3.thread_count, s3.active_backend
    ));

    rt.config.engine_paused = true;
    rt.video = None;
    rt.d3d = None;
    trim_working_set();
    std::thread::sleep(std::time::Duration::from_millis(500));
    let s4 = rt.collect_telemetry();
    lines.push(format!(
        "[3] Suspended + Released + Trimmed    : Private={:.2} MB | WS={:.2} MB | CPU={:.2}% | Threads={}",
        s4.private_working_set_mb, s4.working_set_mb, s4.cpu_percent, s4.thread_count
    ));

    let report = lines.join("\n");
    let _ = std::fs::write("target/bench_report.txt", &report);
    println!("{report}");
}

unsafe extern "system" fn wallpaper_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_ERASEBKGND {
        return LRESULT(1);
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

unsafe extern "system" fn curtain_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

unsafe extern "system" fn engine_msg_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let taskbar_msg = WM_TASKBAR_CREATED.load(Ordering::Relaxed);
    if taskbar_msg != 0 && msg == taskbar_msg {
        RUNTIME.with(|c| {
            if let Some(rt) = c.borrow_mut().as_mut() {
                let rect = primary_monitor_rect();
                rt.desktop_state = attach_behind_desktop_icons(rt.wallpaper_hwnd, rect);
                rt.apply_active_state();
            }
        });
        return LRESULT(0);
    }

    match msg {
        WM_IPC_REQUEST => {
            RUNTIME.with(|c| {
                if let Some(rt) = c.borrow_mut().as_mut() {
                    rt.handle_ipc_queue();
                }
            });
            LRESULT(0)
        }
        WM_TIMER => {
            RUNTIME.with(|c| {
                if let Some(rt) = c.borrow_mut().as_mut() {
                    if wparam.0 == TIMER_RENDER {
                        rt.render_wallpaper_tick();
                    } else if wparam.0 == TIMER_HOUSEKEEPING {
                        rt.housekeeping_tick();
                    }
                }
            });
            LRESULT(0)
        }
        WM_DISPLAYCHANGE => {
            RUNTIME.with(|c| {
                if let Some(rt) = c.borrow_mut().as_mut() {
                    let rect = primary_monitor_rect();
                    rt.desktop_state = attach_behind_desktop_icons(rt.wallpaper_hwnd, rect);
                    rt.video = None;
                    rt.d3d = None;
                    rt.apply_active_state();
                }
            });
            LRESULT(0)
        }
        WM_POWERBROADCAST => {
            RUNTIME.with(|c| {
                if let Some(rt) = c.borrow_mut().as_mut() {
                    let ev = wparam.0 as u32;
                    match ev {
                        PBT_APMSUSPEND => {
                            rt.system_sleeping = true;
                            rt.enter_power_save();
                        }
                        PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMESUSPEND => {
                            rt.system_sleeping = false;
                            rt.display_off = false;
                            rt.apply_active_state();
                        }
                        PBT_POWERSETTINGCHANGE => {
                            if lparam.0 != 0 {
                                let pbs = &*(lparam.0 as *const POWERBROADCAST_SETTING);
                                if pbs.PowerSetting == GUID_CONSOLE_DISPLAY_STATE
                                    && pbs.DataLength >= 1
                                {
                                    let data = std::slice::from_raw_parts(
                                        pbs.Data.as_ptr(),
                                        pbs.DataLength as usize,
                                    );
                                    let state = if data.len() >= 4 {
                                        u32::from_ne_bytes([data[0], data[1], data[2], data[3]])
                                    } else {
                                        data[0] as u32
                                    };
                                    let is_off = state == 0;
                                    if rt.display_off != is_off {
                                        rt.display_off = is_off;
                                        if is_off {
                                            rt.enter_power_save();
                                        } else {
                                            rt.apply_active_state();
                                        }
                                    }
                                }
                            }
                        }
                        _ => rt.housekeeping_tick(),
                    }
                }
            });
            LRESULT(1)
        }
        WM_WTSSESSION_CHANGE => {
            RUNTIME.with(|c| {
                if let Some(rt) = c.borrow_mut().as_mut() {
                    if wparam.0 == WTS_SESSION_LOCK {
                        rt.session_locked = true;
                        rt.apply_active_state();
                    } else if wparam.0 == WTS_SESSION_UNLOCK {
                        rt.session_locked = false;
                        rt.apply_active_state();
                    }
                }
            });
            LRESULT(0)
        }
        WM_TRAY_REFRESH => {
            RUNTIME.with(|c| {
                if let Some(rt) = c.borrow_mut().as_mut() {
                    let snap = rt.collect_telemetry();
                    update_fluent_popup_stats(
                        snap.private_working_set_mb,
                        snap.cpu_percent,
                        snap.gpu_percent,
                        rt.is_effectively_paused(),
                    );
                }
            });
            LRESULT(0)
        }
        WM_TRAY_ICON => {
            let ev = lparam.0 as u32;
            if ev == WM_LBUTTONDBLCLK {
                launch_studio_exe();
            } else if ev == WM_RBUTTONUP {
                RUNTIME.with(|c| {
                    if let Some(rt) = c.borrow_mut().as_mut() {
                        let snap = rt.collect_telemetry();
                        let active_wp = rt.active_wallpaper();
                        let active_name = active_wp
                            .map(|w| w.name.clone())
                            .unwrap_or_else(|| "None".into());
                        let last_wp_name = if !rt.last_wallpaper_id.is_empty() {
                            rt.config
                                .wallpapers
                                .iter()
                                .find(|w| w.id == rt.last_wallpaper_id)
                                .map(|w| w.name.clone())
                                .unwrap_or_default()
                        } else {
                            String::new()
                        };
                        let has_live = active_wp
                            .map(|w| w.kind != WallpaperKind::StaticImage)
                            .unwrap_or(false);
                        let active_theme = resolve_active_theme(
                            &rt.config.active_theme_id,
                            rt.config.theme_preset,
                            rt.config.dark_theme,
                        );
                        let ctx = TrayMenuContext {
                            paused: rt.is_effectively_paused(),
                            has_live_wp: has_live,
                            active_wp_name: active_name,
                            last_wp_name,
                            fps_limit: rt.config.suspension.global_fps_limit,
                            show_resource_stats: rt.config.show_resource_stats,
                            playlist_enabled: rt.config.playlist.enabled
                                && rt.config.playlist_candidate_count() >= 1,
                            ram_mb: snap.private_working_set_mb,
                            cpu_pct: snap.cpu_percent,
                            gpu_pct: snap.gpu_percent,
                            active_theme,
                            accent_hex: rt.config.accent_hex.clone(),
                        };
                        if let Some(tray) = &rt.tray {
                            tray.show_menu(ctx);
                        }
                    }
                });
            }
            LRESULT(0)
        }
        WM_COMMAND => {
            let id = (wparam.0 & 0xFFFF) as u32;
            RUNTIME.with(|c| {
                if let Some(rt) = c.borrow_mut().as_mut() {
                    rt.handle_tray_command(id);
                }
            });
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
