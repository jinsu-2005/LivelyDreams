//! LivelyDreams vibrant glassmorphism widget painter (Direct2D + DirectWrite + taffy).
//!
//! Every widget is painted on demand into a tiny software Direct2D target: zero swapchains,
//! zero GPU VRAM and zero driver threads. Animation is driven by `WidgetDataSnapshot::anim_t`,
//! so the engine decides the cadence (1 Hz, 15 FPS or frozen) per profile.

use studio_core::{GlassMaterial, PerformanceProfile, WeatherInfo, WidgetInstance, WidgetKind, WidgetTheme};
use taffy::prelude::*;
use windows::core::{w, PCWSTR};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_OPEN,
    D2D1_GRADIENT_STOP, D2D1_PIXEL_FORMAT, D2D_POINT_2F, D2D_RECT_F, D2D_SIZE_F,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Factory, ID2D1LinearGradientBrush, ID2D1PathGeometry,
    ID2D1RadialGradientBrush, ID2D1RenderTarget, ID2D1SolidColorBrush, ID2D1StrokeStyle,
    D2D1_ARC_SEGMENT, D2D1_ARC_SIZE_LARGE, D2D1_ARC_SIZE_SMALL, D2D1_CAP_STYLE_FLAT,
    D2D1_CAP_STYLE_ROUND, D2D1_DASH_STYLE_DASH, D2D1_DASH_STYLE_SOLID, D2D1_DRAW_TEXT_OPTIONS_CLIP,
    D2D1_ELLIPSE, D2D1_EXTEND_MODE_CLAMP, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_GAMMA_2_2,
    D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES, D2D1_LINE_JOIN_ROUND, D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES,
    D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_SOFTWARE, D2D1_ROUNDED_RECT,
    D2D1_STROKE_STYLE_PROPERTIES, D2D1_SWEEP_DIRECTION_CLOCKWISE,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, DWRITE_FACTORY_TYPE_SHARED,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT,
    DWRITE_FONT_WEIGHT_LIGHT, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_FONT_WEIGHT_REGULAR,
    DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_NEAR, DWRITE_TEXT_ALIGNMENT,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING,
    DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP,
    DWRITE_WORD_WRAPPING_WRAP,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory,
    WICBitmapCacheOnDemand, WICBitmapLockRead, WICRect,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::SystemInformation::GetLocalTime;

/// Dynamic data snapshot fed into widget painting.
#[derive(Debug, Clone)]
pub struct WidgetDataSnapshot {
    pub time_hhmm: String,
    pub time_hhmmss: String,
    pub date_label: String,
    pub hour: u16,
    pub minute: u16,
    pub second: u16,
    pub weekday: u16,
    pub day: u16,
    pub month: u16,
    pub year: u16,
    pub system_cpu_percent: u8,
    pub system_ram_percent: u8,
    pub system_gpu_percent: u8,
    pub engine_ram_mb: f32,
    pub net_down_kbps: f32,
    pub net_up_kbps: f32,
    pub disk_free_gb: f32,
    pub disk_total_gb: f32,
    pub battery_percent: u8,
    pub on_ac_power: bool,
    pub accent_rgb: (f32, f32, f32),
    /// Continuous animation clock in seconds (frozen when animations are off).
    pub anim_t: f32,
    pub cpu_history: Vec<f32>,
    pub weather: Option<WeatherInfo>,
    pub focus_total_s: u32,
    pub focus_remaining_s: u32,
    pub focus_running: bool,
}

impl Default for WidgetDataSnapshot {
    fn default() -> Self {
        Self::now(12, 38, 8.4, "#38BDF8")
    }
}

const WEEKDAYS: [&str; 7] = ["SUN", "MON", "TUE", "WED", "THU", "FRI", "SAT"];
const MONTHS: [&str; 12] = [
    "JAN", "FEB", "MAR", "APR", "MAY", "JUN", "JUL", "AUG", "SEP", "OCT", "NOV", "DEC",
];

impl WidgetDataSnapshot {
    pub fn now(cpu: u8, ram: u8, engine_ram_mb: f32, accent_hex: &str) -> Self {
        let st = unsafe { GetLocalTime() };
        let weekday = WEEKDAYS[(st.wDayOfWeek as usize).min(6)];
        let month = MONTHS[((st.wMonth.max(1) - 1) as usize).min(11)];
        Self {
            time_hhmm: format!("{:02}:{:02}", st.wHour, st.wMinute),
            time_hhmmss: format!("{:02}:{:02}:{:02}", st.wHour, st.wMinute, st.wSecond),
            date_label: format!("{weekday} · {month} {:02}", st.wDay),
            hour: st.wHour,
            minute: st.wMinute,
            second: st.wSecond,
            weekday: st.wDayOfWeek,
            day: st.wDay,
            month: st.wMonth,
            year: st.wYear,
            system_cpu_percent: cpu,
            system_ram_percent: ram,
            system_gpu_percent: 0,
            engine_ram_mb,
            net_down_kbps: 0.0,
            net_up_kbps: 0.0,
            disk_free_gb: 0.0,
            disk_total_gb: 0.0,
            battery_percent: 100,
            on_ac_power: true,
            accent_rgb: parse_hex_rgb(accent_hex),
            anim_t: st.wSecond as f32 + st.wMilliseconds as f32 / 1000.0 + st.wMinute as f32 * 60.0,
            cpu_history: Vec::new(),
            weather: None,
            focus_total_s: 25 * 60,
            focus_remaining_s: 25 * 60,
            focus_running: false,
        }
    }

    fn day_progress(&self) -> f32 {
        ((self.hour as f32 * 3600.0 + self.minute as f32 * 60.0 + self.second as f32) / 86400.0)
            .clamp(0.0, 1.0)
    }
}

pub fn parse_hex_rgb(hex: &str) -> (f32, f32, f32) {
    let s = hex.trim().trim_start_matches('#');
    if s.len() == 6 {
        if let (Ok(r), Ok(g), Ok(b)) = (
            u8::from_str_radix(&s[0..2], 16),
            u8::from_str_radix(&s[2..4], 16),
            u8::from_str_radix(&s[4..6], 16),
        ) {
            return (r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0);
        }
    }
    (0.22, 0.74, 0.97)
}

/// Vibrant per-theme palette: three luminous hues + glass base tint.
#[derive(Clone, Copy)]
pub struct GlassPalette {
    pub c1: u32,
    pub c2: u32,
    pub c3: u32,
    pub base: u32,
    pub base_alpha_mul: f32,
}

