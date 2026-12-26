#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::cell::RefCell;
use std::ffi::c_void;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use studio_core::{APP_USER_MODEL_ID, APP_VERSION, AUTHOR_NAME, ISSUES_URL, WEBSITE_URL};
use studio_ipc::pipe::send_command;
use studio_ipc::EngineCommand;
use windows::core::{w, Interface, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_IGNORE, D2D1_COLOR_F, D2D1_GRADIENT_STOP, D2D1_PIXEL_FORMAT, D2D_POINT_2F,
    D2D_RECT_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Factory, ID2D1HwndRenderTarget, D2D1_DRAW_TEXT_OPTIONS_CLIP,
    D2D1_EXTEND_MODE_CLAMP, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_GAMMA_2_2,
    D2D1_HWND_RENDER_TARGET_PROPERTIES, D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES,
    D2D1_PRESENT_OPTIONS_NONE, D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_SOFTWARE,
    D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, DWRITE_FACTORY_TYPE_SHARED,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_BOLD,
    DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_FONT_WEIGHT_REGULAR, DWRITE_FONT_WEIGHT_SEMI_BOLD,
    DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_PARAGRAPH_ALIGNMENT_NEAR, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, IPersistFile, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteTreeW, RegDeleteValueW, RegOpenKeyExW, RegSetValueExW,
    HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, KEY_WRITE, REG_DWORD, REG_OPTION_NON_VOLATILE, REG_SZ,
};
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Shell::{IShellLinkW, SetCurrentProcessExplicitAppUserModelID, ShellLink};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect, GetMessageW,
    GetSystemMetrics, LoadImageW, PostQuitMessage, RegisterClassW, SendMessageW, ShowWindow,
    TranslateMessage, CS_HREDRAW, CS_VREDRAW, HICON, ICON_BIG, ICON_SMALL, IMAGE_ICON,
    LR_DEFAULTSIZE, LR_SHARED, MSG, SM_CXICON, SM_CXSCREEN, SM_CXSMICON, SM_CYICON, SM_CYSCREEN,
    SM_CYSMICON, SW_SHOW, WINDOW_EX_STYLE, WM_DESTROY, WM_LBUTTONDOWN, WM_PAINT, WM_SETICON,
    WNDCLASSW, WS_CAPTION, WS_MINIMIZEBOX, WS_OVERLAPPED, WS_SYSMENU,
};

const WIN_W: i32 = 540;
const WIN_H: i32 = 380;

const PAYLOAD_BINS: [&str; 3] = [
    "LivelyDreams.exe",
    "LivelyDreamsEngine.exe",
    "LivelyDreamsWebHelper.exe",
];

struct SetupState {
    install_dir: PathBuf,
    create_desktop_shortcut: bool,
    start_with_windows: bool,
    launch_after: bool,
    installed: bool,
    uninstalling: bool,
    status: String,
    d2d: ID2D1Factory,
    _dwrite: IDWriteFactory,
    rt: Option<ID2D1HwndRenderTarget>,
    fmt_title: IDWriteTextFormat,
    fmt_sub: IDWriteTextFormat,
    fmt_body: IDWriteTextFormat,
    fmt_small: IDWriteTextFormat,
    fmt_btn: IDWriteTextFormat,
}

thread_local! {
    static STATE: RefCell<Option<SetupState>> = const { RefCell::new(None) };
}

fn default_install_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Program Files"));
    base.join("Programs").join("LivelyDreams")
}

fn start_menu_shortcut_path() -> Option<PathBuf> {
    let appdata = std::env::var_os("APPDATA").map(PathBuf::from)?;
    Some(
        appdata
            .join("Microsoft")
            .join("Windows")
            .join("Start Menu")
            .join("Programs")
            .join("LivelyDreams.lnk"),
    )
}

