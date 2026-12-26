use std::cell::RefCell;
use std::ffi::c_void;
use studio_core::themes::ThemeDefinition;
use studio_core::AppIconStyle;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_IGNORE, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_POINT_2F, D2D_RECT_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Factory, ID2D1HwndRenderTarget, ID2D1SolidColorBrush,
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ELLIPSE, D2D1_FACTORY_TYPE_SINGLE_THREADED,
    D2D1_HWND_RENDER_TARGET_PROPERTIES, D2D1_PRESENT_OPTIONS_NONE, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_SOFTWARE, D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, DWRITE_FACTORY_TYPE_SHARED,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_MEDIUM,
    DWRITE_FONT_WEIGHT_REGULAR, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_MEASURING_MODE_NATURAL,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_TEXT_ALIGNMENT_TRAILING,
};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWCP_ROUND, DWMWA_BORDER_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DWMWA_WINDOW_CORNER_PREFERENCE,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, GetMonitorInfoW, InvalidateRect, MonitorFromPoint, MONITORINFO,
    MONITOR_DEFAULTTONEAREST, PAINTSTRUCT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VK_DOWN, VK_ESCAPE, VK_RETURN, VK_UP,
};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, GetCursorPos, GetSystemMetrics,
    LoadIconW, LoadImageW, PostMessageW, RegisterClassW, SetForegroundWindow, ShowWindow,
    CS_DROPSHADOW, CS_HREDRAW, CS_VREDRAW, HICON, HWND_TOPMOST, IDI_APPLICATION, IMAGE_ICON,
    LR_DEFAULTSIZE, LR_SHARED, SM_CXSMICON, SM_CYSMICON, SWP_SHOWWINDOW, SW_SHOW,
    WA_INACTIVE, WM_ACTIVATE, WM_APP, WM_COMMAND, WM_DESTROY, WM_ERASEBKGND, WM_KEYDOWN,
    WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT, WM_TIMER, WNDCLASSW, WS_EX_TOPMOST,
    WS_EX_TOOLWINDOW, WS_POPUP, SetWindowPos, KillTimer, SetTimer,
};

pub const WM_TRAY_ICON: u32 = WM_APP + 10;
pub const WM_TRAY_REFRESH: u32 = WM_APP + 11;
const TIMER_TRAY_LIVE: usize = 77;

pub const IDM_OPEN_STUDIO: u32 = 1001;
pub const IDM_TOGGLE_PAUSE: u32 = 1002;
pub const IDM_CLEAR_WALLPAPER: u32 = 1003;
pub const IDM_FPS_15: u32 = 1004;
pub const IDM_FPS_30: u32 = 1005;
pub const IDM_FPS_60: u32 = 1006;
pub const IDM_NEXT_WALLPAPER: u32 = 1007;
pub const IDM_EXIT: u32 = 1008;
pub const IDM_SET_WALLPAPER: u32 = 1009;

#[derive(Clone)]
pub struct TrayMenuContext {
    pub paused: bool,
    pub has_live_wp: bool,
    pub active_wp_name: String,
    pub last_wp_name: String,
    pub fps_limit: u32,
    pub show_resource_stats: bool,
    pub playlist_enabled: bool,
    pub ram_mb: f32,
    pub cpu_pct: f32,
    pub gpu_pct: f32,
    pub active_theme: ThemeDefinition,
    pub accent_hex: String,
}

#[derive(Clone, Copy)]
struct MenuPalette {
    is_dark: bool,
    bg: u32,
    card: u32,
    hover: u32,
    border: u32,
    border_colref: u32,
    sep: u32,
    text: u32,
    sub: u32,
    accent: u32,
    danger: u32,
    green: u32,
    amber: u32,
}

fn parse_hex_rgb(hex: &str, fallback: u32) -> u32 {
    let s = hex.trim().trim_start_matches('#');
    if s.len() == 6 {
        if let Ok(v) = u32::from_str_radix(s, 16) {
            return v;
        }
    }
    fallback
}

fn rgb_to_colref(rgb: u32) -> u32 {
    let r = (rgb >> 16) & 0xFF;
    let g = (rgb >> 8) & 0xFF;
    let b = rgb & 0xFF;
    (b << 16) | (g << 8) | r
}

