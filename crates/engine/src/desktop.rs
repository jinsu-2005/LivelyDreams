use studio_core::{MonitorSnapshot, MonitorTopologyMode};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{BOOL, COLORREF, HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, EnumDisplaySettingsW, GetMonitorInfoW, MapWindowPoints, DEVMODEW,
    ENUM_CURRENT_SETTINGS, HDC, HMONITOR, MONITORINFOEXW,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowExW, FindWindowW, GetParent, GetSystemMetrics, GetWindow,
    GetWindowLongPtrW, IsWindow, SendMessageTimeoutW, SetLayeredWindowAttributes, SetParent,
    SetWindowLongPtrW, SetWindowPos, SystemParametersInfoW, GWL_EXSTYLE, GWL_STYLE, GW_CHILD,
    GW_HWNDNEXT, HWND_BOTTOM, HWND_TOP, LWA_ALPHA, MONITORINFOF_PRIMARY, SMTO_NORMAL,
    SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
    SPIF_SENDCHANGE, SPIF_UPDATEINIFILE, SPI_SETDESKWALLPAPER, SWP_FRAMECHANGED, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, WS_CAPTION, WS_CHILD, WS_CLIPCHILDREN,
    WS_CLIPSIBLINGS, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW,
    WS_POPUP, WS_THICKFRAME,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DesktopHostMode {
    Win11RaisedDesktop24H2,
    ClassicWorkerW,
    FallbackBottomMost,
}

impl DesktopHostMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Win11RaisedDesktop24H2 => "Win11 24H2+ Raised Progman",
            Self::ClassicWorkerW => "Classic WorkerW",
            Self::FallbackBottomMost => "Fallback Bottom-Most",
        }
    }
}

/// Live handles for the Windows shell desktop stack so we can maintain Z-order
/// across Explorer refreshes, theme switches, and WorkerW recreation.
#[derive(Debug, Clone, Copy)]
pub struct DesktopHostState {
    pub mode: DesktopHostMode,
    pub progman: HWND,
    pub def_view: HWND,
    pub workerw: HWND,
}

impl Default for DesktopHostState {
    fn default() -> Self {
        Self {
            mode: DesktopHostMode::FallbackBottomMost,
            progman: HWND::default(),
            def_view: HWND::default(),
            workerw: HWND::default(),
        }
    }
}

/// Enumerates all connected physical displays with resolution, refresh rate, and effective DPI.
pub fn enumerate_monitors() -> Vec<MonitorSnapshot> {
    let mut results: Vec<MonitorSnapshot> = Vec::new();
    unsafe extern "system" fn enum_proc(
        hmon: HMONITOR,
        _hdc: HDC,
        _rect: *mut RECT,
        data: LPARAM,
    ) -> BOOL {
        let vec = &mut *(data.0 as *mut Vec<MonitorSnapshot>);
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        if GetMonitorInfoW(hmon, &mut info.monitorInfo as *mut _ as *mut _).as_bool() {
            let r = info.monitorInfo.rcMonitor;
            let width = (r.right - r.left).max(1) as u32;
            let height = (r.bottom - r.top).max(1) as u32;
            let primary = (info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY) != 0;

            let mut dm = DEVMODEW {
                dmSize: std::mem::size_of::<DEVMODEW>() as u16,
                ..Default::default()
            };
            let hz = if EnumDisplaySettingsW(
                PCWSTR(info.szDevice.as_ptr()),
                ENUM_CURRENT_SETTINGS,
                &mut dm,
            )
            .as_bool()
                && dm.dmDisplayFrequency > 0
            {
                dm.dmDisplayFrequency
            } else {
                60
            };

            let mut dpi_x = 96u32;
            let mut dpi_y = 96u32;
            let _ = GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y);
            let dpi_percent = ((dpi_x * 100) / 96).max(100);

            let idx = vec.len() as u32;
            vec.push(MonitorSnapshot {
                index: idx,
                name: format!("Display {}", idx + 1),
                x: r.left,
                y: r.top,
                width,
                height,
                refresh_hz: hz,
                dpi_percent,
                primary,
            });
        }
        BOOL(1)
    }

    unsafe {
        let _ = EnumDisplayMonitors(
            HDC::default(),
            None,
            Some(enum_proc),
            LPARAM(&mut results as *mut _ as isize),
        );
    }

    if results.is_empty() {
        results.push(MonitorSnapshot {
            index: 0,
            name: "Display 1".into(),
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
            refresh_hz: 60,
            dpi_percent: 100,
            primary: true,
        });
    }
    results
}