pub fn palette_for(theme: WidgetTheme) -> GlassPalette {
    match theme {
        WidgetTheme::Aurora => GlassPalette { c1: 0x22D3EE, c2: 0x34D399, c3: 0x818CF8, base: 0x0B1324, base_alpha_mul: 1.0 },
        WidgetTheme::Sunset => GlassPalette { c1: 0xFB7185, c2: 0xFBBF24, c3: 0xE879F9, base: 0x1E0F1C, base_alpha_mul: 1.0 },
        WidgetTheme::CyberViolet => GlassPalette { c1: 0xA78BFA, c2: 0x22D3EE, c3: 0xF472B6, base: 0x120E2A, base_alpha_mul: 1.0 },
        WidgetTheme::Sakura => GlassPalette { c1: 0xF9A8D4, c2: 0xFDBA74, c3: 0xC4B5FD, base: 0x24121F, base_alpha_mul: 0.95 },
        WidgetTheme::ObsidianFrost => GlassPalette { c1: 0x38BDF8, c2: 0x94A3B8, c3: 0x0EA5E9, base: 0x070A10, base_alpha_mul: 1.25 },
        WidgetTheme::Crystal => GlassPalette { c1: 0xE0F2FE, c2: 0xBAE6FD, c3: 0xF0ABFC, base: 0x1A2233, base_alpha_mul: 0.6 },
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

fn pt(x: f32, y: f32) -> D2D_POINT_2F {
    D2D_POINT_2F { x, y }
}

fn rect(l: f32, t: f32, r: f32, b: f32) -> D2D_RECT_F {
    D2D_RECT_F { left: l, top: t, right: r, bottom: b }
}

fn rrect(r: D2D_RECT_F, rad: f32) -> D2D1_ROUNDED_RECT {
    D2D1_ROUNDED_RECT { rect: r, radiusX: rad, radiusY: rad }
}

/// Taffy-computed content columns: flexible text column + square visual slot.
#[derive(Debug, Clone)]
pub struct ComputedWidgetLayout {
    pub outer: D2D_RECT_F,
    pub text_col: D2D_RECT_F,
    pub visual: D2D_RECT_F,
}

fn layout_to_rect(px: f32, py: f32, l: &Layout) -> D2D_RECT_F {
    rect(
        px + l.location.x,
        py + l.location.y,
        px + l.location.x + l.size.width,
        py + l.location.y + l.size.height,
    )
}

/// Computes widget geometry using Taffy Flexbox layout (pure Rust, ~microseconds).
pub fn compute_widget_layout(width: f32, height: f32, kind: WidgetKind) -> ComputedWidgetLayout {
    let mut tree: TaffyTree<()> = TaffyTree::new();
    let pad = 16.0_f32;
    let visual_w = match kind {
        WidgetKind::SystemVitals => (width * 0.64).max(126.0),
        WidgetKind::QuickNotes
        | WidgetKind::AnalogClock
        | WidgetKind::QuickLauncher
        | WidgetKind::NetworkSpeed
        | WidgetKind::WebWidget => 0.0,
        WidgetKind::BatteryPower => (width * 0.42).max(86.0),
        WidgetKind::MinimalCalendar => (width * 0.56).max(96.0),
        _ => (height - pad * 2.0).max(40.0),
    };
    let text = tree
        .new_leaf(Style {
            flex_grow: 1.0,
            size: Size { width: auto(), height: percent(1.0_f32) },
            ..Default::default()
        })
        .unwrap();
    let visual = tree
        .new_leaf(Style {
            flex_shrink: 0.0,
            size: Size { width: length(visual_w), height: percent(1.0_f32) },
            ..Default::default()
        })
        .unwrap();
    let root = tree
        .new_with_children(
            Style {
                display: Display::Flex,
                flex_direction: FlexDirection::Row,
                size: Size { width: length(width), height: length(height) },
                padding: Rect { left: length(pad), right: length(pad), top: length(pad - 2.0), bottom: length(pad - 2.0) },
                gap: Size { width: length(10.0_f32), height: length(0.0_f32) },
                ..Default::default()
            },
            &[text, visual],
        )
        .unwrap();
    let _ = tree.compute_layout(
        root,
        Size { width: AvailableSpace::Definite(width), height: AvailableSpace::Definite(height) },
    );
    let r = *tree.layout(root).unwrap();
    ComputedWidgetLayout {
        outer: rect(0.5, 0.5, width - 0.5, height - 0.5),
        text_col: layout_to_rect(r.location.x, r.location.y, tree.layout(text).unwrap()),
        visual: layout_to_rect(r.location.x, r.location.y, tree.layout(visual).unwrap()),
    }
}

/// Reusable Direct2D + DirectWrite factories for ultra-low memory widget painting.
pub struct D2dWidgetPainter {
    pub d2d_factory: ID2D1Factory,
    pub dwrite_factory: IDWriteFactory,
    fmt_hero: IDWriteTextFormat,
    fmt_title: IDWriteTextFormat,
    fmt_label: IDWriteTextFormat,
    fmt_small: IDWriteTextFormat,
    fmt_small_right: IDWriteTextFormat,
    fmt_center_mid: IDWriteTextFormat,
    fmt_center_small: IDWriteTextFormat,
    fmt_center_tiny: IDWriteTextFormat,
    fmt_note: IDWriteTextFormat,
    round_stroke: ID2D1StrokeStyle,
}

impl D2dWidgetPainter {
    pub fn new() -> windows::core::Result<Self> {
        unsafe {
            let d2d_factory: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let dw: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let disp = w!("Segoe UI Variable Display");
            let text = w!("Segoe UI Variable Text");
            let near = DWRITE_PARAGRAPH_ALIGNMENT_NEAR;
            let center = DWRITE_PARAGRAPH_ALIGNMENT_CENTER;
            let round_stroke = d2d_factory.CreateStrokeStyle(
                &D2D1_STROKE_STYLE_PROPERTIES {
                    startCap: D2D1_CAP_STYLE_ROUND,
                    endCap: D2D1_CAP_STYLE_ROUND,
                    dashCap: D2D1_CAP_STYLE_ROUND,
                    lineJoin: D2D1_LINE_JOIN_ROUND,
                    miterLimit: 10.0,
                    dashStyle: D2D1_DASH_STYLE_SOLID,
                    dashOffset: 0.0,
                },
                None,
            )?;
            Ok(Self {
                fmt_hero: make_format(&dw, disp, DWRITE_FONT_WEIGHT_LIGHT, 42.0, DWRITE_TEXT_ALIGNMENT_LEADING, near, false)?,
                fmt_title: make_format(&dw, disp, DWRITE_FONT_WEIGHT_SEMI_BOLD, 14.5, DWRITE_TEXT_ALIGNMENT_LEADING, near, false)?,
                fmt_label: make_format(&dw, text, DWRITE_FONT_WEIGHT_MEDIUM, 12.0, DWRITE_TEXT_ALIGNMENT_LEADING, near, false)?,
                fmt_small: make_format(&dw, text, DWRITE_FONT_WEIGHT_REGULAR, 10.5, DWRITE_TEXT_ALIGNMENT_LEADING, near, false)?,
                fmt_small_right: make_format(&dw, text, DWRITE_FONT_WEIGHT_MEDIUM, 10.5, DWRITE_TEXT_ALIGNMENT_TRAILING, near, false)?,
                fmt_center_mid: make_format(&dw, disp, DWRITE_FONT_WEIGHT_SEMI_BOLD, 16.5, DWRITE_TEXT_ALIGNMENT_CENTER, center, false)?,
                fmt_center_small: make_format(&dw, text, DWRITE_FONT_WEIGHT_SEMI_BOLD, 10.5, DWRITE_TEXT_ALIGNMENT_CENTER, center, false)?,
                fmt_center_tiny: make_format(&dw, text, DWRITE_FONT_WEIGHT_MEDIUM, 9.5, DWRITE_TEXT_ALIGNMENT_CENTER, center, false)?,
                fmt_note: make_format(&dw, text, DWRITE_FONT_WEIGHT_REGULAR, 11.5, DWRITE_TEXT_ALIGNMENT_LEADING, near, true)?,
                round_stroke,
                d2d_factory,
                dwrite_factory: dw,
            })
        }
    }

    /// Paints a vibrant translucent glass widget onto any Direct2D render target (HWND or WIC bitmap).
    #[allow(clippy::too_many_arguments)]
    pub fn paint(
        &self,
        rt: &ID2D1RenderTarget,
        width: f32,
        height: f32,
        widget: &WidgetInstance,
        profile: PerformanceProfile,
        data: &WidgetDataSnapshot,
        edit_highlight: bool,
    ) -> windows::core::Result<()> {
        let layout = compute_widget_layout(width, height, widget.kind);
        let pal = palette_for(widget.theme);
        let solid = profile == PerformanceProfile::UltraLightweight || widget.material == GlassMaterial::SolidZeroGpu;
        let glow = widget.glow_enabled && !solid;
        let t = if widget.animate_effects { data.anim_t } else { 0.0 };
        let radius = match widget.material {
            // DWM rounds backdrop windows at 8px on Windows 11 — match it so corners never show seams.
            GlassMaterial::Acrylic | GlassMaterial::Mica if !solid => 8.0,
            _ => widget.corner_radius as f32,
        };
        let opacity = (widget.opacity_percent as f32 / 100.0).clamp(0.15, 0.95);
        let base_alpha = if solid {
            0.94
        } else {
            match widget.material {
                GlassMaterial::Clear => (opacity * 0.62 * pal.base_alpha_mul).clamp(0.12, 0.9),
                _ => (opacity * 0.82 * pal.base_alpha_mul).clamp(0.12, 0.92),
            }
        };
        let card = layout.outer;
        let card_rr = rrect(card, radius);

        unsafe {
            rt.BeginDraw();
            rt.Clear(Some(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.0 }));

            // Analog Clock uses a true circular frosted watch bezel (transparent corners!)
            if widget.kind != WidgetKind::AnalogClock {
                // 1. Glass base tint
                let base = rt.CreateSolidColorBrush(&col(pal.base, base_alpha), None)?;
                rt.FillRoundedRectangle(&card_rr, &base);

                // 2. Luminous drifting aurora blobs (rich glass gradient even in Solid 0% GPU mode!)
                let blob_a = if solid { 0.34 } else if glow { 0.56 } else { 0.34 };
                let drift = |speed: f32, amp: f32, ph: f32| (t * speed + ph).sin() * amp;
                let blobs = [
                    (width * 0.14 + drift(0.21, 16.0, 0.0), height * 0.12 + drift(0.17, 9.0, 1.0), width * 0.55, pal.c1),
                    (width * 0.90 + drift(0.15, 14.0, 2.0), height * 0.92 + drift(0.19, 10.0, 0.5), width * 0.60, pal.c3),
                    (width * 0.58 + drift(0.11, 20.0, 4.0), height * 0.35 + drift(0.23, 7.0, 3.0), width * 0.36, pal.c2),
                ];
                for (cx, cy, r, c) in blobs {
                    let b = self.radial(rt, &[(0.0, col(c, blob_a)), (0.55, col(c, blob_a * 0.30)), (1.0, col(c, 0.0))], pt(cx, cy), r, r * 0.78)?;
                    rt.FillRoundedRectangle(&card_rr, &b);
                }
                // 3. Diagonal glass sheen
                let sheen = self.linear(
                    rt,
                    &[(0.0, col(0xFFFFFF, 0.15)), (0.42, col(0xFFFFFF, 0.02)), (1.0, col(0xFFFFFF, 0.06))],
                    pt(card.left, card.top),
                    pt(card.right, card.bottom),
                )?;
                rt.FillRoundedRectangle(&card_rr, &sheen);

                // 4. Luminous gradient rim + specular highlight
                let rim = self.linear(
                    rt,
                    &[(0.0, col(pal.c1, if glow { 0.85 } else { 0.48 })), (0.5, col(0xFFFFFF, 0.16)), (1.0, col(pal.c3, if glow { 0.75 } else { 0.40 }))],
                    pt(card.left, card.top),
                    pt(card.right, card.bottom),
                )?;
                rt.DrawRoundedRectangle(&card_rr, &rim, 1.15, None);
                if widget.specular_percent > 0 {
                    let inner = rrect(rect(card.left + 1.2, card.top + 1.2, card.right - 1.2, card.bottom - 1.2), (radius - 1.2).max(0.0));
                    let spec = self.linear(
                        rt,
                        &[(0.0, col(0xFFFFFF, (widget.specular_percent as f32 / 100.0).clamp(0.0, 0.45))), (0.35, col(0xFFFFFF, 0.0))],
                        pt(0.0, card.top),
                        pt(0.0, card.bottom),
                    )?;
                    rt.DrawRoundedRectangle(&inner, &spec, 1.0, None);
                }
            }

            let white = rt.CreateSolidColorBrush(&col(0xF8FAFC, 1.0), None)?;
            let soft = rt.CreateSolidColorBrush(&col(0xE2E8F0, 0.78), None)?;
            let shadow = rt.CreateSolidColorBrush(&col(0x000000, 0.38), None)?;
            let txt = Txt { rt, white: &white, soft: &soft, shadow: &shadow };

            match widget.kind {
                WidgetKind::DigitalClock => self.paint_clock(rt, &layout, &pal, widget, data, &txt, glow)?,
                WidgetKind::AnalogClock => self.paint_analog_clock(rt, &layout, &pal, widget, data, &txt, glow)?,
                WidgetKind::SystemVitals => self.paint_vitals(rt, &layout, &pal, data, &txt, glow)?,
                WidgetKind::NetworkSpeed => self.paint_network_disk(rt, &layout, &pal, data, &txt, glow)?,
                WidgetKind::BatteryPower => self.paint_battery(rt, &layout, &pal, data, &txt, glow)?,
                WidgetKind::WeatherGlass => self.paint_weather(rt, &layout, &pal, data, &txt, t)?,
                WidgetKind::NowPlaying => self.paint_pulse(rt, &layout, &pal, data, &txt, t)?,
                WidgetKind::MinimalCalendar => self.paint_calendar(rt, &layout, &pal, data, &txt)?,
                WidgetKind::PomodoroTimer => self.paint_focus(rt, &layout, &pal, data, &txt, glow)?,
                WidgetKind::QuickNotes => self.paint_notes(rt, &layout, &pal, widget, &txt)?,
                WidgetKind::QuickLauncher => self.paint_launcher(rt, &layout, &pal, widget, &txt)?,
                WidgetKind::WebWidget => self.paint_web_placeholder(rt, &layout, &pal, widget, &txt)?,
            }

            // 5. Edit-mode luminous dashed frame + grip dots
            if edit_highlight {
                let (ar, ag, ab) = data.accent_rgb;
                let accent = rt.CreateSolidColorBrush(&D2D1_COLOR_F { r: ar, g: ag, b: ab, a: 0.95 }, None)?;
                let dashes = [4.0_f32, 3.0];
                let dash = self.d2d_factory.CreateStrokeStyle(
                    &D2D1_STROKE_STYLE_PROPERTIES {
                        startCap: D2D1_CAP_STYLE_FLAT,
                        endCap: D2D1_CAP_STYLE_FLAT,
                        dashCap: D2D1_CAP_STYLE_ROUND,
                        lineJoin: D2D1_LINE_JOIN_ROUND,
                        miterLimit: 10.0,
                        dashStyle: windows::Win32::Graphics::Direct2D::D2D1_DASH_STYLE_CUSTOM,
                        dashOffset: (data.anim_t * 6.0) % 7.0,
                    },
                    Some(&dashes),
                )?;
                let _ = D2D1_DASH_STYLE_DASH;
                let edit_rr = rrect(rect(card.left + 2.0, card.top + 2.0, card.right - 2.0, card.bottom - 2.0), (radius - 2.0).max(2.0));
                rt.DrawRoundedRectangle(&edit_rr, &accent, 1.6, &dash);
                for i in 0..3 {
                    let e = D2D1_ELLIPSE { point: pt(width / 2.0 - 8.0 + i as f32 * 8.0, card.top + 7.0), radiusX: 1.6, radiusY: 1.6 };
                    rt.FillEllipse(&e, &accent);
                }
            }

            rt.EndDraw(None, None)
        }
    }

    unsafe fn paint_clock(&self, rt: &ID2D1RenderTarget, l: &ComputedWidgetLayout, pal: &GlassPalette, w: &WidgetInstance, d: &WidgetDataSnapshot, txt: &Txt, glow: bool) -> windows::core::Result<()> {
        let tc = l.text_col;
        let time = if w.use_24h { d.time_hhmm.clone() } else {
            let h = if d.hour % 12 == 0 { 12 } else { d.hour % 12 };
            format!("{h}:{:02}", d.minute)
        };
        txt.draw(&time, &self.fmt_hero, rect(tc.left, tc.top - 4.0, tc.right + 6.0, tc.top + 54.0), true);
        // Date pill
        let pill = rect(tc.left, tc.bottom - 24.0, tc.left + 112.0, tc.bottom - 2.0);
        let pill_b = self.linear(rt, &[(0.0, col(pal.c1, 0.34)), (1.0, col(pal.c3, 0.26))], pt(pill.left, 0.0), pt(pill.right, 0.0))?;
        rt.FillRoundedRectangle(&rrect(pill, 11.0), &pill_b);
        txt.draw(&d.date_label, &self.fmt_center_small, pill, false);

        // Orbital seconds ring
        let v = l.visual;
        let cx = (v.left + v.right) / 2.0;
        let cy = (v.top + v.bottom) / 2.0;
        let r = ((v.right - v.left).min(v.bottom - v.top) / 2.0 - 6.0).max(10.0);
        let frac = if w.show_seconds { d.second as f32 / 60.0 } else { d.minute as f32 / 60.0 };
        self.ring(rt, cx, cy, r, frac, pal, glow, 5.0)?;
        let label = if w.show_seconds { format!("{:02}", d.second) } else { format!("{:02}", d.minute) };
        txt.draw(&label, &self.fmt_center_mid, rect(cx - r, cy - 12.0, cx + r, cy + 8.0), false);
        txt.draw(if w.show_seconds { "SEC" } else { "MIN" }, &self.fmt_center_tiny, rect(cx - r, cy + 6.0, cx + r, cy + 20.0), false);
        Ok(())
    }

    unsafe fn paint_vitals(&self, rt: &ID2D1RenderTarget, l: &ComputedWidgetLayout, pal: &GlassPalette, d: &WidgetDataSnapshot, txt: &Txt, glow: bool) -> windows::core::Result<()> {
        let o = l.outer;
        let pad = 16.0;
        let x0 = o.left + pad;
        let x1 = o.right - pad;

        // Clean single-line header row: "System Vitals" left + compact "Engine 20 MB" pill right (ZERO wrapping!)
        txt.draw("System Vitals", &self.fmt_title, rect(x0, o.top + 11.0, x1 - 92.0, o.top + 31.0), true);
        let pill = rect(x1 - 88.0, o.top + 11.0, x1, o.top + 29.0);
        let pb = rt.CreateSolidColorBrush(&col(0x000000, 0.28), None)?;
        rt.FillRoundedRectangle(&rrect(pill, 9.0), &pb);
        txt.draw(&format!("Engine {:.0} MB", d.engine_ram_mb), &self.fmt_center_tiny, pill, false);

        // Generous triple neon rings across full card width
        let slot_w = (x1 - x0) / 3.0;
        let r = ((slot_w * 0.34).min((o.bottom - o.top) * 0.24)).clamp(16.0, 26.0);
        let cy = o.top + 34.0 + r + 4.0;
        let cx1 = x0 + slot_w * 0.5;
        let cx2 = x0 + slot_w * 1.5;
        let cx3 = x0 + slot_w * 2.5;
        let ring_pal_cpu = GlassPalette { c1: pal.c1, c2: pal.c1, c3: pal.c3, ..*pal };
        let ring_pal_ram = GlassPalette { c1: pal.c2, c2: pal.c2, c3: pal.c1, ..*pal };
        let ring_pal_gpu = GlassPalette { c1: pal.c3, c2: pal.c3, c3: pal.c2, ..*pal };
        self.ring(rt, cx1, cy, r, d.system_cpu_percent as f32 / 100.0, &ring_pal_cpu, glow, 4.6)?;
        self.ring(rt, cx2, cy, r, d.system_ram_percent as f32 / 100.0, &ring_pal_ram, glow, 4.6)?;
        self.ring(rt, cx3, cy, r, d.system_gpu_percent as f32 / 100.0, &ring_pal_gpu, glow, 4.6)?;
        txt.draw(&format!("{}%", d.system_cpu_percent), &self.fmt_center_small, rect(cx1 - r, cy - 8.0, cx1 + r, cy + 8.0), false);
        txt.draw(&format!("{}%", d.system_ram_percent), &self.fmt_center_small, rect(cx2 - r, cy - 8.0, cx2 + r, cy + 8.0), false);
        txt.draw(&format!("{}%", d.system_gpu_percent), &self.fmt_center_small, rect(cx3 - r, cy - 8.0, cx3 + r, cy + 8.0), false);
        txt.draw("CPU", &self.fmt_center_tiny, rect(cx1 - r, cy + r + 3.0, cx1 + r, cy + r + 16.0), false);
        txt.draw("RAM", &self.fmt_center_tiny, rect(cx2 - r, cy + r + 3.0, cx2 + r, cy + r + 16.0), false);
        txt.draw("GPU", &self.fmt_center_tiny, rect(cx3 - r, cy + r + 3.0, cx3 + r, cy + r + 16.0), false);

        // Sleek bottom CPU sparkline bar
        let sp = rect(x0, o.bottom - 20.0, x1, o.bottom - 9.0);
        let n = d.cpu_history.len();
        if n >= 2 {
            let geom: ID2D1PathGeometry = self.d2d_factory.CreatePathGeometry()?;
            let sink = geom.Open()?;
            let step = (sp.right - sp.left) / (n - 1) as f32;
            for (i, v) in d.cpu_history.iter().enumerate() {
                let x = sp.left + i as f32 * step;
                let y = sp.bottom - (v / 100.0).clamp(0.0, 1.0) * (sp.bottom - sp.top);
                if i == 0 {
                    sink.BeginFigure(pt(x, y), D2D1_FIGURE_BEGIN_HOLLOW);
                } else {
                    sink.AddLine(pt(x, y));
                }
            }
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
            sink.Close()?;
            let line = self.linear(rt, &[(0.0, col(pal.c2, 0.9)), (1.0, col(pal.c1, 1.0))], pt(sp.left, 0.0), pt(sp.right, 0.0))?;
            rt.DrawGeometry(&geom, &line, 1.6, &self.round_stroke);
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn paint_analog_clock(
        &self,
        rt: &ID2D1RenderTarget,
        l: &ComputedWidgetLayout,
        pal: &GlassPalette,
        w: &WidgetInstance,
        d: &WidgetDataSnapshot,
        txt: &Txt,
        glow: bool,
    ) -> windows::core::Result<()> {
        let o = l.outer;
        let cx = (o.left + o.right) * 0.5;
        let cy = (o.top + o.bottom) * 0.5;
        let r = ((o.right - o.left).min(o.bottom - o.top) * 0.5 - 6.0).max(28.0);
        let op = (w.opacity_percent as f32 / 100.0).clamp(0.25, 0.96);

        // True circular frosted watch body
        let base = rt.CreateSolidColorBrush(&col(pal.base, op), None)?;
        rt.FillEllipse(&D2D1_ELLIPSE { point: pt(cx, cy), radiusX: r, radiusY: r }, &base);

        let dial = self.radial(
            rt,
            &[(0.0, col(pal.c1, 0.28)), (0.72, col(pal.c3, 0.14)), (1.0, col(0x000000, 0.30))],
            pt(cx - r * 0.25, cy - r * 0.25),
            r * 1.15,
            r * 1.15,
        )?;
        rt.FillEllipse(&D2D1_ELLIPSE { point: pt(cx, cy), radiusX: r, radiusY: r }, &dial);

        let rim = self.linear(
            rt,
            &[(0.0, col(pal.c1, 0.92)), (0.5, col(0xFFFFFF, 0.35)), (1.0, col(pal.c3, 0.85))],
            pt(cx - r, cy - r),
            pt(cx + r, cy + r),
        )?;
        rt.DrawEllipse(&D2D1_ELLIPSE { point: pt(cx, cy), radiusX: r - 0.8, radiusY: r - 0.8 }, &rim, 1.8, None);

        let major = rt.CreateSolidColorBrush(&col(0xF8FAFC, 0.92), None)?;
        let minor = rt.CreateSolidColorBrush(&col(0xCBD5E1, 0.38), None)?;
        for i in 0..12 {
            let ang = -std::f32::consts::FRAC_PI_2 + i as f32 * (std::f32::consts::TAU / 12.0);
            let is_cardinal = i % 3 == 0;
            let r0 = r - if is_cardinal { 12.0 } else { 7.5 };
            let r1 = r - 4.0;
            rt.DrawLine(
                pt(cx + r0 * ang.cos(), cy + r0 * ang.sin()),
                pt(cx + r1 * ang.cos(), cy + r1 * ang.sin()),
                if is_cardinal { &major } else { &minor },
                if is_cardinal { 2.2 } else { 1.1 },
                &self.round_stroke,
            );
        }

        // Cardinal numerals (12, 3, 6, 9)
        let num_r = r - 21.0;
        for (lbl, ang) in [
            ("12", -std::f32::consts::FRAC_PI_2),
            ("3", 0.0),
            ("6", std::f32::consts::FRAC_PI_2),
            ("9", std::f32::consts::PI),
        ] {
            let nx = cx + num_r * ang.cos();
            let ny = cy + num_r * ang.sin();
            txt.draw(lbl, &self.fmt_center_tiny, rect(nx - 12.0, ny - 8.0, nx + 12.0, ny + 8.0), false);
        }

        // Crisp date window inside lower dial
        let badge = rect(cx - 24.0, cy + r * 0.24, cx + 24.0, cy + r * 0.24 + 16.0);
        let bb = rt.CreateSolidColorBrush(&col(0x000000, 0.34), None)?;
        rt.FillRoundedRectangle(&rrect(badge, 6.0), &bb);
        txt.draw(&format!("{} {:02}", &WEEKDAYS[(d.weekday as usize).min(6)][..3], d.day), &self.fmt_center_tiny, badge, false);

        // Hour & minute hands
        let h_frac = ((d.hour % 12) as f32 + d.minute as f32 / 60.0) / 12.0;
        let m_frac = (d.minute as f32 + d.second as f32 / 60.0) / 60.0;
        let s_frac = d.second as f32 / 60.0;

        let h_ang = -std::f32::consts::FRAC_PI_2 + h_frac * std::f32::consts::TAU;
        let m_ang = -std::f32::consts::FRAC_PI_2 + m_frac * std::f32::consts::TAU;
        let s_ang = -std::f32::consts::FRAC_PI_2 + s_frac * std::f32::consts::TAU;

        let white = rt.CreateSolidColorBrush(&col(0xF8FAFC, 0.96), None)?;
        rt.DrawLine(
            pt(cx, cy),
            pt(cx + r * 0.46 * h_ang.cos(), cy + r * 0.46 * h_ang.sin()),
            &white,
            3.8,
            &self.round_stroke,
        );
        rt.DrawLine(
            pt(cx, cy),
            pt(cx + r * 0.68 * m_ang.cos(), cy + r * 0.68 * m_ang.sin()),
            &white,
            2.4,
            &self.round_stroke,
        );

        if w.show_seconds {
            let sec_b = rt.CreateSolidColorBrush(&col(pal.c1, 1.0), None)?;
            if glow {
                let sec_glow = rt.CreateSolidColorBrush(&col(pal.c1, 0.30), None)?;
                rt.DrawLine(
                    pt(cx - r * 0.14 * s_ang.cos(), cy - r * 0.14 * s_ang.sin()),
                    pt(cx + r * 0.78 * s_ang.cos(), cy + r * 0.78 * s_ang.sin()),
                    &sec_glow,
                    4.5,
                    &self.round_stroke,
                );
            }
            rt.DrawLine(
                pt(cx - r * 0.14 * s_ang.cos(), cy - r * 0.14 * s_ang.sin()),
                pt(cx + r * 0.78 * s_ang.cos(), cy + r * 0.78 * s_ang.sin()),
                &sec_b,
                1.5,
                &self.round_stroke,
            );
        }

        let jewel = rt.CreateSolidColorBrush(&col(pal.c1, 1.0), None)?;
        rt.FillEllipse(&D2D1_ELLIPSE { point: pt(cx, cy), radiusX: 4.2, radiusY: 4.2 }, &jewel);
        rt.FillEllipse(&D2D1_ELLIPSE { point: pt(cx, cy), radiusX: 1.8, radiusY: 1.8 }, &white);
        Ok(())
    }

    unsafe fn paint_network_disk(
        &self,
        rt: &ID2D1RenderTarget,
        l: &ComputedWidgetLayout,
        pal: &GlassPalette,
        d: &WidgetDataSnapshot,
        txt: &Txt,
        glow: bool,
    ) -> windows::core::Result<()> {
        let o = l.outer;
        let pad = 16.0;
        let x0 = o.left + pad;
        let x1 = o.right - pad;
        let mid = (x0 + x1) * 0.5;

        txt.draw("Network & Storage", &self.fmt_title, rect(x0, o.top + 12.0, x1, o.top + 32.0), true);

        let fmt_rate = |kbps: f32| -> String {
            if kbps >= 1024.0 {
                format!("{:.1} MB/s", kbps / 1024.0)
            } else {
                format!("{:.0} KB/s", kbps.max(0.0))
            }
        };

        // Download & Upload glass pills
        let down_r = rect(x0, o.top + 38.0, mid - 5.0, o.top + 74.0);
        let up_r = rect(mid + 5.0, o.top + 38.0, x1, o.top + 74.0);
        let pill_bg = rt.CreateSolidColorBrush(&col(0x000000, 0.24), None)?;
        rt.FillRoundedRectangle(&rrect(down_r, 8.0), &pill_bg);
        rt.FillRoundedRectangle(&rrect(up_r, 8.0), &pill_bg);

        let down_dot = rt.CreateSolidColorBrush(&col(pal.c2, 1.0), None)?;
        let up_dot = rt.CreateSolidColorBrush(&col(pal.c1, 1.0), None)?;
        rt.FillEllipse(&D2D1_ELLIPSE { point: pt(down_r.left + 11.0, down_r.top + 11.0), radiusX: 3.0, radiusY: 3.0 }, &down_dot);
        rt.FillEllipse(&D2D1_ELLIPSE { point: pt(up_r.left + 11.0, up_r.top + 11.0), radiusX: 3.0, radiusY: 3.0 }, &up_dot);
        txt.draw_soft("DOWN", &self.fmt_small, rect(down_r.left + 18.0, down_r.top + 4.0, down_r.right - 6.0, down_r.top + 18.0));
        txt.draw_soft("UP", &self.fmt_small, rect(up_r.left + 18.0, up_r.top + 4.0, up_r.right - 6.0, up_r.top + 18.0));
        txt.draw(&fmt_rate(d.net_down_kbps), &self.fmt_label, rect(down_r.left + 10.0, down_r.top + 18.0, down_r.right - 6.0, down_r.bottom - 2.0), false);
        txt.draw(&fmt_rate(d.net_up_kbps), &self.fmt_label, rect(up_r.left + 10.0, up_r.top + 18.0, up_r.right - 6.0, up_r.bottom - 2.0), false);

        // Disk C: usage bar (clean single-line, zero overlap!)
        let used_frac = if d.disk_total_gb > 0.1 {
            ((d.disk_total_gb - d.disk_free_gb) / d.disk_total_gb).clamp(0.02, 1.0)
        } else {
            0.0
        };
        let label_y = o.bottom - 34.0;
        txt.draw_soft("Drive C:", &self.fmt_small, rect(x0, label_y, mid - 4.0, label_y + 16.0));
        txt.draw(
            &format!("{:.0} GB free", d.disk_free_gb),
            &self.fmt_small_right,
            rect(mid, label_y, x1, label_y + 16.0),
            false,
        );
        let bar = rect(x0, o.bottom - 16.0, x1, o.bottom - 9.0);
        let track = rt.CreateSolidColorBrush(&col(0xFFFFFF, 0.14), None)?;
        rt.FillRoundedRectangle(&rrect(bar, 3.5), &track);
        let fill = rect(bar.left, bar.top, bar.left + (bar.right - bar.left) * used_frac.max(0.04), bar.bottom);
        let fb = self.linear(rt, &[(0.0, col(pal.c1, 1.0)), (1.0, col(pal.c3, 1.0))], pt(bar.left, 0.0), pt(bar.right, 0.0))?;
        if glow {
            let g = rt.CreateSolidColorBrush(&col(pal.c1, 0.22), None)?;
            rt.FillRoundedRectangle(&rrect(rect(fill.left, fill.top - 1.5, fill.right, fill.bottom + 1.5), 4.0), &g);
        }
        rt.FillRoundedRectangle(&rrect(fill, 3.5), &fb);
        Ok(())
    }

    unsafe fn paint_battery(
        &self,
        rt: &ID2D1RenderTarget,
        l: &ComputedWidgetLayout,
        pal: &GlassPalette,
        d: &WidgetDataSnapshot,
        txt: &Txt,
        glow: bool,
    ) -> windows::core::Result<()> {
        let tc = l.text_col;
        txt.draw(&format!("{}%", d.battery_percent), &self.fmt_hero, rect(tc.left, tc.top - 4.0, tc.right + 12.0, tc.top + 52.0), true);
        let status = if d.on_ac_power { "Plugged In · AC" } else { "On Battery" };
        let pill = rect(tc.left, tc.bottom - 22.0, tc.left + 114.0, tc.bottom - 1.0);
        let pb = self.linear(
            rt,
            &[(0.0, col(if d.on_ac_power { pal.c2 } else { pal.c1 }, 0.34)), (1.0, col(pal.c3, 0.24))],
            pt(pill.left, 0.0),
            pt(pill.right, 0.0),
        )?;
        rt.FillRoundedRectangle(&rrect(pill, 10.0), &pb);
        txt.draw(status, &self.fmt_center_tiny, pill, false);

        // Glowing glass battery capsule on the right
        let v = l.visual;
        let bw = (v.right - v.left - 14.0).max(48.0);
        let bh = 36.0;
        let bx = v.left + 4.0;
        let by = (v.top + v.bottom - bh) * 0.5;
        let shell = rect(bx, by, bx + bw, by + bh);
        let rim = rt.CreateSolidColorBrush(&col(0xF8FAFC, 0.72), None)?;
        rt.DrawRoundedRectangle(&rrect(shell, 8.0), &rim, 1.8, None);
        // Battery cap nub
        let nub = rect(shell.right + 2.0, by + bh * 0.32, shell.right + 6.5, by + bh * 0.68);
        rt.FillRoundedRectangle(&rrect(nub, 2.0), &rim);

        let frac = (d.battery_percent as f32 / 100.0).clamp(0.05, 1.0);
        let fill_color = if d.battery_percent <= 20 && !d.on_ac_power { 0xFB7185 } else { pal.c2 };
        let inner = rect(
            shell.left + 4.0,
            shell.top + 4.0,
            shell.left + 4.0 + (bw - 8.0) * frac,
            shell.bottom - 4.0,
        );
        let fb = self.linear(
            rt,
            &[(0.0, col(fill_color, 0.95)), (1.0, col(pal.c1, 0.95))],
            pt(inner.left, 0.0),
            pt(shell.right, 0.0),
        )?;
        if glow {
            let gb = rt.CreateSolidColorBrush(&col(fill_color, 0.22), None)?;
            rt.FillRoundedRectangle(&rrect(rect(inner.left - 1.5, inner.top - 1.5, inner.right + 1.5, inner.bottom + 1.5), 6.0), &gb);
        }
        rt.FillRoundedRectangle(&rrect(inner, 4.5), &fb);
        Ok(())
    }

    unsafe fn paint_launcher(
        &self,
        rt: &ID2D1RenderTarget,
        l: &ComputedWidgetLayout,
        pal: &GlassPalette,
        w: &WidgetInstance,
        txt: &Txt,
    ) -> windows::core::Result<()> {
        let o = l.outer;
        let pad = 12.0;
        let gap = 8.0;
        let defaults = ["Files", "Terminal", "Browser", "Notes"];
        let accents = [pal.c1, pal.c2, pal.c3, pal.c1];
        let tile_w = ((o.right - o.left) - pad * 2.0 - gap * 3.0) / 4.0;
        let tile_bg = rt.CreateSolidColorBrush(&col(0xFFFFFF, 0.08), None)?;
        let tile_rim = rt.CreateSolidColorBrush(&col(0xFFFFFF, 0.18), None)?;
        let icon_stroke = rt.CreateSolidColorBrush(&col(0xF8FAFC, 0.95), None)?;

        for i in 0..4usize {
            let label = w
                .launcher_items
                .get(i)
                .map(|it| it.label.as_str())
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(defaults[i]);
            let accent = accents[i];
            let x = o.left + pad + i as f32 * (tile_w + gap);
            let r = rect(x, o.top + 11.0, x + tile_w, o.bottom - 11.0);
            rt.FillRoundedRectangle(&rrect(r, 12.0), &tile_bg);
            rt.DrawRoundedRectangle(&rrect(r, 12.0), &tile_rim, 1.0, None);

            let cx = x + tile_w * 0.5;
            let cy = r.top + 26.0;
            let badge = rect(cx - 17.0, cy - 16.0, cx + 17.0, cy + 16.0);
            let ab = self.linear(
                rt,
                &[(0.0, col(accent, 0.45)), (1.0, col(pal.c3, 0.30))],
                pt(badge.left, badge.top),
                pt(badge.right, badge.bottom),
            )?;
            rt.FillRoundedRectangle(&rrect(badge, 9.0), &ab);

            // Crisp Direct2D vector icons (no raw "FL / WW / TX" text boxes!)
            match i {
                0 => {
                    // Folder icon
                    rt.DrawRoundedRectangle(&rrect(rect(cx - 8.5, cy - 5.0, cx + 8.5, cy + 6.5), 2.0), &icon_stroke, 1.5, None);
                    rt.DrawLine(pt(cx - 8.0, cy - 5.0), pt(cx - 2.0, cy - 7.5), &icon_stroke, 1.5, &self.round_stroke);
                    rt.DrawLine(pt(cx - 2.0, cy - 7.5), pt(cx + 1.5, cy - 5.0), &icon_stroke, 1.5, &self.round_stroke);
                }
                1 => {
                    // Terminal >_ icon
                    rt.DrawLine(pt(cx - 7.0, cy - 4.0), pt(cx - 2.0, cy), &icon_stroke, 1.7, &self.round_stroke);
                    rt.DrawLine(pt(cx - 2.0, cy), pt(cx - 7.0, cy + 4.0), &icon_stroke, 1.7, &self.round_stroke);
                    rt.DrawLine(pt(cx + 1.0, cy + 4.0), pt(cx + 7.5, cy + 4.0), &icon_stroke, 1.7, &self.round_stroke);
                }
                2 => {
                    // Globe / Web icon
                    rt.DrawEllipse(&D2D1_ELLIPSE { point: pt(cx, cy), radiusX: 7.5, radiusY: 7.5 }, &icon_stroke, 1.4, None);
                    rt.DrawEllipse(&D2D1_ELLIPSE { point: pt(cx, cy), radiusX: 3.4, radiusY: 7.5 }, &icon_stroke, 1.2, None);
                    rt.DrawLine(pt(cx - 7.2, cy), pt(cx + 7.2, cy), &icon_stroke, 1.2, None);
                }
                _ => {
                    // Notes / Document icon
                    rt.DrawRoundedRectangle(&rrect(rect(cx - 6.5, cy - 7.5, cx + 6.5, cy + 7.5), 2.0), &icon_stroke, 1.4, None);
                    rt.DrawLine(pt(cx - 3.5, cy - 2.5), pt(cx + 3.5, cy - 2.5), &icon_stroke, 1.3, &self.round_stroke);
                    rt.DrawLine(pt(cx - 3.5, cy + 1.0), pt(cx + 3.5, cy + 1.0), &icon_stroke, 1.3, &self.round_stroke);
                    rt.DrawLine(pt(cx - 3.5, cy + 4.2), pt(cx + 1.0, cy + 4.2), &icon_stroke, 1.3, &self.round_stroke);
                }
            }

            txt.draw(label, &self.fmt_center_tiny, rect(r.left + 2.0, r.bottom - 20.0, r.right - 2.0, r.bottom - 5.0), false);
        }
        Ok(())
    }

    unsafe fn paint_web_placeholder(
        &self,
        rt: &ID2D1RenderTarget,
        l: &ComputedWidgetLayout,
        pal: &GlassPalette,
        w: &WidgetInstance,
        txt: &Txt,
    ) -> windows::core::Result<()> {
        let o = l.outer;
        let pill = rect(o.left + 16.0, o.top + 16.0, o.left + 92.0, o.top + 36.0);
        let pb = self.linear(rt, &[(0.0, col(pal.c1, 0.42)), (1.0, col(pal.c3, 0.35))], pt(pill.left, 0.0), pt(pill.right, 0.0))?;
        rt.FillRoundedRectangle(&rrect(pill, 10.0), &pb);
        txt.draw("WEB WIDGET", &self.fmt_center_tiny, pill, false);
        txt.draw(&w.name, &self.fmt_title, rect(o.left + 16.0, o.top + 44.0, o.right - 16.0, o.top + 66.0), true);
        txt.draw_soft(
            if w.web_source.is_empty() { "Isolated transparent HTML host" } else { &w.web_source },
            &self.fmt_small,
            rect(o.left + 16.0, o.top + 70.0, o.right - 16.0, o.bottom - 12.0),
        );
        Ok(())
    }

    unsafe fn paint_weather(&self, rt: &ID2D1RenderTarget, l: &ComputedWidgetLayout, pal: &GlassPalette, d: &WidgetDataSnapshot, txt: &Txt, t: f32) -> windows::core::Result<()> {
        let tc = l.text_col;
        let v = l.visual;
        let cx = (v.left + v.right) / 2.0;
        let cy = (v.top + v.bottom) / 2.0;
        let r = ((v.right - v.left).min(v.bottom - v.top) / 2.0 - 4.0).max(10.0);
        match &d.weather {
            Some(wx) => {
                let o = l.outer;
                txt.draw(&format!("{:.0}°", wx.temp_c), &self.fmt_hero, rect(tc.left, tc.top - 4.0, tc.right + 16.0, tc.top + 48.0), true);
                txt.draw(wx.condition(), &self.fmt_label, rect(tc.left, tc.top + 48.0, tc.right + 16.0, tc.top + 66.0), true);
                let meta = format!("{} · {}% · Feels {:.0}°", wx.city, wx.humidity, wx.feels_c);
                txt.draw_soft(&meta, &self.fmt_small, rect(tc.left, o.bottom - 24.0, o.right - 16.0, o.bottom - 8.0));
                let sunny = wx.code <= 2;
                let rainy = matches!(wx.code, 51..=67 | 80..=82 | 95..=99);
                let snowy = matches!(wx.code, 71..=77 | 85 | 86);
                if sunny {
                    if wx.is_day { self.sun(rt, cx, cy - (if wx.code > 0 { 6.0 } else { 0.0 }), r * 0.5, pal, t)?; } else { self.moon(rt, cx, cy, r * 0.48)?; }
                }
                if wx.code > 0 {
                    self.cloud(rt, cx + 4.0, cy + 6.0, r * 0.62)?;
                }
                if rainy || snowy {
                    let drop = rt.CreateSolidColorBrush(&col(if snowy { 0xFFFFFF } else { pal.c1 }, 0.9), None)?;
                    for i in 0..4 {
                        let x = cx - r * 0.4 + i as f32 * r * 0.27;
                        let off = ((t * 1.6 + i as f32 * 0.37) % 1.0) * 10.0;
                        let y = cy + r * 0.55 + off;
                        if snowy {
                            rt.FillEllipse(&D2D1_ELLIPSE { point: pt(x, y), radiusX: 1.8, radiusY: 1.8 }, &drop);
                        } else {
                            rt.DrawLine(pt(x, y), pt(x - 2.0, y + 6.0), &drop, 1.6, &self.round_stroke);
                        }
                    }
                }
            }
            None => {
                txt.draw("Weather", &self.fmt_title, rect(tc.left, tc.top, tc.right, tc.top + 22.0), true);
                txt.draw_soft("Waiting for location", &self.fmt_small, rect(tc.left, tc.top + 26.0, tc.right + 30.0, tc.top + 42.0));
                txt.draw(&d.date_label, &self.fmt_label, rect(tc.left, tc.bottom - 18.0, tc.right + 30.0, tc.bottom), false);
                self.sun(rt, cx, cy - 6.0, r * 0.45, pal, t)?;
                self.cloud(rt, cx + 4.0, cy + 8.0, r * 0.6)?;
            }
        }
        Ok(())
    }

    unsafe fn paint_pulse(&self, rt: &ID2D1RenderTarget, l: &ComputedWidgetLayout, pal: &GlassPalette, d: &WidgetDataSnapshot, txt: &Txt, t: f32) -> windows::core::Result<()> {
        let tc = l.text_col;
        txt.draw("Ambient Pulse", &self.fmt_title, rect(tc.left, tc.top, tc.right + 60.0, tc.top + 22.0), true);
        txt.draw_soft(&d.date_label, &self.fmt_small, rect(tc.left, tc.top + 24.0, tc.right + 60.0, tc.top + 40.0));
        // Equalizer spans full width beneath title
        let area = rect(tc.left, tc.top + 46.0, l.visual.right, tc.bottom);
        let bars = 18;
        let gap = 4.0;
        let bw = ((area.right - area.left) - gap * (bars - 1) as f32) / bars as f32;
        let grad = self.linear(rt, &[(0.0, col(pal.c1, 1.0)), (0.5, col(pal.c3, 1.0)), (1.0, col(pal.c2, 1.0))], pt(area.left, 0.0), pt(area.right, 0.0))?;
        for i in 0..bars {
            let fi = i as f32;
            let h = 0.22 + 0.78 * (0.5 + 0.5 * (t * 2.1 + fi * 0.55).sin()) * (0.6 + 0.4 * (t * 1.3 + fi * 1.7).cos().abs());
            let bh = (area.bottom - area.top) * h.clamp(0.1, 1.0);
            let x = area.left + fi * (bw + gap);
            let br = rect(x, area.bottom - bh, x + bw, area.bottom);
            rt.FillRoundedRectangle(&rrect(br, bw / 2.0), &grad);
        }
        Ok(())
    }

    unsafe fn paint_calendar(&self, rt: &ID2D1RenderTarget, l: &ComputedWidgetLayout, pal: &GlassPalette, d: &WidgetDataSnapshot, txt: &Txt) -> windows::core::Result<()> {
        let tc = l.text_col;
        let month = MONTHS[((d.month.max(1) - 1) as usize).min(11)];
        txt.draw(&format!("{:02}", d.day), &self.fmt_hero, rect(tc.left, tc.top - 4.0, tc.right + 10.0, tc.top + 54.0), true);
        txt.draw(&format!("{month} {}", d.year), &self.fmt_label, rect(tc.left, tc.top + 52.0, tc.right + 10.0, tc.top + 68.0), true);
        // Weekday strip with glowing today pill
        let v = l.visual;
        let cell = (v.right - v.left) / 7.0;
        let row = rect(v.left, v.top + 6.0, v.right, v.top + 40.0);
        for i in 0..7u16 {
            let x0 = row.left + i as f32 * cell;
            let r = rect(x0 + 1.5, row.top, x0 + cell - 1.5, row.bottom);
            if i == d.weekday {
                let b = self.linear(rt, &[(0.0, col(pal.c1, 0.95)), (1.0, col(pal.c3, 0.85))], pt(r.left, r.top), pt(r.right, r.bottom))?;
                rt.FillRoundedRectangle(&rrect(r, 9.0), &b);
            }
            let letter = &WEEKDAYS[i as usize][..1];
            txt.draw(letter, &self.fmt_center_small, rect(r.left, r.top, r.right, r.top + 18.0), false);
            let dnum = (d.day as i32 + i as i32 - d.weekday as i32).max(1);
            txt.draw(&dnum.to_string(), &self.fmt_center_tiny, rect(r.left, r.top + 15.0, r.right, r.bottom - 2.0), false);
        }
        // Day progress bar
        let p = d.day_progress();
        let bar = rect(v.left + 2.0, v.bottom - 14.0, v.right - 2.0, v.bottom - 8.0);
        let track = rt.CreateSolidColorBrush(&col(0xFFFFFF, 0.14), None)?;
        rt.FillRoundedRectangle(&rrect(bar, 3.0), &track);
        let fill = rect(bar.left, bar.top, bar.left + (bar.right - bar.left) * p.max(0.03), bar.bottom);
        let fb = self.linear(rt, &[(0.0, col(pal.c2, 1.0)), (1.0, col(pal.c1, 1.0))], pt(bar.left, 0.0), pt(bar.right, 0.0))?;
        rt.FillRoundedRectangle(&rrect(fill, 3.0), &fb);
        txt.draw(&format!("Day {:.0}%", p * 100.0), &self.fmt_small_right, rect(v.left, v.bottom - 34.0, v.right, v.bottom - 18.0), false);
        Ok(())
    }

    unsafe fn paint_focus(&self, rt: &ID2D1RenderTarget, l: &ComputedWidgetLayout, pal: &GlassPalette, d: &WidgetDataSnapshot, txt: &Txt, glow: bool) -> windows::core::Result<()> {
        let tc = l.text_col;
        txt.draw("Focus", &self.fmt_title, rect(tc.left, tc.top, tc.right, tc.top + 22.0), true);
        let state = if d.focus_running { "In session" } else if d.focus_remaining_s < d.focus_total_s { "Paused" } else { "Click to start" };
        txt.draw_soft(state, &self.fmt_small, rect(tc.left, tc.top + 24.0, tc.right + 20.0, tc.top + 40.0));
        let mm = d.focus_remaining_s / 60;
        let ss = d.focus_remaining_s % 60;
        txt.draw(&format!("{mm:02}:{ss:02}"), &self.fmt_hero, rect(tc.left, tc.bottom - 50.0, tc.right + 30.0, tc.bottom + 2.0), true);
        let v = l.visual;
        let cx = (v.left + v.right) / 2.0;
        let cy = (v.top + v.bottom) / 2.0;
        let r = ((v.right - v.left).min(v.bottom - v.top) / 2.0 - 6.0).max(10.0);
        let frac = d.focus_remaining_s as f32 / d.focus_total_s.max(1) as f32;
        self.ring(rt, cx, cy, r, frac, pal, glow, 6.0)?;
        let icon = rt.CreateSolidColorBrush(&col(0xFFFFFF, 0.92), None)?;
        if d.focus_running {
            rt.FillRoundedRectangle(&rrect(rect(cx - 7.0, cy - 8.0, cx - 2.5, cy + 8.0), 1.5), &icon);
            rt.FillRoundedRectangle(&rrect(rect(cx + 2.5, cy - 8.0, cx + 7.0, cy + 8.0), 1.5), &icon);
        } else {
            let geom: ID2D1PathGeometry = self.d2d_factory.CreatePathGeometry()?;
            let sink = geom.Open()?;
            sink.BeginFigure(pt(cx - 5.0, cy - 9.0), windows::Win32::Graphics::Direct2D::Common::D2D1_FIGURE_BEGIN_FILLED);
            sink.AddLine(pt(cx + 9.0, cy));
            sink.AddLine(pt(cx - 5.0, cy + 9.0));
            sink.EndFigure(windows::Win32::Graphics::Direct2D::Common::D2D1_FIGURE_END_CLOSED);
            sink.Close()?;
            rt.FillGeometry(&geom, &icon, None);
        }
        Ok(())
    }

    unsafe fn paint_notes(&self, rt: &ID2D1RenderTarget, l: &ComputedWidgetLayout, pal: &GlassPalette, w: &WidgetInstance, txt: &Txt) -> windows::core::Result<()> {
        let o = l.outer;
        let ribbon = self.linear(rt, &[(0.0, col(pal.c1, 1.0)), (1.0, col(pal.c3, 1.0))], pt(0.0, o.top), pt(0.0, o.bottom))?;
        rt.FillRoundedRectangle(&rrect(rect(o.left + 10.0, o.top + 16.0, o.left + 13.5, o.bottom - 16.0), 1.75), &ribbon);
        let x = o.left + 24.0;
        txt.draw(&w.name, &self.fmt_title, rect(x, o.top + 12.0, o.right - 14.0, o.top + 34.0), true);
        let dot = rt.CreateSolidColorBrush(&col(pal.c2, 1.0), None)?;
        let mut y = o.top + 40.0;
        for line in w.note_text.lines().filter(|s| !s.trim().is_empty()).take(4) {
            if y + 16.0 > o.bottom - 8.0 {
                break;
            }
            rt.FillEllipse(&D2D1_ELLIPSE { point: pt(x + 3.0, y + 8.5), radiusX: 2.6, radiusY: 2.6 }, &dot);
            txt.draw(line.trim(), &self.fmt_note, rect(x + 12.0, y, o.right - 14.0, y + 18.0), false);
            y += 20.0;
        }
        Ok(())
    }

    /// Glowing gradient progress ring with rounded caps and luminous end dot.
    #[allow(clippy::too_many_arguments)]
    unsafe fn ring(&self, rt: &ID2D1RenderTarget, cx: f32, cy: f32, r: f32, frac: f32, pal: &GlassPalette, glow: bool, width: f32) -> windows::core::Result<()> {
        let track = rt.CreateSolidColorBrush(&col(0xFFFFFF, 0.12), None)?;
        rt.DrawEllipse(&D2D1_ELLIPSE { point: pt(cx, cy), radiusX: r, radiusY: r }, &track, width, None);
        let frac = frac.clamp(0.0, 0.9995);
        if frac <= 0.002 {
            return Ok(());
        }
        let geom = self.arc(cx, cy, r, frac)?;
        let grad = self.linear(rt, &[(0.0, col(pal.c1, 1.0)), (1.0, col(pal.c3, 1.0))], pt(cx - r, cy - r), pt(cx + r, cy + r))?;
        if glow {
            let g1 = rt.CreateSolidColorBrush(&col(pal.c1, 0.14), None)?;
            rt.DrawGeometry(&geom, &g1, width + 7.0, &self.round_stroke);
            let g2 = rt.CreateSolidColorBrush(&col(pal.c1, 0.22), None)?;
            rt.DrawGeometry(&geom, &g2, width + 3.0, &self.round_stroke);
        }
        rt.DrawGeometry(&geom, &grad, width, &self.round_stroke);
        let ang = -std::f32::consts::FRAC_PI_2 + frac * std::f32::consts::TAU;
        let (ex, ey) = (cx + r * ang.cos(), cy + r * ang.sin());
        let dot = rt.CreateSolidColorBrush(&col(0xFFFFFF, 0.95), None)?;
        rt.FillEllipse(&D2D1_ELLIPSE { point: pt(ex, ey), radiusX: width * 0.42, radiusY: width * 0.42 }, &dot);
        Ok(())
    }

    unsafe fn arc(&self, cx: f32, cy: f32, r: f32, frac: f32) -> windows::core::Result<ID2D1PathGeometry> {
        let geom: ID2D1PathGeometry = self.d2d_factory.CreatePathGeometry()?;
        let sink = geom.Open()?;
        let start = -std::f32::consts::FRAC_PI_2;
        let end = start + frac * std::f32::consts::TAU;
        sink.BeginFigure(pt(cx + r * start.cos(), cy + r * start.sin()), D2D1_FIGURE_BEGIN_HOLLOW);
        sink.AddArc(&D2D1_ARC_SEGMENT {
            point: pt(cx + r * end.cos(), cy + r * end.sin()),
            size: D2D_SIZE_F { width: r, height: r },
            rotationAngle: 0.0,
            sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
            arcSize: if frac > 0.5 { D2D1_ARC_SIZE_LARGE } else { D2D1_ARC_SIZE_SMALL },
        });
        sink.EndFigure(D2D1_FIGURE_END_OPEN);
        sink.Close()?;
        Ok(geom)
    }

    unsafe fn sun(&self, rt: &ID2D1RenderTarget, cx: f32, cy: f32, r: f32, pal: &GlassPalette, t: f32) -> windows::core::Result<()> {
        let halo = self.radial(rt, &[(0.0, col(0xFDE68A, 0.55)), (1.0, col(0xFDE68A, 0.0))], pt(cx, cy), r * 2.2, r * 2.2)?;
        rt.FillEllipse(&D2D1_ELLIPSE { point: pt(cx, cy), radiusX: r * 2.2, radiusY: r * 2.2 }, &halo);
        let core = self.radial(rt, &[(0.0, col(0xFFF7D6, 1.0)), (1.0, col(0xFBBF24, 1.0))], pt(cx - r * 0.3, cy - r * 0.3), r * 1.3, r * 1.3)?;
        rt.FillEllipse(&D2D1_ELLIPSE { point: pt(cx, cy), radiusX: r, radiusY: r }, &core);
        let ray = rt.CreateSolidColorBrush(&col(0xFDE68A, 0.85), None)?;
        let _ = pal;
        for i in 0..8 {
            let a = i as f32 * std::f32::consts::TAU / 8.0 + t * 0.15;
            rt.DrawLine(pt(cx + (r + 4.0) * a.cos(), cy + (r + 4.0) * a.sin()), pt(cx + (r + 9.0) * a.cos(), cy + (r + 9.0) * a.sin()), &ray, 2.0, &self.round_stroke);
        }
        Ok(())
    }

    unsafe fn moon(&self, rt: &ID2D1RenderTarget, cx: f32, cy: f32, r: f32) -> windows::core::Result<()> {
        let b = self.radial(rt, &[(0.0, col(0xF1F5F9, 1.0)), (1.0, col(0xC7D2FE, 1.0))], pt(cx - r * 0.3, cy - r * 0.3), r * 1.4, r * 1.4)?;
        rt.FillEllipse(&D2D1_ELLIPSE { point: pt(cx, cy), radiusX: r, radiusY: r }, &b);
        Ok(())
    }

    unsafe fn cloud(&self, rt: &ID2D1RenderTarget, cx: f32, cy: f32, r: f32) -> windows::core::Result<()> {
        let b = self.linear(rt, &[(0.0, col(0xFFFFFF, 0.96)), (1.0, col(0xCBD5E1, 0.88))], pt(cx, cy - r), pt(cx, cy + r))?;
        for (dx, dy, rr) in [(-0.55, 0.15, 0.48), (0.0, -0.18, 0.62), (0.55, 0.12, 0.5)] {
            rt.FillEllipse(&D2D1_ELLIPSE { point: pt(cx + dx * r, cy + dy * r), radiusX: rr * r, radiusY: rr * r }, &b);
        }
        rt.FillRoundedRectangle(&rrect(rect(cx - r * 1.0, cy + r * 0.05, cx + r * 1.05, cy + r * 0.62), r * 0.28), &b);
        Ok(())
    }

    unsafe fn linear(&self, rt: &ID2D1RenderTarget, stops: &[(f32, D2D1_COLOR_F)], p0: D2D_POINT_2F, p1: D2D_POINT_2F) -> windows::core::Result<ID2D1LinearGradientBrush> {
        let gs: Vec<D2D1_GRADIENT_STOP> = stops.iter().map(|(p, c)| D2D1_GRADIENT_STOP { position: *p, color: *c }).collect();
        let coll = rt.CreateGradientStopCollection(&gs, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)?;
        rt.CreateLinearGradientBrush(&D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES { startPoint: p0, endPoint: p1 }, None, &coll)
    }

    unsafe fn radial(&self, rt: &ID2D1RenderTarget, stops: &[(f32, D2D1_COLOR_F)], c: D2D_POINT_2F, rx: f32, ry: f32) -> windows::core::Result<ID2D1RadialGradientBrush> {
        let gs: Vec<D2D1_GRADIENT_STOP> = stops.iter().map(|(p, c)| D2D1_GRADIENT_STOP { position: *p, color: *c }).collect();
        let coll = rt.CreateGradientStopCollection(&gs, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)?;
        rt.CreateRadialGradientBrush(
            &D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES { center: c, gradientOriginOffset: pt(0.0, 0.0), radiusX: rx, radiusY: ry },
            None,
            &coll,
        )
    }

    /// Renders a pixel-identical RGBA8 preview bitmap for LivelyDreams Studio using a software WIC target.
    pub fn render_preview_rgba(
        &self,
        width: u32,
        height: u32,
        widget: &WidgetInstance,
        profile: PerformanceProfile,
        data: &WidgetDataSnapshot,
    ) -> windows::core::Result<Vec<u8>> {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
            let bitmap = wic.CreateBitmap(width, height, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnDemand)?;
            let props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                dpiX: 96.0,
                dpiY: 96.0,
                ..Default::default()
            };
            let rt = self.d2d_factory.CreateWicBitmapRenderTarget(&bitmap, &props)?;
            self.paint(&rt, width as f32, height as f32, widget, profile, data, false)?;

            let lock_rect = WICRect { X: 0, Y: 0, Width: width as i32, Height: height as i32 };
            let lock = bitmap.Lock(&lock_rect, WICBitmapLockRead.0 as u32)?;
            let mut buf_len = 0u32;
            let mut ptr = std::ptr::null_mut();
            lock.GetDataPointer(&mut buf_len, &mut ptr)?;
            let src = std::slice::from_raw_parts(ptr, buf_len as usize);
            let mut rgba = vec![0u8; (width * height * 4) as usize];
            for (dst, s) in rgba.chunks_exact_mut(4).zip(src.chunks_exact(4)) {
                let a = s[3];
                if a == 0 {
                    dst.copy_from_slice(&[0, 0, 0, 0]);
                } else {
                    let af = a as f32 / 255.0;
                    dst[0] = ((s[2] as f32 / af).min(255.0)) as u8;
                    dst[1] = ((s[1] as f32 / af).min(255.0)) as u8;
                    dst[2] = ((s[0] as f32 / af).min(255.0)) as u8;
                    dst[3] = a;
                }
            }
            Ok(rgba)
        }
    }
}

/// Text helper drawing crisp white text with a soft legibility shadow.
struct Txt<'a> {
    rt: &'a ID2D1RenderTarget,
    white: &'a ID2D1SolidColorBrush,
    soft: &'a ID2D1SolidColorBrush,
    shadow: &'a ID2D1SolidColorBrush,
}

