use crate::desktop::monitor_rect_by_index;
use crate::web_helper::{collect_pid_tree, WebHelperManager};
use std::collections::HashMap;
use std::ffi::c_void;
use std::io::Write;
use std::os::windows::io::AsRawHandle;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use studio_core::{webview_data_dir, GlassMaterial, PerformanceProfile, WidgetInstance, WidgetKind};
use studio_widget_core::{D2dWidgetPainter, WidgetDataSnapshot};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_GRADIENT_STOP, D2D1_PIXEL_FORMAT,
    D2D_POINT_2F, D2D_RECT_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    ID2D1HwndRenderTarget, D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_EXTEND_MODE_CLAMP, D2D1_GAMMA_2_2,
    D2D1_HWND_RENDER_TARGET_PROPERTIES, D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES,
    D2D1_PRESENT_OPTIONS_NONE, D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_SOFTWARE,
    D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_MEDIUM,
    DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
};
use windows::Win32::Graphics::Dwm::{
    DwmExtendFrameIntoClientArea, DwmSetWindowAttribute, DWMWA_SYSTEMBACKDROP_TYPE,
    DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND, DWMWCP_ROUND,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT};
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
    SetInformationJobObject, TerminateJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetWindowLongPtrW, GetWindowRect,
    RegisterClassW, SetWindowLongPtrW, SetWindowPos, ShowWindow, CS_DBLCLKS, CS_HREDRAW,
    CS_VREDRAW, GWLP_USERDATA, GWL_EXSTYLE, HTCAPTION, HTCLIENT, HWND_BOTTOM, HWND_TOPMOST,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SW_HIDE, SW_SHOW, SW_SHOWNOACTIVATE, WINDOW_EX_STYLE,
    WM_EXITSIZEMOVE, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_NCHITTEST, WM_PAINT, WNDCLASSW,
    WS_CLIPCHILDREN, WS_CLIPSIBLINGS, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_POPUP,
};

const DWMSBT_NONE: i32 = 1;
const DWMSBT_MAINWINDOW: i32 = 2; // Mica
const DWMSBT_TRANSIENTWINDOW: i32 = 3; // Acrylic

const HUD_WIDTH: i32 = 448;
const HUD_HEIGHT: i32 = 48;
const HUD_DONE_X: i32 = 358;

static EDIT_DONE_CLICKED: AtomicBool = AtomicBool::new(false);
static FOCUS_TOGGLE_CLICKED: AtomicBool = AtomicBool::new(false);
static FOCUS_RESET_CLICKED: AtomicBool = AtomicBool::new(false);

struct WidgetWindowMeta {
    draggable: bool,
    snap_grid: bool,
    is_focus_timer: bool,
    is_launcher: bool,
    launcher_targets: Vec<String>,
    width: i32,
    mon_origin_x: i32,
    mon_origin_y: i32,
    moved_flag: bool,
    last_x: i32,
    last_y: i32,
}

struct LiveWebWidget {
    child: Child,
    stdin: Option<ChildStdin>,
    job: Option<HANDLE>,
    source: String,
    last_rect: (i32, i32, u32, u32),
}