fn desktop_shortcut_path() -> Option<PathBuf> {
    let profile = std::env::var_os("USERPROFILE").map(PathBuf::from)?;
    Some(profile.join("Desktop").join("LivelyDreams.lnk"))
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let silent = args.iter().any(|a| a.eq_ignore_ascii_case("--silent") || a == "/S");
    let exe_is_uninstaller = std::env::current_exe()
        .ok()
        .and_then(|p| p.file_stem().map(|s| s.to_string_lossy().eq_ignore_ascii_case("uninstall")))
        .unwrap_or(false);
    let uninstall = exe_is_uninstaller
        || args
            .iter()
            .any(|a| a.eq_ignore_ascii_case("--uninstall") || a == "/U");

    let custom_dir = args
        .iter()
        .position(|a| a == "--dir")
        .and_then(|i| args.get(i + 1))
        .map(PathBuf::from);
    let install_dir = custom_dir.unwrap_or_else(default_install_dir);

    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let aumid = to_wide(APP_USER_MODEL_ID);
        let _ = SetCurrentProcessExplicitAppUserModelID(PCWSTR(aumid.as_ptr()));
    }

    if uninstall && silent {
        let _ = perform_uninstall(&install_dir);
        unsafe { CoUninitialize() };
        return;
    }

    if silent {
        let desktop_sc = args.iter().any(|a| a == "--desktop-shortcut");
        let autostart = !args.iter().any(|a| a == "--no-autostart");
        match perform_install(&install_dir, desktop_sc, autostart) {
            Ok(_) => {
                unsafe { CoUninitialize() };
                return;
            }
            Err(e) => {
                eprintln!("LivelyDreamsSetup silent install failed: {e}");
                unsafe { CoUninitialize() };
                std::process::exit(1);
            }
        }
    }

    run_gui(install_dir, uninstall);
    unsafe { CoUninitialize() };
}

fn perform_install(
    install_dir: &Path,
    create_desktop_shortcut: bool,
    start_with_windows: bool,
) -> Result<String, String> {
    // 1. Gracefully stop running engine so binaries can be replaced cleanly.
    let _ = send_command(&EngineCommand::Shutdown);
    std::thread::sleep(std::time::Duration::from_millis(350));

    let current_exe = std::env::current_exe()
        .map_err(|e| format!("Cannot resolve installer path: {e}"))?;
    let src_dir = current_exe
        .parent()
        .ok_or_else(|| "Cannot resolve installer parent directory".to_string())?;

    fs::create_dir_all(install_dir)
        .map_err(|e| format!("Failed to create {}: {e}", install_dir.display()))?;

    let mut total_bytes: u64 = 0;
    let mut copied_any = 0usize;
    for bin in PAYLOAD_BINS {
        let src = src_dir.join(bin);
        if src.is_file() {
            let dst = install_dir.join(bin);
            if src != dst {
                fs::copy(&src, &dst)
                    .map_err(|e| format!("Failed to copy {bin} to {}: {e}", dst.display()))?;
            }
            total_bytes += fs::metadata(&dst).map(|m| m.len()).unwrap_or(0);
            copied_any += 1;
        }
    }
    if copied_any == 0 {
        return Err(format!(
            "Missing payload binaries next to {}",
            current_exe.display()
        ));
    }

    // Copy LICENSE and bundled original CC0/GPL-3.0 starter wallpapers if present next to setup
    let src_license = src_dir.join("LICENSE");
    if src_license.is_file() {
        let dst_license = install_dir.join("LICENSE");
        if src_license != dst_license {
            let _ = fs::copy(&src_license, &dst_license);
        }
    }
    let src_bundled = src_dir.join("bundled-wallpapers");
    if src_bundled.is_dir() {
        let dst_bundled = install_dir.join("bundled-wallpapers");
        if src_bundled != dst_bundled {
            total_bytes += copy_dir_recursive(&src_bundled, &dst_bundled).unwrap_or(0);
        }
    }

    // Copy uninstaller binary itself
    let uninst_dst = install_dir.join("Uninstall.exe");
    if current_exe != uninst_dst {
        let _ = fs::copy(&current_exe, &uninst_dst);
    }

    // Create Start Menu shortcut
    let studio_exe = install_dir.join("LivelyDreams.exe");
    if let Some(sm) = start_menu_shortcut_path() {
        let _ = create_shortcut(&sm, &studio_exe, install_dir, "LivelyDreams Live Wallpapers");
    }
    if create_desktop_shortcut {
        if let Some(desk) = desktop_shortcut_path() {
            let _ = create_shortcut(&desk, &studio_exe, install_dir, "LivelyDreams");
        }
    }

    // Optional autostart for Background Engine
    if start_with_windows {
        let engine_exe = install_dir.join("LivelyDreamsEngine.exe");
        let _ = set_autostart_registry(true, Some(&engine_exe));
    }

    // Register in Windows Installed Apps (HKCU\...\Uninstall\LivelyDreams)
    let size_kb = ((total_bytes / 1024).max(1024)) as u32;
    write_uninstall_registry(install_dir, &studio_exe, &uninst_dst, size_kb)?;

    Ok(format!("Installed cleanly to {}", install_dir.display()))
}