fn palette_for(theme: &ThemeDefinition, accent_hex: &str) -> MenuPalette {
    let raw_accent = parse_hex_rgb(accent_hex, parse_hex_rgb(&theme.default_accent, 0x38BDF8));
    let bg = parse_hex_rgb(&theme.bg_popover, if theme.is_dark { 0x202020 } else { 0xF9F9FB });
    let card = parse_hex_rgb(&theme.bg_surface, if theme.is_dark { 0x2B2B2B } else { 0xFFFFFF });
    let hover = parse_hex_rgb(&theme.bg_hover, if theme.is_dark { 0x343434 } else { 0xECEEF3 });
    let border = if theme.is_dark { 0x3D3D3D } else { 0xD4D8E1 };
    let sep = if theme.is_dark { 0x333333 } else { 0xE2E5EC };
    let text = parse_hex_rgb(&theme.text_primary, if theme.is_dark { 0xF5F5F5 } else { 0x18181B });
    let sub = parse_hex_rgb(&theme.text_secondary, if theme.is_dark { 0xA3A3A3 } else { 0x626670 });
    // User's selected Accent Color ALWAYS drives every theme uniformly (no hardcoded overrides!).
    let accent = if !theme.is_dark && raw_accent == 0x38BDF8 {
        0x0067C0
    } else {
        raw_accent
    };
    MenuPalette {
        is_dark: theme.is_dark,
        bg,
        card,
        hover,
        border,
        border_colref: rgb_to_colref(border),
        sep,
        text,
        sub,
        accent,
        danger: if theme.is_dark { 0xF87171 } else { 0xDC2626 },
        green: if theme.is_dark { 0x34D399 } else { 0x059669 },
        amber: if theme.is_dark { 0xFBBF24 } else { 0xD97706 },
    }
}

#[derive(Clone)]
enum RowKind {
    Item {
        cmd: u32,
        label: String,
        hint: String,
        icon: u8, // 0=open, 1=pause, 2=play, 3=clear, 4=radio, 5=trim, 6=exit
        checked: bool,
        danger: bool,
    },
    Separator,
    SectionLabel(String),
}

struct FluentPopupState {
    owner_hwnd: HWND,
    popup_hwnd: HWND,
    ctx: TrayMenuContext,
    pal: MenuPalette,
    rows: Vec<(RowKind, f32, f32)>, // (kind, y_top, y_bottom) in DIPs
    hover_idx: i32,
    tracking_mouse: bool,
    dpi_scale: f32,
    d2d: ID2D1Factory,
    _dwrite: IDWriteFactory,
    rt: Option<ID2D1HwndRenderTarget>,
    fmt_title: IDWriteTextFormat,
    fmt_sub: IDWriteTextFormat,
    fmt_item: IDWriteTextFormat,
    fmt_hint: IDWriteTextFormat,
    fmt_sec: IDWriteTextFormat,
}

thread_local! {
    static POPUP: RefCell<Option<FluentPopupState>> = const { RefCell::new(None) };
    static POPUP_CLASS_REG: RefCell<bool> = const { RefCell::new(false) };
}

fn load_icon_for_style(style: AppIconStyle) -> HICON {
    unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let w = GetSystemMetrics(SM_CXSMICON).max(16);
        let h = GetSystemMetrics(SM_CYSMICON).max(16);
        LoadImageW(
            hinst,
            PCWSTR(style.resource_id() as *const u16),
            IMAGE_ICON,
            w,
            h,
            LR_SHARED,
        )
        .or_else(|_| {
            LoadImageW(
                hinst,
                PCWSTR(1usize as *const u16),
                IMAGE_ICON,
                0,
                0,
                LR_DEFAULTSIZE | LR_SHARED,
            )
        })
        .map(|h| HICON(h.0))
        .ok()
        .filter(|h| !h.0.is_null())
        .unwrap_or_else(|| LoadIconW(None, IDI_APPLICATION).unwrap_or_default())
    }
}

pub struct TrayIcon {
    hwnd: HWND,
    added: bool,
    current_style: AppIconStyle,
}

impl TrayIcon {
    pub fn add(hwnd: HWND, style: AppIconStyle) -> Self {
        let hicon = load_icon_for_style(style);
        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: WM_TRAY_ICON,
            hIcon: hicon,
            ..Default::default()
        };
        let tip = "LivelyDreams — Live Wallpapers";
        for (dst, src) in nid.szTip.iter_mut().zip(tip.encode_utf16()) {
            *dst = src;
        }
        let added = unsafe { Shell_NotifyIconW(NIM_ADD, &nid).as_bool() };
        Self {
            hwnd,
            added,
            current_style: style,
        }
    }

    pub fn update_icon(&mut self, style: AppIconStyle) {
        if !self.added || self.current_style == style {
            return;
        }
        let hicon = load_icon_for_style(style);
        let nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: 1,
            uFlags: NIF_ICON,
            hIcon: hicon,
            ..Default::default()
        };
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
        self.current_style = style;
    }

    pub fn show_menu(&self, ctx: TrayMenuContext) {
        dismiss_fluent_popup();
        show_fluent_popup(self.hwnd, ctx);
    }
}

