//! Native Win32 File Picker (`IFileOpenDialog`), Drag-and-Drop (`WM_DROPFILES`),
//! Managed Library Importer, and Hardware Windows Media Foundation (`IMFSourceReader` + `IMFSinkWriter`)
//! H.264 Video Optimizer & Trimmer — ZERO FFmpeg binary required!

use crate::thumbnails::generate_package_previews;
use std::fs;
use std::path::{Path, PathBuf};
use studio_core::library::{
    classify_any_file, create_managed_package_dir, detect_web_interactivity, extract_zip_to_dir,
    sanitize_relaxed_json, save_wallpaper_manifest, save_wallpaper_settings_at_dir,
    LivelyInfoManifest, ManagedWallpaperManifest,
};
use studio_core::{WallpaperCustomSettings, WallpaperEntry, WallpaperKind};
use windows::core::{GUID, Interface, PCWSTR, PROPVARIANT};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Media::MediaFoundation::{
    IMF2DBuffer, IMFMediaBuffer, IMFSample, IMFSinkWriter, IMFSourceReader, MFCreateAttributes,
    MFCreateMediaType, MFCreateMemoryBuffer, MFCreateSample, MFCreateSinkWriterFromURL,
    MFCreateSourceReaderFromURL, MFShutdown, MFStartup, MFMediaType_Video, MFVideoFormat_H264,
    MFVideoFormat_NV12, MFSTARTUP_NOSOCKET, MF_MT_AVG_BITRATE, MF_MT_DEFAULT_STRIDE,
    MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE,
    MF_MT_PIXEL_ASPECT_RATIO, MF_MT_SUBTYPE, MF_PD_DURATION,
    MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, MF_SINK_WRITER_DISABLE_THROTTLING,
    MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED, MF_SOURCE_READERF_ENDOFSTREAM,
    MF_SOURCE_READER_ALL_STREAMS, MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING,
    MF_SOURCE_READER_FIRST_AUDIO_STREAM, MF_SOURCE_READER_FIRST_VIDEO_STREAM,
    MF_SOURCE_READER_MEDIASOURCE, MF_VERSION,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED,
};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    DefSubclassProc, DragAcceptFiles, DragFinish, DragQueryFileW, FileOpenDialog, IFileOpenDialog,
    SetWindowSubclass, FOS_ALLOWMULTISELECT, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM,
    FOS_PATHMUSTEXIST, FOS_PICKFOLDERS, HDROP, SIGDN_FILESYSPATH,
};
use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, WM_DROPFILES};

const MF_VIDEO_INTERLACE_PROGRESSIVE: u32 = 2;

#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OptimizePreset {
    KeepOriginal,
    Hd1080p30,
    Eco720p24,
}

#[allow(dead_code)]
impl OptimizePreset {
    pub fn from_index(idx: i32) -> Self {
        match idx {
            1 => Self::Hd1080p30,
            2 => Self::Eco720p24,
            _ => Self::KeepOriginal,
        }
    }
}

#[derive(Debug, Clone)]
pub struct VideoProbeInfo {
    pub width: u32,
    pub height: u32,
    pub fps: f32,
    pub duration_s: f64,
    pub size_mb: f32,
}

#[derive(Debug, Clone)]
pub struct OptimizeRequest {
    pub source: PathBuf,
    pub output: PathBuf,
    pub preset: OptimizePreset,
    pub trim_start_s: f64,
    pub trim_end_s: f64,
}

/// Opens a native Win32 COM `IFileOpenDialog` on a dedicated STA thread (never freezes winit/Slint!).
#[allow(dead_code)]
pub fn pick_file_dialog(title: &str, filters: &[(&str, &str)]) -> Option<PathBuf> {
    let title = title.to_string();
    let owned_filters: Vec<(String, String)> = filters
        .iter()
        .map(|(n, s)| ((*n).to_string(), (*s).to_string()))
        .collect();
    std::thread::spawn(move || pick_dialog_sta(&title, &owned_filters, false))
        .join()
        .ok()
        .flatten()
}

/// Opens a native Win32 multi-select COM `IFileOpenDialog` on a dedicated STA thread.
pub fn pick_files_dialog(title: &str, filters: &[(&str, &str)]) -> Vec<PathBuf> {
    let title = title.to_string();
    let owned_filters: Vec<(String, String)> = filters
        .iter()
        .map(|(n, s)| ((*n).to_string(), (*s).to_string()))
        .collect();
    std::thread::spawn(move || pick_files_sta(&title, &owned_filters))
        .join()
        .ok()
        .unwrap_or_default()
}

fn pick_files_sta(title: &str, filters: &[(String, String)]) -> Vec<PathBuf> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let result = (|| -> Vec<PathBuf> {
            let Ok(dialog): Result<IFileOpenDialog, _> =
                CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)
            else {
                return Vec::new();
            };
            let Ok(mut opts) = dialog.GetOptions() else {
                return Vec::new();
            };
            opts |= FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST | FOS_FILEMUSTEXIST | FOS_ALLOWMULTISELECT;
            if dialog.SetOptions(opts).is_err() {
                return Vec::new();
            }
            let title_w: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
            let _ = dialog.SetTitle(PCWSTR(title_w.as_ptr()));
            let wide_pairs: Vec<(Vec<u16>, Vec<u16>)> = filters
                .iter()
                .map(|(n, s)| {
                    (
                        n.encode_utf16().chain(std::iter::once(0)).collect(),
                        s.encode_utf16().chain(std::iter::once(0)).collect(),
                    )
                })
                .collect();
            let specs: Vec<COMDLG_FILTERSPEC> = wide_pairs
                .iter()
                .map(|(n, s)| COMDLG_FILTERSPEC {
                    pszName: PCWSTR(n.as_ptr()),
                    pszSpec: PCWSTR(s.as_ptr()),
                })
                .collect();
            if !specs.is_empty() {
                let _ = dialog.SetFileTypes(&specs);
                let _ = dialog.SetFileTypeIndex(1);
            }
            if dialog.Show(HWND::default()).is_err() {
                return Vec::new();
            }
            let Ok(items) = dialog.GetResults() else {
                return Vec::new();
            };
            let count = items.GetCount().unwrap_or(0);
            let mut out = Vec::with_capacity(count as usize);
            for i in 0..count {
                if let Ok(item) = items.GetItemAt(i) {
                    if let Ok(raw_pwstr) = item.GetDisplayName(SIGDN_FILESYSPATH) {
                        if let Ok(s) = raw_pwstr.to_string() {
                            if !s.is_empty() {
                                out.push(PathBuf::from(s));
                            }
                        }
                        CoTaskMemFree(Some(raw_pwstr.0 as *const _));
                    }
                }
            }
            out
        })();
        CoUninitialize();
        result
    }
}

/// Probes whether a video file actually contains an audio stream via Windows Media Foundation.
pub fn probe_video_has_audio(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        if MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET).is_err() {
            return false;
        }
        let has_audio = (|| -> bool {
            let mut attrs = None;
            if MFCreateAttributes(&mut attrs, 1).is_err() {
                return false;
            }
            let Some(attrs) = attrs else { return false };
            let wide: Vec<u16> = clean_path_str(path)
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            let Ok(reader) = MFCreateSourceReaderFromURL(PCWSTR(wide.as_ptr()), &attrs) else {
                return false;
            };
            reader
                .GetNativeMediaType(MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32, 0)
                .is_ok()
        })();
        let _ = MFShutdown();
        has_audio
    }
}

/// Opens a native Win32 COM folder picker (`FOS_PICKFOLDERS`) on a dedicated STA thread.
pub fn pick_folder_dialog(title: &str) -> Option<PathBuf> {
    let title = title.to_string();
    std::thread::spawn(move || pick_dialog_sta(&title, &[], true))
        .join()
        .ok()
        .flatten()
}

