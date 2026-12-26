#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio_loopback;

use audio_loopback::AudioLoopbackBridge;
use std::cell::RefCell;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::sync::{mpsc, Arc, Mutex};
use webview2_com::Microsoft::Web::WebView2::Win32::{
    CreateCoreWebView2EnvironmentWithOptions, ICoreWebView2, ICoreWebView2Controller,
    ICoreWebView2Controller2, ICoreWebView2Environment, ICoreWebView2EnvironmentOptions,
    ICoreWebView2_3, ICoreWebView2_8, COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG,
    COREWEBVIEW2_COLOR, COREWEBVIEW2_HOST_RESOURCE_ACCESS_KIND_ALLOW,
};
use webview2_com::{
    CapturePreviewCompletedHandler, CreateCoreWebView2ControllerCompletedHandler,
    CreateCoreWebView2EnvironmentCompletedHandler, NavigationCompletedEventHandler,
    NewWindowRequestedEventHandler, TrySuspendCompletedHandler, WebMessageReceivedEventHandler,
};
use windows::core::{w, Interface, HSTRING, PCWSTR};
use windows::Win32::Foundation::{
    BOOL, COLORREF, HGLOBAL, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM,
};
use windows::Win32::Graphics::Gdi::{CreateSolidBrush, MapWindowPoints, ScreenToClient};
use windows::Win32::System::Com::StructuredStorage::{CreateStreamOnHGlobal, GetHGlobalFromStream};
use windows::Win32::System::Com::{
    CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED, STATFLAG_NONAME, STATSTG,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{GlobalLock, GlobalUnlock};
use windows::Win32::System::WinRT::EventRegistrationToken;
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON};
use windows::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, EnumWindows, FindWindowExW,
    FindWindowW, GetClassNameW, GetCursorPos, GetMessageW, GetParent, GetWindow,
    GetWindowLongPtrW, IsChild, IsWindow, KillTimer, PostMessageW, PostQuitMessage, RegisterClassW,
    SendMessageTimeoutW, SetLayeredWindowAttributes, SetParent, SetTimer, SetWindowLongPtrW,
    SetWindowPos, ShowWindow, TranslateMessage, WindowFromPoint, GWL_EXSTYLE, GWL_STYLE, GW_CHILD,
    GW_HWNDNEXT, HWND_BOTTOM, HWND_TOP, LWA_ALPHA, MSG, SMTO_NORMAL, SWP_FRAMECHANGED,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SW_SHOWNOACTIVATE,
    WINDOW_EX_STYLE, WM_APP, WM_ERASEBKGND, WM_TIMER, WNDCLASSW, WS_CAPTION, WS_CHILD,
    WS_CLIPCHILDREN, WS_CLIPSIBLINGS, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP,
    WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT, WS_POPUP, WS_THICKFRAME,
};

const WM_CTRL_CMD: u32 = WM_APP + 7;
const WM_AUDIO_FRAME: u32 = WM_APP + 8;
const TIMER_ZORDER: usize = 9;
const TIMER_MOUSE: usize = 10;
const TIMER_SUSPEND_DEFER: usize = 11;
const TIMER_CAPTURE_WARMUP: usize = 12;
const TIMER_CAPTURE_TICK: usize = 13;
const TIMER_CAPTURE_TIMEOUT: usize = 14;

const LEAN_BROWSER_ARGS: &str = concat!(
    "--disable-extensions ",
    "--disable-component-update ",
    "--disable-background-networking ",
    "--disable-sync ",
    "--disable-default-apps ",
    "--disable-translate ",
    "--disable-breakpad ",
    "--disable-domain-reliability ",
    "--disable-notifications ",
    "--disable-speech-api ",
    "--disable-software-rasterizer ",
    "--disable-dev-shm-usage ",
    "--js-flags=--max-old-space-size=192 ",
    "--disable-features=msEdgeSidebar,msEdgeShopping,TranslateUI,AutofillServerCommunication,OptimizationHints,HardwareMediaKeyHandling ",
    "--autoplay-policy=no-user-gesture-required ",
    "--enable-webgl ",
    "--ignore-gpu-blocklist ",
    "--no-first-run"
);

#[derive(Debug)]
struct LaunchArgs {
    attach_desktop: bool,
    parent_hwnd: usize,
    dir: PathBuf,
    entry: String,
    data_dir: PathBuf,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    fps: u32,
    speed: f32,
    audio_reactive: bool,
    dim: u8,
    volume: u8,
    mouse_input: bool,
    disk_cache: bool,
    css_filter: String,
    props_json: String,
    capture_preview_dir: Option<PathBuf>,
    capture_frames: usize,
    capture_interval_ms: u32,
}

#[derive(Debug)]
enum ControlCmd {
    Pause,
    Resume,
    Fps(u32),
    Speed(f32),
    AudioReactive(bool),
    Resize(i32, i32),
    Move(i32, i32, i32, i32),
    Dim(u8),
    Mute(bool),
    Volume(u8),
    Mouse(bool),
    Filter(String),
    Props(String),
    Trigger(String),
    Quit,
}

#[derive(Clone, Copy, Default)]
struct DesktopLayer {
    is_raised: bool,
    progman: HWND,
    def_view: HWND,
    workerw: HWND,
}

struct HelperState {
    host_hwnd: HWND,
    attach_desktop: bool,
    desktop: DesktopLayer,
    controller: Option<ICoreWebView2Controller>,
    webview: Option<ICoreWebView2>,
    rx: mpsc::Receiver<ControlCmd>,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    fps: u32,
    speed: f32,
    audio_reactive: bool,
    wallpaper_wants_audio: bool,
    audio_bridge: Option<AudioLoopbackBridge>,
    latest_audio: Arc<Mutex<[f32; 128]>>,
    dim: u8,
    volume: u8,
    mouse_input: bool,
    last_cursor: (i32, i32),
    last_lbtn_down: bool,
    css_filter: String,
    props_json: String,
    suspended: bool,
    capture_dir: Option<PathBuf>,
    capture_target: usize,
    capture_count: usize,
    capture_interval_ms: u32,
    capture_in_flight: bool,
    capture_started: bool,
}

thread_local! {
    static STATE: RefCell<Option<HelperState>> = const { RefCell::new(None) };
}

fn parse_args() -> Result<LaunchArgs, String> {
    let mut attach_desktop = false;
    let mut parent_hwnd = 0usize;
    let mut dir: Option<PathBuf> = None;
    let mut entry = "index.html".to_string();
    let mut data_dir: Option<PathBuf> = None;
    let mut x = 0i32;
    let mut y = 0i32;
    let mut width = 1920i32;
    let mut height = 1080i32;
    let mut fps = 30u32;
    let mut speed = 1.0f32;
    let mut audio_reactive = true;
    let mut dim = 0u8;
    let mut mute = true;
    let mut volume_explicit: Option<u8> = None;
    let mut mouse_input = true;
    let mut disk_cache = false;
    let mut css_filter = "none".to_string();
    let mut props_json = "{}".to_string();
    let mut capture_preview_dir: Option<PathBuf> = None;
    let mut capture_frames = 10usize;
    let mut capture_interval_ms = 180u32;

    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--desktop" => attach_desktop = true,
            "--parent" => {
                if let Some(v) = it.next() {
                    parent_hwnd = v.parse::<usize>().map_err(|_| "Invalid --parent HWND")?;
                }
            }
            "--dir" => {
                if let Some(v) = it.next() {
                    dir = Some(PathBuf::from(v));
                }
            }
            "--entry" => {
                if let Some(v) = it.next() {
                    entry = v;
                }
            }
            "--data-dir" => {
                if let Some(v) = it.next() {
                    data_dir = Some(PathBuf::from(v));
                }
            }
            "--x" => {
                if let Some(v) = it.next() {
                    x = v.parse::<i32>().unwrap_or(0);
                }
            }
            "--y" => {
                if let Some(v) = it.next() {
                    y = v.parse::<i32>().unwrap_or(0);
                }
            }
            "--width" => {
                if let Some(v) = it.next() {
                    width = v.parse::<i32>().unwrap_or(1920).max(64);
                }
            }
            "--height" => {
                if let Some(v) = it.next() {
                    height = v.parse::<i32>().unwrap_or(1080).max(64);
                }
            }
            "--fps" => {
                if let Some(v) = it.next() {
                    fps = v.parse::<u32>().unwrap_or(30).clamp(10, 60);
                }
            }
            "--speed" => {
                if let Some(v) = it.next() {
                    speed = v.parse::<f32>().unwrap_or(1.0).clamp(0.25, 8.0);
                }
            }
            "--audio-reactive" => {
                if let Some(v) = it.next() {
                    audio_reactive = v != "0" && v.to_ascii_lowercase() != "false";
                }
            }
            "--dim" => {
                if let Some(v) = it.next() {
                    dim = v.parse::<u8>().unwrap_or(0).min(80);
                }
            }
            "--mute" => {
                if let Some(v) = it.next() {
                    mute = v != "0" && v.to_ascii_lowercase() != "false";
                }
            }
            "--volume" => {
                if let Some(v) = it.next() {
                    if let Ok(n) = v.parse::<u8>() {
                        volume_explicit = Some(n.min(100));
                    }
                }
            }
            "--mouse" => {
                if let Some(v) = it.next() {
                    mouse_input = v != "0" && v.to_ascii_lowercase() != "false";
                }
            }
            "--disk-cache" => {
                if let Some(v) = it.next() {
                    disk_cache = v != "0" && v.to_ascii_lowercase() != "false";
                }
            }
            "--filter" => {
                if let Some(v) = it.next() {
                    css_filter = v;
                }
            }
            "--props-json" => {
                if let Some(v) = it.next() {
                    if !v.trim().is_empty() {
                        props_json = v;
                    }
                }
            }
            "--capture-preview" => {
                if let Some(v) = it.next() {
                    capture_preview_dir = Some(PathBuf::from(v));
                }
            }
            "--frames" => {
                if let Some(v) = it.next() {
                    capture_frames = v.parse::<usize>().unwrap_or(10).clamp(1, 20);
                }
            }
            "--interval-ms" => {
                if let Some(v) = it.next() {
                    capture_interval_ms = v.parse::<u32>().unwrap_or(180).clamp(80, 500);
                }
            }
            _ => {}
        }
    }

    let dir = dir.ok_or_else(|| "Missing --dir".to_string())?;
    if !dir.is_dir() {
        return Err(format!("Wallpaper directory does not exist: {}", dir.display()));
    }
    let data_dir = data_dir.unwrap_or_else(|| {
        std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.join("Cache").join("WebView2Data")))
            .unwrap_or_else(|| PathBuf::from("Cache").join("WebView2Data"))
    });

    let is_capture = capture_preview_dir.is_some();
    Ok(LaunchArgs {
        attach_desktop: if is_capture {
            false
        } else {
            attach_desktop || parent_hwnd == 0
        },
        parent_hwnd,
        dir,
        entry,
        data_dir,
        x,
        y,
        width,
        height,
        fps,
        speed,
        audio_reactive: if is_capture { false } else { audio_reactive },
        dim,
        volume: if is_capture {
            0
        } else {
            volume_explicit.unwrap_or(if mute { 0 } else { 100 })
        },
        mouse_input: if is_capture { false } else { mouse_input },
        disk_cache,
        css_filter,
        props_json,
        capture_preview_dir,
        capture_frames,
        capture_interval_ms,
    })
}