/// Returns the target wallpaper rectangle according to the active Multi-Monitor topology mode.
pub fn target_desktop_rect(mode: MonitorTopologyMode, monitor_index: u32) -> RECT {
    match mode {
        MonitorTopologyMode::SpanAll => unsafe {
            let x = GetSystemMetrics(SM_XVIRTUALSCREEN);
            let y = GetSystemMetrics(SM_YVIRTUALSCREEN);
            let w = GetSystemMetrics(SM_CXVIRTUALSCREEN);
            let h = GetSystemMetrics(SM_CYVIRTUALSCREEN);
            if w > 0 && h > 0 {
                RECT {
                    left: x,
                    top: y,
                    right: x + w,
                    bottom: y + h,
                }
            } else {
                primary_monitor_rect()
            }
        },
        MonitorTopologyMode::Mirror => primary_monitor_rect(),
        MonitorTopologyMode::Independent => monitor_rect_by_index(monitor_index),
    }
}

/// Returns the bounding rectangle of monitor `monitor_index` (or primary if out of bounds).
pub fn monitor_rect_by_index(monitor_index: u32) -> RECT {
    let mons = enumerate_monitors();
    if let Some(m) = mons.get(monitor_index as usize).or_else(|| mons.first()) {
        RECT {
            left: m.x,
            top: m.y,
            right: m.x + m.width as i32,
            bottom: m.y + m.height as i32,
        }
    } else {
        primary_monitor_rect()
    }
}

/// Returns the bounding rectangle of the primary monitor in physical desktop coordinates.
pub fn primary_monitor_rect() -> RECT {
    let mut out = RECT {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1080,
    };
    unsafe extern "system" fn cb(hmon: HMONITOR, _hdc: HDC, _r: *mut RECT, data: LPARAM) -> BOOL {
        let target = &mut *(data.0 as *mut RECT);
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        if GetMonitorInfoW(hmon, &mut info.monitorInfo as *mut _ as *mut _).as_bool() {
            if (info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY) != 0 {
                *target = info.monitorInfo.rcMonitor;
                return BOOL(0);
            }
        }
        BOOL(1)
    }
    unsafe {
        let _ = EnumDisplayMonitors(
            HDC::default(),
            None,
            Some(cb),
            LPARAM(&mut out as *mut _ as isize),
        );
    }
    out
}