fn pick_dialog_sta(title: &str, filters: &[(String, String)], pick_folder: bool) -> Option<PathBuf> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let result = (|| -> Option<PathBuf> {
            let dialog: IFileOpenDialog =
                CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
            let mut opts = dialog.GetOptions().ok()?;
            opts |= FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST;
            if pick_folder {
                opts |= FOS_PICKFOLDERS;
            } else {
                opts |= FOS_FILEMUSTEXIST;
            }
            dialog.SetOptions(opts).ok()?;

            let title_w: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
            let _ = dialog.SetTitle(PCWSTR(title_w.as_ptr()));

            // Keep wide buffers alive while dialog.Show runs!
            let wide_pairs: Vec<(Vec<u16>, Vec<u16>)> = filters
                .iter()
                .map(|(n, s)| {
                    (
                        n.encode_utf16().chain(std::iter::once(0)).collect(),
                        s.encode_utf16().chain(std::iter::once(0)).collect(),
                    )
                })
                .collect();
            let specs: Vec<COMDLG_FILTERSPEC> = wide_pairs
                .iter()
                .map(|(n, s)| COMDLG_FILTERSPEC {
                    pszName: PCWSTR(n.as_ptr()),
                    pszSpec: PCWSTR(s.as_ptr()),
                })
                .collect();
            if !specs.is_empty() && !pick_folder {
                let _ = dialog.SetFileTypes(&specs);
                let _ = dialog.SetFileTypeIndex(1);
            }

            if dialog.Show(HWND::default()).is_err() {
                return None;
            }
            let item = dialog.GetResult().ok()?;
            let raw_pwstr = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
            let s = raw_pwstr.to_string().ok()?;
            CoTaskMemFree(Some(raw_pwstr.0 as *const _));
            if s.is_empty() {
                None
            } else {
                Some(PathBuf::from(s))
            }
        })();
        CoUninitialize();
        result
    }
}

/// Attaches a non-invasive `WM_DROPFILES` subclass to the main `LivelyDreams` window
/// so dragging `.mp4`, `.zip`, `.html`, `.gif`, or image files directly onto the app opens Import
/// with zero polling timers!
pub fn attach_file_drop_handler<F>(title: &str, on_drop: F)
where
    F: Fn(PathBuf) + Send + 'static,
{
    let wide: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        if let Ok(hwnd) = FindWindowW(PCWSTR::null(), PCWSTR(wide.as_ptr())) {
            if !hwnd.0.is_null() {
                DragAcceptFiles(hwnd, true);
                let cb: Box<dyn Fn(PathBuf) + Send + 'static> = Box::new(on_drop);
                let boxed = Box::new(cb);
                let ptr = Box::into_raw(boxed) as usize;
                let _ = SetWindowSubclass(hwnd, Some(drop_subclass_proc), 0x4C44, ptr);
            }
        }
    }
}

unsafe extern "system" fn drop_subclass_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _uid: usize,
    ref_data: usize,
) -> LRESULT {
    if msg == WM_DROPFILES && ref_data != 0 {
        let hdrop = HDROP(wparam.0 as *mut _);
        let count = DragQueryFileW(hdrop, 0xFFFF_FFFF, None);
        if count > 0 {
            let mut buf = [0u16; 1024];
            let len = DragQueryFileW(hdrop, 0, Some(&mut buf)) as usize;
            if len > 0 {
                let path = PathBuf::from(String::from_utf16_lossy(&buf[..len]));
                let cb = &*(ref_data as *const Box<dyn Fn(PathBuf) + Send + 'static>);
                cb(path);
            }
        }
        DragFinish(hdrop);
        return LRESULT(0);
    }
    DefSubclassProc(hwnd, msg, wparam, lparam)
}

/// Probes video resolution, FPS, duration, and file size natively via Windows Media Foundation.
pub fn probe_video_info(path: &Path) -> Option<VideoProbeInfo> {
    if !path.is_file() {
        return None;
    }
    let size_mb = fs::metadata(path)
        .map(|m| m.len() as f32 / (1024.0 * 1024.0))
        .unwrap_or(0.0);
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        if MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET).is_err() {
            return None;
        }
        let res = (|| -> Option<VideoProbeInfo> {
            let mut attrs = None;
            MFCreateAttributes(&mut attrs, 1).ok()?;
            let attrs = attrs?;
            let wide: Vec<u16> = clean_path_str(path)
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            let reader = MFCreateSourceReaderFromURL(PCWSTR(wide.as_ptr()), &attrs).ok()?;
            let mt = reader
                .GetNativeMediaType(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32, 0)
                .or_else(|_| {
                    reader.GetCurrentMediaType(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32)
                })
                .ok()?;

            let mut width = 1920u32;
            let mut height = 1080u32;
            if let Ok(packed) = mt.GetUINT64(&MF_MT_FRAME_SIZE) {
                width = (packed >> 32) as u32;
                height = (packed & 0xFFFF_FFFF) as u32;
            }
            let mut fps = 30.0f32;
            if let Ok(packed) = mt.GetUINT64(&MF_MT_FRAME_RATE) {
                let num = (packed >> 32) as u32;
                let den = (packed & 0xFFFF_FFFF) as u32;
                if num > 0 && den > 0 {
                    let f = num as f32 / den as f32;
                    if (1.0..=240.0).contains(&f) {
                        fps = f;
                    }
                }
            }
            let dur_100ns: i64 = reader
                .GetPresentationAttribute(
                    MF_SOURCE_READER_MEDIASOURCE.0 as u32,
                    &MF_PD_DURATION,
                )
                .ok()
                .and_then(|v| {
                    i64::try_from(&v)
                        .ok()
                        .or_else(|| u64::try_from(&v).ok().map(|u| u as i64))
                })
                .unwrap_or(0);
            let duration_s = (dur_100ns.max(0) as f64) / 10_000_000.0;

            Some(VideoProbeInfo {
                width,
                height,
                fps,
                duration_s,
                size_mb,
            })
        })();
        let _ = MFShutdown();
        res
    }
}

/// Hardware-accelerated native Windows Media Foundation H.264 video optimizer & trimmer.
/// Downscales 4K -> 1080p 30fps or 720p 24fps and trims `trim_start_s..trim_end_s` with ZERO FFmpeg!
pub fn optimize_video_mf(
    req: &OptimizeRequest,
    mut on_progress: impl FnMut(f32),
) -> Result<VideoProbeInfo, String> {
    if !req.source.is_file() {
        return Err(format!("Video source missing: {}", req.source.display()));
    }
    if let Some(parent) = req.output.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Failed creating output dir: {e}"))?;
    }

    let info = probe_video_info(&req.source)
        .ok_or_else(|| "Unsupported or unreadable video file".to_string())?;

    let (max_w, max_h, target_fps, bitrate) = match req.preset {
        OptimizePreset::KeepOriginal => (
            info.width.max(64),
            info.height.max(64),
            info.fps.round().clamp(15.0, 60.0) as u32,
            12_000_000u32,
        ),
        OptimizePreset::Hd1080p30 => (1920u32, 1080u32, 30u32, 8_000_000u32),
        OptimizePreset::Eco720p24 => (1280u32, 720u32, 24u32, 4_000_000u32),
    };

    let (dst_w, dst_h) = compute_even_fit(info.width, info.height, max_w, max_h);
    let eff_fps = (info.fps.round() as u32).clamp(12, target_fps).max(12);
    let trim_start = req.trim_start_s.max(0.0);
    let trim_end = if req.trim_end_s > trim_start + 0.25 {
        req.trim_end_s.min(info.duration_s.max(trim_start + 0.5))
    } else {
        info.duration_s.max(1.0)
    };
    let span_s = (trim_end - trim_start).max(0.5);

    on_progress(0.02);

    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET)
            .map_err(|e| format!("MFStartup failed: {e}"))?;

        let res = transcode_mf_inner(
            &req.source,
            &req.output,
            dst_w,
            dst_h,
            eff_fps,
            bitrate,
            trim_start,
            trim_end,
            span_s,
            &mut on_progress,
        );
        let _ = MFShutdown();
        res?;
    }

    on_progress(1.0);
    probe_video_info(&req.output).ok_or_else(|| "Encoded output could not be verified".into())
}