impl Drop for TrayIcon {
    fn drop(&mut self) {
        dismiss_fluent_popup();
        if self.added {
            let nid = NOTIFYICONDATAW {
                cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: self.hwnd,
                uID: 1,
                ..Default::default()
            };
            unsafe {
                let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
            }
        }
    }
}

pub fn dismiss_fluent_popup() {
    let existing = POPUP.with(|p| p.borrow_mut().take());
    if let Some(st) = existing {
        unsafe {
            let _ = KillTimer(st.popup_hwnd, TIMER_TRAY_LIVE);
            let _ = DestroyWindow(st.popup_hwnd);
        }
    }
}

/// Refreshes the open Fluent tray popup's real-time RAM / CPU / GPU header in place.
pub fn update_fluent_popup_stats(ram_mb: f32, cpu_pct: f32, gpu_pct: f32, paused: bool) {
    let target = POPUP.with(|cell| {
        if let Some(st) = cell.borrow_mut().as_mut() {
            st.ctx.ram_mb = ram_mb;
            st.ctx.cpu_pct = cpu_pct;
            st.ctx.gpu_pct = gpu_pct;
            st.ctx.paused = paused;
            Some(st.popup_hwnd)
        } else {
            None
        }
    });
    if let Some(hwnd) = target {
        unsafe {
            let _ = InvalidateRect(hwnd, None, false);
        }
    }
}