fn main() {
    let Ok(args) = parse_args() else {
        return;
    };
    let is_capture = args.capture_preview_dir.is_some();
    if let Some(ref cap_dir) = args.capture_preview_dir {
        let _ = std::fs::create_dir_all(cap_dir);
    }

    unsafe {
        let _ = SetCurrentProcessExplicitAppUserModelID(w!("LivelyDreams.App"));
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }

    if std::env::var_os("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS").is_none() {
        let mut browser_args = LEAN_BROWSER_ARGS.to_string();
        if !args.disk_cache {
            browser_args.push_str(" --disk-cache-size=1 --media-cache-size=1");
        }
        if is_capture {
            browser_args.push_str(
                " --disable-backgrounding-occluded-windows --disable-renderer-backgrounding",
            );
        }
        std::env::set_var("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS", browser_args);
    }

    let (host_hwnd, desktop) = create_and_attach_host_window(&args);
    let (tx, rx) = mpsc::channel::<ControlCmd>();

    if !is_capture {
        // Stdin control thread: EOF means parent engine exited -> self-terminate immediately.
        let host_raw = host_hwnd.0 as usize;
        let _ = std::thread::Builder::new()
            .name("web-ctrl".into())
            .stack_size(128 * 1024)
            .spawn(move || {
                let stdin = std::io::stdin();
                for line in BufReader::new(stdin.lock()).lines() {
                    let Ok(line) = line else {
                        break;
                    };
                    if let Some(c) = parse_control_line(line.trim()) {
                        let is_quit = matches!(c, ControlCmd::Quit);
                        if tx.send(c).is_err() {
                            break;
                        }
                        unsafe {
                            let _ = PostMessageW(
                                HWND(host_raw as *mut _),
                                WM_CTRL_CMD,
                                WPARAM(0),
                                LPARAM(0),
                            );
                        }
                        if is_quit {
                            return;
                        }
                    }
                }
                let _ = tx.send(ControlCmd::Quit);
                unsafe {
                    let _ = PostMessageW(
                        HWND(host_raw as *mut _),
                        WM_CTRL_CMD,
                        WPARAM(0),
                        LPARAM(0),
                    );
                }
            });
    }

    STATE.with(|s| {
        *s.borrow_mut() = Some(HelperState {
            host_hwnd,
            attach_desktop: args.attach_desktop,
            desktop,
            controller: None,
            webview: None,
            rx,
            x: args.x,
            y: args.y,
            width: args.width,
            height: args.height,
            fps: args.fps,
            speed: args.speed,
            audio_reactive: args.audio_reactive,
            wallpaper_wants_audio: false,
            audio_bridge: None,
            latest_audio: Arc::new(Mutex::new([0.0f32; 128])),
            dim: args.dim,
            volume: args.volume,
            mouse_input: args.mouse_input,
            last_cursor: (-99999, -99999),
            last_lbtn_down: false,
            css_filter: args.css_filter.clone(),
            props_json: args.props_json.clone(),
            suspended: false,
            capture_dir: args.capture_preview_dir.clone(),
            capture_target: args.capture_frames,
            capture_count: 0,
            capture_interval_ms: args.capture_interval_ms,
            capture_in_flight: false,
            capture_started: false,
        });
    });

    if args.attach_desktop {
        unsafe {
            let _ = SetTimer(host_hwnd, TIMER_ZORDER, 1500, None);
            if args.mouse_input {
                let _ = SetTimer(host_hwnd, TIMER_MOUSE, 50, None);
            }
        }
    }
    if is_capture {
        unsafe {
            let _ = SetTimer(host_hwnd, TIMER_CAPTURE_TIMEOUT, 14_000, None);
        }
    }

    if init_webview2(host_hwnd, &args).is_err() {
        unsafe {
            let _ = KillTimer(host_hwnd, TIMER_ZORDER);
            let _ = KillTimer(host_hwnd, TIMER_MOUSE);
            let _ = KillTimer(host_hwnd, TIMER_SUSPEND_DEFER);
            let _ = DestroyWindow(host_hwnd);
            CoUninitialize();
        }
        return;
    }

    let mut msg = MSG::default();
    unsafe {
        while GetMessageW(&mut msg, HWND::default(), 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    STATE.with(|s| {
        if let Some(mut st) = s.borrow_mut().take() {
            st.audio_bridge = None;
            if let Some(ctrl) = st.controller.take() {
                unsafe {
                    let _ = ctrl.Close();
                }
            }
            st.webview = None;
            unsafe {
                let _ = KillTimer(st.host_hwnd, TIMER_ZORDER);
                let _ = KillTimer(st.host_hwnd, TIMER_MOUSE);
                let _ = KillTimer(st.host_hwnd, TIMER_SUSPEND_DEFER);
                let _ = KillTimer(st.host_hwnd, TIMER_CAPTURE_WARMUP);
                let _ = KillTimer(st.host_hwnd, TIMER_CAPTURE_TICK);
                let _ = KillTimer(st.host_hwnd, TIMER_CAPTURE_TIMEOUT);
                let _ = DestroyWindow(st.host_hwnd);
            }
        }
    });

    unsafe {
        CoUninitialize();
    }
}

fn parse_control_line(line: &str) -> Option<ControlCmd> {
    if let Some(rest) = line.strip_prefix("FILTER ") {
        return Some(ControlCmd::Filter(rest.trim().to_string()));
    }
    if let Some(rest) = line.strip_prefix("PROPS ") {
        return Some(ControlCmd::Props(rest.trim().to_string()));
    }
    if let Some(rest) = line.strip_prefix("TRIGGER ") {
        return Some(ControlCmd::Trigger(rest.trim().to_string()));
    }
    let mut parts = line.split_whitespace();
    match parts.next()? {
        "SUSPEND" | "PAUSE" => Some(ControlCmd::Pause),
        "RESUME" => Some(ControlCmd::Resume),
        "QUIT" => Some(ControlCmd::Quit),
        "FPS" => {
            let f = parts.next()?.parse::<u32>().ok()?.clamp(10, 60);
            Some(ControlCmd::Fps(f))
        }
        "SPEED" => {
            let sp = parts.next()?.parse::<f32>().ok()?.clamp(0.25, 8.0);
            Some(ControlCmd::Speed(sp))
        }
        "AUDIO_REACTIVE" => {
            let v = parts.next()?;
            Some(ControlCmd::AudioReactive(
                v != "0" && v.to_ascii_lowercase() != "false",
            ))
        }
        "RESIZE" => {
            let w = parts.next()?.parse::<i32>().ok()?.max(64);
            let h = parts.next()?.parse::<i32>().ok()?.max(64);
            Some(ControlCmd::Resize(w, h))
        }
        "MOVE" => {
            let x = parts.next()?.parse::<i32>().ok()?;
            let y = parts.next()?.parse::<i32>().ok()?;
            let w = parts.next()?.parse::<i32>().ok()?.max(64);
            let h = parts.next()?.parse::<i32>().ok()?.max(64);
            Some(ControlCmd::Move(x, y, w, h))
        }
        "DIM" => {
            let d = parts.next()?.parse::<u8>().ok()?.min(80);
            Some(ControlCmd::Dim(d))
        }
        "MUTE" => {
            let v = parts.next()?;
            Some(ControlCmd::Mute(v != "0" && v.to_ascii_lowercase() != "false"))
        }
        "VOLUME" => {
            let v = parts.next()?.parse::<u8>().ok()?.min(100);
            Some(ControlCmd::Volume(v))
        }
        "MOUSE" => {
            let v = parts.next()?;
            Some(ControlCmd::Mouse(v != "0" && v.to_ascii_lowercase() != "false"))
        }
        _ => None,
    }
}

/// Discovers Win11 24H2+/26H2 Raised Desktop (`Progman` with `WS_EX_NOREDIRECTIONBITMAP`)
/// or classic top-level `WorkerW`, matching Lively Wallpaper's exact `WinDesktopCore.cs`.
fn attach_host_to_desktop(hwnd: HWND, x: i32, y: i32, width: i32, height: i32) -> DesktopLayer {
    unsafe {
        let progman = match FindWindowW(w!("Progman"), PCWSTR::null()) {
            Ok(h) if !h.0.is_null() => h,
            _ => return DesktopLayer::default(),
        };

        let progman_ex = GetWindowLongPtrW(progman, GWL_EXSTYLE) as u32;
        let is_raised = (progman_ex & WS_EX_NOREDIRECTIONBITMAP.0) != 0;

        let mut res: usize = 0;
        let _ = SendMessageTimeoutW(
            progman,
            0x052C,
            WPARAM(0x000D),
            LPARAM(0x0001),
            SMTO_NORMAL,
            1000,
            Some(&mut res),
        );

        struct FindCtx {
            def_view: HWND,
            classic_workerw: HWND,
        }
        let mut ctx = FindCtx {
            def_view: HWND::default(),
            classic_workerw: HWND::default(),
        };
        unsafe extern "system" fn cb(top: HWND, lp: LPARAM) -> BOOL {
            let c = &mut *(lp.0 as *mut FindCtx);
            if let Ok(dv) = FindWindowExW(top, HWND::default(), w!("SHELLDLL_DefView"), PCWSTR::null())
            {
                if !dv.0.is_null() {
                    c.def_view = dv;
                    if let Ok(w) =
                        FindWindowExW(HWND::default(), top, w!("WorkerW"), PCWSTR::null())
                    {
                        if !w.0.is_null() {
                            c.classic_workerw = w;
                        }
                    }
                    return BOOL(0);
                }
            }
            BOOL(1)
        }
        let _ = EnumWindows(Some(cb), LPARAM(&mut ctx as *mut _ as isize));

        if is_raised {
            let def_view = if !ctx.def_view.0.is_null() {
                ctx.def_view
            } else {
                FindWindowExW(progman, HWND::default(), w!("SHELLDLL_DefView"), PCWSTR::null())
                    .unwrap_or_default()
            };
            let workerw = FindWindowExW(progman, HWND::default(), w!("WorkerW"), PCWSTR::null())
                .unwrap_or_default();

            // Lively 24H2+ sequence: WS_CHILD + WS_EX_LAYERED + LWA_ALPHA(255) BEFORE SetParent!
            let style = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
            SetWindowLongPtrW(
                hwnd,
                GWL_STYLE,
                ((style & !(WS_POPUP.0 | WS_CAPTION.0 | WS_THICKFRAME.0))
                    | WS_CHILD.0
                    | WS_CLIPSIBLINGS.0
                    | WS_CLIPCHILDREN.0) as isize,
            );
            let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
            SetWindowLongPtrW(
                hwnd,
                GWL_EXSTYLE,
                (ex | WS_EX_LAYERED.0 | WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0) as isize,
            );
            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA);

            let mut pts = [POINT { x, y }];
            let _ = MapWindowPoints(HWND::default(), progman, &mut pts);
            let _ = SetParent(hwnd, progman);

            let insert_after = if !def_view.0.is_null() {
                def_view
            } else {
                HWND_TOP
            };
            let _ = SetWindowPos(
                hwnd,
                insert_after,
                pts[0].x,
                pts[0].y,
                width,
                height,
                SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_FRAMECHANGED,
            );

            let layer = DesktopLayer {
                is_raised: true,
                progman,
                def_view,
                workerw,
            };
            ensure_workerw_bottom(layer, hwnd);
            return layer;
        }

        if !ctx.classic_workerw.0.is_null() {
            let style = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
            SetWindowLongPtrW(
                hwnd,
                GWL_STYLE,
                ((style & !(WS_POPUP.0 | WS_CAPTION.0 | WS_THICKFRAME.0))
                    | WS_CHILD.0
                    | WS_CLIPSIBLINGS.0
                    | WS_CLIPCHILDREN.0) as isize,
            );
            let mut pts = [POINT { x, y }];
            let _ = MapWindowPoints(HWND::default(), ctx.classic_workerw, &mut pts);
            let _ = SetParent(hwnd, ctx.classic_workerw);
            let _ = SetWindowPos(
                hwnd,
                HWND_TOP,
                pts[0].x,
                pts[0].y,
                width,
                height,
                SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_FRAMECHANGED,
            );
            return DesktopLayer {
                is_raised: false,
                progman,
                def_view: ctx.def_view,
                workerw: ctx.classic_workerw,
            };
        }

        DesktopLayer::default()
    }
}

fn ensure_workerw_bottom(layer: DesktopLayer, host_hwnd: HWND) {
    if !layer.is_raised || layer.progman.0.is_null() {
        return;
    }
    unsafe {
        let workerw = if !layer.workerw.0.is_null() && IsWindow(layer.workerw).as_bool() {
            layer.workerw
        } else {
            FindWindowExW(layer.progman, HWND::default(), w!("WorkerW"), PCWSTR::null())
                .unwrap_or_default()
        };
        let def_view = if !layer.def_view.0.is_null() && IsWindow(layer.def_view).as_bool() {
            layer.def_view
        } else {
            FindWindowExW(
                layer.progman,
                HWND::default(),
                w!("SHELLDLL_DefView"),
                PCWSTR::null(),
            )
            .unwrap_or_default()
        };

        let next_after_def = if !def_view.0.is_null() {
            GetWindow(def_view, GW_HWNDNEXT).unwrap_or_default()
        } else {
            HWND::default()
        };
        let not_slot_one = !def_view.0.is_null() && next_after_def != host_hwnd;

        let mut seen_host = false;
        let mut workerw_above_host = false;
        let mut last = HWND::default();
        let mut cur = GetWindow(layer.progman, GW_CHILD).unwrap_or_default();
        while !cur.0.is_null() {
            last = cur;
            if cur == host_hwnd {
                seen_host = true;
            } else if cur == workerw && !seen_host {
                workerw_above_host = true;
            }
            cur = GetWindow(cur, GW_HWNDNEXT).unwrap_or_default();
        }
        if not_slot_one || workerw_above_host || (!workerw.0.is_null() && last != workerw) {
            if !def_view.0.is_null() {
                let _ = SetWindowPos(
                    host_hwnd,
                    def_view,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
            }
            if !workerw.0.is_null() {
                let _ = SetWindowPos(
                    workerw,
                    HWND_BOTTOM,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
            }
        }
    }
}

fn create_and_attach_host_window(args: &LaunchArgs) -> (HWND, DesktopLayer) {
    unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let cls_name = w!("LivelyDreamsWebHelperHost");
        let cls = WNDCLASSW {
            lpfnWndProc: Some(host_wnd_proc),
            hInstance: hinst.into(),
            hbrBackground: CreateSolidBrush(COLORREF(0x0012_0D0B)),
            lpszClassName: cls_name,
            ..Default::default()
        };
        let _ = RegisterClassW(&cls);

        let is_capture = args.capture_preview_dir.is_some();
        let ex_style = if is_capture {
            WINDOW_EX_STYLE(
                WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0 | WS_EX_TRANSPARENT.0 | WS_EX_LAYERED.0,
            )
        } else {
            WINDOW_EX_STYLE(WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0)
        };
        let hwnd = CreateWindowExW(
            ex_style,
            cls_name,
            PCWSTR::null(),
            WS_POPUP | WS_CLIPSIBLINGS | WS_CLIPCHILDREN,
            args.x,
            args.y,
            args.width,
            args.height,
            HWND::default(),
            None,
            hinst,
            None,
        )
        .expect("create web helper window");

        if is_capture {
            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 1, LWA_ALPHA);
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            (hwnd, DesktopLayer::default())
        } else if args.attach_desktop {
            let layer = attach_host_to_desktop(hwnd, args.x, args.y, args.width, args.height);
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            (hwnd, layer)
        } else {
            let parent = HWND(args.parent_hwnd as *mut _);
            let cur_style = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
            SetWindowLongPtrW(hwnd, GWL_STYLE, ((cur_style & !WS_POPUP.0) | WS_CHILD.0) as isize);
            let _ = SetParent(hwnd, parent);
            let _ = SetWindowPos(
                hwnd,
                HWND_TOP,
                0,
                0,
                args.width,
                args.height,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            (hwnd, DesktopLayer::default())
        }
    }
}

fn init_webview2(host_hwnd: HWND, args: &LaunchArgs) -> Result<(), String> {
    let _ = std::fs::create_dir_all(&args.data_dir);
    let data_dir_w = HSTRING::from(args.data_dir.display().to_string());
    let dir_str = args.dir.display().to_string();
    let entry = args.entry.clone();
    let width = args.width;
    let height = args.height;
    let fps = args.fps;
    let speed = args.speed;
    let dim = args.dim;
    let volume = args.volume;
    let desktop_mode = args.attach_desktop || args.capture_preview_dir.is_some();
    let css_filter = args.css_filter.clone();
    let props_json = args.props_json.clone();

    let env_handler = CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(
        move |res, env_opt| {
            let Ok(()) = res else {
                unsafe { PostQuitMessage(1) };
                return Ok(());
            };
            let Some(env): Option<ICoreWebView2Environment> = env_opt else {
                unsafe { PostQuitMessage(1) };
                return Ok(());
            };

            let dir_str = dir_str.clone();
            let entry = entry.clone();
            let css_filter = css_filter.clone();
            let props_json = props_json.clone();
            let ctrl_handler = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(
                move |ctrl_res, ctrl_opt| {
                    let Ok(()) = ctrl_res else {
                        unsafe { PostQuitMessage(1) };
                        return Ok(());
                    };
                    let Some(ctrl) = ctrl_opt else {
                        unsafe { PostQuitMessage(1) };
                        return Ok(());
                    };

                    unsafe {
                        if let Ok(ctrl2) = ctrl.cast::<ICoreWebView2Controller2>() {
                            let _ = ctrl2.SetDefaultBackgroundColor(COREWEBVIEW2_COLOR {
                                A: 255,
                                R: 11,
                                G: 13,
                                B: 18,
                            });
                        }
                        let _ = ctrl.SetBounds(RECT {
                            left: 0,
                            top: 0,
                            right: width,
                            bottom: height,
                        });
                        let _ = ctrl.SetIsVisible(true);

                        if let Ok(wv) = ctrl.CoreWebView2() {
                            if let Ok(settings) = wv.Settings() {
                                let _ = settings.SetAreDefaultContextMenusEnabled(false);
                                let _ = settings.SetAreDevToolsEnabled(false);
                                let _ = settings.SetIsStatusBarEnabled(false);
                                let _ = settings.SetIsZoomControlEnabled(false);
                                let _ = settings.SetIsBuiltInErrorPageEnabled(false);
                            }

                            let mut token = EventRegistrationToken::default();
                            let _ = wv.add_NewWindowRequested(
                                &NewWindowRequestedEventHandler::create(Box::new(
                                    |_, req_opt| {
                                        if let Some(req) = req_opt {
                                            let _ = req.SetHandled(true);
                                        }
                                        Ok(())
                                    },
                                )),
                                &mut token,
                            );

                            let mut nav_token = EventRegistrationToken::default();
                            let _ = wv.add_NavigationCompleted(
                                &NavigationCompletedEventHandler::create(Box::new(
                                    |wv_opt, _| {
                                        if let Some(wv) = wv_opt {
                                            STATE.with(|s| {
                                                if let Some(st) = s.borrow_mut().as_mut() {
                                                    let js = build_push_state_js(
                                                        st.dim,
                                                        st.volume,
                                                        st.fps,
                                                        st.speed,
                                                        &st.css_filter,
                                                        &st.props_json,
                                                    );
                                                    let _ = wv.ExecuteScript(
                                                        &HSTRING::from(js),
                                                        None,
                                                    );
                                                    if st.capture_dir.is_some()
                                                        && !st.capture_started
                                                    {
                                                        st.capture_started = true;
                                                        let _ = SetTimer(
                                                            st.host_hwnd,
                                                            TIMER_CAPTURE_WARMUP,
                                                            1600,
                                                            None,
                                                        );
                                                    }
                                                }
                                            });
                                        }
                                        Ok(())
                                    },
                                )),
                                &mut nav_token,
                            );

                            let mut msg_token = EventRegistrationToken::default();
                            let _ = wv.add_WebMessageReceived(
                                &WebMessageReceivedEventHandler::create(Box::new(
                                    |_, args_opt| {
                                        if let Some(args) = args_opt {
                                            let mut pw = windows::core::PWSTR::null();
                                            if args.TryGetWebMessageAsString(&mut pw).is_ok()
                                                && !pw.0.is_null()
                                            {
                                                let s = pw.to_string().unwrap_or_default();
                                                windows::Win32::System::Com::CoTaskMemFree(Some(
                                                    pw.0 as *const _,
                                                ));
                                                if s == "__ld_audio_needed:1" {
                                                    STATE.with(|st_cell| {
                                                        if let Some(st) =
                                                            st_cell.borrow_mut().as_mut()
                                                        {
                                                            st.wallpaper_wants_audio = true;
                                                            sync_audio_bridge(st);
                                                        }
                                                    });
                                                }
                                            }
                                        }
                                        Ok(())
                                    },
                                )),
                                &mut msg_token,
                            );

                            if let Ok(wv8) = wv.cast::<ICoreWebView2_8>() {
                                let _ = wv8.SetIsMuted(volume == 0);
                            }

                            let script = overlay_and_lively_bridge_js(
                                dim,
                                volume,
                                fps,
                                speed,
                                desktop_mode,
                                &css_filter,
                                &props_json,
                            );
                            let _ = wv.AddScriptToExecuteOnDocumentCreated(
                                &HSTRING::from(script),
                                None,
                            );

                            if let Ok(wv3) = wv.cast::<ICoreWebView2_3>() {
                                let clean_dir = dir_str.strip_prefix(r"\\?\").unwrap_or(&dir_str);
                                let _ = wv3.SetVirtualHostNameToFolderMapping(
                                    w!("wallpaper.local"),
                                    &HSTRING::from(clean_dir),
                                    COREWEBVIEW2_HOST_RESOURCE_ACCESS_KIND_ALLOW,
                                );
                            }

                            let url =
                                format!("https://wallpaper.local/{}", entry.trim_start_matches('/'));
                            let _ = wv.Navigate(&HSTRING::from(url));

                            STATE.with(|s| {
                                if let Some(st) = s.borrow_mut().as_mut() {
                                    st.controller = Some(ctrl);
                                    st.webview = Some(wv);
                                    if st.attach_desktop {
                                        ensure_workerw_bottom(st.desktop, st.host_hwnd);
                                    }
                                }
                            });
                        }
                    }
                    Ok(())
                },
            ));

            unsafe {
                let _ = env.CreateCoreWebView2Controller(host_hwnd, &ctrl_handler);
            }
            Ok(())
        },
    ));

    let no_opts: Option<&ICoreWebView2EnvironmentOptions> = None;
    unsafe {
        CreateCoreWebView2EnvironmentWithOptions(
            PCWSTR::null(),
            &data_dir_w,
            no_opts,
            &env_handler,
        )
        .map_err(|e| format!("WebView2 init failed: {e}"))
    }
}

fn sanitize_json_literal(json: &str) -> &str {
    let trimmed = json.trim();
    if trimmed.starts_with('{') && trimmed.ends_with('}') {
        trimmed
    } else {
        "{}"
    }
}

fn sync_audio_bridge(st: &mut HelperState) {
    let want = st.audio_reactive && st.wallpaper_wants_audio && !st.suspended;
    if want && st.audio_bridge.is_none() {
        st.audio_bridge = AudioLoopbackBridge::start(
            st.host_hwnd,
            st.latest_audio.clone(),
            WM_AUDIO_FRAME,
        );
    } else if !want && st.audio_bridge.is_some() {
        st.audio_bridge = None;
    }
}

fn dispatch_audio_frame() {
    STATE.with(|s| {
        let borrow = s.borrow();
        let Some(st) = borrow.as_ref() else { return };
        if st.suspended || !st.audio_reactive || !st.wallpaper_wants_audio {
            return;
        }
        let Some(wv) = &st.webview else { return };
        let bands = match st.latest_audio.lock() {
            Ok(g) => *g,
            Err(_) => return,
        };
        let mut js = String::with_capacity(960);
        js.push_str("window.__ldDispatchAudio && window.__ldDispatchAudio([");
        for (i, v) in bands.iter().enumerate() {
            if i > 0 {
                js.push(',');
            }
            use std::fmt::Write;
            let _ = write!(&mut js, "{:.3}", v.clamp(0.0, 1.0));
        }
        js.push_str("]);");
        unsafe {
            let _ = wv.ExecuteScript(&HSTRING::from(js), None);
        }
    });
}

fn build_push_state_js(
    dim_percent: u8,
    volume_percent: u8,
    target_fps: u32,
    speed: f32,
    css_filter: &str,
    props_json: &str,
) -> String {
    let alpha = (dim_percent.min(80) as f32) / 100.0;
    let vol = (volume_percent.min(100) as f32) / 100.0;
    let spd = speed.clamp(0.25, 8.0);
    let esc_filter = css_filter.replace('\\', "\\\\").replace('\'', "\\'");
    let safe_props = sanitize_json_literal(props_json);
    format!(
        "window.__ldSetFps && window.__ldSetFps({target_fps});\
         window.__ldSetSpeed && window.__ldSetSpeed({spd:.2});\
         window.__ldSetVolume && window.__ldSetVolume({vol:.3});\
         window.__studioSetDim && window.__studioSetDim({alpha:.3});\
         window.__studioSetFilter && window.__studioSetFilter('{esc_filter}');\
         window.__ldApplyProps && window.__ldApplyProps({safe_props});"
    )
}

fn overlay_and_lively_bridge_js(
    dim_percent: u8,
    volume_percent: u8,
    target_fps: u32,
    speed: f32,
    desktop_mode: bool,
    css_filter: &str,
    props_json: &str,
) -> String {
    let alpha = (dim_percent.min(80) as f32) / 100.0;
    let vol = (volume_percent.min(100) as f32) / 100.0;
    let spd = speed.clamp(0.25, 8.0);
    let esc_filter = css_filter.replace('\\', "\\\\").replace('\'', "\\'");
    let safe_props = sanitize_json_literal(props_json);
    let desktop_flag = if desktop_mode { "true" } else { "false" };
    format!(
        r#"(function(){{
  var pendingProps = {safe_props};
  var targetFps = {target_fps};
  var timeScale = {spd:.2};
  var masterVol = {vol:.3};
  var isPaused = false;
  var desktopMode = {desktop_flag};

  function applyMediaVolume(el){{
    try{{
      if(!el) return;
      el.volume = Math.max(0, Math.min(1, masterVol));
      el.muted = masterVol <= 0.001;
      if(el.tagName === 'VIDEO'){{
        el.playbackRate = Math.max(0.25, Math.min(8.0, timeScale));
      }}
    }}catch(_e){{}}
  }}
  function applyAllVolume(){{
    try{{
      var els = document.querySelectorAll('video, audio');
      for(var i = 0; i < els.length; i++){{ applyMediaVolume(els[i]); }}
      if(window.__ldAudioCtxs){{
        for(var j = 0; j < window.__ldAudioCtxs.length; j++){{
          var g = window.__ldAudioCtxs[j].__ldMasterGain;
          if(g && g.gain){{ g.gain.value = masterVol; }}
        }}
      }}
    }}catch(_e){{}}
  }}
  window.__ldSetVolume = function(v){{
    var n = Number(v);
    if(!Number.isFinite(n)) return;
    masterVol = Math.max(0, Math.min(1, n));
    applyAllVolume();
  }};
  window.addEventListener('play', function(ev){{
    if(ev && ev.target && (ev.target.tagName === 'VIDEO' || ev.target.tagName === 'AUDIO')){{
      applyMediaVolume(ev.target);
    }}
  }}, true);
  try{{
    if(window.AudioNode && AudioNode.prototype && !AudioNode.prototype.__ldHooked){{
      window.__ldAudioCtxs = [];
      var origConnect = AudioNode.prototype.connect;
      AudioNode.prototype.connect = function(dest){{
        try{{
          if(dest && dest.context && dest === dest.context.destination && this !== dest.context.__ldMasterGain){{
            var ctx = dest.context;
            if(!ctx.__ldMasterGain && ctx.createGain){{
              var g = ctx.createGain();
              g.gain.value = masterVol;
              origConnect.call(g, ctx.destination);
              ctx.__ldMasterGain = g;
              window.__ldAudioCtxs.push(ctx);
            }}
            if(ctx.__ldMasterGain){{
              var args = Array.prototype.slice.call(arguments);
              args[0] = ctx.__ldMasterGain;
              return origConnect.apply(this, args);
            }}
          }}
        }}catch(_e){{}}
        return origConnect.apply(this, arguments);
      }};
      AudioNode.prototype.__ldHooked = true;
    }}
  }}catch(_e){{}}

  // 1. Cap devicePixelRatio to 1.0 & prefer low-power WebGL without heavy MSAA on desktop wallpapers
  //    so 125%-150% DPI & 4x MSAA don't spike GPU usage!
  if(desktopMode){{
    try{{
      Object.defineProperty(window, 'devicePixelRatio', {{
        get: function(){{ return 1; }},
        configurable: true
      }});
    }}catch(_e){{}}
    try{{
      var origGetContext = HTMLCanvasElement.prototype.getContext;
      HTMLCanvasElement.prototype.getContext = function(type, attrs){{
        if(type === 'webgl' || type === 'webgl2' || type === 'experimental-webgl'){{
          var merged = Object.assign({{}}, attrs || {{}}, {{
            powerPreference: 'low-power',
            antialias: false
          }});
          return origGetContext.call(this, type, merged);
        }}
        return origGetContext.call(this, type, attrs);
      }};
    }}catch(_e){{}}
  }}

  // 2. Time-Scale Shim (0.25x..8.0x) on performance.now & rAF timestamps — leaves Date() untouched for clocks!
  var nativePerfNow = performance.now.bind(performance);
  var scaledPerfAccum = nativePerfNow();
  var lastRealPerf = scaledPerfAccum;
  var scaledRafAccum = 0;
  var lastRealRaf = null;
  try{{
    performance.now = function(){{
      var r = nativePerfNow();
      scaledPerfAccum += (r - lastRealPerf) * timeScale;
      lastRealPerf = r;
      return scaledPerfAccum;
    }};
  }}catch(_e){{}}

  window.__ldSetSpeed = function(s){{
    var n = Number(s);
    if(!Number.isFinite(n)) return;
    // Flush accumulated real time at old speed before switching!
    var r = nativePerfNow();
    scaledPerfAccum += (r - lastRealPerf) * timeScale;
    lastRealPerf = r;
    timeScale = Math.max(0.25, Math.min(8.0, n));
    try{{
      var vids = document.querySelectorAll('video');
      for(var i = 0; i < vids.length; i++){{ vids[i].playbackRate = timeScale; }}
    }}catch(_e){{}}
  }};

  // 3. Precision requestAnimationFrame FPS Governor + In-Place Frame Freeze (0% GPU when paused,
  //    and caps 120Hz/144Hz monitors to targetFps e.g. 30 FPS — cutting WebGL GPU by 4x!)
  var nativeRAF = window.requestAnimationFrame.bind(window);
  var nativeCAF = window.cancelAnimationFrame.bind(window);
  var rafQueue = [];
  var rafIdSeq = 1;
  var rafTimer = null;
  var lastFrameMs = 0;

  function flushQueue(){{
    rafTimer = null;
    if(isPaused) return;
    var batch = rafQueue;
    rafQueue = [];
    if(batch.length === 0) return;
    nativeRAF(function(ts){{
      lastFrameMs = nativePerfNow();
      if(lastRealRaf === null){{ lastRealRaf = ts; scaledRafAccum = ts; }}
      else {{ scaledRafAccum += (ts - lastRealRaf) * timeScale; lastRealRaf = ts; }}
      for(var i = 0; i < batch.length; i++){{
        var item = batch[i];
        if(!item.cancelled){{
          try{{ item.cb(scaledRafAccum); }}catch(_e){{}}
        }}
      }}
    }});
  }}

  function scheduleFlush(){{
    if(isPaused || rafTimer !== null || rafQueue.length === 0) return;
    if(targetFps <= 0 || targetFps >= 95){{
      rafTimer = 1;
      flushQueue();
      return;
    }}
    var budget = Math.max(8, Math.floor(1000 / targetFps));
    var now = nativePerfNow();
    var wait = Math.max(0, budget - (now - lastFrameMs));
    if(wait <= 1){{
      rafTimer = 1;
      flushQueue();
    }} else {{
      rafTimer = setTimeout(flushQueue, wait);
    }}
  }}

  window.requestAnimationFrame = function(cb){{
    var id = rafIdSeq++;
    rafQueue.push({{ id: id, cb: cb, cancelled: false }});
    scheduleFlush();
    return id;
  }};
  window.cancelAnimationFrame = function(id){{
    for(var i = 0; i < rafQueue.length; i++){{
      if(rafQueue[i].id === id){{ rafQueue[i].cancelled = true; }}
    }}
    try{{ nativeCAF(id); }}catch(_e){{}}
  }};

  window.__ldSetFps = function(f){{
    var n = Number(f);
    if(n >= 10 && n <= 60) targetFps = n;
  }};

  window.__ldSetPaused = function(p){{
    isPaused = !!p;
    try{{
      if(document.documentElement){{
        if(isPaused){{ document.documentElement.classList.add('__ld_paused'); }}
        else {{ document.documentElement.classList.remove('__ld_paused'); }}
      }}
      var media = document.querySelectorAll('video, audio');
      for(var i = 0; i < media.length; i++){{
        if(isPaused){{ media[i].pause(); }} else {{ media[i].play().catch(function(){{}}); }}
      }}
      if(typeof window.livelyWallpaperPlaybackChanged === 'function'){{
        try{{ window.livelyWallpaperPlaybackChanged(JSON.stringify({{ IsPaused: isPaused }})); }}catch(_e){{}}
      }}
    }}catch(_e){{}}
    if(!isPaused && rafQueue.length > 0){{
      lastFrameMs = 0;
      scheduleFlush();
    }}
  }};

  function injectDesktopCss(){{
    if(!desktopMode || document.getElementById('__ld_desktop_css')) return;
    var st = document.createElement('style');
    st.id = '__ld_desktop_css';
    st.textContent = '#gear,#hint,#cp-gear,#cp-panel,.wp-settings,.yf-fab,.yf-gear,.yf-panel,.bk-gear,.bk-panel,.bk-hint,.dg,.dg.ac,#info.info-modal,#cover-info,#container-controls,#container-stats,.mobile,.instruction,.footer,#panel:not(.open),#settings-btn,#settings-toggle,.settings-btn,.settings-toggle,.settings-fab,[id*="settings-fab"],[class*="settings-fab"],[data-ld-hide-desktop]{{display:none!important;visibility:hidden!important;pointer-events:none!important;opacity:0!important;}} *::-webkit-scrollbar{{display:none!important;width:0!important;height:0!important;}} html,body{{overflow:hidden!important;margin:0!important;}} html.__ld_paused *,html.__ld_paused *::before,html.__ld_paused *::after{{animation-play-state:paused!important;transition:none!important;}}';
    (document.head || document.documentElement).appendChild(st);
  }}
  // 4. Real 64-band stereo WASAPI Loopback audio listener bridge (zero-cost unless registered!)
  window.__ldAudioCbs = window.__ldAudioCbs || [];
  var __ldAudioNotified = false;
  function notifyAudioNeeded(){{
    if(__ldAudioNotified) return;
    __ldAudioNotified = true;
    try{{
      if(window.chrome && window.chrome.webview && typeof window.chrome.webview.postMessage === 'function'){{
        window.chrome.webview.postMessage('__ld_audio_needed:1');
      }}
    }}catch(_e){{}}
  }}
  function probeLivelyAudioListener(){{
    if(typeof window.livelyAudioListener === 'function'
      || typeof window.SucroseAudioData === 'function'
      || window.__ldAudioCbs.length > 0){{
      notifyAudioNeeded();
    }}
  }}
  window.wallpaperRegisterAudioListener = function(cb){{
    if(typeof cb === 'function'){{
      window.__ldAudioCbs.push(cb);
      notifyAudioNeeded();
    }}
  }};
  window.dh = window.dh || {{}};
  window.dh.onAudio = function(cb){{
    window.wallpaperRegisterAudioListener(cb);
  }};
  window.__ldDispatchAudio = function(arr){{
    if(isPaused || !arr) return;
    if(typeof window.livelyAudioListener === 'function'){{
      try{{ window.livelyAudioListener(arr); }}catch(_e){{}}
    }}
    if(typeof window.SucroseAudioData === 'function'){{
      try{{ window.SucroseAudioData(arr); }}catch(_e){{}}
    }}
    for(var i = 0; i < window.__ldAudioCbs.length; i++){{
      try{{ window.__ldAudioCbs[i](arr); }}catch(_e){{}}
    }}
  }};
  function hexToWeRgb(v){{
    if(typeof v === 'string' && /^#[0-9a-fA-F]{{6}}$/.test(v)){{
      var r = (parseInt(v.slice(1,3),16)/255).toFixed(4);
      var g = (parseInt(v.slice(3,5),16)/255).toFixed(4);
      var b = (parseInt(v.slice(5,7),16)/255).toFixed(4);
      return r + ' ' + g + ' ' + b;
    }}
    return v;
  }}

  function applyDim(a){{
    var el = document.getElementById('__studio_dim_overlay');
    if(!el && (document.body || document.documentElement)){{
      el = document.createElement('div');
      el.id = '__studio_dim_overlay';
      el.style.cssText = 'position:fixed;inset:0;pointer-events:none;z-index:2147483647;background:#000;transition:opacity 180ms ease;';
      (document.body || document.documentElement).appendChild(el);
    }}
    if(el){{ el.style.opacity = String(a); }}
  }}
  function applyFilter(f){{
    if(document.documentElement){{
      document.documentElement.style.filter = (f && f !== 'none') ? f : '';
    }}
  }}
  function dispatchPropsNow(){{
    var keys = Object.keys(pendingProps);
    if(keys.length === 0) return;
    if(typeof window.livelyPropertyListener === 'function'){{
      for(var i = 0; i < keys.length; i++){{
        try{{ window.livelyPropertyListener(keys[i], pendingProps[keys[i]]); }}catch(_e){{}}
      }}
    }} else if(typeof window.SucrosePropertyListener === 'function'){{
      for(var s = 0; s < keys.length; s++){{
        try{{ window.SucrosePropertyListener(keys[s], pendingProps[keys[s]]); }}catch(_e){{}}
      }}
    }} else if(window.wallpaperPropertyListener && typeof window.wallpaperPropertyListener.applyUserProperties === 'function'){{
      var weObj = {{}};
      for(var j = 0; j < keys.length; j++){{
        var k = keys[j];
        var v = pendingProps[k];
        if(typeof v === 'number' && Number.isInteger(v)){{
          try{{
            var btns = document.querySelectorAll('button[data-k="' + k + '"][data-v]');
            if(btns && btns[v]){{
              var rawAttr = btns[v].getAttribute('data-v');
              v = (/^-?\d+(\.\d+)?$/.test(rawAttr)) ? Number(rawAttr) : rawAttr;
            }}
          }}catch(_e){{}}
        }} else if(typeof v === 'string' && /^-?\d+(\.\d+)?$/.test(v) && k === 'fps'){{
          v = Number(v);
        }}
        weObj[k] = {{ value: hexToWeRgb(v) }};
      }}
      try{{ window.wallpaperPropertyListener.applyUserProperties(weObj); }}catch(_e){{}}
    }}
  }}
  function applyProps(obj){{
    if(!obj || typeof obj !== 'object') return;
    pendingProps = Object.assign({{}}, pendingProps, obj);
    dispatchPropsNow();
  }}
  function triggerButton(key){{
    if(!key) return;
    if(typeof window.livelyPropertyListener === 'function'){{
      try{{ window.livelyPropertyListener(key, true); }}catch(_e){{}}
    }}
    if(typeof window.SucrosePropertyListener === 'function'){{
      try{{ window.SucrosePropertyListener(key, true); }}catch(_e){{}}
    }}
  }}
  function forwardMouse(x, y, btnState){{
    try{{
      var target = document.elementFromPoint(x, y) || document.querySelector('canvas') || document.body || window;
      var opts = {{ clientX: x, clientY: y, pageX: x, pageY: y, screenX: x, screenY: y, bubbles: true, cancelable: true, view: window }};
      if(btnState === 1){{
        target.dispatchEvent(new PointerEvent('pointerdown', Object.assign({{ pointerId: 1, pointerType: 'mouse', button: 0, buttons: 1 }}, opts)));
        target.dispatchEvent(new MouseEvent('mousedown', Object.assign({{ button: 0, buttons: 1 }}, opts)));
      }} else if(btnState === 2){{
        target.dispatchEvent(new PointerEvent('pointerup', Object.assign({{ pointerId: 1, pointerType: 'mouse', button: 0, buttons: 0 }}, opts)));
        target.dispatchEvent(new MouseEvent('mouseup', Object.assign({{ button: 0, buttons: 0 }}, opts)));
        target.dispatchEvent(new MouseEvent('click', Object.assign({{ button: 0, buttons: 0 }}, opts)));
      }} else {{
        target.dispatchEvent(new PointerEvent('pointermove', Object.assign({{ pointerId: 1, pointerType: 'mouse' }}, opts)));
        target.dispatchEvent(new MouseEvent('mousemove', opts));
      }}
    }}catch(_e){{}}
  }}
  window.__studioSetDim = applyDim;
  window.__studioSetFilter = applyFilter;
  window.__ldApplyProps = applyProps;
  window.__ldTriggerBtn = triggerButton;
  window.__ldForwardMouse = forwardMouse;
  function init(){{
    injectDesktopCss();
    applyDim({alpha:.3});
    applyFilter('{esc_filter}');
    applyAllVolume();
    dispatchPropsNow();
    probeLivelyAudioListener();
    setTimeout(applyAllVolume, 300);
    setTimeout(probeLivelyAudioListener, 500);
    setTimeout(probeLivelyAudioListener, 1500);
    setTimeout(dispatchPropsNow, 150);
    setTimeout(dispatchPropsNow, 480);
    setTimeout(dispatchPropsNow, 1100);
    setTimeout(dispatchPropsNow, 2200);
  }}
  if(document.readyState === 'loading'){{
    document.addEventListener('DOMContentLoaded', init);
  }} else {{
    init();
  }}
  window.addEventListener('load', function(){{
    injectDesktopCss();
    dispatchPropsNow();
    setTimeout(dispatchPropsNow, 400);
  }});
}})();"#
    )
}