#[allow(clippy::too_many_arguments)]
unsafe fn transcode_mf_inner(
    source: &Path,
    output: &Path,
    dst_w: u32,
    dst_h: u32,
    target_fps: u32,
    bitrate: u32,
    trim_start_s: f64,
    trim_end_s: f64,
    span_s: f64,
    on_progress: &mut impl FnMut(f32),
) -> Result<(), String> {
    // 1. Open SourceReader with hardware transforms + built-in MF video processing
    let mut r_attrs = None;
    MFCreateAttributes(&mut r_attrs, 3).map_err(|e| format!("MFCreateAttributes: {e}"))?;
    let r_attrs = r_attrs.unwrap();
    let _ = r_attrs.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1);
    let _ = r_attrs.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1);

    let src_w_str: Vec<u16> = clean_path_str(source)
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let reader: IMFSourceReader = MFCreateSourceReaderFromURL(PCWSTR(src_w_str.as_ptr()), &r_attrs)
        .map_err(|e| format!("MFCreateSourceReaderFromURL failed: {e}"))?;

    let _ = reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false);
    reader
        .SetStreamSelection(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32, true)
        .map_err(|e| format!("Select video stream failed: {e}"))?;

    // Try requesting NV12 directly at target resolution; fallback to native NV12 + Rust bilinear scale!
    let req_mt = MFCreateMediaType().map_err(|e| format!("MFCreateMediaType: {e}"))?;
    let _ = req_mt.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video);
    let _ = req_mt.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12);
    let _ = req_mt.SetUINT64(&MF_MT_FRAME_SIZE, pack_u32(dst_w, dst_h));

    if reader
        .SetCurrentMediaType(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32, None, &req_mt)
        .is_err()
    {
        let fallback_mt = MFCreateMediaType().map_err(|e| format!("MFCreateMediaType: {e}"))?;
        let _ = fallback_mt.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video);
        let _ = fallback_mt.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12);
        reader
            .SetCurrentMediaType(
                MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32,
                None,
                &fallback_mt,
            )
            .map_err(|e| format!("SetCurrentMediaType(NV12) failed: {e}"))?;
    }

    let (mut cur_w, mut cur_h, mut cur_stride) = read_current_nv12_format(&reader);

    // 2. Open SinkWriter for hardware H.264 MP4 output
    let mut w_attrs = None;
    MFCreateAttributes(&mut w_attrs, 3).map_err(|e| format!("Sink MFCreateAttributes: {e}"))?;
    let w_attrs = w_attrs.unwrap();
    let _ = w_attrs.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1);
    let _ = w_attrs.SetUINT32(&MF_SINK_WRITER_DISABLE_THROTTLING, 1);

    let dst_w_str: Vec<u16> = clean_path_str(output)
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let writer: IMFSinkWriter =
        MFCreateSinkWriterFromURL(PCWSTR(dst_w_str.as_ptr()), None, &w_attrs)
            .map_err(|e| format!("MFCreateSinkWriterFromURL failed: {e}"))?;

    let out_mt = MFCreateMediaType().map_err(|e| format!("Out MFCreateMediaType: {e}"))?;
    let _ = out_mt.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video);
    let _ = out_mt.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264);
    let _ = out_mt.SetUINT32(&MF_MT_AVG_BITRATE, bitrate);
    let _ = out_mt.SetUINT32(&MF_MT_INTERLACE_MODE, MF_VIDEO_INTERLACE_PROGRESSIVE);
    let _ = out_mt.SetUINT64(&MF_MT_FRAME_SIZE, pack_u32(dst_w, dst_h));
    let _ = out_mt.SetUINT64(&MF_MT_FRAME_RATE, pack_u32(target_fps, 1));
    let _ = out_mt.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack_u32(1, 1));

    let stream_idx = writer
        .AddStream(&out_mt)
        .map_err(|e| format!("SinkWriter AddStream(H264) failed: {e}"))?;

    let in_mt = MFCreateMediaType().map_err(|e| format!("In MFCreateMediaType: {e}"))?;
    let _ = in_mt.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video);
    let _ = in_mt.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12);
    let _ = in_mt.SetUINT32(&MF_MT_INTERLACE_MODE, MF_VIDEO_INTERLACE_PROGRESSIVE);
    let _ = in_mt.SetUINT64(&MF_MT_FRAME_SIZE, pack_u32(dst_w, dst_h));
    let _ = in_mt.SetUINT64(&MF_MT_FRAME_RATE, pack_u32(target_fps, 1));
    let _ = in_mt.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack_u32(1, 1));
    let _ = in_mt.SetUINT32(&MF_MT_DEFAULT_STRIDE, dst_w);

    writer
        .SetInputMediaType(stream_idx, &in_mt, None)
        .map_err(|e| format!("SinkWriter SetInputMediaType(NV12) failed: {e}"))?;

    writer
        .BeginWriting()
        .map_err(|e| format!("SinkWriter BeginWriting failed: {e}"))?;

    // Seek to trim start if requested
    if trim_start_s > 0.05 {
        let seek_100ns = (trim_start_s * 10_000_000.0) as i64;
        let pv = PROPVARIANT::from(seek_100ns);
        let _ = reader.SetCurrentPosition(&GUID::zeroed(), &pv);
    }

    let frame_dur_100ns: i64 = (10_000_000i64 / target_fps.max(1) as i64).max(1);
    let start_100ns = (trim_start_s * 10_000_000.0) as i64;
    let end_100ns = (trim_end_s * 10_000_000.0) as i64;
    let mut written_frames: i64 = 0;
    let mut next_accept_ts: i64 = start_100ns;
    let mut last_prog = 0.02f32;

    loop {
        let mut flags = 0u32;
        let mut ts_100ns = 0i64;
        let mut sample_opt: Option<IMFSample> = None;

        let hr = reader.ReadSample(
            MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32,
            0,
            None,
            Some(&mut flags),
            Some(&mut ts_100ns),
            Some(&mut sample_opt),
        );
        if hr.is_err() {
            break;
        }
        if (flags & MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32) != 0 {
            let (w, h, s) = read_current_nv12_format(&reader);
            if w > 0 && h > 0 {
                cur_w = w;
                cur_h = h;
                cur_stride = s;
            }
        }
        if (flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32) != 0 {
            break;
        }
        if ts_100ns > end_100ns && written_frames > 0 {
            break;
        }
        if ts_100ns < start_100ns - frame_dur_100ns {
            continue;
        }
        if written_frames > 0 && ts_100ns + (frame_dur_100ns / 3) < next_accept_ts {
            continue;
        }

        let Some(sample) = sample_opt else {
            continue;
        };

        let out_sample = pack_nv12_sample_for_sink(
            &sample,
            cur_w,
            cur_h,
            cur_stride,
            dst_w,
            dst_h,
            written_frames * frame_dur_100ns,
            frame_dur_100ns,
        )?;

        writer
            .WriteSample(stream_idx, &out_sample)
            .map_err(|e| format!("SinkWriter WriteSample failed: {e}"))?;

        written_frames += 1;
        next_accept_ts = ts_100ns + frame_dur_100ns;

        let cur_s = (ts_100ns.saturating_sub(start_100ns) as f64) / 10_000_000.0;
        let prog = (0.04 + 0.92 * (cur_s / span_s).clamp(0.0, 1.0)) as f32;
        if prog - last_prog >= 0.02 {
            last_prog = prog;
            on_progress(prog);
        }
    }

    if written_frames == 0 {
        return Err("No video frames could be decoded in the selected range".into());
    }

    writer
        .Finalize()
        .map_err(|e| format!("SinkWriter Finalize failed: {e}"))?;
    Ok(())
}

unsafe fn read_current_nv12_format(reader: &IMFSourceReader) -> (u32, u32, u32) {
    let mut w = 1920u32;
    let mut h = 1080u32;
    let mut stride = 0u32;
    if let Ok(mt) = reader.GetCurrentMediaType(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32) {
        if let Ok(packed) = mt.GetUINT64(&MF_MT_FRAME_SIZE) {
            w = (packed >> 32) as u32;
            h = (packed & 0xFFFF_FFFF) as u32;
        }
        if let Ok(s) = mt.GetUINT32(&MF_MT_DEFAULT_STRIDE) {
            stride = (s as i32).unsigned_abs();
        }
    }
    (w, h, stride.max(w))
}