impl Drop for LiveWebWidget {
    fn drop(&mut self) {
        if let Some(mut st) = self.stdin.take() {
            let _ = writeln!(st, "QUIT");
            let _ = st.flush();
        }
        if let Some(job) = self.job.take() {
            unsafe {
                let _ = TerminateJobObject(job, 0);
                let _ = CloseHandle(job);
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct LiveWidgetWindow {
    hwnd: HWND,
    rt: Option<ID2D1HwndRenderTarget>,
    meta_ptr: *mut WidgetWindowMeta,
    cfg: WidgetInstance,
    last_phys: (u32, u32),
    last_dpi: u32,
}

impl Drop for LiveWidgetWindow {
    fn drop(&mut self) {
        unsafe {
            let _ = SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
            let _ = DestroyWindow(self.hwnd);
            if !self.meta_ptr.is_null() {
                drop(Box::from_raw(self.meta_ptr));
                self.meta_ptr = std::ptr::null_mut();
            }
        }
    }
}

struct EditHudBar {
    hwnd: HWND,
    rt: Option<ID2D1HwndRenderTarget>,
}

impl Drop for EditHudBar {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

pub struct WidgetManager {
    painter: D2dWidgetPainter,
    windows: HashMap<String, LiveWidgetWindow>,
    web_widgets: HashMap<String, LiveWebWidget>,
    edit_hud: Option<EditHudBar>,
    class_registered: bool,
    pub edit_mode: bool,
}

impl WidgetManager {
    pub fn new() -> Result<Self, String> {
        let painter =
            D2dWidgetPainter::new().map_err(|e| format!("Direct2D/DirectWrite init failed: {e}"))?;
        Ok(Self {
            painter,
            windows: HashMap::new(),
            web_widgets: HashMap::new(),
            edit_hud: None,
            class_registered: false,
            edit_mode: false,
        })
    }

    pub fn web_widget_pids(&mut self) -> Vec<u32> {
        let mut pids = Vec::new();
        for ww in self.web_widgets.values_mut() {
            if matches!(ww.child.try_wait(), Ok(None)) {
                pids.extend(collect_pid_tree(ww.child.id()));
            }
        }
        pids
    }

    fn ensure_class(&mut self) {
        if self.class_registered {
            return;
        }
        unsafe {
            let hinst = GetModuleHandleW(None).unwrap_or_default();
            let wc = WNDCLASSW {
                style: CS_HREDRAW | CS_VREDRAW | CS_DBLCLKS,
                lpfnWndProc: Some(widget_wnd_proc),
                hInstance: hinst.into(),
                lpszClassName: w!("LivelyDreamsWidgetClass"),
                ..Default::default()
            };
            let _ = RegisterClassW(&wc);

            let hud_wc = WNDCLASSW {
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(edit_hud_wnd_proc),
                hInstance: hinst.into(),
                lpszClassName: w!("LivelyDreamsEditHud"),
                ..Default::default()
            };
            let _ = RegisterClassW(&hud_wc);
        }
        self.class_registered = true;
    }

    /// Shows or hides the floating top-center translucent "Arrange Widgets · [Done]" bar.
    pub fn set_edit_mode(&mut self, on: bool, monitor_rect: RECT) {
        self.edit_mode = on;
        self.ensure_class();
        if on {
            EDIT_DONE_CLICKED.store(false, Ordering::Relaxed);
            if self.edit_hud.is_none() {
                self.edit_hud = self.create_edit_hud(monitor_rect).ok();
            } else if let Some(hud) = &self.edit_hud {
                let x = monitor_rect.left + ((monitor_rect.right - monitor_rect.left) - HUD_WIDTH) / 2;
                let y = monitor_rect.top + 22;
                unsafe {
                    let _ = SetWindowPos(
                        hud.hwnd,
                        HWND_TOPMOST,
                        x,
                        y,
                        HUD_WIDTH,
                        HUD_HEIGHT,
                        SWP_NOACTIVATE,
                    );
                    let _ = ShowWindow(hud.hwnd, SW_SHOWNOACTIVATE);
                }
            }
            self.paint_edit_hud();
        } else {
            self.edit_hud = None;
        }
    }

    pub fn take_edit_done_requested(&self) -> bool {
        EDIT_DONE_CLICKED.swap(false, Ordering::Relaxed)
    }

    pub fn take_focus_actions(&self) -> (bool, bool) {
        (
            FOCUS_TOGGLE_CLICKED.swap(false, Ordering::Relaxed),
            FOCUS_RESET_CLICKED.swap(false, Ordering::Relaxed),
        )
    }

    pub fn sync_widgets(
        &mut self,
        widgets: &[WidgetInstance],
        master_visible: bool,
        profile: PerformanceProfile,
        data: &WidgetDataSnapshot,
    ) {
        self.ensure_class();

        let active_native_ids: Vec<String> = widgets
            .iter()
            .filter(|w| w.enabled && w.visible && master_visible && w.kind != WidgetKind::WebWidget)
            .map(|w| w.id.clone())
            .collect();
        self.windows.retain(|id, _| active_native_ids.contains(id));

        let active_web_ids: Vec<String> = widgets
            .iter()
            .filter(|w| {
                w.enabled
                    && w.visible
                    && master_visible
                    && w.kind == WidgetKind::WebWidget
                    && !w.web_source.trim().is_empty()
            })
            .map(|w| w.id.clone())
            .collect();
        self.web_widgets.retain(|id, _| active_web_ids.contains(id));

        for cfg in widgets {
            if !(cfg.enabled && cfg.visible && master_visible) {
                continue;
            }
            let mon_rect = monitor_rect_by_index(cfg.monitor_index);
            let abs_x = mon_rect.left + cfg.x;
            let abs_y = mon_rect.top + cfg.y;

            if cfg.kind == WidgetKind::WebWidget {
                self.sync_web_widget(cfg, abs_x, abs_y);
                continue;
            }

            if !self.windows.contains_key(&cfg.id) {
                if let Ok(win) = self.create_widget_window(cfg, profile, mon_rect) {
                    self.windows.insert(cfg.id.clone(), win);
                }
            }
            if let Some(win) = self.windows.get_mut(&cfg.id) {
                let dpi = unsafe { GetDpiForWindow(win.hwnd).max(96) };
                let (phys_w, phys_h, render_dpi) = widget_physical_metrics(cfg, dpi);
                let size_changed = win.last_phys != (phys_w, phys_h)
                    || win.last_dpi != dpi
                    || win.cfg.scale_percent != cfg.scale_percent
                    || win.cfg.width != cfg.width
                    || win.cfg.height != cfg.height;
                let pos_changed = win.cfg.x != cfg.x
                    || win.cfg.y != cfg.y
                    || win.cfg.monitor_index != cfg.monitor_index;
                win.cfg = cfg.clone();
                win.last_phys = (phys_w, phys_h);
                win.last_dpi = dpi;
                let _ = render_dpi;
                unsafe {
                    let meta = &mut *win.meta_ptr;
                    meta.draggable = self.edit_mode
                        || (!cfg.locked
                            && cfg.kind != WidgetKind::PomodoroTimer
                            && cfg.kind != WidgetKind::QuickLauncher);
                    meta.snap_grid = self.edit_mode;
                    meta.is_focus_timer = cfg.kind == WidgetKind::PomodoroTimer;
                    meta.is_launcher = cfg.kind == WidgetKind::QuickLauncher;
                    meta.launcher_targets = cfg
                        .launcher_items
                        .iter()
                        .map(|it| it.target.clone())
                        .collect();
                    meta.width = phys_w as i32;
                    meta.mon_origin_x = mon_rect.left;
                    meta.mon_origin_y = mon_rect.top;

                    let mut ex = GetWindowLongPtrW(win.hwnd, GWL_EXSTYLE) as u32;
                    if cfg.click_through && !self.edit_mode {
                        ex |= WS_EX_TRANSPARENT.0;
                    } else {
                        ex &= !WS_EX_TRANSPARENT.0;
                    }
                    SetWindowLongPtrW(win.hwnd, GWL_EXSTYLE, ex as isize);

                    apply_dwm_backdrop(win.hwnd, cfg, profile);

                    if size_changed || pos_changed {
                        let z = if self.edit_mode { HWND_TOPMOST } else { HWND_BOTTOM };
                        let _ = SetWindowPos(
                            win.hwnd,
                            z,
                            abs_x,
                            abs_y,
                            phys_w as i32,
                            phys_h as i32,
                            SWP_NOACTIVATE,
                        );
                        if size_changed {
                            win.rt = None;
                        }
                    } else {
                        let z = if self.edit_mode { HWND_TOPMOST } else { HWND_BOTTOM };
                        let _ = SetWindowPos(
                            win.hwnd,
                            z,
                            0,
                            0,
                            0,
                            0,
                            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                        );
                    }
                    let _ = ShowWindow(win.hwnd, SW_SHOWNOACTIVATE);
                }
            }
        }

        self.repaint_all(profile, data);
    }

    fn sync_web_widget(&mut self, cfg: &WidgetInstance, abs_x: i32, abs_y: i32) {
        if cfg.web_source.trim().is_empty() {
            self.web_widgets.remove(&cfg.id);
            return;
        }
        let target_rect = (abs_x, abs_y, cfg.width, cfg.height);
        if let Some(existing) = self.web_widgets.get_mut(&cfg.id) {
            if matches!(existing.child.try_wait(), Ok(None)) && existing.source == cfg.web_source {
                if existing.last_rect != target_rect {
                    existing.last_rect = target_rect;
                    if let Some(st) = &mut existing.stdin {
                        let _ = writeln!(st, "MOVE {abs_x} {abs_y} {} {}", cfg.width, cfg.height);
                        let _ = st.flush();
                    }
                }
                return;
            }
            self.web_widgets.remove(&cfg.id);
        }

        let Some(helper_exe) = WebHelperManager::helper_exe_path() else {
            return;
        };
        let Ok((dir, entry)) = studio_core::library::resolve_web_wallpaper(&cfg.web_source, &cfg.id)
        else {
            return;
        };
        let data_dir = webview_data_dir().join("Widgets").join(&cfg.id);
        let _ = std::fs::create_dir_all(&data_dir);

        let Ok(mut child) = Command::new(&helper_exe)
            .arg("--widget")
            .arg("--dir")
            .arg(&dir)
            .arg("--entry")
            .arg(&entry)
            .arg("--data-dir")
            .arg(&data_dir)
            .arg("--x")
            .arg(abs_x.to_string())
            .arg("--y")
            .arg(abs_y.to_string())
            .arg("--width")
            .arg(cfg.width.max(64).to_string())
            .arg("--height")
            .arg(cfg.height.max(64).to_string())
            .arg("--mute")
            .arg("1")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        else {
            return;
        };

        let job = unsafe {
            CreateJobObjectW(None, None).ok().and_then(|j| {
                let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
                info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                if SetInformationJobObject(
                    j,
                    JobObjectExtendedLimitInformation,
                    &info as *const _ as *const _,
                    std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                )
                .is_ok()
                {
                    let proc_handle = HANDLE(child.as_raw_handle() as *mut _);
                    let _ = AssignProcessToJobObject(j, proc_handle);
                    Some(j)
                } else {
                    let _ = CloseHandle(j);
                    None
                }
            })
        };

        let stdin = child.stdin.take();
        self.web_widgets.insert(
            cfg.id.clone(),
            LiveWebWidget {
                child,
                stdin,
                job,
                source: cfg.web_source.clone(),
                last_rect: target_rect,
            },
        );
    }

    pub fn hide_all(&mut self) {
        for win in self.windows.values() {
            unsafe {
                let _ = ShowWindow(win.hwnd, SW_HIDE);
            }
        }
        self.web_widgets.clear();
    }

    pub fn repaint_all(&mut self, profile: PerformanceProfile, data: &WidgetDataSnapshot) {
        let edit_mode = self.edit_mode;
        for win in self.windows.values_mut() {
            let dpi = unsafe { GetDpiForWindow(win.hwnd).max(96) };
            let (phys_w, phys_h, render_dpi) = widget_physical_metrics(&win.cfg, dpi);
            if win.rt.is_none() || win.last_phys != (phys_w, phys_h) || win.last_dpi != dpi {
                win.last_phys = (phys_w, phys_h);
                win.last_dpi = dpi;
                win.rt = create_hwnd_rt(&self.painter, win.hwnd, phys_w, phys_h, render_dpi).ok();
            }
            if let Some(rt) = &win.rt {
                let base_rt: windows::Win32::Graphics::Direct2D::ID2D1RenderTarget =
                    rt.clone().into();
                let res = self.painter.paint(
                    &base_rt,
                    win.cfg.width as f32,
                    win.cfg.height as f32,
                    &win.cfg,
                    profile,
                    data,
                    edit_mode,
                );
                if res.is_err() {
                    win.rt = None;
                }
            }
            unsafe {
                let _ = InvalidateRect(win.hwnd, None, false);
            }
        }
        if edit_mode {
            self.paint_edit_hud();
        }
    }

    /// Collects any widget positions changed by live desktop dragging so config stays in sync.
    pub fn drain_moved_positions(&mut self) -> Vec<(String, i32, i32)> {
        let mut moved = Vec::new();
        for (id, win) in &mut self.windows {
            unsafe {
                let meta = &mut *win.meta_ptr;
                if meta.moved_flag {
                    meta.moved_flag = false;
                    win.cfg.x = meta.last_x;
                    win.cfg.y = meta.last_y;
                    moved.push((id.clone(), meta.last_x, meta.last_y));
                }
            }
        }
        moved
    }

    fn create_edit_hud(&self, monitor_rect: RECT) -> Result<EditHudBar, String> {
        unsafe {
            let hinst = GetModuleHandleW(None).unwrap_or_default();
            let x = monitor_rect.left + ((monitor_rect.right - monitor_rect.left) - HUD_WIDTH) / 2;
            let y = monitor_rect.top + 22;

            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE(WS_EX_TOPMOST.0 | WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0),
                w!("LivelyDreamsEditHud"),
                PCWSTR::null(),
                WS_POPUP | WS_CLIPSIBLINGS | WS_CLIPCHILDREN,
                x,
                y,
                HUD_WIDTH,
                HUD_HEIGHT,
                HWND::default(),
                None,
                hinst,
                None,
            )
            .map_err(|e| format!("CreateWindowExW edit hud failed: {e}"))?;

            let margins = MARGINS {
                cxLeftWidth: -1,
                cxRightWidth: -1,
                cyTopHeight: -1,
                cyBottomHeight: -1,
            };
            let _ = DwmExtendFrameIntoClientArea(hwnd, &margins);
            let dark: i32 = 1;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                &dark as *const i32 as *const c_void,
                4,
            );
            let corner = DWMWCP_ROUND;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                &corner as *const _ as *const c_void,
                std::mem::size_of_val(&corner) as u32,
            );
            let backdrop = DWMSBT_TRANSIENTWINDOW;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_SYSTEMBACKDROP_TYPE,
                &backdrop as *const i32 as *const c_void,
                4,
            );
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            let rt = create_hwnd_rt(&self.painter, hwnd, HUD_WIDTH as u32, HUD_HEIGHT as u32, 96.0).ok();
            Ok(EditHudBar { hwnd, rt })
        }
    }

    fn paint_edit_hud(&mut self) {
        let Some(hud) = &mut self.edit_hud else {
            return;
        };
        if hud.rt.is_none() {
            hud.rt =
                create_hwnd_rt(&self.painter, hud.hwnd, HUD_WIDTH as u32, HUD_HEIGHT as u32, 96.0).ok();
        }
        let Some(rt) = &hud.rt else {
            return;
        };
        unsafe {
            let w = HUD_WIDTH as f32;
            let h = HUD_HEIGHT as f32;
            rt.BeginDraw();
            rt.Clear(Some(&D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            }));

            let bg_stops = [
                D2D1_GRADIENT_STOP {
                    position: 0.0,
                    color: D2D1_COLOR_F {
                        r: 0.07,
                        g: 0.10,
                        b: 0.17,
                        a: 0.90,
                    },
                },
                D2D1_GRADIENT_STOP {
                    position: 1.0,
                    color: D2D1_COLOR_F {
                        r: 0.11,
                        g: 0.08,
                        b: 0.22,
                        a: 0.90,
                    },
                },
            ];
            if let Ok(coll) =
                rt.CreateGradientStopCollection(&bg_stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
            {
                if let Ok(bg) = rt.CreateLinearGradientBrush(
                    &D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                        startPoint: D2D_POINT_2F { x: 0.0, y: 0.0 },
                        endPoint: D2D_POINT_2F { x: w, y: h },
                    },
                    None,
                    &coll,
                ) {
                    let rr = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: 0.5,
                            top: 0.5,
                            right: w - 0.5,
                            bottom: h - 0.5,
                        },
                        radiusX: 10.0,
                        radiusY: 10.0,
                    };
                    rt.FillRoundedRectangle(&rr, &bg);
                }
            }

