use std::ffi::c_void;
use studio_core::{BatteryAction, PauseAction, SuspensionConfig};
use windows::core::PWSTR;
use windows::Win32::Foundation::{CloseHandle, HWND, RECT};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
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
    GetClassNameW, GetForegroundWindow, GetWindowPlacement, GetWindowRect,
    GetWindowThreadProcessId, IsIconic, IsWindowVisible, SW_SHOWMAXIMIZED, WINDOWPLACEMENT,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SuspensionDecision {
    Active,
    Paused { reason: String, release_memory: bool },
}

/// Evaluates whether the wallpaper engine should suspend right now (zero polling overhead: called on timer/events).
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

    // 3. Foreground window occlusion & per-app rules
    let fg = unsafe { GetForegroundWindow() };
    if fg.0.is_null()
        || !unsafe { IsWindowVisible(fg) }.as_bool()
        || unsafe { IsIconic(fg) }.as_bool()
        || is_cloaked_window(fg)
    {
        return SuspensionDecision::Active;
    }

    // Never pause when the desktop shell, Start/Search, or screenshot snipping overlay is focused!
    if is_desktop_shell_window(fg) {
        return SuspensionDecision::Active;
    }

    let fg_exe = foreground_exe_name(fg);
    // Never pause for transient Windows shell / screenshot overlays
    if let Some(exe) = &fg_exe {
        if is_ignored_overlay_exe(exe) {
            return SuspensionDecision::Active;
        }
    }

    let mut fg_rect = RECT::default();
    let _ = unsafe { GetWindowRect(fg, &mut fg_rect) };
    let mon_area = ((monitor_rect.right - monitor_rect.left).max(1) as f64)
        * ((monitor_rect.bottom - monitor_rect.top).max(1) as f64);

    let ix = (fg_rect.right.min(monitor_rect.right) - fg_rect.left.max(monitor_rect.left)).max(0);
    let iy = (fg_rect.bottom.min(monitor_rect.bottom) - fg_rect.top.max(monitor_rect.top)).max(0);
    let coverage = ((ix as f64) * (iy as f64)) / mon_area;

    let mut wp = WINDOWPLACEMENT {
        length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    };
    let is_maximized = unsafe { GetWindowPlacement(fg, &mut wp) }.is_ok()
        && wp.showCmd == SW_SHOWMAXIMIZED.0 as u32;

    // For LivelyDreams Studio itself: keep wallpaper visible while windowed/floating so the user
    // can customize live, BUT allow PauseMaximized / fullscreen occlusion to save 100% GPU when maximized!
    if let Some(exe) = &fg_exe {
        if is_self_studio_exe(exe) && !is_maximized && coverage < 0.92 {
            return SuspensionDecision::Active;
        }
    }

    // Check per-application rules
    if let Some(exe) = fg_exe {
        for rule in &cfg.per_app_rules {
            if exe.eq_ignore_ascii_case(&rule.executable) {
                if !rule.fullscreen_only || coverage >= 0.98 {
                    return SuspensionDecision::Paused {
                        reason: format!("Rule: {}", rule.executable),
                        release_memory: rule.release_memory,
                    };
                }
            }
        }
    }

    if cfg.fullscreen_pause == PauseAction::Pause && coverage >= 0.99 {
        return SuspensionDecision::Paused {
            reason: "Fullscreen Window".into(),
            release_memory: false,
        };
    }

    match cfg.focused_app_pause {
        PauseAction::Pause => {
            return SuspensionDecision::Paused {
                reason: "Focused App".into(),
                release_memory: false,
            };
        }
        PauseAction::PauseMaximized => {
            if is_maximized || coverage >= 0.92 {
                return SuspensionDecision::Paused {
                    reason: "Maximized Window".into(),
                    release_memory: false,
                };
            }
        }
        PauseAction::KeepRunning => {}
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

fn is_self_studio_exe(exe: &str) -> bool {
    matches!(
        exe.to_ascii_lowercase().as_str(),
        "livelydreams.exe"
            | "livelydreamsengine.exe"
            | "livelydreamswebhelper.exe"
            | "studio.exe"
            | "studio-engine.exe"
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