#[allow(clippy::too_many_arguments)]
unsafe fn pack_nv12_sample_for_sink(
    in_sample: &IMFSample,
    src_w: u32,
    src_h: u32,
    default_stride: u32,
    dst_w: u32,
    dst_h: u32,
    out_ts: i64,
    out_dur: i64,
) -> Result<IMFSample, String> {
    let buf = in_sample
        .ConvertToContiguousBuffer()
        .map_err(|e| format!("ConvertToContiguousBuffer: {e}"))?;

    let dst_len = (dst_w as usize) * (dst_h as usize) * 3 / 2;
    let out_buf: IMFMediaBuffer =
        MFCreateMemoryBuffer(dst_len as u32).map_err(|e| format!("MFCreateMemoryBuffer: {e}"))?;
    let mut out_ptr = std::ptr::null_mut();
    out_buf
        .Lock(&mut out_ptr, None, None)
        .map_err(|e| format!("Out buffer Lock: {e}"))?;
    let dst_slice = std::slice::from_raw_parts_mut(out_ptr, dst_len);

    let mut copied = false;
    if let Ok(buf2d) = buf.cast::<IMF2DBuffer>() {
        let mut ptr = std::ptr::null_mut();
        let mut pitch = 0i32;
        if buf2d.Lock2D(&mut ptr, &mut pitch).is_ok() && !ptr.is_null() && pitch > 0 {
            let stride = pitch as u32;
            let src_len = (stride as usize) * (src_h as usize) * 3 / 2;
            let src_slice = std::slice::from_raw_parts(ptr, src_len);
            rescale_or_copy_nv12(src_slice, src_w, src_h, stride, dst_slice, dst_w, dst_h);
            let _ = buf2d.Unlock2D();
            copied = true;
        }
    }
    if !copied {
        let mut ptr = std::ptr::null_mut();
        let mut cur_len = 0u32;
        if buf.Lock(&mut ptr, None, Some(&mut cur_len)).is_ok() && !ptr.is_null() {
            let stride = default_stride.max(src_w);
            let src_slice = std::slice::from_raw_parts(ptr, cur_len as usize);
            rescale_or_copy_nv12(src_slice, src_w, src_h, stride, dst_slice, dst_w, dst_h);
            let _ = buf.Unlock();
        }
    }

    let _ = out_buf.Unlock();
    let _ = out_buf.SetCurrentLength(dst_len as u32);

    let out_sample = MFCreateSample().map_err(|e| format!("MFCreateSample: {e}"))?;
    out_sample
        .AddBuffer(&out_buf)
        .map_err(|e| format!("AddBuffer: {e}"))?;
    let _ = out_sample.SetSampleTime(out_ts);
    let _ = out_sample.SetSampleDuration(out_dur);
    Ok(out_sample)
}

/// Fast NV12 copy (when dimensions match) or crisp bilinear downscale (e.g., 4K -> 1080p/720p).
fn rescale_or_copy_nv12(
    src: &[u8],
    src_w: u32,
    src_h: u32,
    src_stride: u32,
    dst: &mut [u8],
    dst_w: u32,
    dst_h: u32,
) {
    let s_stride = src_stride.max(src_w) as usize;
    let total_rows = src.len() / s_stride.max(1);
    let src_y_h = ((total_rows * 2) / 3).max(src_h as usize);
    let src_uv_off = src_y_h * s_stride;

    let d_w = dst_w as usize;
    let d_h = dst_h as usize;
    let dst_uv_off = d_w * d_h;

    if src_w == dst_w && src_h == dst_h {
        for y in 0..d_h {
            let s0 = y * s_stride;
            let d0 = y * d_w;
            if s0 + d_w <= src.len() && d0 + d_w <= dst_uv_off {
                dst[d0..d0 + d_w].copy_from_slice(&src[s0..s0 + d_w]);
            }
        }
        for y in 0..(d_h / 2) {
            let s0 = src_uv_off + y * s_stride;
            let d0 = dst_uv_off + y * d_w;
            if s0 + d_w <= src.len() && d0 + d_w <= dst.len() {
                dst[d0..d0 + d_w].copy_from_slice(&src[s0..s0 + d_w]);
            }
        }
        return;
    }

    // Crisp box/bilinear downscale for Y plane
    let sw = src_w.max(1) as usize;
    let sh = src_h.max(1) as usize;
    for dy in 0..d_h {
        let sy0 = (dy * sh) / d_h;
        let sy1 = (sy0 + 1).min(sh - 1);
        let row0 = sy0 * s_stride;
        let row1 = sy1 * s_stride;
        let drow = dy * d_w;
        for dx in 0..d_w {
            let sx0 = (dx * sw) / d_w;
            let sx1 = (sx0 + 1).min(sw - 1);
            let i00 = row0 + sx0;
            let i10 = row0 + sx1;
            let i01 = row1 + sx0;
            let i11 = row1 + sx1;
            if i11 < src.len() {
                let sum = src[i00] as u32 + src[i10] as u32 + src[i01] as u32 + src[i11] as u32;
                dst[drow + dx] = ((sum + 2) >> 2) as u8;
            }
        }
    }

    // Crisp UV plane downscale
    let sw_uv = (sw / 2).max(1);
    let sh_uv = (sh / 2).max(1);
    let dw_uv = (d_w / 2).max(1);
    let dh_uv = (d_h / 2).max(1);
    for dy in 0..dh_uv {
        let sy = (dy * sh_uv) / dh_uv;
        let srow = src_uv_off + sy * s_stride;
        let drow = dst_uv_off + dy * d_w;
        for dx in 0..dw_uv {
            let sx = (dx * sw_uv) / dw_uv;
            let si = srow + sx * 2;
            let di = drow + dx * 2;
            if si + 1 < src.len() && di + 1 < dst.len() {
                dst[di] = src[si];
                dst[di + 1] = src[si + 1];
            }
        }
    }
}

/// Validates that `dir` is a real Web Wallpaper folder containing `index.html`, `index.htm`,
/// `LivelyInfo.json`, or Wallpaper Engine `project.json` with a valid HTML entry.
/// Returns `Ok((display_title, entry_html_filename))` or a user-friendly validation error.
pub fn validate_web_wallpaper_folder(dir: &Path) -> Result<(String, String), String> {
    if !dir.is_dir() {
        return Err("Selected path is not a folder.".into());
    }
    let info = read_lively_info_from_dir(dir);
    let we_info = read_project_json_meta(dir);

    let entry = info
        .as_ref()
        .and_then(|i| i.file_name.clone())
        .filter(|f| {
            let fl = f.to_ascii_lowercase();
            (fl.ends_with(".html") || fl.ends_with(".htm")) && dir.join(f).is_file()
        })
        .or_else(|| {
            we_info.as_ref().and_then(|(_, file)| {
                file.clone().filter(|f| {
                    let fl = f.to_ascii_lowercase();
                    (fl.ends_with(".html") || fl.ends_with(".htm")) && dir.join(f).is_file()
                })
            })
        })
        .or_else(|| find_html_in_dir(dir))
        .ok_or_else(|| {
            "Not a valid web wallpaper folder: missing index.html, LivelyInfo.json, or project.json."
                .to_string()
        })?;

    let fallback = dir
        .file_name()
        .and_then(|s| s.to_str())
        .map(humanize_label)
        .unwrap_or_else(|| "Web Wallpaper".into());
    let title = info
        .and_then(|i| i.title)
        .filter(|t| !t.trim().is_empty())
        .or_else(|| we_info.and_then(|(t, _)| t).filter(|t| !t.trim().is_empty()))
        .unwrap_or(fallback);

    Ok((title, entry))
}

fn read_project_json_meta(dir: &Path) -> Option<(Option<String>, Option<String>)> {
    let raw = fs::read_to_string(dir.join("project.json")).ok()?;
    let clean = sanitize_relaxed_json(&raw);
    let v: serde_json::Value = serde_json::from_str(&clean).ok()?;
    let title = v.get("title").and_then(|x| x.as_str()).map(|s| s.to_string());
    let file = v.get("file").and_then(|x| x.as_str()).map(|s| s.to_string());
    Some((title, file))
}

/// Thresholds above which an imported video is treated as a large video / movie and linked
/// without cloning disk space by default (250 MB or 5 minutes).
pub const LARGE_VIDEO_SIZE_BYTES: u64 = 250 * 1024 * 1024;
pub const LARGE_VIDEO_DURATION_S: f64 = 300.0;

pub fn is_large_video_file(path: &Path, duration_s: Option<f64>) -> bool {
    let bytes = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    bytes > LARGE_VIDEO_SIZE_BYTES || duration_s.unwrap_or(0.0) > LARGE_VIDEO_DURATION_S
}

/// Checks available disk space on the volume containing `target_dir` before cloning a file,
/// keeping a 256 MB safety buffer so LivelyDreams can never fill up a user's drive.
pub fn check_free_disk_space(target_dir: &Path, needed_bytes: u64) -> Result<(), String> {
    use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    if needed_bytes == 0 {
        return Ok(());
    }
    let probe = if target_dir.exists() {
        target_dir.to_path_buf()
    } else {
        target_dir
            .parent()
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| target_dir.to_path_buf())
    };
    let wide: Vec<u16> = probe
        .as_os_str()
        .to_string_lossy()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mut avail = 0u64;
    let ok = unsafe { GetDiskFreeSpaceExW(PCWSTR(wide.as_ptr()), Some(&mut avail), None, None) };
    if ok.is_ok() {
        let headroom = 256u64 * 1024 * 1024;
        let required = needed_bytes.saturating_add(headroom);
        if avail < required {
            let need_mb = needed_bytes as f64 / (1024.0 * 1024.0);
            let avail_mb = avail as f64 / (1024.0 * 1024.0);
            return Err(format!(
                "Not enough disk space in library folder ({avail_mb:.0} MB free, need {need_mb:.0} MB + buffer). Choose Link Original instead."
            ));
        }
    }
    Ok(())
}