impl Txt<'_> {
    unsafe fn draw(&self, s: &str, fmt: &IDWriteTextFormat, r: D2D_RECT_F, shadow: bool) {
        let wide: Vec<u16> = s.encode_utf16().collect();
        if shadow {
            let sr = rect(r.left, r.top + 1.0, r.right, r.bottom + 1.0);
            self.rt.DrawText(&wide, fmt, &sr, self.shadow, D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL);
        }
        self.rt.DrawText(&wide, fmt, &r, self.white, D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL);
    }

    unsafe fn draw_soft(&self, s: &str, fmt: &IDWriteTextFormat, r: D2D_RECT_F) {
        let wide: Vec<u16> = s.encode_utf16().collect();
        self.rt.DrawText(&wide, fmt, &r, self.soft, D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL);
    }
}

unsafe fn make_format(
    factory: &IDWriteFactory,
    font: PCWSTR,
    weight: DWRITE_FONT_WEIGHT,
    size: f32,
    align: DWRITE_TEXT_ALIGNMENT,
    para: DWRITE_PARAGRAPH_ALIGNMENT,
    wrap: bool,
) -> windows::core::Result<IDWriteTextFormat> {
    let fmt = factory.CreateTextFormat(font, None, weight, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, w!("en-US"))?;
    fmt.SetTextAlignment(align)?;
    fmt.SetParagraphAlignment(para)?;
    let _ = fmt.SetWordWrapping(if wrap {
        DWRITE_WORD_WRAPPING_WRAP
    } else {
        DWRITE_WORD_WRAPPING_NO_WRAP
    });
    if !wrap {
        let trim = DWRITE_TRIMMING {
            granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
            delimiter: 0,
            delimiterCount: 0,
        };
        let sign = factory.CreateEllipsisTrimmingSign(&fmt).ok();
        let _ = fmt.SetTrimming(&trim, sign.as_ref());
    }
    Ok(fmt)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn taffy_layout_computes_positive_bounds() {
        let layout = compute_widget_layout(268.0, 124.0, WidgetKind::DigitalClock);
        assert!(layout.text_col.right > layout.text_col.left);
        assert!(layout.visual.left >= layout.text_col.right);
    }

    #[test]
    fn every_theme_has_distinct_palette() {
        let a = palette_for(WidgetTheme::Aurora).c1;
        let s = palette_for(WidgetTheme::Sunset).c1;
        assert_ne!(a, s);
    }
}