fn forward_desktop_mouse_tick() {
    STATE.with(|s| {
        let mut borrow = s.borrow_mut();
        let Some(st) = borrow.as_mut() else {
            return;
        };
        if !st.attach_desktop || !st.mouse_input || st.suspended {
            return;
        }
        let Some(wv) = st.webview.clone() else {
            return;
        };

        unsafe {
            let mut pt = POINT::default();
            if GetCursorPos(&mut pt).is_err() {
                return;
            }
            let lbtn_down = (GetAsyncKeyState(VK_LBUTTON.0 as i32) as u16 & 0x8000) != 0;
            let moved = (pt.x, pt.y) != st.last_cursor;
            let btn_changed = lbtn_down != st.last_lbtn_down;
            if !moved && !btn_changed {
                return;
            }
            let btn_state = if btn_changed {
                if lbtn_down { 1 } else { 2 }
            } else {
                0
            };
            st.last_cursor = (pt.x, pt.y);
            st.last_lbtn_down = lbtn_down;

            let under = WindowFromPoint(pt);
            if under.0.is_null() {
                return;
            }
            let is_desktop = under == st.host_hwnd
                || IsChild(st.host_hwnd, under).as_bool()
                || is_desktop_window_class(under);
            if !is_desktop {
                return;
            }

            let mut client = pt;
            let _ = ScreenToClient(st.host_hwnd, &mut client);
            if client.x < 0 || client.y < 0 || client.x > st.width || client.y > st.height {
                return;
            }
            let js = format!(
                "window.__ldForwardMouse && window.__ldForwardMouse({},{},{});",
                client.x, client.y, btn_state
            );
            let _ = wv.ExecuteScript(&HSTRING::from(js), None);
        }
    });
}