fn perform_uninstall(install_dir: &Path) -> Result<String, String> {
    let _ = send_command(&EngineCommand::Shutdown);
    std::thread::sleep(std::time::Duration::from_millis(350));

    if let Some(sm) = start_menu_shortcut_path() {
        let _ = fs::remove_file(sm);
    }
    if let Some(desk) = desktop_shortcut_path() {
        let _ = fs::remove_file(desk);
    }
    let _ = set_autostart_registry(false, None);
    unsafe {
        let _ = RegDeleteTreeW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\LivelyDreams"),
        );
    }

    for bin in PAYLOAD_BINS {
        let _ = fs::remove_file(install_dir.join(bin));
    }
    let _ = fs::remove_file(install_dir.join("app.ico"));
    let _ = fs::remove_file(install_dir.join("LICENSE"));
    let _ = fs::remove_dir_all(install_dir.join("bundled-wallpapers"));

    Ok("LivelyDreams uninstalled cleanly".into())
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> std::io::Result<u64> {
    fs::create_dir_all(dst)?;
    let mut bytes = 0u64;
    for entry in fs::read_dir(src)?.flatten() {
        let sp = entry.path();
        let dp = dst.join(entry.file_name());
        if sp.is_dir() {
            bytes += copy_dir_recursive(&sp, &dp)?;
        } else if sp.is_file() {
            bytes += fs::copy(&sp, &dp)?;
        }
    }
    Ok(bytes)
}

fn create_shortcut(
    lnk_path: &Path,
    target_exe: &Path,
    work_dir: &Path,
    desc: &str,
) -> Result<(), String> {
    if let Some(p) = lnk_path.parent() {
        let _ = fs::create_dir_all(p);
    }
    unsafe {
        let sl: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)
            .map_err(|e| format!("IShellLinkW create failed: {e}"))?;

        let target_w = to_wide(&target_exe.display().to_string());
        let work_w = to_wide(&work_dir.display().to_string());
        let desc_w = to_wide(desc);
        let lnk_w = to_wide(&lnk_path.display().to_string());

        sl.SetPath(PCWSTR(target_w.as_ptr()))
            .map_err(|e| format!("SetPath: {e}"))?;
        let _ = sl.SetWorkingDirectory(PCWSTR(work_w.as_ptr()));
        let _ = sl.SetDescription(PCWSTR(desc_w.as_ptr()));
        let _ = sl.SetIconLocation(PCWSTR(target_w.as_ptr()), 0);

        let pf: IPersistFile = sl.cast().map_err(|e| format!("IPersistFile cast: {e}"))?;
        pf.Save(PCWSTR(lnk_w.as_ptr()), true)
            .map_err(|e| format!("Shortcut Save failed: {e}"))?;
        Ok(())
    }
}

fn write_uninstall_registry(
    install_dir: &Path,
    studio_exe: &Path,
    uninst_exe: &Path,
    size_kb: u32,
) -> Result<(), String> {
    unsafe {
        let mut hkey = HKEY::default();
        let res = RegCreateKeyExW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\LivelyDreams"),
            0,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            None,
            &mut hkey,
            None,
        );
        if res.is_err() {
            return Err("Failed creating Uninstall registry key".into());
        }

        set_reg_sz(hkey, "DisplayName", "LivelyDreams");
        set_reg_sz(hkey, "DisplayVersion", APP_VERSION);
        set_reg_sz(hkey, "Publisher", AUTHOR_NAME);
        set_reg_sz(hkey, "URLInfoAbout", WEBSITE_URL);
        set_reg_sz(hkey, "HelpLink", ISSUES_URL);
        set_reg_sz(hkey, "InstallLocation", &install_dir.display().to_string());
        set_reg_sz(hkey, "DisplayIcon", &format!("{},0", studio_exe.display()));
        set_reg_sz(
            hkey,
            "UninstallString",
            &format!("\"{}\" --uninstall", uninst_exe.display()),
        );
        set_reg_dword(hkey, "NoModify", 1);
        set_reg_dword(hkey, "NoRepair", 1);
        set_reg_dword(hkey, "EstimatedSize", size_kb);

        let _ = RegCloseKey(hkey);
        Ok(())
    }
}