/// Discovers the current Windows desktop shell hierarchy (Win11 24H2+/26H2 raised Progman
/// detected via `WS_EX_NOREDIRECTIONBITMAP`, OR Win10/pre-24H2 classic top-level `WorkerW`).
/// Matches the exact Microsoft-guided strategy used by Lively Wallpaper and Wallpaper Engine.
pub fn discover_desktop_layer() -> DesktopHostState {
    unsafe {
        let progman = match FindWindowW(w!("Progman"), PCWSTR::null()) {
            Ok(h) if !h.0.is_null() => h,
            _ => return DesktopHostState::default(),
        };

        let progman_ex = GetWindowLongPtrW(progman, GWL_EXSTYLE) as u32;
        let is_raised = (progman_ex & WS_EX_NOREDIRECTIONBITMAP.0) != 0;

        // Trigger Explorer to raise the desktop / spawn WorkerW behind desktop icons.
        let mut result: usize = 0;
        let _ = SendMessageTimeoutW(
            progman,
            0x052C,
            WPARAM(0x000D),
            LPARAM(0x0001),
            SMTO_NORMAL,
            1000,
            Some(&mut result),
        );

        // Locate SHELLDLL_DefView and classic sibling WorkerW across top-level windows.
        struct FindCtx {
            def_view: HWND,
            classic_workerw: HWND,
        }
        let mut ctx = FindCtx {
            def_view: HWND::default(),
            classic_workerw: HWND::default(),
        };

        unsafe extern "system" fn enum_cb(top: HWND, lparam: LPARAM) -> BOOL {
            let ctx = &mut *(lparam.0 as *mut FindCtx);
            if let Ok(dv) = FindWindowExW(top, HWND::default(), w!("SHELLDLL_DefView"), PCWSTR::null())
            {
                if !dv.0.is_null() {
                    ctx.def_view = dv;
                    if let Ok(next_w) =
                        FindWindowExW(HWND::default(), top, w!("WorkerW"), PCWSTR::null())
                    {
                        if !next_w.0.is_null() {
                            ctx.classic_workerw = next_w;
                        }
                    }
                    return BOOL(0);
                }
            }
            BOOL(1)
        }
        let _ = EnumWindows(Some(enum_cb), LPARAM(&mut ctx as *mut _ as isize));

        if is_raised {
            // Windows 11 24H2 / 25H2 / 26H2 Raised Desktop:
            // Progman (WS_EX_NOREDIRECTIONBITMAP)
            //  ├── SHELLDLL_DefView (WS_EX_LAYERED — desktop icons)
            //  ├── [OUR WS_EX_LAYERED CHILD WINDOW]
            //  └── WorkerW (child — system static wallpaper, must be at HWND_BOTTOM!)
            let def_view = if !ctx.def_view.0.is_null() {
                ctx.def_view
            } else {
                FindWindowExW(progman, HWND::default(), w!("SHELLDLL_DefView"), PCWSTR::null())
                    .unwrap_or_default()
            };
            let workerw = FindWindowExW(progman, HWND::default(), w!("WorkerW"), PCWSTR::null())
                .unwrap_or_default();

            return DesktopHostState {
                mode: DesktopHostMode::Win11RaisedDesktop24H2,
                progman,
                def_view,
                workerw,
            };
        }

        if !ctx.classic_workerw.0.is_null() {
            return DesktopHostState {
                mode: DesktopHostMode::ClassicWorkerW,
                progman,
                def_view: ctx.def_view,
                workerw: ctx.classic_workerw,
            };
        }

        // Secondary check: if SHELLDLL_DefView is directly under Progman without classic WorkerW
        if let Ok(def_view) =
            FindWindowExW(progman, HWND::default(), w!("SHELLDLL_DefView"), PCWSTR::null())
        {
            if !def_view.0.is_null() {
                let workerw =
                    FindWindowExW(progman, HWND::default(), w!("WorkerW"), PCWSTR::null())
                        .unwrap_or_default();
                return DesktopHostState {
                    mode: DesktopHostMode::Win11RaisedDesktop24H2,
                    progman,
                    def_view,
                    workerw,
                };
            }
        }

        DesktopHostState {
            mode: DesktopHostMode::FallbackBottomMost,
            progman,
            def_view: ctx.def_view,
            workerw: HWND::default(),
        }
    }
}