unsafe fn is_desktop_window_class(hwnd: HWND) -> bool {
    let mut buf = [0u16; 64];
    let len = GetClassNameW(hwnd, &mut buf) as usize;
    if len == 0 {
        return false;
    }
    let name = String::from_utf16_lossy(&buf[..len]);
    matches!(
        name.as_str(),
        "SysListView32" | "SHELLDLL_DefView" | "Progman" | "WorkerW"
    )
}

fn handle_control_queue() {
    let cmds: Vec<ControlCmd> = STATE.with(|s| {
        let mut out = Vec::new();
        if let Some(st) = s.borrow_mut().as_mut() {
            while let Ok(c) = st.rx.try_recv() {
                out.push(c);
            }
        }
        out
    });

    for cmd in cmds {
        match cmd {
            ControlCmd::Quit => {
                unsafe { PostQuitMessage(0) };
                return;
            }
            ControlCmd::Pause => {
                // Freeze JS rAF/CSS/media immediately, then invoke real WebView2 TrySuspend()
                // after 150ms so Chromium releases GPU/CPU cleanly to 0.0% while retaining the frozen frame!
                STATE.with(|s| {
                    if let Some(st) = s.borrow_mut().as_mut() {
                        if !st.suspended {
                            st.suspended = true;
                            sync_audio_bridge(st);
                            unsafe {
                                let _ = KillTimer(st.host_hwnd, TIMER_MOUSE);
                                if let Some(wv) = &st.webview {
                                    let _ = wv.ExecuteScript(
                                        &HSTRING::from("window.__ldSetPaused && window.__ldSetPaused(true);"),
                                        None,
                                    );
                                }
                                let _ = SetTimer(st.host_hwnd, TIMER_SUSPEND_DEFER, 150, None);
                            }
                        }
                    }
                });
            }
            ControlCmd::Resume => {
                STATE.with(|s| {
                    if let Some(st) = s.borrow_mut().as_mut() {
                        if st.suspended {
                            st.suspended = false;
                            sync_audio_bridge(st);
                            unsafe {
                                let _ = KillTimer(st.host_hwnd, TIMER_SUSPEND_DEFER);
                                if let Some(wv) = &st.webview {
                                    if let Ok(wv3) = wv.cast::<ICoreWebView2_3>() {
                                        let _ = wv3.Resume();
                                    }
                                    let _ = wv.ExecuteScript(
                                        &HSTRING::from("window.__ldSetPaused && window.__ldSetPaused(false);"),
                                        None,
                                    );
                                }
                                let _ = ShowWindow(st.host_hwnd, SW_SHOWNOACTIVATE);
                                if st.attach_desktop {
                                    ensure_workerw_bottom(st.desktop, st.host_hwnd);
                                    if st.mouse_input {
                                        let _ = SetTimer(st.host_hwnd, TIMER_MOUSE, 50, None);
                                    }
                                }
                                if let Some(ctrl) = &st.controller {
                                    let _ = ctrl.SetIsVisible(true);
                                    let _ = ctrl.SetBounds(RECT {
                                        left: 0,
                                        top: 0,
                                        right: st.width,
                                        bottom: st.height,
                                    });
                                }
                            }
                        }
                    }
                });
            }
            ControlCmd::Fps(f) => {
                STATE.with(|s| {
                    if let Some(st) = s.borrow_mut().as_mut() {
                        st.fps = f;
                        if let Some(wv) = &st.webview {
                            let js = format!("window.__ldSetFps && window.__ldSetFps({f});");
                            unsafe {
                                let _ = wv.ExecuteScript(&HSTRING::from(js), None);
                            }
                        }
                    }
                });
            }
            ControlCmd::Speed(sp) => {
                STATE.with(|s| {
                    if let Some(st) = s.borrow_mut().as_mut() {
                        st.speed = sp.clamp(0.25, 8.0);
                        let val = st.speed;
                        if let Some(wv) = &st.webview {
                            let js = format!("window.__ldSetSpeed && window.__ldSetSpeed({val:.2});");
                            unsafe {
                                let _ = wv.ExecuteScript(&HSTRING::from(js), None);
                            }
                        }
                    }
                });
            }
            ControlCmd::AudioReactive(on) => {
                STATE.with(|s| {
                    if let Some(st) = s.borrow_mut().as_mut() {
                        st.audio_reactive = on;
                        sync_audio_bridge(st);
                    }
                });
            }
            ControlCmd::Trigger(key) => {
                STATE.with(|s| {
                    if let Some(st) = s.borrow_mut().as_mut() {
                        if let Some(wv) = &st.webview {
                            let esc = key.replace('\\', "\\\\").replace('\'', "\\'");
                            let js = format!("window.__ldTriggerBtn && window.__ldTriggerBtn('{esc}');");
                            unsafe {
                                let _ = wv.ExecuteScript(&HSTRING::from(js), None);
                            }
                        }
                    }
                });
            }
            ControlCmd::Resize(w, h) => {
                STATE.with(|s| {
                    if let Some(st) = s.borrow_mut().as_mut() {
                        st.width = w;
                        st.height = h;
                        unsafe {
                            let _ = SetWindowPos(
                                st.host_hwnd,
                                HWND::default(),
                                0,
                                0,
                                w,
                                h,
                                SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOZORDER,
                            );
                            if let Some(ctrl) = &st.controller {
                                let _ = ctrl.SetBounds(RECT {
                                    left: 0,
                                    top: 0,
                                    right: w,
                                    bottom: h,
                                });
                            }
                        }
                    }
                });
            }
            ControlCmd::Move(x, y, w, h) => {
                STATE.with(|s| {
                    if let Some(st) = s.borrow_mut().as_mut() {
                        st.x = x;
                        st.y = y;
                        st.width = w;
                        st.height = h;
                        unsafe {
                            let _ = SetWindowPos(
                                st.host_hwnd,
                                HWND::default(),
                                x,
                                y,
                                w,
                                h,
                                SWP_NOACTIVATE | SWP_NOZORDER,
                            );
                            if let Some(ctrl) = &st.controller {
                                let _ = ctrl.SetBounds(RECT {
                                    left: 0,
                                    top: 0,
                                    right: w,
                                    bottom: h,
                                });
                            }
                        }
                    }
                });
            }
            ControlCmd::Dim(d) => {
                STATE.with(|s| {
                    if let Some(st) = s.borrow_mut().as_mut() {
                        st.dim = d;
                        if let Some(wv) = &st.webview {
                            let alpha = (d as f32) / 100.0;
                            let js = format!(
                                "window.__studioSetDim && window.__studioSetDim({alpha:.3});"
                            );
                            unsafe {
                                let _ = wv.ExecuteScript(&HSTRING::from(js), None);
                            }
                        }
                    }
                });
            }
            ControlCmd::Mute(m) => {
                STATE.with(|s| {
                    if let Some(st) = s.borrow_mut().as_mut() {
                        st.volume = if m { 0 } else { if st.volume == 0 { 100 } else { st.volume } };
                        let vol = st.volume;
                        if let Some(wv) = &st.webview {
                            unsafe {
                                if let Ok(wv8) = wv.cast::<ICoreWebView2_8>() {
                                    let _ = wv8.SetIsMuted(vol == 0);
                                }
                                let js = format!(
                                    "window.__ldSetVolume && window.__ldSetVolume({:.3});",
                                    vol as f32 / 100.0
                                );
                                let _ = wv.ExecuteScript(&HSTRING::from(js), None);
                            }
                        }
                    }
                });
            }
            ControlCmd::Volume(v) => {
                STATE.with(|s| {
                    if let Some(st) = s.borrow_mut().as_mut() {
                        st.volume = v.min(100);
                        let vol = st.volume;
                        if let Some(wv) = &st.webview {
                            unsafe {
                                if let Ok(wv8) = wv.cast::<ICoreWebView2_8>() {
                                    let _ = wv8.SetIsMuted(vol == 0);
                                }
                                let js = format!(
                                    "window.__ldSetVolume && window.__ldSetVolume({:.3});",
                                    vol as f32 / 100.0
                                );
                                let _ = wv.ExecuteScript(&HSTRING::from(js), None);
                            }
                        }
                    }
                });
            }
            ControlCmd::Mouse(on) => {
                STATE.with(|s| {
                    if let Some(st) = s.borrow_mut().as_mut() {
                        st.mouse_input = on;
                        unsafe {
                            if on && st.attach_desktop && !st.suspended {
                                let _ = SetTimer(st.host_hwnd, TIMER_MOUSE, 50, None);
                            } else {
                                let _ = KillTimer(st.host_hwnd, TIMER_MOUSE);
                            }
                        }
                    }
                });
            }
            ControlCmd::Filter(f) => {
                STATE.with(|s| {
                    if let Some(st) = s.borrow_mut().as_mut() {
                        st.css_filter = f.clone();
                        if let Some(wv) = &st.webview {
                            let esc = f.replace('\\', "\\\\").replace('\'', "\\'");
                            let js = format!(
                                "window.__studioSetFilter && window.__studioSetFilter('{esc}');"
                            );
                            unsafe {
                                let _ = wv.ExecuteScript(&HSTRING::from(js), None);
                            }
                        }
                    }
                });
            }
            ControlCmd::Props(json) => {
                STATE.with(|s| {
                    if let Some(st) = s.borrow_mut().as_mut() {
                        st.props_json = json.clone();
                        if let Some(wv) = &st.webview {
                            let safe = sanitize_json_literal(&json);
                            let js = format!("window.__ldApplyProps && window.__ldApplyProps({safe});");
                            unsafe {
                                let _ = wv.ExecuteScript(&HSTRING::from(js), None);
                            }
                        }
                    }
                });
            }
        }
    }
}