fn set_autostart_registry(enable: bool, engine_exe: Option<&Path>) -> Result<(), String> {
    unsafe {
        let mut hkey = HKEY::default();
        let res = RegOpenKeyExW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run"),
            0,
            KEY_SET_VALUE,
            &mut hkey,
        );
        if res.is_err() {
            return Err("Cannot open HKCU Run key".into());
        }
        if enable {
            if let Some(exe) = engine_exe {
                set_reg_sz(hkey, "LivelyDreamsEngine", &format!("\"{}\"", exe.display()));
            }
        } else {
            let _ = RegDeleteValueW(hkey, w!("LivelyDreamsEngine"));
        }
        let _ = RegCloseKey(hkey);
        Ok(())
    }
}

unsafe fn set_reg_sz(hkey: HKEY, name: &str, value: &str) {
    let nw = to_wide(name);
    let vw = to_wide(value);
    let bytes = std::slice::from_raw_parts(vw.as_ptr() as *const u8, vw.len() * 2);
    let _ = RegSetValueExW(hkey, PCWSTR(nw.as_ptr()), 0, REG_SZ, Some(bytes));
}

unsafe fn set_reg_dword(hkey: HKEY, name: &str, value: u32) {
    let nw = to_wide(name);
    let bytes = value.to_le_bytes();
    let _ = RegSetValueExW(hkey, PCWSTR(nw.as_ptr()), 0, REG_DWORD, Some(&bytes));
}

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

// ==================== CLEAN NATIVE FLUENT WIN32 + DIRECT2D SETUP GUI ====================

fn run_gui(install_dir: PathBuf, uninstall_mode: bool) {
    unsafe {
        let Ok(d2d): Result<ID2D1Factory, _> =
            D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)
        else {
            return;
        };
        let Ok(dwrite): Result<IDWriteFactory, _> = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)
        else {
            return;
        };

        let mk = |size: f32, weight, align, para| {
            let fmt = dwrite
                .CreateTextFormat(
                    w!("Segoe UI Variable Display"),
                    None,
                    weight,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size,
                    w!("en-US"),
                )
                .unwrap();
            let _ = fmt.SetTextAlignment(align);
            let _ = fmt.SetParagraphAlignment(para);
            fmt
        };

        let status = if uninstall_mode {
            format!("Remove LivelyDreams from {}", install_dir.display())
        } else {
            format!("Ready to install LivelyDreams v{APP_VERSION}")
        };

        let fmt_title = mk(20.0, DWRITE_FONT_WEIGHT_BOLD, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
        let fmt_sub = mk(12.5, DWRITE_FONT_WEIGHT_REGULAR, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
        let fmt_body = mk(13.0, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        let fmt_small = mk(11.5, DWRITE_FONT_WEIGHT_REGULAR, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        let fmt_btn = mk(13.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);

        STATE.with(|s| {
            *s.borrow_mut() = Some(SetupState {
                install_dir,
                create_desktop_shortcut: true,
                start_with_windows: true,
                launch_after: true,
                installed: false,
                uninstalling: uninstall_mode,
                status,
                fmt_title,
                fmt_sub,
                fmt_body,
                fmt_small,
                fmt_btn,
                d2d,
                _dwrite: dwrite,
                rt: None,
            });
        });

        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let hicon_big = LoadImageW(
            hinst,
            PCWSTR(1usize as *const u16),
            IMAGE_ICON,
            GetSystemMetrics(SM_CXICON),
            GetSystemMetrics(SM_CYICON),
            LR_SHARED | LR_DEFAULTSIZE,
        )
        .map(|h| HICON(h.0))
        .unwrap_or_default();
        let hicon_small = LoadImageW(
            hinst,
            PCWSTR(1usize as *const u16),
            IMAGE_ICON,
            GetSystemMetrics(SM_CXSMICON),
            GetSystemMetrics(SM_CYSMICON),
            LR_SHARED,
        )
        .map(|h| HICON(h.0))
        .unwrap_or(hicon_big);
        let cls = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(setup_wnd_proc),
            hInstance: hinst.into(),
            hIcon: hicon_big,
            lpszClassName: w!("LivelyDreamsSetupWnd"),
            ..Default::default()
        };
        let _ = RegisterClassW(&cls);

        let sx = GetSystemMetrics(SM_CXSCREEN);
        let sy = GetSystemMetrics(SM_CYSCREEN);
        let x = ((sx - WIN_W) / 2).max(40);
        let y = ((sy - WIN_H) / 2).max(40);

        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("LivelyDreamsSetupWnd"),
            w!("LivelyDreams Setup"),
            WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX,
            x,
            y,
            WIN_W,
            WIN_H,
            HWND::default(),
            None,
            hinst,
            None,
        )
        .expect("create setup window");

        if !hicon_small.0.is_null() {
            let _ = SendMessageW(hwnd, WM_SETICON, WPARAM(ICON_SMALL as usize), LPARAM(hicon_small.0 as isize));
        }
        if !hicon_big.0.is_null() {
            let _ = SendMessageW(hwnd, WM_SETICON, WPARAM(ICON_BIG as usize), LPARAM(hicon_big.0 as isize));
        }

        let dark: i32 = 1;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark as *const i32 as *const c_void,
            4,
        );
        let caption: u32 = 0x001C1C1C;
        let border: u32 = 0x00333333;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_CAPTION_COLOR,
            &caption as *const u32 as *const c_void,
            4,
        );
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR,
            &border as *const u32 as *const c_void,
            4,
        );

        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = InvalidateRect(hwnd, None, false);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, HWND::default(), 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        let _ = DestroyWindow(hwnd);
    }
}