/// Attaches a wallpaper render HWND cleanly behind desktop icons on BOTH
/// Windows 11 24H2/25H2/26H2 (raised Progman layered child) AND Windows 10 / pre-24H2 (classic WorkerW).
pub fn attach_behind_desktop_icons(hwnd: HWND, rect: RECT) -> DesktopHostState {
    let state = discover_desktop_layer();
    let w = (rect.right - rect.left).max(1);
    let h = (rect.bottom - rect.top).max(1);

    unsafe {
        match state.mode {
            DesktopHostMode::Win11RaisedDesktop24H2 => {
                // Microsoft / Lively 24H2+ sequence:
                // 1. Apply WS_CHILD + WS_EX_LAYERED + SetLayeredWindowAttributes(255) BEFORE SetParent!
                let style = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
                let new_style = (style & !(WS_POPUP.0 | WS_CAPTION.0 | WS_THICKFRAME.0))
                    | WS_CHILD.0
                    | WS_CLIPSIBLINGS.0
                    | WS_CLIPCHILDREN.0;
                SetWindowLongPtrW(hwnd, GWL_STYLE, new_style as isize);

                let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
                let new_ex = ex | WS_EX_LAYERED.0 | WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0;
                SetWindowLongPtrW(hwnd, GWL_EXSTYLE, new_ex as isize);
                let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA);

                // 2. Map screen coordinates into Progman client space (handles multi-monitor offsets).
                let mut pts = [POINT {
                    x: rect.left,
                    y: rect.top,
                }];
                let _ = MapWindowPoints(HWND::default(), state.progman, &mut pts);

                // 3. Re-parent directly under Progman.
                let _ = SetParent(hwnd, state.progman);

                // 4. Sandwich directly beneath SHELLDLL_DefView (desktop icons) and above WorkerW!
                let insert_after = if !state.def_view.0.is_null() {
                    state.def_view
                } else {
                    HWND_TOP
                };
                let _ = SetWindowPos(
                    hwnd,
                    insert_after,
                    pts[0].x,
                    pts[0].y,
                    w,
                    h,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_FRAMECHANGED,
                );

                // 5. CRITICAL (Lively EnsureWorkerWZOrder): Force Explorer's opaque WorkerW
                // wallpaper layer to HWND_BOTTOM so it NEVER sits on top of our wallpaper!
                ensure_workerw_zorder(&state, hwnd);
            }
            DesktopHostMode::ClassicWorkerW => {
                let style = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
                let new_style = (style & !(WS_POPUP.0 | WS_CAPTION.0 | WS_THICKFRAME.0))
                    | WS_CHILD.0
                    | WS_CLIPSIBLINGS.0
                    | WS_CLIPCHILDREN.0;
                SetWindowLongPtrW(hwnd, GWL_STYLE, new_style as isize);

                let mut pts = [POINT {
                    x: rect.left,
                    y: rect.top,
                }];
                let _ = MapWindowPoints(HWND::default(), state.workerw, &mut pts);

                let _ = SetParent(hwnd, state.workerw);
                let _ = SetWindowPos(
                    hwnd,
                    HWND_TOP,
                    pts[0].x,
                    pts[0].y,
                    w,
                    h,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_FRAMECHANGED,
                );
            }
            DesktopHostMode::FallbackBottomMost => {
                let _ = SetWindowPos(
                    hwnd,
                    HWND_BOTTOM,
                    rect.left,
                    rect.top,
                    w,
                    h,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
            }
        }
    }

    state
}