fn show_fluent_popup(owner_hwnd: HWND, ctx: TrayMenuContext) {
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

        let mk = |size: f32, weight, align| {
            let fmt = dwrite
                .CreateTextFormat(
                    w!("Segoe UI Variable Text"),
                    None,
                    weight,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size,
                    w!("en-US"),
                )
                .unwrap();
            let _ = fmt.SetTextAlignment(align);
            let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            fmt
        };

        let fmt_title = mk(13.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_ALIGNMENT_LEADING);
        let fmt_sub = mk(11.0, DWRITE_FONT_WEIGHT_REGULAR, DWRITE_TEXT_ALIGNMENT_LEADING);
        let fmt_item = mk(12.5, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_TEXT_ALIGNMENT_LEADING);
        let fmt_hint = mk(11.0, DWRITE_FONT_WEIGHT_REGULAR, DWRITE_TEXT_ALIGNMENT_TRAILING);
        let fmt_sec = mk(10.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_ALIGNMENT_LEADING);

        // Build rows dynamically based on whether a wallpaper is active
        let mut raw_rows: Vec<RowKind> = Vec::new();
        raw_rows.push(RowKind::Item {
            cmd: IDM_OPEN_STUDIO,
            label: "Open LivelyDreams".into(),
            hint: "Studio".into(),
            icon: 0,
            checked: false,
            danger: false,
        });
        if ctx.has_live_wp {
            raw_rows.push(RowKind::Item {
                cmd: IDM_TOGGLE_PAUSE,
                label: if ctx.paused {
                    "Resume Wallpaper".into()
                } else {
                    "Pause Wallpaper".into()
                },
                hint: if ctx.paused { "Paused".into() } else { "Active".into() },
                icon: if ctx.paused { 2 } else { 1 },
                checked: false,
                danger: false,
            });
            if ctx.playlist_enabled {
                raw_rows.push(RowKind::Item {
                    cmd: IDM_NEXT_WALLPAPER,
                    label: "Next Wallpaper".into(),
                    hint: "Playlist".into(),
                    icon: 5,
                    checked: false,
                    danger: false,
                });
            }
            raw_rows.push(RowKind::Item {
                cmd: IDM_CLEAR_WALLPAPER,
                label: "Remove Wallpaper".into(),
                hint: "".into(),
                icon: 3,
                checked: false,
                danger: false,
            });
        } else {
            raw_rows.push(RowKind::Item {
                cmd: IDM_SET_WALLPAPER,
                label: "Set Wallpaper".into(),
                hint: if !ctx.last_wp_name.is_empty() {
                    "Restore".into()
                } else {
                    "Library".into()
                },
                icon: 7,
                checked: false,
                danger: false,
            });
        }
        raw_rows.push(RowKind::Separator);
        raw_rows.push(RowKind::SectionLabel("FRAME RATE LIMIT".into()));
        raw_rows.push(RowKind::Item {
            cmd: IDM_FPS_15,
            label: "15 FPS".into(),
            hint: "Eco".into(),
            icon: 4,
            checked: ctx.fps_limit <= 18,
            danger: false,
        });
        raw_rows.push(RowKind::Item {
            cmd: IDM_FPS_30,
            label: "30 FPS".into(),
            hint: "Balanced".into(),
            icon: 4,
            checked: (19..=36).contains(&ctx.fps_limit),
            danger: false,
        });
        raw_rows.push(RowKind::Item {
            cmd: IDM_FPS_60,
            label: "60 FPS".into(),
            hint: "Smooth".into(),
            icon: 4,
            checked: ctx.fps_limit > 36,
            danger: false,
        });
        raw_rows.push(RowKind::Separator);
        raw_rows.push(RowKind::Item {
            cmd: IDM_EXIT,
            label: "Exit Background Engine".into(),
            hint: "".into(),
            icon: 6,
            checked: false,
            danger: true,
        });

        let header_h = if ctx.show_resource_stats { 68.0f32 } else { 46.0f32 };
        let show_stats_timer = ctx.show_resource_stats;
        let mut y = header_h + 6.0;
        let mut rows = Vec::with_capacity(raw_rows.len());
        for r in raw_rows {
            let h = match r {
                RowKind::Item { .. } => 34.0,
                RowKind::Separator => 10.0,
                RowKind::SectionLabel(_) => 22.0,
            };
            rows.push((r, y, y + h));
            y += h;
        }
        let total_dip_w = 272.0f32;
        let total_dip_h = y + 8.0;

        let hinst = GetModuleHandleW(None).unwrap_or_default();
        POPUP_CLASS_REG.with(|reg| {
            if !*reg.borrow() {
                let cls = WNDCLASSW {
                    style: CS_HREDRAW | CS_VREDRAW | CS_DROPSHADOW,
                    lpfnWndProc: Some(fluent_popup_wnd_proc),
                    hInstance: hinst.into(),
                    lpszClassName: w!("LivelyDreamsFluentTrayMenu"),
                    ..Default::default()
                };
                let _ = RegisterClassW(&cls);
                *reg.borrow_mut() = true;
            }
        });

        let Ok(popup_hwnd) = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            w!("LivelyDreamsFluentTrayMenu"),
            PCWSTR::null(),
            WS_POPUP,
            0,
            0,
            10,
            10,
            owner_hwnd,
            None,
            hinst,
            None,
        ) else {
            return;
        };

        let dpi = GetDpiForWindow(popup_hwnd).max(96) as f32;
        let scale = dpi / 96.0;
        let px_w = (total_dip_w * scale).round() as i32;
        let px_h = (total_dip_h * scale).round() as i32;

        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let hmon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let work = if GetMonitorInfoW(hmon, &mut mi).as_bool() {
            mi.rcWork
        } else {
            RECT {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1040,
            }
        };

        let margin = (8.0 * scale).round() as i32;
        let mut x = pt.x - px_w / 2;
        let mut py = pt.y - px_h - margin;
        if x + px_w > work.right - margin {
            x = work.right - px_w - margin;
        }
        if x < work.left + margin {
            x = work.left + margin;
        }
        if py < work.top + margin {
            py = (pt.y + margin).min(work.bottom - px_h - margin);
        }
        if py + px_h > work.bottom - margin {
            py = work.bottom - px_h - margin;
        }

        let pal = palette_for(&ctx.active_theme, &ctx.accent_hex);

        let dark_val: i32 = if pal.is_dark { 1 } else { 0 };
        let _ = DwmSetWindowAttribute(
            popup_hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark_val as *const i32 as *const c_void,
            4,
        );
        let corner_pref = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            popup_hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &corner_pref as *const _ as *const c_void,
            std::mem::size_of_val(&corner_pref) as u32,
        );
        let _ = DwmSetWindowAttribute(
            popup_hwnd,
            DWMWA_BORDER_COLOR,
            &pal.border_colref as *const u32 as *const c_void,
            4,
        );

        POPUP.with(|cell| {
            *cell.borrow_mut() = Some(FluentPopupState {
                owner_hwnd,
                popup_hwnd,
                ctx,
                pal,
                rows,
                hover_idx: -1,
                tracking_mouse: false,
                dpi_scale: scale,
                d2d,
                _dwrite: dwrite,
                rt: None,
                fmt_title,
                fmt_sub,
                fmt_item,
                fmt_hint,
                fmt_sec,
            });
        });

        let _ = SetWindowPos(
            popup_hwnd,
            HWND_TOPMOST,
            x,
            py,
            px_w,
            px_h,
            SWP_SHOWWINDOW,
        );
        let _ = ShowWindow(popup_hwnd, SW_SHOW);
        let _ = SetForegroundWindow(popup_hwnd);
        if show_stats_timer {
            let _ = SetTimer(popup_hwnd, TIMER_TRAY_LIVE, 1000, None);
        }
        let _ = InvalidateRect(popup_hwnd, None, false);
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