fn capture_preview_frame() {
    let (wv, out_dir, idx, target) = STATE.with(|s| {
        let mut b = s.borrow_mut();
        let Some(st) = b.as_mut() else {
            return (None, None, 0, 0);
        };
        if st.capture_in_flight || st.capture_count >= st.capture_target {
            return (None, None, st.capture_count, st.capture_target);
        }
        let Some(dir) = st.capture_dir.clone() else {
            return (None, None, 0, 0);
        };
        let Some(wv) = st.webview.clone() else {
            return (None, None, 0, 0);
        };
        st.capture_in_flight = true;
        (Some(wv), Some(dir), st.capture_count, st.capture_target)
    });
    let (Some(wv), Some(out_dir)) = (wv, out_dir) else {
        return;
    };
    unsafe {
        let Ok(stream) = CreateStreamOnHGlobal(HGLOBAL::default(), true) else {
            STATE.with(|s| {
                if let Some(st) = s.borrow_mut().as_mut() {
                    st.capture_in_flight = false;
                }
            });
            return;
        };
        let stream_for_cb = stream.clone();
        let out_file = out_dir.join(format!("frame_{idx:02}.png"));
        let handler = CapturePreviewCompletedHandler::create(Box::new(move |hr| {
            let mut wrote = false;
            if hr.is_ok() {
                let mut stat = STATSTG::default();
                if stream_for_cb.Stat(&mut stat, STATFLAG_NONAME).is_ok() && stat.cbSize > 0 {
                    if let Ok(hglobal) = GetHGlobalFromStream(&stream_for_cb) {
                        let ptr = GlobalLock(hglobal) as *const u8;
                        if !ptr.is_null() {
                            let len = stat.cbSize as usize;
                            let bytes = std::slice::from_raw_parts(ptr, len);
                            if std::fs::write(&out_file, bytes).is_ok() {
                                wrote = true;
                            }
                            let _ = GlobalUnlock(hglobal);
                        }
                    }
                }
            }
            let done = STATE.with(|s| {
                let mut b = s.borrow_mut();
                let Some(st) = b.as_mut() else { return true };
                st.capture_in_flight = false;
                if wrote {
                    st.capture_count += 1;
                }
                st.capture_count >= target
            });
            if done {
                PostQuitMessage(0);
            }
            Ok(())
        }));
        if wv
            .CapturePreview(COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG, &stream, &handler)
            .is_err()
        {
            STATE.with(|s| {
                if let Some(st) = s.borrow_mut().as_mut() {
                    st.capture_in_flight = false;
                }
            });
        }
    }
}