fn copy_file_with_progress(
    src: &Path,
    dst: &Path,
    on_progress: &mut impl FnMut(f32, &str),
) -> Result<(), String> {
    use std::io::{Read, Write};
    let total = fs::metadata(src).map(|m| m.len()).unwrap_or(0);
    if let Some(parent) = dst.parent() {
        check_free_disk_space(parent, total)?;
    }
    if total < 32 * 1024 * 1024 {
        on_progress(0.45, "Copying video into library...");
        fs::copy(src, dst).map_err(|e| format!("Copy video failed: {e}"))?;
        return Ok(());
    }
    let mut reader = fs::File::open(src).map_err(|e| format!("Open video failed: {e}"))?;
    let mut writer = fs::File::create(dst).map_err(|e| format!("Create destination failed: {e}"))?;
    let mut buf = vec![0u8; 4 * 1024 * 1024];
    let mut copied = 0u64;
    let total_mb = total as f64 / (1024.0 * 1024.0);
    loop {
        let n = reader.read(&mut buf).map_err(|e| format!("Read failed: {e}"))?;
        if n == 0 {
            break;
        }
        writer.write_all(&buf[..n]).map_err(|e| {
            let _ = fs::remove_file(dst);
            format!("Write failed: {e}")
        })?;
        copied += n as u64;
        let frac = (copied as f32 / total.max(1) as f32).clamp(0.0, 1.0);
        let done_mb = copied as f64 / (1024.0 * 1024.0);
        let msg = format!("Copying video ({done_mb:.0} / {total_mb:.0} MB)...");
        on_progress(0.10 + frac * 0.74, &msg);
    }
    Ok(())
}

/// Imports a wallpaper file (`.mp4`/`.webm`/`.mkv`/`.mov`/`.zip`/`.html`/`.gif`/image)
/// OR folder (Web wallpaper folder, single-video folder, or multi-video/collection folder)
/// into clean individual managed folders inside the active library directory.
pub fn import_any_path_batch(
    source_path: &Path,
    preset: OptimizePreset,
    trim_start_s: f64,
    trim_end_s: f64,
    link_large_video: bool,
    mut on_progress: impl FnMut(f32, &str),
) -> Result<Vec<WallpaperEntry>, String> {
    if source_path.is_dir() {
        // Case 1: valid Web wallpaper folder (index.html / project.json / HTML LivelyInfo.json)
        if validate_web_wallpaper_folder(source_path).is_ok() {
            let one = import_into_managed_library(
                source_path,
                preset,
                trim_start_s,
                trim_end_s,
                link_large_video,
                on_progress,
            )?;
            return Ok(vec![one]);
        }

        // Case 2: video / ZIP / web-subfolder collection folder — copy each item into its own managed folder!
        let mut items: Vec<PathBuf> = fs::read_dir(source_path)
            .map_err(|e| format!("Cannot read folder: {e}"))?
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                if p.is_dir() {
                    validate_web_wallpaper_folder(p).is_ok()
                } else {
                    let ext = p
                        .extension()
                        .and_then(|e| e.to_str())
                        .unwrap_or("")
                        .to_ascii_lowercase();
                    matches!(
                        ext.as_str(),
                        "mp4" | "webm" | "mkv" | "mov" | "avi" | "zip" | "html" | "htm" | "gif" | "png" | "jpg" | "jpeg" | "webp"
                    )
                }
            })
            .collect();
        items.sort();
        if items.is_empty() {
            return Err("No valid web wallpaper (index.html) or video files found in that folder.".into());
        }

        // Single-video folder with optional existing thumb.png / preview.gif: preserve folder title & previews!
        let single_vid_dir = items.len() == 1
            && items[0].is_file()
            && matches!(
                items[0].extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase().as_str(),
                "mp4" | "webm" | "mkv" | "mov" | "avi"
            );
        if single_vid_dir {
            let mut entry = import_into_managed_library(
                &items[0],
                OptimizePreset::KeepOriginal,
                0.0,
                0.0,
                link_large_video,
                |p, m| on_progress(p, m),
            )?;
            if let Some(dir_name) = source_path.file_name().and_then(|s| s.to_str()) {
                let title = humanize_label(dir_name);
                if !title.is_empty() && entry.name != title {
                    entry.name = title;
                    if let Some(pkg_dir) = studio_core::library::find_managed_package_dir_by_id(&entry.id)
                        .or_else(|| Path::new(&entry.source).parent().map(|p| p.to_path_buf()))
                    {
                        let _ = save_entry_manifest(&pkg_dir, &entry);
                    }
                }
            }
            return Ok(vec![entry]);
        }

        let total = items.len();
        let mut results = Vec::new();
        for (i, item) in items.iter().enumerate() {
            let label = item
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("item")
                .to_string();
            let base = i as f32 / total as f32;
            let span = 1.0 / total as f32;
            if let Ok(entry) = import_into_managed_library(
                item,
                OptimizePreset::KeepOriginal,
                0.0,
                0.0,
                link_large_video,
                |p, _| on_progress(base + p * span, &format!("Importing {}/{total}: {label}", i + 1)),
            ) {
                results.push(entry);
            }
        }
        if results.is_empty() {
            return Err("None of the files in that folder could be imported.".into());
        }
        on_progress(1.0, &format!("Imported {} wallpapers", results.len()));
        return Ok(results);
    }

    let one = import_into_managed_library(
        source_path,
        preset,
        trim_start_s,
        trim_end_s,
        link_large_video,
        on_progress,
    )?;
    Ok(vec![one])
}

fn sanitize_web_package_json(pkg_dir: &Path) {
    let lp = pkg_dir.join("LivelyProperties.json");
    if lp.is_file() {
        if let Ok(raw) = fs::read_to_string(&lp) {
            let clean = sanitize_relaxed_json(&raw);
            if serde_json::from_str::<serde_json::Value>(&clean).is_ok() && clean != raw {
                let _ = fs::write(&lp, clean);
            }
        }
    }
}