unsafe fn draw_txt(
    rt: &ID2D1HwndRenderTarget,
    s: &str,
    fmt: &IDWriteTextFormat,
    br: &ID2D1SolidColorBrush,
    l: f32,
    t: f32,
    r: f32,
    b: f32,
) {
    let w: Vec<u16> = s.encode_utf16().collect();
    let rc = D2D_RECT_F {
        left: l,
        top: t,
        right: r,
        bottom: b,
    };
    rt.DrawText(
        &w,
        fmt,
        &rc,
        br,
        D2D1_DRAW_TEXT_OPTIONS_CLIP,
        DWRITE_MEASURING_MODE_NATURAL,
    );
}

unsafe fn draw_row_icon(
    rt: &ID2D1HwndRenderTarget,
    icon: u8,
    checked: bool,
    cx: f32,
    cy: f32,
    br: &ID2D1SolidColorBrush,
    accent: &ID2D1SolidColorBrush,
) {
    match icon {
        0 => {
            // Window / Open Studio icon
            let rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: cx - 6.0,
                    top: cy - 5.5,
                    right: cx + 6.0,
                    bottom: cy + 5.5,
                },
                radiusX: 2.0,
                radiusY: 2.0,
            };
            rt.DrawRoundedRectangle(&rr, accent, 1.5, None);
            rt.DrawLine(
                D2D_POINT_2F { x: cx - 6.0, y: cy - 1.5 },
                D2D_POINT_2F { x: cx + 6.0, y: cy - 1.5 },
                accent,
                1.3,
                None,
            );
        }
        1 => {
            // Pause bars
            rt.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: cx - 4.2,
                        top: cy - 5.0,
                        right: cx - 1.4,
                        bottom: cy + 5.0,
                    },
                    radiusX: 1.0,
                    radiusY: 1.0,
                },
                br,
            );
            rt.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: cx + 1.4,
                        top: cy - 5.0,
                        right: cx + 4.2,
                        bottom: cy + 5.0,
                    },
                    radiusX: 1.0,
                    radiusY: 1.0,
                },
                br,
            );
        }
        2 => {
            // Play triangle (3 crisp lines)
            let p1 = D2D_POINT_2F { x: cx - 3.5, y: cy - 5.0 };
            let p2 = D2D_POINT_2F { x: cx + 5.0, y: cy };
            let p3 = D2D_POINT_2F { x: cx - 3.5, y: cy + 5.0 };
            rt.DrawLine(p1, p2, accent, 1.8, None);
            rt.DrawLine(p2, p3, accent, 1.8, None);
            rt.DrawLine(p3, p1, accent, 1.8, None);
        }
        3 => {
            // Clear / Stop square
            let rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: cx - 4.5,
                    top: cy - 4.5,
                    right: cx + 4.5,
                    bottom: cy + 4.5,
                },
                radiusX: 1.5,
                radiusY: 1.5,
            };
            rt.DrawRoundedRectangle(&rr, br, 1.5, None);
        }
        4 => {
            // Radio dot
            let outer = D2D1_ELLIPSE {
                point: D2D_POINT_2F { x: cx, y: cy },
                radiusX: 5.5,
                radiusY: 5.5,
            };
            rt.DrawEllipse(&outer, if checked { accent } else { br }, 1.4, None);
            if checked {
                let inner = D2D1_ELLIPSE {
                    point: D2D_POINT_2F { x: cx, y: cy },
                    radiusX: 2.8,
                    radiusY: 2.8,
                };
                rt.FillEllipse(&inner, accent);
            }
        }
        5 => {
            // Skip-Next icon (play triangle + vertical bar)
            let p1 = D2D_POINT_2F { x: cx - 4.8, y: cy - 4.6 };
            let p2 = D2D_POINT_2F { x: cx + 2.0, y: cy };
            let p3 = D2D_POINT_2F { x: cx - 4.8, y: cy + 4.6 };
            rt.DrawLine(p1, p2, accent, 1.7, None);
            rt.DrawLine(p2, p3, accent, 1.7, None);
            rt.DrawLine(p3, p1, accent, 1.7, None);
            rt.DrawLine(
                D2D_POINT_2F { x: cx + 4.6, y: cy - 4.8 },
                D2D_POINT_2F { x: cx + 4.6, y: cy + 4.8 },
                accent,
                1.7,
                None,
            );
        }
        7 => {
            // Picture-frame / Set Wallpaper icon
            let rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: cx - 5.8,
                    top: cy - 4.8,
                    right: cx + 5.8,
                    bottom: cy + 4.8,
                },
                radiusX: 1.8,
                radiusY: 1.8,
            };
            rt.DrawRoundedRectangle(&rr, accent, 1.5, None);
            rt.DrawLine(
                D2D_POINT_2F { x: cx - 3.8, y: cy + 2.8 },
                D2D_POINT_2F { x: cx - 1.0, y: cy - 0.5 },
                accent,
                1.3,
                None,
            );
            rt.DrawLine(
                D2D_POINT_2F { x: cx - 1.0, y: cy - 0.5 },
                D2D_POINT_2F { x: cx + 1.4, y: cy + 1.8 },
                accent,
                1.3,
                None,
            );
            rt.DrawLine(
                D2D_POINT_2F { x: cx + 1.4, y: cy + 1.8 },
                D2D_POINT_2F { x: cx + 3.8, y: cy - 0.8 },
                accent,
                1.3,
                None,
            );
        }
        _ => {
            // Power / Exit icon
            let ring = D2D1_ELLIPSE {
                point: D2D_POINT_2F { x: cx, y: cy + 0.8 },
                radiusX: 5.0,
                radiusY: 5.0,
            };
            rt.DrawEllipse(&ring, br, 1.5, None);
            rt.DrawLine(
                D2D_POINT_2F { x: cx, y: cy - 6.0 },
                D2D_POINT_2F { x: cx, y: cy - 0.5 },
                br,
                1.6,
                None,
            );
        }
    }
}