unsafe extern "system" fn host_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_CTRL_CMD => {
            handle_control_queue();
            LRESULT(0)
        }
        WM_AUDIO_FRAME => {
            dispatch_audio_frame();
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == TIMER_CAPTURE_WARMUP => {
            let _ = KillTimer(hwnd, TIMER_CAPTURE_WARMUP);
            let interval = STATE.with(|s| {
                s.borrow()
                    .as_ref()
                    .map(|st| st.capture_interval_ms)
                    .unwrap_or(180)
            });
            capture_preview_frame();
            let _ = SetTimer(hwnd, TIMER_CAPTURE_TICK, interval, None);
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == TIMER_CAPTURE_TICK => {
            capture_preview_frame();
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == TIMER_CAPTURE_TIMEOUT => {
            let _ = KillTimer(hwnd, TIMER_CAPTURE_TIMEOUT);
            let _ = KillTimer(hwnd, TIMER_CAPTURE_WARMUP);
            let _ = KillTimer(hwnd, TIMER_CAPTURE_TICK);
            PostQuitMessage(0);
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == TIMER_MOUSE => {
            forward_desktop_mouse_tick();
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == TIMER_SUSPEND_DEFER => {
            let _ = KillTimer(hwnd, TIMER_SUSPEND_DEFER);
            STATE.with(|s| {
                if let Some(st) = s.borrow().as_ref() {
                    if st.suspended {
                        if let Some(wv) = &st.webview {
                            if let Ok(wv3) = wv.cast::<ICoreWebView2_3>() {
                                let handler = TrySuspendCompletedHandler::create(Box::new(
                                    |_hr, _ok| Ok(()),
                                ));
                                let _ = wv3.TrySuspend(&handler);
                            }
                        }
                    }
                }
            });
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == TIMER_ZORDER => {
            STATE.with(|s| {
                if let Some(st) = s.borrow_mut().as_mut() {
                    if st.attach_desktop && !st.suspended {
                        let parent_ok = if st.desktop.is_raised {
                            !st.desktop.progman.0.is_null()
                                && IsWindow(st.desktop.progman).as_bool()
                                && GetParent(st.host_hwnd).unwrap_or_default() == st.desktop.progman
                        } else {
                            !st.desktop.workerw.0.is_null()
                                && IsWindow(st.desktop.workerw).as_bool()
                                && GetParent(st.host_hwnd).unwrap_or_default() == st.desktop.workerw
                        };
                        if !parent_ok {
                            st.desktop = attach_host_to_desktop(
                                st.host_hwnd,
                                st.x,
                                st.y,
                                st.width,
                                st.height,
                            );
                        } else {
                            ensure_workerw_bottom(st.desktop, st.host_hwnd);
                        }
                    }
                }
            });
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