/// Imports ANY supported wallpaper file (`.mp4`/`.webm`/`.mkv`/`.mov`/`.zip`/`.html`/`.gif`/images)
/// into the managed `<LibraryDir>\<slug-hash>\` package folder, linking large movies without cloning
/// disk space when `link_large_video == true`, and generating crisp `thumb.png` + safe `preview.gif`!
pub fn import_into_managed_library(
    source_path: &Path,
    preset: OptimizePreset,
    trim_start_s: f64,
    trim_end_s: f64,
    link_large_video: bool,
    mut on_progress: impl FnMut(f32, &str),
) -> Result<WallpaperEntry, String> {
    if !source_path.exists() {
        return Err(format!("Source does not exist: {}", source_path.display()));
    }

    on_progress(0.02, "Inspecting source file...");
    let stem = source_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Wallpaper");
    let ext = source_path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    // 1. ZIP package (extract into staging first so final folder uses clean title!)
    if ext == "zip" {
        on_progress(0.15, "Extracting ZIP package...");
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(1);
        let stage_dir = studio_core::library_dir().join(format!(".import-staging-{ts}"));
        let _ = fs::remove_dir_all(&stage_dir);
        fs::create_dir_all(&stage_dir).map_err(|e| format!("Create staging dir failed: {e}"))?;

        if let Err(e) = extract_zip_to_dir(source_path, &stage_dir) {
            let _ = fs::remove_dir_all(&stage_dir);
            return Err(e);
        }
        sanitize_web_package_json(&stage_dir);

        let info = read_lively_info_from_dir(&stage_dir);
        let we_title = read_project_json_meta(&stage_dir).and_then(|(t, _)| t);
        let title = info
            .as_ref()
            .and_then(|i| i.title.clone())
            .filter(|s| !s.trim().is_empty())
            .or_else(|| we_title.filter(|s| !s.trim().is_empty()))
            .unwrap_or_else(|| humanize_label(stem));

        let (pkg_id, pkg_dir) = match create_managed_package_dir(&title) {
            Ok(pair) => pair,
            Err(e) => {
                let _ = fs::remove_dir_all(&stage_dir);
                return Err(format!("Create package dir failed: {e}"));
            }
        };
        if let Err(e) = move_dir_contents(&stage_dir, &pkg_dir) {
            let _ = fs::remove_dir_all(&stage_dir);
            let _ = fs::remove_dir_all(&pkg_dir);
            return Err(e);
        }
        let _ = fs::remove_dir_all(&stage_dir);

        let html_entry = info
            .as_ref()
            .and_then(|i| i.file_name.clone())
            .filter(|f| {
                let fl = f.to_ascii_lowercase();
                (fl.ends_with(".html") || fl.ends_with(".htm")) && pkg_dir.join(f).is_file()
            })
            .or_else(|| find_html_in_dir(&pkg_dir));

        let mut entry = if let Some(entry_html) = html_entry {
            on_progress(0.70, "Generating web preview GIF...");
            let is_interactive = detect_web_interactivity(&pkg_dir);
            WallpaperEntry {
                id: pkg_id.clone(),
                name: title.clone(),
                kind: WallpaperKind::WebHelper,
                source: pkg_dir.display().to_string(),
                codec_label: "HTML / WebGL".into(),
                resolution: if is_interactive { "Interactive".into() } else { "WebView2".into() },
                default_fps: 30,
                est_ram_mb: 75.0,
                favorite: false,
                accent_hex: "#A78BFA".into(),
                entry_file: Some(entry_html),
                thumb_file: info.as_ref().and_then(|i| i.thumbnail.clone()),
                preview_file: info.as_ref().and_then(|i| i.preview.clone()),
                managed: true,
                is_interactive,
            }
        } else if let Some(vid_file) = find_video_in_dir(&pkg_dir) {
            let final_vid = maybe_optimize_video(
                &vid_file,
                &pkg_dir.join("wallpaper.mp4"),
                preset,
                trim_start_s,
                trim_end_s,
                &mut on_progress,
            )?;
            let probe = probe_video_info(&final_vid);
            WallpaperEntry {
                id: pkg_id.clone(),
                name: title.clone(),
                kind: WallpaperKind::Video,
                source: final_vid.display().to_string(),
                codec_label: "MP4 · DXVA".into(),
                resolution: probe
                    .as_ref()
                    .map(|p| format!("{}x{} · {:.1} MB", p.width, p.height, p.size_mb))
                    .unwrap_or_else(|| "Video".into()),
                default_fps: probe
                    .as_ref()
                    .map(|p| p.fps.round().clamp(15.0, 60.0) as u32)
                    .unwrap_or(30),
                est_ram_mb: 22.0,
                favorite: false,
                accent_hex: "#38BDF8".into(),
                entry_file: None,
                thumb_file: info.as_ref().and_then(|i| i.thumbnail.clone()),
                preview_file: info.as_ref().and_then(|i| i.preview.clone()),
                managed: true,
                is_interactive: false,
            }
        } else {
            let _ = fs::remove_dir_all(&pkg_dir);
            return Err("ZIP contains neither an HTML wallpaper nor a video file".into());
        };

        on_progress(0.86, "Creating thumbnail & animated GIF...");
        generate_package_previews(&pkg_dir, &mut entry);
        save_entry_manifest(&pkg_dir, &entry)?;
        let _ = save_wallpaper_settings_at_dir(&pkg_dir, &WallpaperCustomSettings::default());
        on_progress(1.0, "Imported cleanly");
        return Ok(entry);
    }

    let pkg_title_hint = if source_path.is_dir() {
        let info = read_lively_info_from_dir(source_path);
        let we_title = read_project_json_meta(source_path).and_then(|(t, _)| t);
        info.as_ref()
            .and_then(|i| i.title.clone())
            .filter(|s| !s.trim().is_empty())
            .or_else(|| we_title.filter(|s| !s.trim().is_empty()))
            .unwrap_or_else(|| humanize_label(stem))
    } else {
        humanize_label(stem)
    };
    let (pkg_id, pkg_dir) = create_managed_package_dir(&pkg_title_hint)
        .map_err(|e| format!("Create package dir failed: {e}"))?;

    // 2. Video file (zero-clone link for large movies, or lossless copy/hardware optimize + auto preview.gif & thumb.png)
    if matches!(ext.as_str(), "mp4" | "webm" | "mkv" | "mov" | "avi") {
        let probe_src = probe_video_info(source_path);
        let should_link = link_large_video
            && preset == OptimizePreset::KeepOriginal
            && trim_start_s <= 0.05
            && trim_end_s <= 0.05
            && is_large_video_file(source_path, probe_src.as_ref().map(|p| p.duration_s));

        let final_vid = if should_link {
            on_progress(0.35, "Linking original video (0 MB cloned)...");
            fs::canonicalize(source_path)
                .map(|p| PathBuf::from(clean_path_str(&p)))
                .unwrap_or_else(|_| source_path.to_path_buf())
        } else {
            let out_name = if preset == OptimizePreset::KeepOriginal
                && trim_start_s <= 0.05
                && trim_end_s <= 0.05
            {
                format!("wallpaper.{ext}")
            } else {
                "wallpaper.mp4".to_string()
            };
            let dst = pkg_dir.join(out_name);
            maybe_optimize_video(
                source_path,
                &dst,
                preset,
                trim_start_s,
                trim_end_s,
                &mut on_progress,
            )?
        };
        let probe = if should_link {
            probe_src.or_else(|| probe_video_info(&final_vid))
        } else {
            probe_video_info(&final_vid)
        };
        let res_label = probe
            .as_ref()
            .map(|p| {
                let sz = if p.size_mb >= 1024.0 {
                    format!("{:.2} GB", p.size_mb / 1024.0)
                } else {
                    format!("{:.1} MB", p.size_mb)
                };
                format!("{}x{} · {sz}", p.width, p.height)
            })
            .unwrap_or_else(|| "Video".into());
        let mut entry = WallpaperEntry {
            id: pkg_id.clone(),
            name: humanize_label(stem),
            kind: WallpaperKind::Video,
            source: clean_path_str(&final_vid),
            codec_label: if should_link {
                format!("{} · DXVA · Linked", ext.to_ascii_uppercase())
            } else {
                match preset {
                    OptimizePreset::Hd1080p30 => "MP4 · 1080p DXVA".into(),
                    OptimizePreset::Eco720p24 => "MP4 · 720p Eco".into(),
                    OptimizePreset::KeepOriginal => format!("{} · DXVA", ext.to_ascii_uppercase()),
                }
            },
            resolution: res_label,
            default_fps: probe
                .as_ref()
                .map(|p| p.fps.round().clamp(15.0, 60.0) as u32)
                .unwrap_or(30),
            est_ram_mb: if preset == OptimizePreset::Eco720p24 {
                16.0
            } else {
                22.0
            },
            favorite: false,
            accent_hex: "#38BDF8".into(),
            entry_file: None,
            thumb_file: None,
            preview_file: None,
            managed: true,
            is_interactive: false,
        };
        on_progress(0.84, "Creating thumbnail & safe preview GIF...");
        generate_package_previews(&pkg_dir, &mut entry);
        save_entry_manifest(&pkg_dir, &entry)?;
        let _ = save_wallpaper_settings_at_dir(&pkg_dir, &WallpaperCustomSettings::default());
        on_progress(1.0, if should_link { "Video linked cleanly" } else { "Video ready" });
        return Ok(entry);
    }

    // 3. Single HTML file or Web Wallpaper folder
    if ext == "html" || ext == "htm" || source_path.is_dir() {
        on_progress(0.28, "Copying web wallpaper files...");
        let (src_dir, entry_name) = if source_path.is_dir() {
            let (_, entry) = validate_web_wallpaper_folder(source_path)?;
            (source_path.to_path_buf(), entry)
        } else {
            let fname = source_path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("index.html")
                .to_string();
            let dst_file = pkg_dir.join(&fname);
            fs::copy(source_path, &dst_file).map_err(|e| format!("Copy HTML failed: {e}"))?;
            let is_interactive = detect_web_interactivity(&pkg_dir);
            let mut entry = WallpaperEntry {
                id: pkg_id.clone(),
                name: humanize_label(stem),
                kind: WallpaperKind::WebHelper,
                source: pkg_dir.display().to_string(),
                codec_label: "HTML / WebGL".into(),
                resolution: if is_interactive { "Interactive".into() } else { "WebView2".into() },
                default_fps: 30,
                est_ram_mb: 75.0,
                favorite: false,
                accent_hex: "#A78BFA".into(),
                entry_file: Some(fname),
                thumb_file: None,
                preview_file: None,
                managed: true,
                is_interactive,
            };
            generate_package_previews(&pkg_dir, &mut entry);
            save_entry_manifest(&pkg_dir, &entry)?;
            let _ = save_wallpaper_settings_at_dir(&pkg_dir, &WallpaperCustomSettings::default());
            on_progress(1.0, "HTML wallpaper imported");
            return Ok(entry);
        };
        copy_dir_recursive(&src_dir, &pkg_dir)?;
        sanitize_web_package_json(&pkg_dir);
        let info = read_lively_info_from_dir(&pkg_dir);
        let we_title = read_project_json_meta(&pkg_dir).and_then(|(t, _)| t);
        let is_interactive = detect_web_interactivity(&pkg_dir);
        let mut entry = WallpaperEntry {
            id: pkg_id.clone(),
            name: info
                .as_ref()
                .and_then(|i| i.title.clone())
                .filter(|s| !s.trim().is_empty())
                .or_else(|| we_title.filter(|s| !s.trim().is_empty()))
                .unwrap_or_else(|| humanize_label(stem)),
            kind: WallpaperKind::WebHelper,
            source: pkg_dir.display().to_string(),
            codec_label: "HTML / WebGL".into(),
            resolution: if is_interactive { "Interactive".into() } else { "WebView2".into() },
            default_fps: 30,
            est_ram_mb: 75.0,
            favorite: false,
            accent_hex: "#A78BFA".into(),
            entry_file: Some(entry_name),
            thumb_file: info.as_ref().and_then(|i| i.thumbnail.clone()),
            preview_file: info.as_ref().and_then(|i| i.preview.clone()),
            managed: true,
            is_interactive,
        };
        on_progress(0.84, "Creating thumbnail & animated GIF...");
        generate_package_previews(&pkg_dir, &mut entry);
        save_entry_manifest(&pkg_dir, &entry)?;
        let _ = save_wallpaper_settings_at_dir(&pkg_dir, &WallpaperCustomSettings::default());
        on_progress(1.0, "Web folder imported");
        return Ok(entry);
    }

    // 4. Static image / GIF fallback
    if matches!(ext.as_str(), "jpg" | "jpeg" | "png" | "webp" | "bmp" | "gif") {
        on_progress(0.4, "Copying image into library...");
        let dst = pkg_dir.join(format!("wallpaper.{ext}"));
        fs::copy(source_path, &dst).map_err(|e| format!("Copy image failed: {e}"))?;
        let mut entry = classify_any_file(&dst)
            .ok_or_else(|| "Unsupported image format".to_string())?;
        entry.id = pkg_id.clone();
        entry.name = humanize_label(stem);
        entry.managed = true;
        generate_package_previews(&pkg_dir, &mut entry);
        save_entry_manifest(&pkg_dir, &entry)?;
        let _ = save_wallpaper_settings_at_dir(&pkg_dir, &WallpaperCustomSettings::default());
        on_progress(1.0, "Image imported");
        return Ok(entry);
    }

    let _ = fs::remove_dir_all(&pkg_dir);
    Err(format!("Unsupported file type: .{ext}"))
}