fn paint_fluent_popup(hwnd: HWND) {
    POPUP.with(|cell| {
        let mut borrow = cell.borrow_mut();
        let Some(st) = borrow.as_mut() else { return };
        unsafe {
            let mut cr = RECT::default();
            let _ = GetClientRect(hwnd, &mut cr);
            let pw = (cr.right - cr.left).max(16) as u32;
            let ph = (cr.bottom - cr.top).max(16) as u32;

            if st.rt.is_none() {
                let dpi = 96.0 * st.dpi_scale;
                let props = D2D1_RENDER_TARGET_PROPERTIES {
                    r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                    pixelFormat: D2D1_PIXEL_FORMAT {
                        format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        alphaMode: D2D1_ALPHA_MODE_IGNORE,
                    },
                    dpiX: dpi,
                    dpiY: dpi,
                    ..Default::default()
                };
                let hp = D2D1_HWND_RENDER_TARGET_PROPERTIES {
                    hwnd,
                    pixelSize: D2D_SIZE_U {
                        width: pw,
                        height: ph,
                    },
                    presentOptions: D2D1_PRESENT_OPTIONS_NONE,
                };
                st.rt = st.d2d.CreateHwndRenderTarget(&props, &hp).ok();
            }

            let Some(rt) = &st.rt else { return };
            let wf = pw as f32 / st.dpi_scale;
            let p = st.pal;

            rt.BeginDraw();
            rt.Clear(Some(&col(p.bg, 1.0)));

            let br_card = rt.CreateSolidColorBrush(&col(p.card, 1.0), None).unwrap();
            let br_hover = rt.CreateSolidColorBrush(&col(p.hover, 1.0), None).unwrap();
            let br_border = rt.CreateSolidColorBrush(&col(p.border, 1.0), None).unwrap();
            let br_sep = rt.CreateSolidColorBrush(&col(p.sep, 1.0), None).unwrap();
            let br_txt = rt.CreateSolidColorBrush(&col(p.text, 1.0), None).unwrap();
            let br_sub = rt.CreateSolidColorBrush(&col(p.sub, 1.0), None).unwrap();
            let br_acc = rt.CreateSolidColorBrush(&col(p.accent, 1.0), None).unwrap();
            let br_danger = rt.CreateSolidColorBrush(&col(p.danger, 1.0), None).unwrap();
            let br_danger_bg = rt.CreateSolidColorBrush(&col(p.danger, 0.14), None).unwrap();
            let br_status = rt
                .CreateSolidColorBrush(
                    &col(
                        if !st.ctx.has_live_wp {
                            p.sub
                        } else if st.ctx.paused {
                            p.amber
                        } else {
                            p.green
                        },
                        1.0,
                    ),
                    None,
                )
                .unwrap();

            // Header Telemetry Card (compact status-only header when Resource Stats are hidden)
            let hdr_bottom = if st.ctx.show_resource_stats { 64.0 } else { 44.0 };
            let hdr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: 8.0,
                    top: 8.0,
                    right: wf - 8.0,
                    bottom: hdr_bottom,
                },
                radiusX: 8.0,
                radiusY: 8.0,
            };
            rt.FillRoundedRectangle(&hdr, &br_card);
            rt.DrawRoundedRectangle(&hdr, &br_border, 1.0, None);

            // Live status dot + title
            let title_cy = if st.ctx.show_resource_stats { 24.0 } else { 26.0 };
            rt.FillEllipse(
                &D2D1_ELLIPSE {
                    point: D2D_POINT_2F { x: 22.0, y: title_cy },
                    radiusX: 3.8,
                    radiusY: 3.8,
                },
                &br_status,
            );
            let title = if !st.ctx.has_live_wp
                || st.ctx.active_wp_name.is_empty()
                || st.ctx.active_wp_name == "None"
            {
                "No Active Wallpaper".to_string()
            } else {
                st.ctx.active_wp_name.clone()
            };
            let title_top = if st.ctx.show_resource_stats { 14.0 } else { 15.0 };
            draw_txt(rt, &title, &st.fmt_title, &br_txt, 32.0, title_top, wf - 16.0, title_top + 22.0);

            if st.ctx.show_resource_stats {
                let stats = format!(
                    "{:.1} MB  ·  {:.1}% CPU  ·  {:.1}% GPU",
                    st.ctx.ram_mb, st.ctx.cpu_pct, st.ctx.gpu_pct
                );
                draw_txt(rt, &stats, &st.fmt_sub, &br_sub, 18.0, 36.0, wf - 16.0, 56.0);
            }

            // Menu Rows
            for (idx, (kind, y0, y1)) in st.rows.iter().enumerate() {
                match kind {
                    RowKind::Separator => {
                        let mid = (*y0 + *y1) * 0.5;
                        rt.DrawLine(
                            D2D_POINT_2F { x: 12.0, y: mid },
                            D2D_POINT_2F { x: wf - 12.0, y: mid },
                            &br_sep,
                            1.0,
                            None,
                        );
                    }
                    RowKind::SectionLabel(txt) => {
                        draw_txt(rt, txt, &st.fmt_sec, &br_sub, 16.0, *y0, wf - 16.0, *y1);
                    }
                    RowKind::Item {
                        label,
                        hint,
                        icon,
                        checked,
                        danger,
                        ..
                    } => {
                        let hovered = st.hover_idx == idx as i32;
                        if hovered {
                            let bg_rr = D2D1_ROUNDED_RECT {
                                rect: D2D_RECT_F {
                                    left: 7.0,
                                    top: *y0 + 1.0,
                                    right: wf - 7.0,
                                    bottom: *y1 - 1.0,
                                },
                                radiusX: 6.0,
                                radiusY: 6.0,
                            };
                            rt.FillRoundedRectangle(
                                &bg_rr,
                                if *danger { &br_danger_bg } else { &br_hover },
                            );
                        }
                        let cy = (*y0 + *y1) * 0.5;
                        let icon_br = if *danger {
                            &br_danger
                        } else if *checked {
                            &br_acc
                        } else {
                            &br_sub
                        };
                        let txt_br = if *danger {
                            &br_danger
                        } else if *checked {
                            &br_txt
                        } else {
                            &br_txt
                        };
                        draw_row_icon(rt, *icon, *checked, 24.0, cy, icon_br, &br_acc);
                        draw_txt(rt, label, &st.fmt_item, txt_br, 40.0, *y0, wf - 66.0, *y1);
                        if !hint.is_empty() {
                            draw_txt(
                                rt,
                                hint,
                                &st.fmt_hint,
                                if *checked { &br_acc } else { &br_sub },
                                wf - 84.0,
                                *y0,
                                wf - 16.0,
                                *y1,
                            );
                        }
                    }
                }
            }

            if rt.EndDraw(None, None).is_err() {
                st.rt = None;
            }
        }
    });
}