            if let Ok(border) = rt.CreateSolidColorBrush(
                &D2D1_COLOR_F {
                    r: 0.22,
                    g: 0.74,
                    b: 0.97,
                    a: 0.65,
                },
                None,
            ) {
                let rr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: 0.75,
                        top: 0.75,
                        right: w - 0.75,
                        bottom: h - 0.75,
                    },
                    radiusX: 10.0,
                    radiusY: 10.0,
                };
                rt.DrawRoundedRectangle(&rr, &border, 1.25, None);
            }

            // Done pill button
            let btn_rect = D2D_RECT_F {
                left: HUD_DONE_X as f32,
                top: 9.0,
                right: w - 10.0,
                bottom: h - 9.0,
            };
            let btn_stops = [
                D2D1_GRADIENT_STOP {
                    position: 0.0,
                    color: D2D1_COLOR_F {
                        r: 0.13,
                        g: 0.83,
                        b: 0.93,
                        a: 1.0,
                    },
                },
                D2D1_GRADIENT_STOP {
                    position: 1.0,
                    color: D2D1_COLOR_F {
                        r: 0.51,
                        g: 0.55,
                        b: 0.97,
                        a: 1.0,
                    },
                },
            ];
            if let Ok(coll) =
                rt.CreateGradientStopCollection(&btn_stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
            {
                if let Ok(btn_brush) = rt.CreateLinearGradientBrush(
                    &D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                        startPoint: D2D_POINT_2F {
                            x: btn_rect.left,
                            y: 0.0,
                        },
                        endPoint: D2D_POINT_2F {
                            x: btn_rect.right,
                            y: 0.0,
                        },
                    },
                    None,
                    &coll,
                ) {
                    rt.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: btn_rect,
                            radiusX: 9.0,
                            radiusY: 9.0,
                        },
                        &btn_brush,
                    );
                }
            }

            if let Ok(fmt_msg) = self.painter.dwrite_factory.CreateTextFormat(
                w!("Segoe UI Variable Text"),
                None,
                DWRITE_FONT_WEIGHT_MEDIUM,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                12.5,
                w!("en-US"),
            ) {
                let _ = fmt_msg.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
                let _ = fmt_msg.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
                if let Ok(white) = rt.CreateSolidColorBrush(
                    &D2D1_COLOR_F {
                        r: 0.95,
                        g: 0.97,
                        b: 0.99,
                        a: 0.96,
                    },
                    None,
                ) {
                    let msg: Vec<u16> = "Arrange Widgets  ·  Drag to move (16px snap)"
                        .encode_utf16()
                        .collect();
                    let r = D2D_RECT_F {
                        left: 16.0,
                        top: 0.0,
                        right: (HUD_DONE_X - 8) as f32,
                        bottom: h,
                    };
                    rt.DrawText(
                        &msg,
                        &fmt_msg,
                        &r,
                        &white,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
            }

            if let Ok(fmt_btn) = self.painter.dwrite_factory.CreateTextFormat(
                w!("Segoe UI Variable Text"),
                None,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                12.5,
                w!("en-US"),
            ) {
                let _ = fmt_btn.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
                let _ = fmt_btn.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
                if let Ok(dark_txt) = rt.CreateSolidColorBrush(
                    &D2D1_COLOR_F {
                        r: 0.03,
                        g: 0.06,
                        b: 0.11,
                        a: 1.0,
                    },
                    None,
                ) {
                    let done: Vec<u16> = "Done".encode_utf16().collect();
                    rt.DrawText(
                        &done,
                        &fmt_btn,
                        &btn_rect,
                        &dark_txt,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
            }

            let _ = rt.EndDraw(None, None);
            let _ = InvalidateRect(hud.hwnd, None, false);
        }
    }

    fn create_widget_window(
        &self,
        cfg: &WidgetInstance,
        profile: PerformanceProfile,
        mon_rect: RECT,
    ) -> Result<LiveWidgetWindow, String> {
        unsafe {
            let hinst = GetModuleHandleW(None).unwrap_or_default();
            let mut ex = WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
            if cfg.click_through && !self.edit_mode {
                ex |= WS_EX_TRANSPARENT;
            }
            let abs_x = mon_rect.left + cfg.x;
            let abs_y = mon_rect.top + cfg.y;

            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE(ex.0),
                w!("LivelyDreamsWidgetClass"),
                PCWSTR::null(),
                WS_POPUP | WS_CLIPSIBLINGS | WS_CLIPCHILDREN,
                abs_x,
                abs_y,
                cfg.width as i32,
                cfg.height as i32,
                HWND::default(),
                None,
                hinst,
                None,
            )
            .map_err(|e| format!("CreateWindowExW widget failed: {e}"))?;

            let meta = Box::new(WidgetWindowMeta {
                draggable: self.edit_mode
                    || (!cfg.locked
                        && cfg.kind != WidgetKind::PomodoroTimer
                        && cfg.kind != WidgetKind::QuickLauncher),
                snap_grid: self.edit_mode,
                is_focus_timer: cfg.kind == WidgetKind::PomodoroTimer,
                is_launcher: cfg.kind == WidgetKind::QuickLauncher,
                launcher_targets: cfg
                    .launcher_items
                    .iter()
                    .map(|it| it.target.clone())
                    .collect(),
                width: cfg.width as i32,
                mon_origin_x: mon_rect.left,
                mon_origin_y: mon_rect.top,
                moved_flag: false,
                last_x: cfg.x,
                last_y: cfg.y,
            });
            let meta_ptr = Box::into_raw(meta);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, meta_ptr as isize);

            let dpi = GetDpiForWindow(hwnd).max(96);
            let (phys_w, phys_h, render_dpi) = widget_physical_metrics(cfg, dpi);
            (*meta_ptr).width = phys_w as i32;

            let margins = MARGINS {
                cxLeftWidth: -1,
                cxRightWidth: -1,
                cyTopHeight: -1,
                cyBottomHeight: -1,
            };
            let _ = DwmExtendFrameIntoClientArea(hwnd, &margins);
            apply_dwm_backdrop(hwnd, cfg, profile);

            let z = if self.edit_mode {
                HWND_TOPMOST
            } else {
                HWND_BOTTOM
            };
            let _ = SetWindowPos(
                hwnd,
                z,
                abs_x,
                abs_y,
                phys_w as i32,
                phys_h as i32,
                SWP_NOACTIVATE,
            );
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);

            let rt = create_hwnd_rt(&self.painter, hwnd, phys_w, phys_h, render_dpi).ok();

            Ok(LiveWidgetWindow {
                hwnd,
                rt,
                meta_ptr,
                cfg: cfg.clone(),
                last_phys: (phys_w, phys_h),
                last_dpi: dpi,
            })
        }
    }
}

