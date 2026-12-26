use std::ffi::c_void;
use studio_core::{BatteryAction, PauseAction, SuspensionConfig};
use windows::core::PWSTR;
use windows::Win32::Foundation::{BOOL, CloseHandle, HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromRect, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::System::Memory::SetProcessWorkingSetSizeEx;
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::Threading::{
    GetCurrentProcess, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_FORMAT,
    PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Shell::{
    SHQueryUserNotificationState, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClassNameW, GetForegroundWindow, GetWindowLongW, GetWindowPlacement,
    GetWindowRect, GetWindowThreadProcessId, IsIconic, IsWindowVisible, IsZoomed, GWL_EXSTYLE,
    SW_SHOWMAXIMIZED, WINDOWPLACEMENT, WS_EX_TOOLWINDOW,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SuspensionDecision {
    Active,
    Paused { reason: String, release_memory: bool },
}

struct OcclusionScanCtx<'a> {
    cfg: &'a SuspensionConfig,
    mon_rect: RECT,
    work_rect: RECT,
    mon_area: f64,
    work_area: f64,
    decision: Option<SuspensionDecision>,
}

fn rect_coverage(win: RECT, target: RECT, target_area: f64) -> f64 {
    let ix = (win.right.min(target.right) - win.left.max(target.left)).max(0);
    let iy = (win.bottom.min(target.bottom) - win.top.max(target.top)).max(0);
    ((ix as f64) * (iy as f64)) / target_area.max(1.0)
}

fn is_engine_self_exe(exe: &str) -> bool {
    matches!(
        exe.to_ascii_lowercase().as_str(),
        "livelydreamsengine.exe"
            | "livelydreamswebhelper.exe"
            | "studio-engine.exe"
    )
}

fn is_studio_exe(exe: &str) -> bool {
    matches!(
        exe.to_ascii_lowercase().as_str(),
        "livelydreams.exe" | "studio.exe"
    )
}

fn is_taskbar_or_transient_class(hwnd: HWND) -> bool {
    let mut buf = [0u16; 64];
    let len = unsafe { GetClassNameW(hwnd, &mut buf) } as usize;
    if len == 0 {
        return false;
    }
    let cls = String::from_utf16_lossy(&buf[..len]);
    matches!(
        cls.as_str(),
        "LivelyDreamsFluentTrayMenu"
            | "LivelyDreamsEngineMsg"
            | "LivelyDreamsWallpaperHost"
            | "LivelyDreamsWebHost"
            | "Windows.UI.Core.CoreWindow"
            | "ApplicationFrameInputSinkWindow"
            | "ThumbnailDeviceHelperWnd"
    )
}

unsafe extern "system" fn enum_occlusion_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let ctx = &mut *(lparam.0 as *mut OcclusionScanCtx<'_>);
    if hwnd.0.is_null()
        || !IsWindowVisible(hwnd).as_bool()
        || IsIconic(hwnd).as_bool()
        || is_cloaked_window(hwnd)
        || is_desktop_shell_window(hwnd)
        || is_taskbar_or_transient_class(hwnd)
    {
        return BOOL(1);
    }

    let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
    if (ex_style & WS_EX_TOOLWINDOW.0) != 0 {
        return BOOL(1);
    }

    let mut wr = RECT::default();
    if GetWindowRect(hwnd, &mut wr).is_err() {
        return BOOL(1);
    }
    let ww = wr.right - wr.left;
    let wh = wr.bottom - wr.top;
    if ww < 120 || wh < 120 {
        return BOOL(1);
    }

    let exe_opt = foreground_exe_name(hwnd);
    if let Some(ref exe) = exe_opt {
        if is_ignored_overlay_exe(exe) || is_engine_self_exe(exe) {
            return BOOL(1);
        }
    }

    let mon_cov = rect_coverage(wr, ctx.mon_rect, ctx.mon_area);
    if mon_cov < 0.35 {
        return BOOL(1);
    }
    let work_cov = rect_coverage(wr, ctx.work_rect, ctx.work_area);

    let mut wp = WINDOWPLACEMENT {
        length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    };
    let is_maximized = IsZoomed(hwnd).as_bool()
        || (GetWindowPlacement(hwnd, &mut wp).is_ok() && wp.showCmd == SW_SHOWMAXIMIZED.0 as u32);

    // Floating LivelyDreams Studio shouldn't block scanning windows behind it:
    // if another app is maximized UNDERNEATH floating Studio, we still pause at 0% GPU!
    if let Some(ref exe) = exe_opt {
        if is_studio_exe(exe) && !is_maximized && work_cov < 0.90 {
            return BOOL(1);
        }
    }

    // Per-application rules
    if let Some(ref exe) = exe_opt {
        for rule in &ctx.cfg.per_app_rules {
            if exe.eq_ignore_ascii_case(&rule.executable) {
                if !rule.fullscreen_only || mon_cov >= 0.98 {
                    ctx.decision = Some(SuspensionDecision::Paused {
                        reason: format!("Rule: {}", rule.executable),
                        release_memory: rule.release_memory,
                    });
                    return BOOL(0);
                }
            }
        }
    }

    if ctx.cfg.fullscreen_pause == PauseAction::Pause && mon_cov >= 0.99 {
        ctx.decision = Some(SuspensionDecision::Paused {
            reason: "Fullscreen Window".into(),
            release_memory: false,
        });
        return BOOL(0);
    }

    if ctx.cfg.focused_app_pause == PauseAction::PauseMaximized
        && ((is_maximized && work_cov >= 0.65) || work_cov >= 0.90)
    {
        ctx.decision = Some(SuspensionDecision::Paused {
            reason: "Maximized Window".into(),
            release_memory: false,
        });
        return BOOL(0);
    }

    BOOL(1)
}

/// Evaluates whether the wallpaper engine should suspend right now (zero polling overhead: called on timer/events).
/// Uses a top-down `EnumWindows` Z-order scan against the monitor's work area (`rcWork`), so right-clicking
/// the system tray or floating a dialog on top of a maximized app NEVER falsely unpauses the wallpaper!
pub fn evaluate_suspension(
    cfg: &SuspensionConfig,
    monitor_rect: RECT,
) -> SuspensionDecision {
    // 1. Battery power check
    if cfg.battery_action == BatteryAction::PauseAndRelease && is_on_battery() {
        return SuspensionDecision::Paused {
            reason: "On Battery".into(),
            release_memory: true,
        };
    }

    // 2. Fullscreen game / D3D exclusive / presentation mode check
    if cfg.fullscreen_pause == PauseAction::Pause {
        if let Ok(state) = unsafe { SHQueryUserNotificationState() } {
            if state == QUNS_RUNNING_D3D_FULL_SCREEN || state == QUNS_PRESENTATION_MODE {
                return SuspensionDecision::Paused {
                    reason: "Fullscreen App".into(),
                    release_memory: false,
                };
            }
        }
    }

    // Resolve monitor work area (excludes taskbar so frameless/Electron maximized apps match accurately)
    let work_rect = unsafe {
        let hmon = MonitorFromRect(&monitor_rect, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(hmon, &mut mi).as_bool() {
            mi.rcWork
        } else {
            monitor_rect
        }
    };

    let mon_area = ((monitor_rect.right - monitor_rect.left).max(1) as f64)
        * ((monitor_rect.bottom - monitor_rect.top).max(1) as f64);
    let work_area = ((work_rect.right - work_rect.left).max(1) as f64)
        * ((work_rect.bottom - work_rect.top).max(1) as f64);

    // 3. Explicit "Pause on ANY Focused App" check (still ignores tray/shell/self)
    if cfg.focused_app_pause == PauseAction::Pause {
        let fg = unsafe { GetForegroundWindow() };
        if !fg.0.is_null()
            && unsafe { IsWindowVisible(fg) }.as_bool()
            && !unsafe { IsIconic(fg) }.as_bool()
            && !is_cloaked_window(fg)
            && !is_desktop_shell_window(fg)
            && !is_taskbar_or_transient_class(fg)
        {
            let fg_exe = foreground_exe_name(fg);
            let ignored = fg_exe
                .as_deref()
                .map(|e| is_ignored_overlay_exe(e) || is_engine_self_exe(e) || is_studio_exe(e))
                .unwrap_or(false);
            if !ignored {
                return SuspensionDecision::Paused {
                    reason: "Focused App".into(),
                    release_memory: false,
                };
            }
        }
    }

    // 4. Top-down Z-order occlusion scan across all visible top-level windows on this monitor
    let mut ctx = OcclusionScanCtx {
        cfg,
        mon_rect: monitor_rect,
        work_rect,
        mon_area,
        work_area,
        decision: None,
    };
    unsafe {
        let _ = EnumWindows(
            Some(enum_occlusion_cb),
            LPARAM(&mut ctx as *mut OcclusionScanCtx<'_> as isize),
        );
    }
    if let Some(d) = ctx.decision {
        return d;
    }

    SuspensionDecision::Active
}

pub fn is_on_battery() -> bool {
    let mut ps = SYSTEM_POWER_STATUS::default();
    if unsafe { GetSystemPowerStatus(&mut ps) }.is_ok() {
        ps.ACLineStatus == 0
    } else {
        false
    }
}

/// Asks Windows to trim unused pages from this process working set.
pub fn trim_working_set() {
    unsafe {
        let _ = SetProcessWorkingSetSizeEx(
            GetCurrentProcess(),
            usize::MAX,
            usize::MAX,
            windows::Win32::System::Memory::SETPROCESSWORKINGSETSIZEEX_FLAGS(0),
        );
    }
}

fn is_cloaked_window(hwnd: HWND) -> bool {
    let mut cloaked: u32 = 0;
    let ok = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            &mut cloaked as *mut u32 as *mut c_void,
            std::mem::size_of::<u32>() as u32,
        )
    };
    ok.is_ok() && cloaked != 0
}

fn is_desktop_shell_window(hwnd: HWND) -> bool {
    let mut buf = [0u16; 64];
    let len = unsafe { GetClassNameW(hwnd, &mut buf) } as usize;
    if len == 0 {
        return false;
    }
    let cls = String::from_utf16_lossy(&buf[..len]);
    matches!(
        cls.as_str(),
        "Progman"
            | "WorkerW"
            | "Shell_TrayWnd"
            | "Shell_SecondaryTrayWnd"
            | "Shell_InputSwitchTopLevelWindow"
            | "Windows.UI.Core.CoreWindow"
            | "XamlExplorerHostIslandWindow"
            | "TopLevelWindowForOverflowXamlIsland"
            | "NotifyIconOverflowWindow"
            | "Microsoft-Windows-SnipperToolbar"
            | "ScreenClippingHost"
    )
}

pub fn is_ignored_overlay_exe(exe: &str) -> bool {
    matches!(
        exe.to_ascii_lowercase().as_str(),
        "screenclippinghost.exe"
            | "snippingtool.exe"
            | "screensketch.exe"
            | "searchhost.exe"
            | "searchapp.exe"
            | "startmenuexperiencehost.exe"
            | "shellexperiencehost.exe"
            | "textinputhost.exe"
            | "gamebar.exe"
            | "gamebarftserver.exe"
            | "explorer.exe"
            | "sharex.exe"
            | "lightshot.exe"
            | "greenshot.exe"
            | "flameshot.exe"
    )
}

fn foreground_exe_name(hwnd: HWND) -> Option<String> {
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    if pid == 0 {
        return None;
    }
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let mut buf = [0u16; 260];
    let mut len = buf.len() as u32;
    let ok = unsafe {
        QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_FORMAT(0),
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
    }
    .is_ok();
    let _ = unsafe { CloseHandle(handle) };
    if !ok || len == 0 {
        return None;
    }
    let full = String::from_utf16_lossy(&buf[..len as usize]);
    full.rsplit('\\').next().map(|s| s.to_string())
}