/// Ensures that on Windows 11 24H2+/26H2 Raised Desktop, Explorer's `WorkerW` child sits at the
/// very bottom of `Progman`'s Z-order (`HWND_BOTTOM`) and our wallpaper sits right under `SHELLDLL_DefView`.
pub fn ensure_workerw_zorder(state: &DesktopHostState, wallpaper_hwnd: HWND) {
    if state.mode != DesktopHostMode::Win11RaisedDesktop24H2 || state.progman.0.is_null() {
        return;
    }

    unsafe {
        // Re-discover WorkerW in case Explorer recreated it during a wallpaper/theme change.
        let workerw = if !state.workerw.0.is_null() && IsWindow(state.workerw).as_bool() {
            state.workerw
        } else {
            FindWindowExW(state.progman, HWND::default(), w!("WorkerW"), PCWSTR::null())
                .unwrap_or_default()
        };

        let def_view = if !state.def_view.0.is_null() && IsWindow(state.def_view).as_bool() {
            state.def_view
        } else {
            FindWindowExW(
                state.progman,
                HWND::default(),
                w!("SHELLDLL_DefView"),
                PCWSTR::null(),
            )
            .unwrap_or_default()
        };

        if !wallpaper_hwnd.0.is_null() && IsWindow(wallpaper_hwnd).as_bool() {
            // Check Z-order: wallpaper_hwnd MUST sit IMMEDIATELY beneath SHELLDLL_DefView (slot [1])
            // AND above WorkerW — so even if another wallpaper app or shell refresh inserts a window,
            // we reclaim slot [1] immediately!
            let next_after_def = if !def_view.0.is_null() {
                GetWindow(def_view, GW_HWNDNEXT).unwrap_or_default()
            } else {
                HWND::default()
            };
            let not_directly_under_icons = !def_view.0.is_null() && next_after_def != wallpaper_hwnd;

            let mut seen_wallpaper = false;
            let mut workerw_above_wallpaper = false;
            let mut last_child = HWND::default();

            let mut cur = GetWindow(state.progman, GW_CHILD).unwrap_or_default();
            while !cur.0.is_null() {
                last_child = cur;
                if cur == wallpaper_hwnd {
                    seen_wallpaper = true;
                } else if cur == workerw && !seen_wallpaper {
                    workerw_above_wallpaper = true;
                }
                cur = GetWindow(cur, GW_HWNDNEXT).unwrap_or_default();
            }

            if not_directly_under_icons
                || workerw_above_wallpaper
                || (!workerw.0.is_null() && last_child != workerw)
            {
                if !def_view.0.is_null() {
                    let _ = SetWindowPos(
                        wallpaper_hwnd,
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
}

/// Positions the opaque dark `#0B0D12` backdrop curtain (`curtain_hwnd`) cleanly between the active
/// live wallpaper renderer (or `SHELLDLL_DefView` during swaps) and Explorer's `WorkerW` static
/// wallpaper, so switching Video <-> Web or Web <-> Web NEVER flashes the Windows 11 desktop behind!
pub fn attach_backdrop_curtain(
    curtain_hwnd: HWND,
    state: &DesktopHostState,
    behind_hwnd: Option<HWND>,
    rect: RECT,
) {
    if curtain_hwnd.0.is_null() {
        return;
    }
    let w = (rect.right - rect.left).max(1);
    let h = (rect.bottom - rect.top).max(1);

    unsafe {
        match state.mode {
            DesktopHostMode::Win11RaisedDesktop24H2 if !state.progman.0.is_null() => {
                let style = GetWindowLongPtrW(curtain_hwnd, GWL_STYLE) as u32;
                let new_style = (style & !(WS_POPUP.0 | WS_CAPTION.0 | WS_THICKFRAME.0))
                    | WS_CHILD.0
                    | WS_CLIPSIBLINGS.0
                    | WS_CLIPCHILDREN.0;
                SetWindowLongPtrW(curtain_hwnd, GWL_STYLE, new_style as isize);

                let ex = GetWindowLongPtrW(curtain_hwnd, GWL_EXSTYLE) as u32;
                let new_ex = ex | WS_EX_LAYERED.0 | WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0;
                SetWindowLongPtrW(curtain_hwnd, GWL_EXSTYLE, new_ex as isize);
                let _ = SetLayeredWindowAttributes(curtain_hwnd, COLORREF(0), 255, LWA_ALPHA);

                let mut pts = [POINT {
                    x: rect.left,
                    y: rect.top,
                }];
                let _ = MapWindowPoints(HWND::default(), state.progman, &mut pts);
                let _ = SetParent(curtain_hwnd, state.progman);

                let insert_after = behind_hwnd
                    .filter(|h| !h.0.is_null() && IsWindow(*h).as_bool())
                    .or_else(|| {
                        if !state.def_view.0.is_null() && IsWindow(state.def_view).as_bool() {
                            Some(state.def_view)
                        } else {
                            None
                        }
                    })
                    .unwrap_or(HWND_TOP);

                let _ = SetWindowPos(
                    curtain_hwnd,
                    insert_after,
                    pts[0].x,
                    pts[0].y,
                    w,
                    h,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_FRAMECHANGED,
                );

                let workerw = if !state.workerw.0.is_null() && IsWindow(state.workerw).as_bool() {
                    state.workerw
                } else {
                    FindWindowExW(state.progman, HWND::default(), w!("WorkerW"), PCWSTR::null())
                        .unwrap_or_default()
                };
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
            DesktopHostMode::ClassicWorkerW if !state.workerw.0.is_null() => {
                let style = GetWindowLongPtrW(curtain_hwnd, GWL_STYLE) as u32;
                let new_style = (style & !(WS_POPUP.0 | WS_CAPTION.0 | WS_THICKFRAME.0))
                    | WS_CHILD.0
                    | WS_CLIPSIBLINGS.0
                    | WS_CLIPCHILDREN.0;
                SetWindowLongPtrW(curtain_hwnd, GWL_STYLE, new_style as isize);

                let mut pts = [POINT {
                    x: rect.left,
                    y: rect.top,
                }];
                let _ = MapWindowPoints(HWND::default(), state.workerw, &mut pts);
                let _ = SetParent(curtain_hwnd, state.workerw);

                let insert_after = behind_hwnd
                    .filter(|h| !h.0.is_null() && IsWindow(*h).as_bool())
                    .unwrap_or(HWND_BOTTOM);
                let _ = SetWindowPos(
                    curtain_hwnd,
                    insert_after,
                    pts[0].x,
                    pts[0].y,
                    w,
                    h,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_FRAMECHANGED,
                );
            }
            _ => {}
        }
    }
}

/// Self-healing desktop guard called on wallpaper apply, resume, and housekeeping ticks.
/// Re-attaches if `explorer.exe` restarted or `WorkerW` jumped above our wallpaper.
pub fn maintain_desktop_attachment(hwnd: HWND, state: &mut DesktopHostState, rect: RECT) {
    unsafe {
        if hwnd.0.is_null() || !IsWindow(hwnd).as_bool() {
            return;
        }

        let needs_reattach = match state.mode {
            DesktopHostMode::Win11RaisedDesktop24H2 => {
                state.progman.0.is_null()
                    || !IsWindow(state.progman).as_bool()
                    || GetParent(hwnd).unwrap_or_default() != state.progman
            }
            DesktopHostMode::ClassicWorkerW => {
                state.workerw.0.is_null()
                    || !IsWindow(state.workerw).as_bool()
                    || GetParent(hwnd).unwrap_or_default() != state.workerw
            }
            DesktopHostMode::FallbackBottomMost => true,
        };

        if needs_reattach {
            *state = attach_behind_desktop_icons(hwnd, rect);
        } else if state.mode == DesktopHostMode::Win11RaisedDesktop24H2 {
            // Refresh workerw handle if Explorer recreated it.
            if state.workerw.0.is_null() || !IsWindow(state.workerw).as_bool() {
                state.workerw =
                    FindWindowExW(state.progman, HWND::default(), w!("WorkerW"), PCWSTR::null())
                        .unwrap_or_default();
            }
            ensure_workerw_zorder(state, hwnd);
        }
    }
}

/// Zero-overhead OS fast path for static image wallpapers (0 MB / 0% CPU / 0% GPU).
pub fn set_os_static_wallpaper(path: &str) -> Result<(), String> {
    if path == "os:current" || path.is_empty() {
        return Ok(());
    }
    let wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        SystemParametersInfoW(
            SPI_SETDESKWALLPAPER,
            0,
            Some(wide.as_ptr() as *mut _),
            SPIF_UPDATEINIFILE | SPIF_SENDCHANGE,
        )
        .map_err(|e| format!("SPI_SETDESKWALLPAPER failed: {e}"))
    }
}