/// Computes crisp per-monitor HiDPI physical pixel dimensions and Direct2D render DPI
/// combining Windows monitor DPI (`100%–200%`) with user widget scale (`75%–150%`).
fn widget_physical_metrics(cfg: &WidgetInstance, monitor_dpi: u32) -> (u32, u32, f32) {
    let dpi_scale = (monitor_dpi.max(96) as f32) / 96.0;
    let user_scale = (cfg.scale_percent.clamp(75, 150) as f32) / 100.0;
    let total_scale = dpi_scale * user_scale;
    let phys_w = ((cfg.width as f32) * total_scale).round().max(32.0) as u32;
    let phys_h = ((cfg.height as f32) * total_scale).round().max(32.0) as u32;
    let render_dpi = 96.0 * total_scale;
    (phys_w, phys_h, render_dpi)
}

fn create_hwnd_rt(
    painter: &D2dWidgetPainter,
    hwnd: HWND,
    width: u32,
    height: u32,
    dpi: f32,
) -> windows::core::Result<ID2D1HwndRenderTarget> {
    let rt_props = D2D1_RENDER_TARGET_PROPERTIES {
        r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: dpi.max(72.0),
        dpiY: dpi.max(72.0),
        ..Default::default()
    };
    let hwnd_props = D2D1_HWND_RENDER_TARGET_PROPERTIES {
        hwnd,
        pixelSize: D2D_SIZE_U {
            width: width.max(16),
            height: height.max(16),
        },
        presentOptions: D2D1_PRESENT_OPTIONS_NONE,
    };

    unsafe { painter.d2d_factory.CreateHwndRenderTarget(&rt_props, &hwnd_props) }
}