fn maybe_optimize_video(
    src: &Path,
    dst: &Path,
    preset: OptimizePreset,
    trim_start_s: f64,
    trim_end_s: f64,
    on_progress: &mut impl FnMut(f32, &str),
) -> Result<PathBuf, String> {
    let needs_encode = preset != OptimizePreset::KeepOriginal
        || trim_start_s > 0.05
        || trim_end_s > 0.05;
    if !needs_encode {
        if src != dst {
            copy_file_with_progress(src, dst, on_progress)?;
        }
        return Ok(dst.to_path_buf());
    }
    let label = match preset {
        OptimizePreset::Hd1080p30 => "Hardware encoding 1080p 30fps...",
        OptimizePreset::Eco720p24 => "Hardware encoding 720p 24fps...",
        OptimizePreset::KeepOriginal => "Trimming video...",
    };
    on_progress(0.1, label);
    let tmp_out = dst.with_extension("tmp.mp4");
    let req = OptimizeRequest {
        source: src.to_path_buf(),
        output: tmp_out.clone(),
        preset,
        trim_start_s,
        trim_end_s,
    };
    optimize_video_mf(&req, |p| on_progress(0.1 + p * 0.85, label))?;
    let _ = fs::remove_file(dst);
    fs::rename(&tmp_out, dst).map_err(|e| format!("Finalize output file failed: {e}"))?;
    Ok(dst.to_path_buf())
}

fn compute_even_fit(src_w: u32, src_h: u32, max_w: u32, max_h: u32) -> (u32, u32) {
    let sw = src_w.max(64);
    let sh = src_h.max(64);
    let scale = (max_w as f32 / sw as f32)
        .min(max_h as f32 / sh as f32)
        .min(1.0);
    let dw = (((sw as f32 * scale).round() as u32).max(64) + 1) & !1;
    let dh = (((sh as f32 * scale).round() as u32).max(64) + 1) & !1;
    (dw, dh)
}

fn pack_u32(hi: u32, lo: u32) -> u64 {
    ((hi as u64) << 32) | (lo as u64)
}