fn col(hex: u32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: ((hex >> 16) & 0xFF) as f32 / 255.0,
        g: ((hex >> 8) & 0xFF) as f32 / 255.0,
        b: (hex & 0xFF) as f32 / 255.0,
        a,
    }
}

fn paint_setup_window(hwnd: HWND) {
    STATE.with(|cell| {
        let mut borrow = cell.borrow_mut();
        let Some(st) = borrow.as_mut() else { return };

        unsafe {
            let mut cr = RECT::default();
            let _ = GetClientRect(hwnd, &mut cr);
            let w = (cr.right - cr.left).max(64) as u32;
            let h = (cr.bottom - cr.top).max(64) as u32;

            if st.rt.is_none() {
                let props = D2D1_RENDER_TARGET_PROPERTIES {
                    r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                    pixelFormat: D2D1_PIXEL_FORMAT {
                        format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        alphaMode: D2D1_ALPHA_MODE_IGNORE,
                    },
                    dpiX: 96.0,
                    dpiY: 96.0,
                    ..Default::default()
                };
                let hp = D2D1_HWND_RENDER_TARGET_PROPERTIES {
                    hwnd,
                    pixelSize: D2D_SIZE_U { width: w, height: h },
                    presentOptions: D2D1_PRESENT_OPTIONS_NONE,
                };
                st.rt = st.d2d.CreateHwndRenderTarget(&props, &hp).ok();
            }

            let Some(rt) = &st.rt else { return };
            let wf = w as f32;
            let hf = h as f32;

            rt.BeginDraw();
            rt.Clear(Some(&col(0x1C1C1C, 1.0)));

            let white = rt.CreateSolidColorBrush(&col(0xF5F5F5, 1.0), None).unwrap();
            let sec = rt.CreateSolidColorBrush(&col(0xA3A3A3, 1.0), None).unwrap();
            let card_bg = rt.CreateSolidColorBrush(&col(0x272727, 1.0), None).unwrap();
            let border = rt.CreateSolidColorBrush(&col(0x3B3B3B, 1.0), None).unwrap();
            let accent = rt.CreateSolidColorBrush(&col(0x38BDF8, 1.0), None).unwrap();
            let dark_txt = rt.CreateSolidColorBrush(&col(0x04131C, 1.0), None).unwrap();
            let pane_pink = rt.CreateSolidColorBrush(&col(0xF472B6, 0.92), None).unwrap();
            let pane_amber = rt.CreateSolidColorBrush(&col(0xFB923C, 0.92), None).unwrap();
            let pane_cyan = rt.CreateSolidColorBrush(&col(0x38BDF8, 0.95), None).unwrap();

            // Header gradient emblem (layered LivelyDreams icon)
            let badge_stops = [
                D2D1_GRADIENT_STOP { position: 0.0, color: col(0x4F46E5, 1.0) },
                D2D1_GRADIENT_STOP { position: 1.0, color: col(0x9333EA, 1.0) },
            ];
            let coll = rt
                .CreateGradientStopCollection(&badge_stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
                .unwrap();
            let grad = rt
                .CreateLinearGradientBrush(
                    &D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                        startPoint: D2D_POINT_2F { x: 26.0, y: 24.0 },
                        endPoint: D2D_POINT_2F { x: 68.0, y: 66.0 },
                    },
                    None,
                    &coll,
                )
                .unwrap();

            let btn_stops = [
                D2D1_GRADIENT_STOP { position: 0.0, color: col(0x38BDF8, 1.0) },
                D2D1_GRADIENT_STOP { position: 1.0, color: col(0x0EA5E9, 1.0) },
            ];
            let btn_coll = rt
                .CreateGradientStopCollection(&btn_stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
                .unwrap();
            let btn_grad = rt
                .CreateLinearGradientBrush(
                    &D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                        startPoint: D2D_POINT_2F { x: wf - 146.0, y: hf - 54.0 },
                        endPoint: D2D_POINT_2F { x: wf - 26.0, y: hf - 20.0 },
                    },
                    None,
                    &btn_coll,
                )
                .unwrap();

            let icon_rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F { left: 26.0, top: 24.0, right: 68.0, bottom: 66.0 },
                radiusX: 11.0,
                radiusY: 11.0,
            };
            rt.FillRoundedRectangle(&icon_rr, &grad);
            // Stylized 3-pane emblem matching app.ico
            for (dx, dy, br) in [(-4.0f32, -3.5f32, &pane_pink), (0.0, 0.0, &pane_amber), (4.0, 3.5, &pane_cyan)] {
                let p = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: 37.0 + dx,
                        top: 37.0 + dy,
                        right: 57.0 + dx,
                        bottom: 53.0 + dy,
                    },
                    radiusX: 3.0,
                    radiusY: 3.0,
                };
                rt.FillRoundedRectangle(&p, br);
            }

            let title = if st.uninstalling {
                "Uninstall LivelyDreams"
            } else {
                "Install LivelyDreams"
            };
            draw_str(rt, title, &st.fmt_title, &white, 82.0, 22.0, wf - 26.0, 50.0);
            draw_str(
                rt,
                &format!("Version {APP_VERSION} · GNU GPL v3.0 · Created by {AUTHOR_NAME}"),
                &st.fmt_sub,
                &sec,
                82.0,
                49.0,
                wf - 26.0,
                70.0,
            );

            // Install path card
            let path_rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F { left: 26.0, top: 86.0, right: wf - 26.0, bottom: 138.0 },
                radiusX: 11.0,
                radiusY: 11.0,
            };
            rt.FillRoundedRectangle(&path_rr, &card_bg);
            rt.DrawRoundedRectangle(&path_rr, &border, 1.0, None);
            draw_str(rt, "Install Location", &st.fmt_small, &sec, 40.0, 91.0, wf - 40.0, 111.0);
            draw_str(
                rt,
                &st.install_dir.display().to_string(),
                &st.fmt_body,
                &white,
                40.0,
                111.0,
                wf - 40.0,
                133.0,
            );

            // Checkboxes (Install mode)
            if !st.uninstalling {
                let rows = [
                    (154.0f32, st.create_desktop_shortcut, "Create Desktop shortcut"),
                    (188.0f32, st.start_with_windows, "Start Background Engine with Windows"),
                    (222.0f32, st.launch_after, "Launch LivelyDreams when setup completes"),
                ];
                for (y, checked, label) in rows {
                    let bx = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F { left: 28.0, top: y + 4.0, right: 46.0, bottom: y + 22.0 },
                        radiusX: 5.0,
                        radiusY: 5.0,
                    };
                    if checked {
                        rt.FillRoundedRectangle(&bx, &accent);
                        rt.DrawLine(
                            D2D_POINT_2F { x: 32.0, y: y + 13.0 },
                            D2D_POINT_2F { x: 35.5, y: y + 16.8 },
                            &dark_txt,
                            2.0,
                            None,
                        );
                        rt.DrawLine(
                            D2D_POINT_2F { x: 35.5, y: y + 16.8 },
                            D2D_POINT_2F { x: 42.2, y: y + 9.2 },
                            &dark_txt,
                            2.0,
                            None,
                        );
                    } else {
                        rt.FillRoundedRectangle(&bx, &card_bg);
                        rt.DrawRoundedRectangle(&bx, &border, 1.2, None);
                    }
                    draw_str(rt, label, &st.fmt_body, &white, 58.0, y, wf - 28.0, y + 26.0);
                }
            }

            // Status text
            draw_str(
                rt,
                &st.status,
                &st.fmt_small,
                if st.installed { &accent } else { &sec },
                28.0,
                hf - 84.0,
                wf - 28.0,
                hf - 62.0,
            );

            // Bottom action buttons
            let close_rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F { left: wf - 252.0, top: hf - 54.0, right: wf - 156.0, bottom: hf - 20.0 },
                radiusX: 9.0,
                radiusY: 9.0,
            };
            rt.FillRoundedRectangle(&close_rr, &card_bg);
            rt.DrawRoundedRectangle(&close_rr, &border, 1.0, None);
            draw_str(rt, "Close", &st.fmt_btn, &white, close_rr.rect.left, close_rr.rect.top, close_rr.rect.right, close_rr.rect.bottom);

            let primary_rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F { left: wf - 146.0, top: hf - 54.0, right: wf - 26.0, bottom: hf - 20.0 },
                radiusX: 9.0,
                radiusY: 9.0,
            };
            rt.FillRoundedRectangle(&primary_rr, &btn_grad);
            let primary_lbl = if st.installed {
                "Finish"
            } else if st.uninstalling {
                "Uninstall"
            } else {
                "Install"
            };
            draw_str(rt, primary_lbl, &st.fmt_btn, &dark_txt, primary_rr.rect.left, primary_rr.rect.top, primary_rr.rect.right, primary_rr.rect.bottom);

            if rt.EndDraw(None, None).is_err() {
                st.rt = None;
            }
        }
    });
}