fn find_next_selectable(rows: &[(RowKind, f32, f32)], cur: i32, dir: i32) -> i32 {
    if rows.is_empty() {
        return -1;
    }
    let len = rows.len() as i32;
    let mut i = if cur < 0 {
        if dir > 0 { 0 } else { len - 1 }
    } else {
        (cur + dir).rem_euclid(len)
    };
    for _ in 0..len {
        if matches!(rows[i as usize].0, RowKind::Item { .. }) {
            return i;
        }
        i = (i + dir).rem_euclid(len);
    }
    -1
}

unsafe extern "system" fn fluent_popup_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let _ = BeginPaint(hwnd, &mut ps);
            paint_fluent_popup(hwnd);
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let py = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let mut changed = false;
            POPUP.with(|cell| {
                if let Some(st) = cell.borrow_mut().as_mut() {
                    if !st.tracking_mouse {
                        let mut tme = TRACKMOUSEEVENT {
                            cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                            dwFlags: TME_LEAVE,
                            hwndTrack: hwnd,
                            dwHoverTime: 0,
                        };
                        let _ = TrackMouseEvent(&mut tme);
                        st.tracking_mouse = true;
                    }
                    let dip_y = py / st.dpi_scale;
                    let mut hit = -1;
                    for (i, (k, y0, y1)) in st.rows.iter().enumerate() {
                        if matches!(k, RowKind::Item { .. }) && dip_y >= *y0 && dip_y < *y1 {
                            hit = i as i32;
                            break;
                        }
                    }
                    if st.hover_idx != hit {
                        st.hover_idx = hit;
                        changed = true;
                    }
                }
            });
            if changed {
                let _ = InvalidateRect(hwnd, None, false);
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            POPUP.with(|cell| {
                if let Some(st) = cell.borrow_mut().as_mut() {
                    st.tracking_mouse = false;
                    st.hover_idx = -1;
                }
            });
            let _ = InvalidateRect(hwnd, None, false);
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let py = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let cmd_and_owner = POPUP.with(|cell| {
                let borrow = cell.borrow();
                let st = borrow.as_ref()?;
                let dip_y = py / st.dpi_scale;
                for (k, y0, y1) in &st.rows {
                    if dip_y >= *y0 && dip_y < *y1 {
                        if let RowKind::Item { cmd, .. } = k {
                            return Some((*cmd, st.owner_hwnd));
                        }
                    }
                }
                None
            });
            dismiss_fluent_popup();
            if let Some((cmd, owner)) = cmd_and_owner {
                let _ = PostMessageW(owner, WM_COMMAND, WPARAM(cmd as usize), LPARAM(0));
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = wparam.0 as u16;
            if vk == VK_ESCAPE.0 {
                dismiss_fluent_popup();
                return LRESULT(0);
            }
            if vk == VK_UP.0 || vk == VK_DOWN.0 {
                let dir = if vk == VK_DOWN.0 { 1 } else { -1 };
                POPUP.with(|cell| {
                    if let Some(st) = cell.borrow_mut().as_mut() {
                        st.hover_idx = find_next_selectable(&st.rows, st.hover_idx, dir);
                    }
                });
                let _ = InvalidateRect(hwnd, None, false);
                return LRESULT(0);
            }
            if vk == VK_RETURN.0 {
                let cmd_and_owner = POPUP.with(|cell| {
                    let borrow = cell.borrow();
                    let st = borrow.as_ref()?;
                    let idx = st.hover_idx;
                    if idx >= 0 {
                        if let Some((RowKind::Item { cmd, .. }, _, _)) = st.rows.get(idx as usize) {
                            return Some((*cmd, st.owner_hwnd));
                        }
                    }
                    None
                });
                dismiss_fluent_popup();
                if let Some((cmd, owner)) = cmd_and_owner {
                    let _ = PostMessageW(owner, WM_COMMAND, WPARAM(cmd as usize), LPARAM(0));
                }
                return LRESULT(0);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_ACTIVATE => {
            if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE {
                dismiss_fluent_popup();
            }
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == TIMER_TRAY_LIVE {
                let owner = POPUP.with(|cell| cell.borrow().as_ref().map(|s| s.owner_hwnd));
                if let Some(o) = owner {
                    let _ = PostMessageW(o, WM_TRAY_REFRESH, WPARAM(0), LPARAM(0));
                }
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            let _ = KillTimer(hwnd, TIMER_TRAY_LIVE);
            POPUP.with(|cell| {
                let _ = cell.borrow_mut().take();
            });
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