fn clean_path_str(p: &Path) -> String {
    let s = p.display().to_string();
    s.strip_prefix(r"\\?\").unwrap_or(&s).to_string()
}

fn find_html_in_dir(dir: &Path) -> Option<String> {
    if dir.join("index.html").is_file() {
        return Some("index.html".into());
    }
    let Ok(rd) = fs::read_dir(dir) else {
        return None;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_file() {
            if let Some(ext) = p.extension().and_then(|x| x.to_str()) {
                if ext.eq_ignore_ascii_case("html") || ext.eq_ignore_ascii_case("htm") {
                    return p.file_name().and_then(|n| n.to_str()).map(|s| s.to_string());
                }
            }
        }
    }
    None
}

fn find_video_in_dir(dir: &Path) -> Option<PathBuf> {
    let Ok(rd) = fs::read_dir(dir) else {
        return None;
    };
    let mut best: Option<(u64, PathBuf)> = None;
    for e in rd.flatten() {
        let p = e.path();
        if p.is_file() {
            let ext = p
                .extension()
                .and_then(|x| x.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if matches!(ext.as_str(), "mp4" | "webm" | "mkv" | "mov") {
                let sz = fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
                if best.as_ref().map(|(b, _)| sz > *b).unwrap_or(true) {
                    best = Some((sz, p));
                }
            }
        }
    }
    best.map(|(_, p)| p)
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<(), String> {
    fs::create_dir_all(dst).map_err(|e| format!("Create dir failed: {e}"))?;
    let rd = fs::read_dir(src).map_err(|e| format!("Read dir failed: {e}"))?;
    for entry in rd.flatten() {
        let sp = entry.path();
        let dp = dst.join(entry.file_name());
        if sp.is_dir() {
            copy_dir_recursive(&sp, &dp)?;
        } else if sp.is_file() {
            fs::copy(&sp, &dp).map_err(|e| format!("Copy file failed: {e}"))?;
        }
    }
    Ok(())
}

fn read_lively_info_from_dir(dir: &Path) -> Option<LivelyInfoManifest> {
    let p = dir.join("LivelyInfo.json");
    let raw = fs::read_to_string(&p).ok()?;
    let cleaned = raw.trim_start_matches('\u{feff}');
    serde_json::from_str::<LivelyInfoManifest>(cleaned).ok()
}

fn move_dir_contents(src: &Path, dst: &Path) -> Result<(), String> {
    fs::create_dir_all(dst).map_err(|e| format!("Create dir failed: {e}"))?;
    let rd = fs::read_dir(src).map_err(|e| format!("Read dir failed: {e}"))?;
    for entry in rd.flatten() {
        let sp = entry.path();
        let dp = dst.join(entry.file_name());
        if fs::rename(&sp, &dp).is_err() {
            if sp.is_dir() {
                copy_dir_recursive(&sp, &dp)?;
                let _ = fs::remove_dir_all(&sp);
            } else if sp.is_file() {
                fs::copy(&sp, &dp).map_err(|e| format!("Copy file failed: {e}"))?;
                let _ = fs::remove_file(&sp);
            }
        }
    }
    Ok(())
}

fn save_entry_manifest(pkg_dir: &Path, entry: &WallpaperEntry) -> Result<(), String> {
    let src_path = Path::new(&entry.source);
    let is_external_linked = entry.kind == WallpaperKind::Video
        && src_path.parent().map(|p| p != pkg_dir).unwrap_or(false);
    let payload_file = if entry.kind == WallpaperKind::WebHelper {
        ".".to_string()
    } else if is_external_linked {
        clean_path_str(src_path)
    } else {
        src_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("wallpaper.mp4")
            .to_string()
    };
    let normalize_pkg_asset = |val: &Option<String>| -> Option<String> {
        val.as_deref().map(|s| {
            let p = Path::new(s);
            if p.parent() == Some(pkg_dir) {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or(s)
                    .to_string()
            } else {
                s.to_string()
            }
        })
    };
    let manifest = ManagedWallpaperManifest {
        id: entry.id.clone(),
        name: entry.name.clone(),
        kind: entry.kind,
        payload_file,
        codec_label: entry.codec_label.clone(),
        resolution: entry.resolution.clone(),
        entry_file: entry.entry_file.clone(),
        thumb_file: normalize_pkg_asset(&entry.thumb_file),
        preview_file: normalize_pkg_asset(&entry.preview_file),
        is_interactive: entry.is_interactive,
    };
    save_wallpaper_manifest(pkg_dir, &manifest).map_err(|e| format!("Save manifest failed: {e}"))
}

fn humanize_label(raw: &str) -> String {
    let stripped = raw
        .split_once(['-', '_'])
        .and_then(|(prefix, rest)| {
            let looks_like_id = prefix.len() >= 8
                && prefix.len() <= 18
                && prefix.chars().all(|c| c.is_ascii_alphanumeric())
                && prefix.chars().any(|c| c.is_ascii_digit())
                && prefix.chars().any(|c| c.is_ascii_uppercase());
            if looks_like_id && !rest.trim().is_empty() {
                Some(rest)
            } else {
                None
            }
        })
        .unwrap_or(raw);
    let cleaned = stripped
        .replace(".3840x2160", "")
        .replace(".1920x1080", "")
        .replace("live-wallpaper", "")
        .replace("Live Wallpaper", "")
        .replace(['_', '-'], " ");
    cleaned
        .split_whitespace()
        .map(|w| {
            let mut ch = w.chars();
            match ch.next() {
                Some(first) => format!("{}{}", first.to_ascii_uppercase(), ch.as_str()),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transcodes_and_trims_short_clip() {
        let mp4 = Path::new(r"D:\WallpaperEngine\Live Wallpaers\2IQOH1gpFCXFBDI_Christmas LoFi_2_prob4.mp4");
        if !mp4.is_file() {
            return;
        }
        let info = probe_video_info(mp4).expect("probe mp4");
        assert!(info.width >= 1280);
        assert!(info.duration_s >= 2.0);

        let out = std::env::temp_dir().join("livelydreams_test_opt_720p.mp4");
        let _ = fs::remove_file(&out);
        let req = OptimizeRequest {
            source: mp4.to_path_buf(),
            output: out.clone(),
            preset: OptimizePreset::Eco720p24,
            trim_start_s: 0.0,
            trim_end_s: 2.0,
        };
        let mut last_p = 0.0f32;
        let out_info = optimize_video_mf(&req, |p| last_p = p).expect("hardware transcode");
        assert!(out.is_file());
        assert!(out_info.width <= 1280);
        assert!(out_info.height <= 720);
        assert!(out_info.size_mb > 0.05);
        assert!(last_p >= 0.99);
        let _ = fs::remove_file(&out);
    }

    #[test]
    #[ignore]
    fn qa_sandbox_import_and_move_library() {
        let sandbox = std::env::var_os("LIVELYDREAMS_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| std::env::temp_dir().join("ld_v03_qa"));
        let moved_dir = std::env::temp_dir().join("ld_v03_moved_lib");
        let _ = fs::remove_dir_all(&sandbox);
        let _ = fs::remove_dir_all(&moved_dir);
        fs::create_dir_all(&sandbox).expect("create sandbox");
        std::env::set_var("LIVELYDREAMS_HOME", &sandbox);
        studio_core::set_active_library_dir_override(None);

        let mut cfg = studio_core::AppConfig::default();
        assert!(cfg.wallpapers.is_empty(), "Fresh config must not pre-connect wallpapers");
        assert!(cfg.wallpaper_folders.is_empty(), "Fresh config must have 0 watched folders");

        let sources = [
            r"D:\WallpaperEngine\Live Wallpaers\1YzrFTSPnG-gengar-on-night-road-live-wallpaper.mp4",
            r"D:\WallpaperEngine\Live Wallpaers\web-fluids",
            r"D:\WallpaperEngine\Live Wallpaers\web-clouds-3d",
            r"D:\WallpaperEngine\Live Wallpaers\web-rain-heartfelt",
            r"D:\WallpaperEngine\Live Wallpaers\w9dSBlPZ3V-bushido-samurai-red-sun-live-wallpaper.zip",
        ];

        for src in sources {
            let p = Path::new(src);
            assert!(p.exists(), "Missing sample source: {src}");
            let entry = import_into_managed_library(p, OptimizePreset::KeepOriginal, 0.0, 0.0, true, |_, _| {})
                .unwrap_or_else(|e| panic!("Import failed for {src}: {e}"));
            let pkg_dir = studio_core::library_dir().join(&entry.id);
            assert!(pkg_dir.join("thumb.png").is_file(), "Missing thumb.png for {}", entry.id);
            let gif_path = pkg_dir.join("preview.gif");
            assert!(gif_path.is_file(), "Missing preview.gif for {}", entry.id);
            let gif_hdr = fs::read(&gif_path).expect("read gif");
            assert!(gif_hdr.len() > 8000 && &gif_hdr[..4] == b"GIF8", "Bad GIF for {}", entry.id);
            assert!(pkg_dir.join("LivelyInfo.json").is_file(), "Missing LivelyInfo.json for {}", entry.id);
            assert!(pkg_dir.join("manifest.json").is_file(), "Missing manifest.json for {}", entry.id);
            assert!(pkg_dir.join("settings.json").is_file(), "Missing settings.json for {}", entry.id);
            println!(
                "Imported {} ({:?}, interactive={}) -> {}",
                entry.name, entry.kind, entry.is_interactive, entry.source
            );
            cfg.wallpapers.push(entry);
        }

        // Verify interactivity classification
        let fluids = cfg.wallpapers.iter().find(|w| w.name.to_ascii_lowercase().contains("fluid")).expect("fluids");
        assert!(fluids.is_interactive, "Fluids should be Interactive");
        let clouds = cfg.wallpapers.iter().find(|w| w.name.to_ascii_lowercase().contains("cloud")).expect("clouds");
        assert!(!clouds.is_interactive, "Clouds should be ambient Web");
        let bushido = cfg.wallpapers.iter().find(|w| w.name.to_ascii_lowercase().contains("bushido")).expect("bushido");
        assert!(bushido.is_interactive, "Bushido should be Interactive");
        let b_props = studio_core::library::load_lively_properties(&bushido.source, &std::collections::HashMap::new());
        assert!(b_props.iter().any(|p| p.key == "mood"), "Bushido missing mood property");

        // Test Move Library -> moved_dir
        let new_loc = studio_core::move_library_directory(&mut cfg, Some(moved_dir.clone()))
            .expect("move_library_directory to moved_dir");
        assert_eq!(new_loc, moved_dir);
        assert!(sandbox.join("library_location.txt").is_file());
        for w in &cfg.wallpapers {
            assert!(
                w.source.to_ascii_lowercase().starts_with(&moved_dir.display().to_string().to_ascii_lowercase()),
                "Moved source mismatch: {}",
                w.source
            );
            assert!(Path::new(&w.source).exists(), "Moved path missing: {}", w.source);
        }
        println!("Verified Move Library -> {}", moved_dir.display());

        // Test Reset Default Library -> sandbox\Library
        let reset_loc = studio_core::move_library_directory(&mut cfg, None)
            .expect("move_library_directory reset");
        assert_eq!(reset_loc, sandbox.join("Library"));
        assert!(!sandbox.join("library_location.txt").exists());
        for w in &cfg.wallpapers {
            assert!(
                w.source.to_ascii_lowercase().starts_with(&reset_loc.display().to_string().to_ascii_lowercase()),
                "Reset source mismatch: {}",
                w.source
            );
            assert!(Path::new(&w.source).exists(), "Reset path missing: {}", w.source);
        }
        println!("Verified Reset Library -> {}", reset_loc.display());

        // Set Rain v2 active for live desktop verification
        if let Some(rain) = cfg.wallpapers.iter().find(|w| w.name.to_ascii_lowercase().contains("rain")) {
            if let Some(m) = cfg.monitors.first_mut() {
                m.wallpaper_id = rain.id.clone();
            }
        }
        cfg.save().expect("save sandbox config");
        let _ = fs::remove_dir_all(&moved_dir);
    }
}