unsafe fn apply_dwm_backdrop(hwnd: HWND, cfg: &WidgetInstance, profile: PerformanceProfile) {
    let dark: i32 = 1;
    let _ = DwmSetWindowAttribute(
        hwnd,
        DWMWA_USE_IMMERSIVE_DARK_MODE,
        &dark as *const i32 as *const c_void,
        std::mem::size_of::<i32>() as u32,
    );

    let is_circular = cfg.kind == WidgetKind::AnalogClock;
    let corner = if is_circular || cfg.corner_radius == 0 || cfg.material == GlassMaterial::Clear {
        DWMWCP_DONOTROUND
    } else {
        DWMWCP_ROUND
    };
    let _ = DwmSetWindowAttribute(
        hwnd,
        DWMWA_WINDOW_CORNER_PREFERENCE,
        &corner as *const _ as *const c_void,
        std::mem::size_of_val(&corner) as u32,
    );

    let backdrop = if is_circular
        || profile == PerformanceProfile::UltraLightweight
        || cfg.material == GlassMaterial::SolidZeroGpu
    {
        DWMSBT_NONE
    } else {
        match cfg.material {
            GlassMaterial::Acrylic => DWMSBT_TRANSIENTWINDOW,
            GlassMaterial::Mica => DWMSBT_MAINWINDOW,
            GlassMaterial::Clear => DWMSBT_NONE,
            GlassMaterial::SolidZeroGpu => DWMSBT_NONE,
        }
    };
    let _ = DwmSetWindowAttribute(
        hwnd,
        DWMWA_SYSTEMBACKDROP_TYPE,
        &backdrop as *const i32 as *const c_void,
        std::mem::size_of::<i32>() as u32,
    );
}