unsafe fn draw_str(
    rt: &ID2D1HwndRenderTarget,
    text: &str,
    fmt: &IDWriteTextFormat,
    brush: &windows::Win32::Graphics::Direct2D::ID2D1SolidColorBrush,
    l: f32,
    t: f32,
    r: f32,
    b: f32,
) {
    let wide: Vec<u16> = text.encode_utf16().collect();
    let rc = D2D_RECT_F { left: l, top: t, right: r, bottom: b };
    rt.DrawText(
        &wide,
        fmt,
        &rc,
        brush,
        D2D1_DRAW_TEXT_OPTIONS_CLIP,
        DWRITE_MEASURING_MODE_NATURAL,
    );
}

unsafe extern "system" fn setup_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let _ = BeginPaint(hwnd, &mut ps);
            paint_setup_window(hwnd);
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let mut cr = RECT::default();
            let _ = GetClientRect(hwnd, &mut cr);
            let wf = (cr.right - cr.left) as f32;
            let hf = (cr.bottom - cr.top) as f32;

            let mut should_quit = false;
            STATE.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(st) = borrow.as_mut() else { return };

                // Checkboxes
                if !st.uninstalling && !st.installed && x >= 24.0 && x <= wf - 24.0 {
                    if (152.0..=180.0).contains(&y) {
                        st.create_desktop_shortcut = !st.create_desktop_shortcut;
                    } else if (186.0..=214.0).contains(&y) {
                        st.start_with_windows = !st.start_with_windows;
                    } else if (220.0..=248.0).contains(&y) {
                        st.launch_after = !st.launch_after;
                    }
                }

                // Close button
                if x >= wf - 252.0 && x <= wf - 156.0 && y >= hf - 54.0 && y <= hf - 20.0 {
                    should_quit = true;
                }

                // Primary Install / Uninstall / Finish button
                if x >= wf - 146.0 && x <= wf - 26.0 && y >= hf - 54.0 && y <= hf - 20.0 {
                    if st.installed {
                        if !st.uninstalling && st.launch_after {
                            let exe = st.install_dir.join("LivelyDreams.exe");
                            if exe.is_file() {
                                let _ = Command::new(exe).spawn();
                            }
                        }
                        should_quit = true;
                    } else if st.uninstalling {
                        match perform_uninstall(&st.install_dir) {
                            Ok(m) => {
                                st.status = m;
                                st.installed = true;
                            }
                            Err(e) => st.status = format!("Error: {e}"),
                        }
                    } else {
                        match perform_install(
                            &st.install_dir,
                            st.create_desktop_shortcut,
                            st.start_with_windows,
                        ) {
                            Ok(m) => {
                                st.status = m;
                                st.installed = true;
                            }
                            Err(e) => st.status = format!("Error: {e}"),
                        }
                    }
                }
            });

            if should_quit {
                PostQuitMessage(0);
            } else {
                let _ = InvalidateRect(hwnd, None, false);
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