unsafe extern "system" fn edit_hud_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_LBUTTONDOWN => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            if x >= HUD_DONE_X - 8 {
                EDIT_DONE_CLICKED.store(true, Ordering::Relaxed);
            }
            LRESULT(0)
        }
        WM_NCHITTEST => {
            // Let user click Done button, or drag the bar from the left area
            let mut r = RECT::default();
            let _ = GetWindowRect(hwnd, &mut r);
            let screen_x = (lparam.0 & 0xFFFF) as i16 as i32;
            let rel_x = screen_x - r.left;
            if rel_x >= HUD_DONE_X - 8 {
                LRESULT(HTCLIENT as isize)
            } else {
                LRESULT(HTCAPTION as isize)
            }
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let _ = BeginPaint(hwnd, &mut ps);
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe extern "system" fn widget_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_NCHITTEST => {
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const WidgetWindowMeta;
            if !ptr.is_null() && (*ptr).draggable {
                return LRESULT(HTCAPTION as isize);
            }
            LRESULT(HTCLIENT as isize)
        }
        WM_LBUTTONDOWN => {
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const WidgetWindowMeta;
            if !ptr.is_null() {
                let meta = &*ptr;
                if !meta.snap_grid {
                    if meta.is_focus_timer {
                        FOCUS_TOGGLE_CLICKED.store(true, Ordering::Relaxed);
                    } else if meta.is_launcher {
                        let x = (lparam.0 & 0xFFFF) as i16 as i32;
                        let w = meta.width.max(1);
                        let idx = ((x.max(0) * 4) / w).clamp(0, 3) as usize;
                        let fallback = match idx {
                            0 => "explorer.exe",
                            1 => "cmd.exe",
                            2 => "https://google.com",
                            _ => "notepad.exe",
                        };
                        let target_str = meta
                            .launcher_targets
                            .get(idx)
                            .map(|s| s.trim())
                            .filter(|s| !s.is_empty())
                            .unwrap_or(fallback);
                        let wide: Vec<u16> = target_str
                            .encode_utf16()
                            .chain(std::iter::once(0))
                            .collect();
                        let _ = ShellExecuteW(
                            HWND::default(),
                            w!("open"),
                            PCWSTR(wide.as_ptr()),
                            PCWSTR::null(),
                            PCWSTR::null(),
                            SW_SHOW,
                        );
                    }
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONDBLCLK => {
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const WidgetWindowMeta;
            if !ptr.is_null() && (*ptr).is_focus_timer && !(*ptr).snap_grid {
                FOCUS_RESET_CLICKED.store(true, Ordering::Relaxed);
            }
            LRESULT(0)
        }
        WM_EXITSIZEMOVE => {
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut WidgetWindowMeta;
            if !ptr.is_null() {
                let mut r = RECT::default();
                if GetWindowRect(hwnd, &mut r).is_ok() {
                    let (mut nx, mut ny) = (r.left, r.top);
                    if (*ptr).snap_grid {
                        nx = ((nx + 8) / 16) * 16;
                        ny = ((ny + 8) / 16) * 16;
                        let z = HWND_TOPMOST;
                        let _ = SetWindowPos(hwnd, z, nx, ny, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE);
                    }
                    (*ptr).last_x = nx - (*ptr).mon_origin_x;
                    (*ptr).last_y = ny - (*ptr).mon_origin_y;
                    (*ptr).moved_flag = true;
                }
            }
            LRESULT(0)
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let _ = BeginPaint(hwnd, &mut ps);
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
