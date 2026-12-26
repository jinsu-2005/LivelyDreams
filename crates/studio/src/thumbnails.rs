use crate::gif89a::encode_gif89a_to_file;
use slint::{Image, Rgba8Pixel, SharedPixelBuffer};
use std::fs;
use std::path::Path;
use studio_core::{thumb_cache_dir, WallpaperEntry, WallpaperKind};
use windows::core::{w, GUID, Interface, PCWSTR, PROPVARIANT};
use windows::Win32::Foundation::{GENERIC_WRITE, HWND, SIZE};
use windows::Win32::Graphics::Gdi::{
    DeleteObject, GetDC, GetDIBits, GetObjectW, ReleaseDC, BITMAP, BITMAPINFO, BITMAPINFOHEADER,
    BI_RGB, DIB_RGB_COLORS, HBITMAP, HGDIOBJ,
};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_ContainerFormatPng, GUID_WICPixelFormat32bppRGBA,
    IWICBitmapDecoder, IWICBitmapSource, IWICImagingFactory, IWICMetadataQueryReader,
    WICBitmapDitherTypeNone, WICBitmapEncoderNoCache, WICBitmapInterpolationModeFant,
    WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnLoad, WICRect,
};
use windows::Win32::Media::MediaFoundation::{
    IMF2DBuffer, MFCreateAttributes, MFCreateMediaType, MFCreateSourceReaderFromURL, MFShutdown,
    MFStartup, MFMediaType_Video, MFVideoFormat_NV12, MFSTARTUP_NOSOCKET, MF_MT_DEFAULT_STRIDE,
    MF_MT_FRAME_SIZE, MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE, MF_PD_DURATION,
    MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED,
    MF_SOURCE_READERF_ENDOFSTREAM, MF_SOURCE_READER_ALL_STREAMS,
    MF_SOURCE_READER_FIRST_VIDEO_STREAM, MF_SOURCE_READER_MEDIASOURCE, MF_VERSION,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
};
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use windows::Win32::UI::Shell::{
    IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_BIGGERSIZEOK, SIIGBF_RESIZETOFIT,
    SIIGBF_THUMBNAILONLY,
};
use windows::Win32::UI::WindowsAndMessaging::{SystemParametersInfoW, SPI_GETDESKWALLPAPER};

pub const ANIM_W: u32 = 480;
pub const ANIM_H: u32 = 270;
const ANIM_CACHE_MAGIC: &[u8; 4] = b"LDA4";
const POSTER_CACHE_MAGIC: &[u8; 4] = b"LDP2";

pub struct AnimatedPreview {
    pub frames: Vec<Vec<u8>>,
    pub frame_ms: u32,
}

#[derive(Clone, Copy)]
pub struct PreviewGrade {
    pub saturation: f32,
    pub hue_deg: f32,
    pub brightness: f32,
    pub contrast: f32,
    pub gamma: f32,
    pub dim: f32,
}

impl Default for PreviewGrade {
    fn default() -> Self {
        Self {
            saturation: 1.0,
            hue_deg: 0.0,
            brightness: 1.0,
            contrast: 1.0,
            gamma: 1.0,
            dim: 0.0,
        }
    }
}

/// Renders an ungraded 16:9 RGBA poster frame for a wallpaper (instant startup thumbnail with disk cache).
pub fn render_wallpaper_rgba(wp: &WallpaperEntry, width: u32, height: u32) -> Vec<u8> {
    if wp.kind != WallpaperKind::ProceduralShader
        && wp.kind != WallpaperKind::AudioReactive
        && wp.source != "os:current"
    {
        if let Some(cached) = load_poster_cache(&wp.id, width, height) {
            return cached;
        }
    }

    let rgba = match wp.kind {
        WallpaperKind::StaticImage => {
            let path = if wp.source == "os:current" {
                current_os_wallpaper_path()
            } else {
                Some(wp.source.clone())
            };
            path.and_then(|p| decode_wic_file_cover(&p, width, height))
                .unwrap_or_else(|| render_procedural_rgba("shader:nordic_mist", width, height, 0.0))
        }
        WallpaperKind::Video => {
            let path = Path::new(&wp.source);
            let is_zip = path
                .extension()
                .and_then(|e| e.to_str())
                .map(|s| s.eq_ignore_ascii_case("zip"))
                .unwrap_or(false);
            if is_zip {
                if let Some(bytes) = studio_core::library::extract_zip_preview_bytes(path) {
                    if let Some(rgba) = decode_wic_bytes_cover(&bytes, width, height) {
                        save_poster_cache(&wp.id, width, height, &rgba);
                        return rgba;
                    }
                }
            }
            if let Some(parent) = path.parent() {
                if let Some(tf) = &wp.thumb_file {
                    let p = parent.join(tf);
                    if p.is_file() {
                        if let Some(rgba) =
                            decode_wic_file_cover(&p.display().to_string(), width, height)
                        {
                            save_poster_cache(&wp.id, width, height, &rgba);
                            return rgba;
                        }
                    }
                }
            }
            if let Some(rgba) = extract_shell_thumbnail_cover(&wp.source, width, height) {
                save_poster_cache(&wp.id, width, height, &rgba);
                return rgba;
            }
            // Fallback: grab frame 1 natively via Media Foundation when Shell thumbnail cache misses!
            if let Some(frames) = extract_video_filmstrip_mf(&wp.source, width, height, 1) {
                if let Some(first) = frames.into_iter().next() {
                    save_poster_cache(&wp.id, width, height, &first);
                    return first;
                }
            }
            render_unique_fallback_rgba(&wp.id, width, height)
        }
        WallpaperKind::WebHelper => {
            let path = Path::new(&wp.source);
            if path.is_dir() {
                let mut candidates: Vec<String> = Vec::new();
                if let Some(t) = &wp.thumb_file {
                    candidates.push(t.clone());
                }
                if let Some(p) = &wp.preview_file {
                    candidates.push(p.clone());
                }
                for c in [
                    "thumb.png",
                    "lively_t.jpg",
                    "lively_t.png",
                    "lively_p.gif",
                    "preview.gif",
                    "previews.gif",
                    "original-preview.gif",
                    "preview.jpg",
                    "preview.png",
                    "thumbnail.jpg",
                    "thumbnails.jpg",
                    "thumbnail.png",
                    "thumbnails.png",
                ] {
                    candidates.push(c.to_string());
                }
                for cand in candidates {
                    let p = path.join(&cand);
                    if p.is_file() {
                        if let Some(rgba) =
                            decode_wic_file_cover(&p.display().to_string(), width, height)
                        {
                            save_poster_cache(&wp.id, width, height, &rgba);
                            return rgba;
                        }
                    }
                }
                // Last resort: any image in root directory
                if let Ok(rd) = fs::read_dir(path) {
                    for e in rd.flatten() {
                        let p = e.path();
                        let ext = p
                            .extension()
                            .and_then(|x| x.to_str())
                            .unwrap_or("")
                            .to_ascii_lowercase();
                        if matches!(ext.as_str(), "jpg" | "jpeg" | "png" | "webp" | "gif") {
                            if let Some(rgba) =
                                decode_wic_file_cover(&p.display().to_string(), width, height)
                            {
                                save_poster_cache(&wp.id, width, height, &rgba);
                                return rgba;
                            }
                        }
                    }
                }
            } else if path
                .extension()
                .and_then(|e| e.to_str())
                .map(|s| s.eq_ignore_ascii_case("zip"))
                .unwrap_or(false)
            {
                if let Some(bytes) = studio_core::library::extract_zip_preview_bytes(path) {
                    if let Some(rgba) = decode_wic_bytes_cover(&bytes, width, height) {
                        save_poster_cache(&wp.id, width, height, &rgba);
                        return rgba;
                    }
                }
            }
            render_unique_fallback_rgba(&wp.id, width, height)
        }
        WallpaperKind::ProceduralShader | WallpaperKind::AudioReactive => {
            render_procedural_rgba(&wp.source, width, height, 0.0)
        }
    };

    if wp.kind != WallpaperKind::ProceduralShader
        && wp.kind != WallpaperKind::AudioReactive
        && wp.source != "os:current"
    {
        save_poster_cache(&wp.id, width, height, &rgba);
    }
    rgba
}

/// Extracts a smooth continuous animated preview (`480 × 270` RGBA frames + authentic frame delay).
/// - Animated `.gif` / `LivelyInfo.json` `preview_file` / ZIP `lively_p.gif` -> up to 32 composited GIF frames at native GIF delay
/// - Local `.mp4`/`.webm`/`.mkv`/`.mov` -> smooth continuous ~2.8s real-time clip (single seek + sequential decode, NOT erratic sparse jumps!)
/// - Web wallpapers without a preview GIF -> subtle smooth 16-frame parallax loop synthesized from poster
/// - Built-in HLSL shaders -> 16 seamless phase-animated frames
/// Checks `is_cancelled()` continuously so leaving a card aborts extraction immediately.
pub fn extract_animated_preview(
    wp: &WallpaperEntry,
    is_cancelled: &dyn Fn() -> bool,
) -> Option<AnimatedPreview> {
    if is_cancelled() {
        return None;
    }
    match wp.kind {
        WallpaperKind::ProceduralShader | WallpaperKind::AudioReactive => {
            let count = 16u32;
            let mut frames = Vec::with_capacity(count as usize);
            for i in 0..count {
                if is_cancelled() {
                    return None;
                }
                let phase = (i as f32 / count as f32) * std::f32::consts::TAU;
                frames.push(render_procedural_rgba(&wp.source, ANIM_W, ANIM_H, phase));
            }
            Some(AnimatedPreview {
                frames,
                frame_ms: 83,
            })
        }
        WallpaperKind::StaticImage => {
            let path = Path::new(&wp.source);
            let is_gif = path
                .extension()
                .and_then(|e| e.to_str())
                .map(|s| s.eq_ignore_ascii_case("gif"))
                .unwrap_or(false);
            if is_gif {
                return decode_wic_gif_file_frames(&wp.source, ANIM_W, ANIM_H, 32, is_cancelled);
            }
            None
        }
        WallpaperKind::WebHelper => {
            if let Some(cached) = load_anim_cache(&wp.id) {
                return Some(cached);
            }
            let path = Path::new(&wp.source);
            let preview = if path.is_dir() {
                let mut cands: Vec<String> = Vec::new();
                if let Some(pf) = &wp.preview_file {
                    cands.push(pf.clone());
                }
                for c in ["lively_p.gif", "preview.gif", "previews.gif", "original-preview.gif", "thumb.gif"] {
                    cands.push(c.to_string());
                }
                cands.iter().find_map(|c| {
                    if is_cancelled() {
                        return None;
                    }
                    let p = path.join(c);
                    if p.is_file() {
                        decode_wic_gif_file_frames(
                            &p.display().to_string(),
                            ANIM_W,
                            ANIM_H,
                            32,
                            is_cancelled,
                        )
                    } else {
                        None
                    }
                })
            } else if path
                .extension()
                .and_then(|e| e.to_str())
                .map(|s| s.eq_ignore_ascii_case("zip"))
                .unwrap_or(false)
            {
                studio_core::library::extract_zip_animated_gif_bytes(path)
                    .and_then(|bytes| {
                        decode_wic_gif_bytes_frames(&bytes, ANIM_W, ANIM_H, 32, is_cancelled)
                    })
            } else {
                None
            };

            let result = match preview {
                Some(p) if p.frames.len() >= 2 => p,
                _ => return None,
            };
            if result.frames.len() >= 2 && !is_cancelled() {
                save_anim_cache(&wp.id, &result);
                Some(result)
            } else {
                None
            }
        }
        WallpaperKind::Video => {
            if let Some(cached) = load_anim_cache(&wp.id) {
                return Some(cached);
            }
            let path = Path::new(&wp.source);
            let is_zip = path
                .extension()
                .and_then(|e| e.to_str())
                .map(|s| s.eq_ignore_ascii_case("zip"))
                .unwrap_or(false);
            let preview = if is_zip {
                studio_core::library::extract_zip_animated_gif_bytes(path).and_then(|bytes| {
                    decode_wic_gif_bytes_frames(&bytes, ANIM_W, ANIM_H, 28, is_cancelled)
                })
            } else {
                // Prefer pre-generated managed `preview.gif` next to video when present,
                // otherwise decode a smooth continuous 28-frame real-time clip via Media Foundation!
                let sibling_gif = path.parent().and_then(|dir| {
                    wp.preview_file
                        .as_deref()
                        .map(|f| dir.join(f))
                        .filter(|p| p.is_file())
                        .or_else(|| {
                            let p = dir.join("preview.gif");
                            if p.is_file() { Some(p) } else { None }
                        })
                });
                sibling_gif
                    .and_then(|g| {
                        decode_wic_gif_file_frames(
                            &g.display().to_string(),
                            ANIM_W,
                            ANIM_H,
                            28,
                            is_cancelled,
                        )
                    })
                    .or_else(|| {
                        extract_video_continuous_clip_mf(
                            &wp.source,
                            ANIM_W,
                            ANIM_H,
                            28,
                            10.0,
                            is_cancelled,
                        )
                    })
            };
            if let Some(p) = preview {
                if p.frames.len() >= 2 && !is_cancelled() {
                    save_anim_cache(&wp.id, &p);
                    return Some(p);
                }
            }
            None
        }
    }
}

/// Converts raw RGBA bytes directly to a Slint `Image`.
pub fn rgba_to_image(rgba: &[u8], width: u32, height: u32) -> Image {
    let mut buf = SharedPixelBuffer::<Rgba8Pixel>::new(width, height);
    let expected = (width * height * 4) as usize;
    if rgba.len() == expected {
        buf.make_mut_bytes().copy_from_slice(rgba);
    }
    Image::from_rgba8(buf)
}

/// Applies real-time color grading to an ungraded RGBA buffer and converts to a Slint `Image`.
pub fn grade_rgba_to_image(raw: &[u8], width: u32, height: u32, grade: PreviewGrade) -> Image {
    let mut rgba = raw.to_vec();
    apply_color_grade(&mut rgba, grade);
    rgba_to_image(&rgba, width, height)
}

/// Renders a crisp 16:9 visual thumbnail with optional color grading.
pub fn render_wallpaper_thumbnail(
    wp: &WallpaperEntry,
    width: u32,
    height: u32,
    grade: PreviewGrade,
) -> Image {
    let raw = render_wallpaper_rgba(wp, width, height);
    grade_rgba_to_image(&raw, width, height, grade)
}

fn poster_cache_path(id: &str) -> std::path::PathBuf {
    thumb_cache_dir().join(format!("{id}.poster"))
}

fn load_poster_cache(id: &str, req_w: u32, req_h: u32) -> Option<Vec<u8>> {
    let data = fs::read(poster_cache_path(id)).ok()?;
    if data.len() < 8 || &data[0..4] != POSTER_CACHE_MAGIC {
        return None;
    }
    let w = u16::from_le_bytes([data[4], data[5]]) as u32;
    let h = u16::from_le_bytes([data[6], data[7]]) as u32;
    if w != req_w || h != req_h {
        return None;
    }
    let rgb_len = (w * h * 3) as usize;
    if data.len() != 8 + rgb_len {
        return None;
    }
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    for px in data[8..].chunks_exact(3) {
        rgba.extend_from_slice(&[px[0], px[1], px[2], 255]);
    }
    Some(rgba)
}

fn save_poster_cache(id: &str, w: u32, h: u32, rgba: &[u8]) {
    let expected = (w * h * 4) as usize;
    if rgba.len() != expected {
        return;
    }
    let dir = thumb_cache_dir();
    if fs::create_dir_all(&dir).is_err() {
        return;
    }
    let mut out = Vec::with_capacity(8 + (w * h * 3) as usize);
    out.extend_from_slice(POSTER_CACHE_MAGIC);
    out.extend_from_slice(&(w as u16).to_le_bytes());
    out.extend_from_slice(&(h as u16).to_le_bytes());
    for px in rgba.chunks_exact(4) {
        out.extend_from_slice(&px[0..3]);
    }
    let _ = fs::write(poster_cache_path(id), out);
}

fn anim_cache_path(id: &str) -> std::path::PathBuf {
    thumb_cache_dir().join(format!("{id}.ldanim4"))
}

fn load_anim_cache(id: &str) -> Option<AnimatedPreview> {
    let data = fs::read(anim_cache_path(id)).ok()?;
    if data.len() < 12 || &data[0..4] != ANIM_CACHE_MAGIC {
        return None;
    }
    let w = u16::from_le_bytes([data[4], data[5]]) as u32;
    let h = u16::from_le_bytes([data[6], data[7]]) as u32;
    let count = u16::from_le_bytes([data[8], data[9]]) as usize;
    let frame_ms = (u16::from_le_bytes([data[10], data[11]]) as u32).clamp(40, 250);
    if w != ANIM_W || h != ANIM_H || count < 2 || count > 36 {
        return None;
    }
    let rgb_len = (w * h * 3) as usize;
    if data.len() != 12 + count * rgb_len {
        return None;
    }
    let mut frames = Vec::with_capacity(count);
    for i in 0..count {
        let start = 12 + i * rgb_len;
        let rgb = &data[start..start + rgb_len];
        let mut rgba = Vec::with_capacity((w * h * 4) as usize);
        for px in rgb.chunks_exact(3) {
            rgba.extend_from_slice(&[px[0], px[1], px[2], 255]);
        }
        frames.push(rgba);
    }
    Some(AnimatedPreview { frames, frame_ms })
}

fn save_anim_cache(id: &str, preview: &AnimatedPreview) {
    let dir = thumb_cache_dir();
    if fs::create_dir_all(&dir).is_err() {
        return;
    }
    let expected = (ANIM_W * ANIM_H * 4) as usize;
    let count = preview.frames.len().min(36);
    let delay = (preview.frame_ms.clamp(40, 250)) as u16;
    let mut out = Vec::with_capacity(12 + count * (ANIM_W * ANIM_H * 3) as usize);
    out.extend_from_slice(ANIM_CACHE_MAGIC);
    out.extend_from_slice(&(ANIM_W as u16).to_le_bytes());
    out.extend_from_slice(&(ANIM_H as u16).to_le_bytes());
    out.extend_from_slice(&(count as u16).to_le_bytes());
    out.extend_from_slice(&delay.to_le_bytes());
    for f in preview.frames.iter().take(count) {
        if f.len() != expected {
            return;
        }
        for px in f.chunks_exact(4) {
            out.extend_from_slice(&px[0..3]);
        }
    }
    let _ = fs::write(anim_cache_path(id), out);
}

/// Smooth continuous real-time clip extractor via Windows Media Foundation:
/// Performs ONE seek into the clip, then decodes frames sequentially in stream order,
/// capturing `max_frames` frames paced at `target_fps` (e.g. 28 frames @ 10 FPS = 2.8s smooth loop!)
/// rather than erratic sparse timestamp jumps across the entire video.
/// Captures a crisp continuous clip (and optional 640×360 poster from the very first decoded frame
/// in a single pass!) with a hard wall-clock deadline so huge/exotic movie files never hang import.
fn extract_video_continuous_clip_with_poster_mf(
    path: &str,
    dst_w: u32,
    dst_h: u32,
    max_frames: usize,
    target_fps: f64,
    poster_size: Option<(u32, u32)>,
    max_duration: std::time::Duration,
    is_cancelled: &dyn Fn() -> bool,
) -> (Option<Vec<u8>>, Option<AnimatedPreview>) {
    if !Path::new(path).is_file() || is_cancelled() {
        return (None, None);
    }
    let deadline = std::time::Instant::now() + max_duration;
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        if MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET).is_err() {
            return (None, None);
        }

        let result = (|| -> (Option<Vec<u8>>, Option<AnimatedPreview>) {
            let mut attrs = None;
            if MFCreateAttributes(&mut attrs, 1).is_err() {
                return (None, None);
            }
            let Some(attrs) = attrs else {
                return (None, None);
            };
            let _ = attrs.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1);

            let wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
            let Ok(reader) = MFCreateSourceReaderFromURL(PCWSTR(wide.as_ptr()), &attrs) else {
                return (None, None);
            };
            let _ = reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false);
            if reader
                .SetStreamSelection(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32, true)
                .is_err()
            {
                return (None, None);
            }

            let Ok(out_type) = MFCreateMediaType() else {
                return (None, None);
            };
            let _ = out_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video);
            let _ = out_type.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12);
            if reader
                .SetCurrentMediaType(
                    MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32,
                    None,
                    &out_type,
                )
                .is_err()
            {
                return (None, None);
            }

            let mut src_w = 1920u32;
            let mut src_h = 1080u32;
            let mut default_stride = 0u32;
            if let Ok(mt) = reader.GetCurrentMediaType(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32)
            {
                if let Ok(packed) = mt.GetUINT64(&MF_MT_FRAME_SIZE) {
                    src_w = (packed >> 32) as u32;
                    src_h = (packed & 0xFFFF_FFFF) as u32;
                }
                if let Ok(s) = mt.GetUINT32(&MF_MT_DEFAULT_STRIDE) {
                    default_stride = (s as i32).unsigned_abs();
                }
            }
            if src_w < 16 || src_h < 16 {
                return (None, None);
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
                .filter(|&d| d > 2_000_000)
                .unwrap_or(100_000_000);

            // Smart keyframe seek:
            // - Normal live wallpapers (<= 3 min): start at ~10% capped at 1.2s (skips brief fade-in)
            // - Long movies (> 3 min): jump straight to ~8% (clamped 30s..90s) via keyframe index to skip black studio logos!
            let clip_need_100ns = ((max_frames as f64 / target_fps.max(4.0)) * 10_000_000.0) as i64;
            let start_pos = if dur_100ns > 1_800_000_000 {
                (dur_100ns / 12).clamp(300_000_000, 900_000_000)
            } else if dur_100ns > clip_need_100ns + 12_000_000 {
                (dur_100ns / 10).min(12_000_000)
            } else {
                0
            };
            if start_pos > 0 {
                let pv = PROPVARIANT::from(start_pos);
                let _ = reader.SetCurrentPosition(&GUID::zeroed(), &pv);
            }

            let step_100ns = (10_000_000.0 / target_fps.clamp(6.0, 15.0)) as i64;
            let mut next_capture_ts: Option<i64> = None;
            let mut frames = Vec::with_capacity(max_frames);
            let mut poster_rgba: Option<Vec<u8>> = None;
            let mut reads = 0usize;
            let max_reads = max_frames * 8 + 24;

            while frames.len() < max_frames && reads < max_reads {
                if is_cancelled() || std::time::Instant::now() >= deadline {
                    break;
                }
                reads += 1;
                let mut flags = 0u32;
                let mut ts = 0i64;
                let mut sample = None;
                if reader
                    .ReadSample(
                        MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32,
                        0,
                        None,
                        Some(&mut flags),
                        Some(&mut ts),
                        Some(&mut sample),
                    )
                    .is_err()
                {
                    break;
                }
                if (flags & MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32) != 0 {
                    if let Ok(mt) =
                        reader.GetCurrentMediaType(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32)
                    {
                        if let Ok(packed) = mt.GetUINT64(&MF_MT_FRAME_SIZE) {
                            src_w = (packed >> 32) as u32;
                            src_h = (packed & 0xFFFF_FFFF) as u32;
                        }
                        if let Ok(s) = mt.GetUINT32(&MF_MT_DEFAULT_STRIDE) {
                            default_stride = (s as i32).unsigned_abs();
                        }
                    }
                }
                if (flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32) != 0 {
                    break;
                }
                let Some(sample) = sample else {
                    continue;
                };

                let target_ts = *next_capture_ts.get_or_insert(ts);
                if ts + (step_100ns / 4) < target_ts {
                    continue;
                }
                next_capture_ts = Some(ts + step_100ns);

                if let Ok(buf) = sample.ConvertToContiguousBuffer() {
                    let mut extracted = None;
                    let want_poster = poster_rgba.is_none();
                    if let Ok(buf2d) = buf.cast::<IMF2DBuffer>() {
                        let mut ptr = std::ptr::null_mut();
                        let mut pitch = 0i32;
                        if buf2d.Lock2D(&mut ptr, &mut pitch).is_ok()
                            && !ptr.is_null()
                            && pitch > 0
                        {
                            let stride = pitch as u32;
                            let len = (stride as usize) * (src_h as usize) * 3 / 2;
                            let nv12 = std::slice::from_raw_parts(ptr, len);
                            extracted = Some(nv12_cover_to_rgba(
                                nv12, src_w, src_h, stride, dst_w, dst_h,
                            ));
                            if want_poster {
                                if let Some((pw, ph)) = poster_size {
                                    poster_rgba = Some(nv12_cover_to_rgba(
                                        nv12, src_w, src_h, stride, pw, ph,
                                    ));
                                }
                            }
                            let _ = buf2d.Unlock2D();
                        }
                    }
                    if extracted.is_none() {
                        let mut ptr = std::ptr::null_mut();
                        let mut cur_len = 0u32;
                        if buf.Lock(&mut ptr, None, Some(&mut cur_len)).is_ok() && !ptr.is_null() {
                            let stride = default_stride.max(src_w);
                            let need = (stride as usize) * (src_h as usize) * 3 / 2;
                            if (cur_len as usize) >= need {
                                let nv12 = std::slice::from_raw_parts(ptr, cur_len as usize);
                                extracted = Some(nv12_cover_to_rgba(
                                    nv12, src_w, src_h, stride, dst_w, dst_h,
                                ));
                                if want_poster {
                                    if let Some((pw, ph)) = poster_size {
                                        poster_rgba = Some(nv12_cover_to_rgba(
                                            nv12, src_w, src_h, stride, pw, ph,
                                        ));
                                    }
                                }
                            }
                            let _ = buf.Unlock();
                        }
                    }
                    if let Some(rgba) = extracted {
                        frames.push(rgba);
                    }
                }
            }

            let anim = if frames.len() >= 2 {
                let frame_ms = (1000.0 / target_fps.clamp(6.0, 15.0)).round() as u32;
                Some(AnimatedPreview { frames, frame_ms })
            } else {
                None
            };
            (poster_rgba, anim)
        })();

        let _ = MFShutdown();
        result
    }
}

fn extract_video_continuous_clip_mf(
    path: &str,
    dst_w: u32,
    dst_h: u32,
    max_frames: usize,
    target_fps: f64,
    is_cancelled: &dyn Fn() -> bool,
) -> Option<AnimatedPreview> {
    let (_, anim) = extract_video_continuous_clip_with_poster_mf(
        path,
        dst_w,
        dst_h,
        max_frames,
        target_fps,
        None,
        std::time::Duration::from_secs(7),
        is_cancelled,
    );
    anim
}

/// Native Windows Media Foundation 8-frame NV12 filmstrip extractor (ZERO FFmpeg, ~10ms total!).
/// Samples directly from NV12 Y+UV planes into `dst_w × dst_h` RGBA (256x less work than full 4K RGB32!).
fn extract_video_filmstrip_mf(
    path: &str,
    dst_w: u32,
    dst_h: u32,
    frame_count: usize,
) -> Option<Vec<Vec<u8>>> {
    if !Path::new(path).is_file() {
        return None;
    }
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        if MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET).is_err() {
            return None;
        }

        let result = (|| -> Option<Vec<Vec<u8>>> {
            let mut attrs = None;
            MFCreateAttributes(&mut attrs, 1).ok()?;
            let attrs = attrs?;
            let _ = attrs.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1);

            let wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
            let reader = MFCreateSourceReaderFromURL(PCWSTR(wide.as_ptr()), &attrs).ok()?;
            let _ = reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false);
            reader
                .SetStreamSelection(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32, true)
                .ok()?;

            let out_type = MFCreateMediaType().ok()?;
            let _ = out_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video);
            let _ = out_type.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12);
            reader
                .SetCurrentMediaType(
                    MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32,
                    None,
                    &out_type,
                )
                .ok()?;

            let mut src_w = 1920u32;
            let mut src_h = 1080u32;
            let mut default_stride = 0u32;
            if let Ok(mt) = reader.GetCurrentMediaType(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32)
            {
                if let Ok(packed) = mt.GetUINT64(&MF_MT_FRAME_SIZE) {
                    src_w = (packed >> 32) as u32;
                    src_h = (packed & 0xFFFF_FFFF) as u32;
                }
                if let Ok(s) = mt.GetUINT32(&MF_MT_DEFAULT_STRIDE) {
                    default_stride = (s as i32).unsigned_abs();
                }
            }
            if src_w < 16 || src_h < 16 {
                return None;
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
                .filter(|&d| d > 2_000_000)
                .unwrap_or(120_000_000);

            let mut frames = Vec::with_capacity(frame_count);
            for i in 0..frame_count {
                let frac = 0.05 + (i as f64 / frame_count.max(1) as f64) * 0.85;
                let seek_pos = (dur_100ns as f64 * frac) as i64;
                let pv = PROPVARIANT::from(seek_pos);
                let _ = reader.SetCurrentPosition(&GUID::zeroed(), &pv);

                for _ in 0..4 {
                    let mut flags = 0u32;
                    let mut sample = None;
                    if reader
                        .ReadSample(
                            MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32,
                            0,
                            None,
                            Some(&mut flags),
                            None,
                            Some(&mut sample),
                        )
                        .is_err()
                    {
                        break;
                    }
                    if (flags & MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32) != 0 {
                        if let Ok(mt) =
                            reader.GetCurrentMediaType(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32)
                        {
                            if let Ok(packed) = mt.GetUINT64(&MF_MT_FRAME_SIZE) {
                                src_w = (packed >> 32) as u32;
                                src_h = (packed & 0xFFFF_FFFF) as u32;
                            }
                            if let Ok(s) = mt.GetUINT32(&MF_MT_DEFAULT_STRIDE) {
                                default_stride = (s as i32).unsigned_abs();
                            }
                        }
                    }
                    if (flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32) != 0 {
                        break;
                    }
                    if let Some(sample) = sample {
                        if let Ok(buf) = sample.ConvertToContiguousBuffer() {
                            // Prefer IMF2DBuffer for exact pitch, fallback to contiguous Lock
                            let mut extracted = None;
                            if let Ok(buf2d) = buf.cast::<IMF2DBuffer>() {
                                let mut ptr = std::ptr::null_mut();
                                let mut pitch = 0i32;
                                if buf2d.Lock2D(&mut ptr, &mut pitch).is_ok()
                                    && !ptr.is_null()
                                    && pitch > 0
                                {
                                    let stride = pitch as u32;
                                    let len = (stride as usize) * (src_h as usize) * 3 / 2;
                                    let nv12 = std::slice::from_raw_parts(ptr, len);
                                    extracted = Some(nv12_cover_to_rgba(
                                        nv12, src_w, src_h, stride, dst_w, dst_h,
                                    ));
                                    let _ = buf2d.Unlock2D();
                                }
                            }
                            if extracted.is_none() {
                                let mut ptr = std::ptr::null_mut();
                                let mut cur_len = 0u32;
                                if buf.Lock(&mut ptr, None, Some(&mut cur_len)).is_ok()
                                    && !ptr.is_null()
                                {
                                    let stride = default_stride.max(src_w);
                                    let need = (stride as usize) * (src_h as usize) * 3 / 2;
                                    if (cur_len as usize) >= need {
                                        let nv12 = std::slice::from_raw_parts(ptr, cur_len as usize);
                                        extracted = Some(nv12_cover_to_rgba(
                                            nv12, src_w, src_h, stride, dst_w, dst_h,
                                        ));
                                    }
                                    let _ = buf.Unlock();
                                }
                            }
                            if let Some(rgba) = extracted {
                                frames.push(rgba);
                            }
                            break;
                        }
                    }
                }
            }
            if frames.len() >= frame_count.min(2).max(1) {
                Some(frames)
            } else {
                None
            }
        })();

        let _ = MFShutdown();
        result
    }
}

/// Directly samples an NV12 Y+UV buffer into a center-cropped `dst_w × dst_h` RGBA thumbnail (BT.709).
fn nv12_cover_to_rgba(
    nv12: &[u8],
    src_w: u32,
    src_h: u32,
    stride: u32,
    dst_w: u32,
    dst_h: u32,
) -> Vec<u8> {
    let mut out = vec![0u8; (dst_w * dst_h * 4) as usize];
    let src_aspect = src_w as f32 / src_h.max(1) as f32;
    let dst_aspect = dst_w as f32 / dst_h.max(1) as f32;

    let (crop_x, crop_y, crop_w, crop_h) = if src_aspect > dst_aspect {
        let cw = (src_h as f32 * dst_aspect).min(src_w as f32);
        ((src_w as f32 - cw) * 0.5, 0.0, cw, src_h as f32)
    } else {
        let ch = (src_w as f32 / dst_aspect).min(src_h as f32);
        (0.0, (src_h as f32 - ch) * 0.5, src_w as f32, ch)
    };

    // Crisp 2x2 bilinear-averaged NV12 sampling (zero shimmering/jaggies on 4K -> 384x216!)
    let stride_u = stride as usize;
    let total_rows = nv12.len() / stride_u.max(1);
    let y_plane_h = ((total_rows * 2) / 3).max(src_h as usize);
    let uv_offset = y_plane_h * stride_u;
    let max_x = (src_w.saturating_sub(1)) as f32;
    let max_y = (src_h.saturating_sub(1)) as f32;

    for dy in 0..dst_h {
        let fy_src = (crop_y + ((dy as f32 + 0.5) / dst_h as f32) * crop_h - 0.5).clamp(0.0, max_y);
        let sy0 = fy_src.floor() as usize;
        let sy1 = (sy0 + 1).min(src_h as usize - 1);
        let wy = fy_src - sy0 as f32;
        let uv_row = uv_offset + (sy0 / 2) * stride_u;

        for dx in 0..dst_w {
            let fx_src =
                (crop_x + ((dx as f32 + 0.5) / dst_w as f32) * crop_w - 0.5).clamp(0.0, max_x);
            let sx0 = fx_src.floor() as usize;
            let sx1 = (sx0 + 1).min(src_w as usize - 1);
            let wx = fx_src - sx0 as f32;

            let i00 = sy0 * stride_u + sx0;
            let i10 = sy0 * stride_u + sx1;
            let i01 = sy1 * stride_u + sx0;
            let i11 = sy1 * stride_u + sx1;
            let uv_idx = uv_row + (sx0 & !1);
            if i11 >= nv12.len() || uv_idx + 1 >= nv12.len() {
                continue;
            }

            let y_top = nv12[i00] as f32 * (1.0 - wx) + nv12[i10] as f32 * wx;
            let y_bot = nv12[i01] as f32 * (1.0 - wx) + nv12[i11] as f32 * wx;
            let y_raw = y_top * (1.0 - wy) + y_bot * wy;
            let yv = (y_raw - 16.0) * 1.164383;
            let u = nv12[uv_idx] as f32 - 128.0;
            let v = nv12[uv_idx + 1] as f32 - 128.0;
            // BT.709 YCbCr -> RGB
            let r = (yv + 1.792741 * v).clamp(0.0, 255.0) as u8;
            let g = (yv - 0.213249 * u - 0.532909 * v).clamp(0.0, 255.0) as u8;
            let b = (yv + 2.112402 * u).clamp(0.0, 255.0) as u8;
            let idx = ((dy * dst_w + dx) * 4) as usize;
            out[idx] = r;
            out[idx + 1] = g;
            out[idx + 2] = b;
            out[idx + 3] = 255;
        }
    }
    out
}

/// Decodes up to `max_frames` evenly sampled frames from an animated GIF via WIC,
/// preserving authentic frame delay timing.
pub fn decode_wic_gif_file_frames(
    path: &str,
    target_w: u32,
    target_h: u32,
    max_frames: usize,
    is_cancelled: &dyn Fn() -> bool,
) -> Option<AnimatedPreview> {
    if !Path::new(path).exists() || is_cancelled() {
        return None;
    }
    let wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let wic: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let decoder = wic
            .CreateDecoderFromFilename(
                PCWSTR(wide.as_ptr()),
                None,
                windows::Win32::Foundation::GENERIC_READ,
                WICDecodeMetadataCacheOnLoad,
            )
            .ok()?;
        decode_wic_multiframe(&wic, &decoder, target_w, target_h, max_frames, is_cancelled)
    }
}

fn decode_wic_gif_bytes_frames(
    bytes: &[u8],
    target_w: u32,
    target_h: u32,
    max_frames: usize,
    is_cancelled: &dyn Fn() -> bool,
) -> Option<AnimatedPreview> {
    if bytes.is_empty() || is_cancelled() {
        return None;
    }
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let wic: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let stream = wic.CreateStream().ok()?;
        stream.InitializeFromMemory(bytes).ok()?;
        let decoder = wic
            .CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnLoad)
            .ok()?;
        decode_wic_multiframe(&wic, &decoder, target_w, target_h, max_frames, is_cancelled)
    }
}

/// Sequential GIF89a canvas & disposal-mode compositor:
/// Properly composites transparent delta sub-rectangles onto a persistent logical canvas
/// and reads authentic GIF frame timing so animated previews never glitch or run at wrong speed.
unsafe fn decode_wic_multiframe(
    wic: &IWICImagingFactory,
    decoder: &IWICBitmapDecoder,
    target_w: u32,
    target_h: u32,
    max_frames: usize,
    is_cancelled: &dyn Fn() -> bool,
) -> Option<AnimatedPreview> {
    let total = decoder.GetFrameCount().ok()? as usize;
    if total < 2 {
        return None;
    }

    let first = decoder.GetFrame(0).ok()?;
    let mut f0_w = 0u32;
    let mut f0_h = 0u32;
    first.GetSize(&mut f0_w, &mut f0_h).ok()?;

    let mut canvas_w = f0_w;
    let mut canvas_h = f0_h;
    if let Ok(reader) = decoder.GetMetadataQueryReader() {
        if let Some(lw) = read_meta_u32(&reader, w!("/logscrdesc/Width")) {
            if lw > 0 {
                canvas_w = lw;
            }
        }
        if let Some(lh) = read_meta_u32(&reader, w!("/logscrdesc/Height")) {
            if lh > 0 {
                canvas_h = lh;
            }
        }
    }
    if canvas_w == 0 || canvas_h == 0 || canvas_w > 4096 || canvas_h > 4096 {
        return None;
    }

    let sample_count = total.min(max_frames.max(2));
    let mut wanted = vec![false; total];
    for i in 0..sample_count {
        let idx = ((i * total) / sample_count).min(total - 1);
        wanted[idx] = true;
    }

    let mut canvas = vec![0u8; (canvas_w * canvas_h * 4) as usize];
    for px in canvas.chunks_exact_mut(4) {
        px.copy_from_slice(&[12, 16, 26, 255]);
    }
    let mut prev_canvas = canvas.clone();
    let mut frames = Vec::with_capacity(sample_count);
    let mut delay_sum_ms: u64 = 0;
    let mut delay_samples: u64 = 0;

    for idx in 0..total {
        if is_cancelled() {
            return None;
        }
        let Ok(frame) = decoder.GetFrame(idx as u32) else {
            continue;
        };
        let mut fw = 0u32;
        let mut fh = 0u32;
        if frame.GetSize(&mut fw, &mut fh).is_err() || fw == 0 || fh == 0 {
            continue;
        }
        let (mut left, mut top, mut disposal) = (0u32, 0u32, 0u32);
        if let Ok(mr) = frame.GetMetadataQueryReader() {
            left = read_meta_u32(&mr, w!("/imgdesc/Left")).unwrap_or(0);
            top = read_meta_u32(&mr, w!("/imgdesc/Top")).unwrap_or(0);
            disposal = read_meta_u32(&mr, w!("/grctlext/Disposal")).unwrap_or(0);
            if let Some(d_cs) = read_meta_u32(&mr, w!("/grctlext/Delay")) {
                if d_cs > 0 {
                    delay_sum_ms += (d_cs * 10).clamp(30, 300) as u64;
                    delay_samples += 1;
                }
            }
        }

        if disposal == 3 {
            prev_canvas.copy_from_slice(&canvas);
        }

        if let Ok(conv) = wic.CreateFormatConverter() {
            if conv
                .Initialize(
                    &frame,
                    &GUID_WICPixelFormat32bppRGBA,
                    WICBitmapDitherTypeNone,
                    None,
                    0.0,
                    WICBitmapPaletteTypeCustom,
                )
                .is_ok()
            {
                let stride = fw * 4;
                let mut fbuf = vec![0u8; (stride * fh) as usize];
                if conv.CopyPixels(std::ptr::null(), stride, &mut fbuf).is_ok() {
                    for y in 0..fh {
                        let dy = top + y;
                        if dy >= canvas_h {
                            break;
                        }
                        for x in 0..fw {
                            let dx = left + x;
                            if dx >= canvas_w {
                                break;
                            }
                            let si = ((y * fw + x) * 4) as usize;
                            let a = fbuf[si + 3];
                            if a == 0 {
                                continue;
                            }
                            let di = ((dy * canvas_w + dx) * 4) as usize;
                            if a == 255 {
                                canvas[di..di + 4].copy_from_slice(&fbuf[si..si + 4]);
                            } else {
                                let af = a as u16;
                                let inv = 255 - af;
                                canvas[di] = ((fbuf[si] as u16 * af + canvas[di] as u16 * inv) / 255) as u8;
                                canvas[di + 1] = ((fbuf[si + 1] as u16 * af + canvas[di + 1] as u16 * inv) / 255) as u8;
                                canvas[di + 2] = ((fbuf[si + 2] as u16 * af + canvas[di + 2] as u16 * inv) / 255) as u8;
                                canvas[di + 3] = 255;
                            }
                        }
                    }
                }
            }
        }

        if wanted[idx] {
            frames.push(cover_resize_rgba_to_rgba(
                &canvas, canvas_w, canvas_h, target_w, target_h,
            ));
        }

        if disposal == 2 {
            // Restore sub-rect to dark background
            for y in 0..fh {
                let dy = top + y;
                if dy >= canvas_h {
                    break;
                }
                for x in 0..fw {
                    let dx = left + x;
                    if dx >= canvas_w {
                        break;
                    }
                    let di = ((dy * canvas_w + dx) * 4) as usize;
                    canvas[di..di + 4].copy_from_slice(&[9, 13, 22, 255]);
                }
            }
        } else if disposal == 3 {
            canvas.copy_from_slice(&prev_canvas);
        }
    }

    if frames.len() >= 2 {
        let base_ms = if delay_samples > 0 {
            (delay_sum_ms / delay_samples) as f64
        } else {
            80.0
        };
        // Scale frame duration proportionally if the GIF had more frames than max_frames so playback speed stays real-time!
        let step_ratio = (total as f64 / frames.len() as f64).clamp(1.0, 3.0);
        let frame_ms = ((base_ms * step_ratio).round() as u32).clamp(45, 220);
        Some(AnimatedPreview { frames, frame_ms })
    } else {
        None
    }
}

unsafe fn read_meta_u32(reader: &IWICMetadataQueryReader, query: PCWSTR) -> Option<u32> {
    let mut pv = PROPVARIANT::default();
    reader.GetMetadataByName(query, &mut pv).ok()?;
    u32::try_from(&pv)
        .ok()
        .or_else(|| u16::try_from(&pv).ok().map(|v| v as u32))
        .or_else(|| i32::try_from(&pv).ok().map(|v| v.max(0) as u32))
        .or_else(|| pv.to_string().trim().parse::<u32>().ok())
}

/// Crisp bilinear center-crop cover resize from RGBA8 (`src_w × src_h`) to RGBA8 (`dst_w × dst_h`).
pub fn cover_resize_rgba_to_rgba(
    src: &[u8],
    src_w: u32,
    src_h: u32,
    dst_w: u32,
    dst_h: u32,
) -> Vec<u8> {
    if src_w == dst_w && src_h == dst_h {
        return src.to_vec();
    }
    let mut out = vec![0u8; (dst_w * dst_h * 4) as usize];
    let src_aspect = src_w as f32 / src_h.max(1) as f32;
    let dst_aspect = dst_w as f32 / dst_h.max(1) as f32;
    let (crop_x, crop_y, crop_w, crop_h) = if src_aspect > dst_aspect {
        let cw = (src_h as f32 * dst_aspect).min(src_w as f32);
        ((src_w as f32 - cw) * 0.5, 0.0, cw, src_h as f32)
    } else {
        let ch = (src_w as f32 / dst_aspect).min(src_h as f32);
        (0.0, (src_h as f32 - ch) * 0.5, src_w as f32, ch)
    };
    let max_x = src_w.saturating_sub(1) as f32;
    let max_y = src_h.saturating_sub(1) as f32;
    for y in 0..dst_h {
        let sy = (crop_y + ((y as f32 + 0.5) / dst_h as f32) * crop_h - 0.5).clamp(0.0, max_y);
        let y0 = sy.floor() as u32;
        let y1 = (y0 + 1).min(src_h - 1);
        let fy = sy - y0 as f32;
        for x in 0..dst_w {
            let sx = (crop_x + ((x as f32 + 0.5) / dst_w as f32) * crop_w - 0.5).clamp(0.0, max_x);
            let x0 = sx.floor() as u32;
            let x1 = (x0 + 1).min(src_w - 1);
            let fx = sx - x0 as f32;
            let i00 = ((y0 * src_w + x0) * 4) as usize;
            let i10 = ((y0 * src_w + x1) * 4) as usize;
            let i01 = ((y1 * src_w + x0) * 4) as usize;
            let i11 = ((y1 * src_w + x1) * 4) as usize;
            let dst = ((y * dst_w + x) * 4) as usize;
            for c in 0..3 {
                let top = src[i00 + c] as f32 * (1.0 - fx) + src[i10 + c] as f32 * fx;
                let bot = src[i01 + c] as f32 * (1.0 - fx) + src[i11 + c] as f32 * fx;
                out[dst + c] = (top * (1.0 - fy) + bot * fy).round().clamp(0.0, 255.0) as u8;
            }
            out[dst + 3] = 255;
        }
    }
    out
}

/// Saves an RGBA8 buffer as a crisp PNG file natively via Windows Imaging Component (WIC).
pub fn encode_png_wic(path: &Path, width: u32, height: u32, rgba: &[u8]) -> Result<(), String> {
    if width == 0 || height == 0 || rgba.len() != (width * height * 4) as usize {
        return Err("Invalid RGBA dimensions for PNG".into());
    }
    if let Some(p) = path.parent() {
        fs::create_dir_all(p).map_err(|e| format!("mkdir PNG failed: {e}"))?;
    }
    let wide: Vec<u16> = path
        .display()
        .to_string()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let wic: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)
                .map_err(|e| format!("WIC factory: {e}"))?;
        let stream = wic.CreateStream().map_err(|e| format!("WIC stream: {e}"))?;
        stream
            .InitializeFromFilename(PCWSTR(wide.as_ptr()), GENERIC_WRITE.0)
            .map_err(|e| format!("WIC stream file: {e}"))?;
        let encoder = wic
            .CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null())
            .map_err(|e| format!("WIC PNG encoder: {e}"))?;
        encoder
            .Initialize(&stream, WICBitmapEncoderNoCache)
            .map_err(|e| format!("WIC encoder init: {e}"))?;
        let mut frame = None;
        let mut bag = None;
        encoder
            .CreateNewFrame(&mut frame, &mut bag)
            .map_err(|e| format!("WIC PNG frame: {e}"))?;
        let frame = frame.ok_or("Missing WIC frame")?;
        frame
            .Initialize(bag.as_ref())
            .map_err(|e| format!("WIC frame init: {e}"))?;
        frame
            .SetSize(width, height)
            .map_err(|e| format!("WIC frame size: {e}"))?;
        let mut fmt = GUID_WICPixelFormat32bppRGBA;
        let _ = frame.SetPixelFormat(&mut fmt);
        // If WIC negotiated BGRA instead of RGBA, swizzle R <-> B cleanly
        let mut buf = rgba.to_vec();
        if fmt != GUID_WICPixelFormat32bppRGBA {
            for px in buf.chunks_exact_mut(4) {
                px.swap(0, 2);
            }
        }
        frame
            .WritePixels(height, width * 4, &buf)
            .map_err(|e| format!("WIC WritePixels: {e}"))?;
        frame.Commit().map_err(|e| format!("WIC frame commit: {e}"))?;
        encoder
            .Commit()
            .map_err(|e| format!("WIC encoder commit: {e}"))?;
        Ok(())
    }
}

/// Captures real animated live WebGL/HTML frames using sibling `LivelyDreamsWebHelper.exe --capture-preview`
/// (with isolated WebView2 profile so it never collides with an active desktop wallpaper).
/// Returns `(poster_640x360, frames_480x270)` when at least 2 non-blank frames are captured.
pub fn capture_live_web_frames(
    pkg_dir: &Path,
    entry_file: &str,
    count: usize,
) -> Option<(Vec<u8>, Vec<Vec<u8>>)> {
    let exe = std::env::current_exe().ok()?;
    let helper = exe.parent()?.join("LivelyDreamsWebHelper.exe");
    if !helper.is_file() {
        return None;
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp_dir = std::env::temp_dir().join(format!("ld_cap_{}_{}", std::process::id(), stamp));
    fs::create_dir_all(&tmp_dir).ok()?;
    let data_dir = studio_core::app_data_dir()
        .join("Cache")
        .join("WebView2PreviewData");
    let _ = fs::create_dir_all(&data_dir);

    let mut cmd = std::process::Command::new(&helper);
    cmd.args([
        "--capture-preview",
        &tmp_dir.display().to_string(),
        "--dir",
        &pkg_dir.display().to_string(),
        "--entry",
        entry_file,
        "--data-dir",
        &data_dir.display().to_string(),
        "--width",
        "640",
        "--height",
        "360",
        "--frames",
        &count.clamp(4, 16).to_string(),
        "--interval-ms",
        "180",
    ]);
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW

    let ok = match cmd.spawn() {
        Ok(mut child) => {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(18);
            loop {
                match child.try_wait() {
                    Ok(Some(status)) => break status.success(),
                    Ok(None) => {
                        if std::time::Instant::now() >= deadline {
                            let _ = child.kill();
                            let _ = child.wait();
                            break false;
                        }
                        std::thread::sleep(std::time::Duration::from_millis(120));
                    }
                    Err(_) => break false,
                }
            }
        }
        Err(_) => false,
    };

    let mut paths: Vec<std::path::PathBuf> = fs::read_dir(&tmp_dir)
        .ok()
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.extension()
                .and_then(|s| s.to_str())
                .map(|s| s.eq_ignore_ascii_case("png"))
                .unwrap_or(false)
        })
        .collect();
    paths.sort();

    let mut raw_640: Vec<Vec<u8>> = Vec::new();
    let mut frames_480: Vec<Vec<u8>> = Vec::new();
    for p in &paths {
        let ps = p.display().to_string();
        if let Some(f640) = decode_wic_file_cover(&ps, 640, 360) {
            if let Some(f480) = decode_wic_file_cover(&ps, ANIM_W, ANIM_H) {
                raw_640.push(f640);
                frames_480.push(f480);
            }
        }
    }
    let _ = fs::remove_dir_all(&tmp_dir);

    if (!ok && frames_480.len() < 2) || frames_480.is_empty() {
        return None;
    }

    // Skip leading black/loading frames if later frames have visible artwork
    let mean_luma = |rgba: &[u8]| -> f32 {
        if rgba.is_empty() {
            return 0.0;
        }
        let mut sum = 0u64;
        let step = (rgba.len() / 4 / 256).max(1) * 4;
        let mut n = 0u64;
        let mut i = 0usize;
        while i + 2 < rgba.len() {
            sum += (rgba[i] as u64 * 299 + rgba[i + 1] as u64 * 587 + rgba[i + 2] as u64 * 114) / 1000;
            n += 1;
            i += step;
        }
        if n == 0 { 0.0 } else { sum as f32 / n as f32 }
    };
    let lumas: Vec<f32> = raw_640.iter().map(|f| mean_luma(f)).collect();
    let max_luma = lumas.iter().copied().fold(0.0f32, f32::max);
    if max_luma < 3.0 {
        return None;
    }
    let keep: Vec<usize> = lumas
        .iter()
        .enumerate()
        .filter(|(_, &l)| l >= 4.0 || max_luma < 8.0)
        .map(|(i, _)| i)
        .collect();
    if keep.is_empty() {
        return None;
    }
    let poster = raw_640[keep[keep.len() / 2]].clone();
    let anim: Vec<Vec<u8>> = keep.into_iter().map(|i| frames_480[i].clone()).collect();
    Some((poster, anim))
}

fn is_external_video(source: &str, pkg_dir: &Path) -> bool {
    Path::new(source)
        .parent()
        .map(|p| p != pkg_dir)
        .unwrap_or(false)
}

/// Generates crisp `thumb.png` (`640×360`) AND animated `preview.gif` (`480×270`) directly inside
/// a managed package folder (for BOTH Video AND Web wallpapers!) and updates `entry.thumb_file` / `preview_file`.
pub fn generate_package_previews(pkg_dir: &Path, entry: &mut WallpaperEntry) {
    let thumb_out = pkg_dir.join("thumb.png");
    let gif_out = pkg_dir.join("preview.gif");

    match entry.kind {
        WallpaperKind::Video => {
            let never = || false;
            let file_bytes = fs::metadata(&entry.source).map(|m| m.len()).unwrap_or(0);
            let is_large_file = file_bytes > crate::transcode::LARGE_VIDEO_SIZE_BYTES
                || is_external_video(&entry.source, pkg_dir);
            // Normal live wallpapers keep full smooth 24-frame @ 10 FPS previews;
            // large movies (> 250 MB / linked) use a single-pass lean 14-frame @ 8 FPS clip
            // with a strict 6s time budget so import stays snappy and never stalls!
            let (max_frames, target_fps, budget_secs) = if is_large_file {
                (14usize, 8.0f64, 6u64)
            } else {
                (24usize, 10.0f64, 10u64)
            };
            let (poster_640, preview_opt) = extract_video_continuous_clip_with_poster_mf(
                &entry.source,
                ANIM_W,
                ANIM_H,
                max_frames,
                target_fps,
                Some((640, 360)),
                std::time::Duration::from_secs(budget_secs),
                &never,
            );
            let mut got_thumb = false;
            if let Some(hi) = poster_640 {
                if encode_png_wic(&thumb_out, 640, 360, &hi).is_ok() {
                    got_thumb = true;
                }
            }
            if !got_thumb {
                if let Some(preview) = &preview_opt {
                    if let Some(first) = preview.frames.first() {
                        if encode_png_wic(&thumb_out, ANIM_W, ANIM_H, first).is_ok() {
                            got_thumb = true;
                        }
                    }
                }
            }
            // Guaranteed fallback: Windows Shell Thumbnail ensures exotic movie codecs still get a crisp poster!
            if !got_thumb {
                if let Some(shell_rgba) = extract_shell_thumbnail_cover(&entry.source, 640, 360) {
                    if encode_png_wic(&thumb_out, 640, 360, &shell_rgba).is_ok() {
                        got_thumb = true;
                    }
                }
            }
            if got_thumb {
                entry.thumb_file = Some(if is_external_video(&entry.source, pkg_dir) {
                    thumb_out.display().to_string()
                } else {
                    "thumb.png".into()
                });
            }
            if let Some(preview) = preview_opt {
                let min_frames = if is_large_file { 4 } else { 2 };
                if preview.frames.len() >= min_frames
                    && encode_gif89a_to_file(
                        &gif_out,
                        ANIM_W as u16,
                        ANIM_H as u16,
                        &preview.frames,
                        (preview.frame_ms / 10).clamp(6, 15) as u16,
                    )
                    .is_ok()
                {
                    entry.preview_file = Some(if is_external_video(&entry.source, pkg_dir) {
                        gif_out.display().to_string()
                    } else {
                        "preview.gif".into()
                    });
                }
            }
        }
        WallpaperKind::WebHelper => {
            // Check if a real multi-frame GIF already exists in pkg_dir
            let existing_gif = entry
                .preview_file
                .as_deref()
                .map(|f| pkg_dir.join(f))
                .filter(|p| p.is_file())
                .or_else(|| {
                    ["preview.gif", "previews.gif", "lively_p.gif", "original-preview.gif"]
                        .iter()
                        .map(|n| pkg_dir.join(n))
                        .find(|p| p.is_file())
                });

            let never = || false;
            let has_real_gif = existing_gif
                .as_ref()
                .and_then(|p| {
                    decode_wic_gif_file_frames(&p.display().to_string(), ANIM_W, ANIM_H, 24, &never)
                })
                .map(|preview| {
                    let frames = preview.frames;
                    if frames.len() >= 2 {
                        if !thumb_out.is_file() {
                            let _ = encode_png_wic(&thumb_out, ANIM_W, ANIM_H, &frames[0]);
                        }
                        if existing_gif.as_deref() != Some(gif_out.as_path()) {
                            let _ = fs::copy(existing_gif.as_ref().unwrap(), &gif_out);
                        }
                        entry.preview_file = Some("preview.gif".into());
                        if thumb_out.is_file() {
                            entry.thumb_file = Some("thumb.png".into());
                        }
                        true
                    } else {
                        false
                    }
                })
                .unwrap_or(false);

            // If no real multi-frame GIF existed, capture genuine live animated WebView2 frames
            // (zero fake Ken-Burns camera panning!).
            if !has_real_gif {
                let entry_file = entry.entry_file.as_deref().unwrap_or("index.html");
                if let Some((cap_poster, cap_frames)) = capture_live_web_frames(pkg_dir, entry_file, 10) {
                    if encode_png_wic(&thumb_out, 640, 360, &cap_poster).is_ok() {
                        entry.thumb_file = Some("thumb.png".into());
                    }
                    if cap_frames.len() >= 2
                        && encode_gif89a_to_file(&gif_out, ANIM_W as u16, ANIM_H as u16, &cap_frames, 12)
                            .is_ok()
                    {
                        entry.preview_file = Some("preview.gif".into());
                    }
                } else {
                    let poster_640 = find_best_web_poster_rgba(pkg_dir, entry, 640, 360);
                    if let Some(ref hi) = poster_640 {
                        if encode_png_wic(&thumb_out, 640, 360, hi).is_ok() {
                            entry.thumb_file = Some("thumb.png".into());
                        }
                    }
                }
            } else if !thumb_out.is_file() {
                if let Some(ref hi) = find_best_web_poster_rgba(pkg_dir, entry, 640, 360) {
                    if encode_png_wic(&thumb_out, 640, 360, hi).is_ok() {
                        entry.thumb_file = Some("thumb.png".into());
                    }
                }
            }
        }
        WallpaperKind::StaticImage => {
            if let Some(hi) = decode_wic_file_cover(&entry.source, 640, 360) {
                if encode_png_wic(&thumb_out, 640, 360, &hi).is_ok() {
                    entry.thumb_file = Some("thumb.png".into());
                }
            }
        }
        _ => {}
    }

    // Write or refresh LivelyInfo.json in the managed package so it is 100% self-contained!
    let li_path = pkg_dir.join("LivelyInfo.json");
    if !li_path.is_file() {
        let file_name = if entry.kind == WallpaperKind::WebHelper {
            entry.entry_file.clone().unwrap_or_else(|| "index.html".into())
        } else {
            Path::new(&entry.source)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("wallpaper.mp4")
                .to_string()
        };
        let info_json = serde_json::json!({
            "AppVersion": studio_core::APP_VERSION,
            "Title": entry.name,
            "Thumbnail": entry.thumb_file.as_deref().unwrap_or("thumb.png"),
            "Preview": entry.preview_file.as_deref().unwrap_or("preview.gif"),
            "FileName": file_name,
            "Type": if entry.kind == WallpaperKind::WebHelper { 1 } else { 0 }
        });
        let _ = fs::write(
            &li_path,
            serde_json::to_string_pretty(&info_json).unwrap_or_default(),
        );
    }
}

fn find_best_web_poster_rgba(
    dir: &Path,
    entry: &WallpaperEntry,
    w: u32,
    h: u32,
) -> Option<Vec<u8>> {
    let mut cands: Vec<String> = Vec::new();
    if let Some(t) = &entry.thumb_file {
        cands.push(t.clone());
    }
    for c in [
        "thumb.png",
        "preview.png",
        "preview.jpg",
        "thumbnail.jpg",
        "thumbnails.jpg",
        "thumbnail.png",
        "thumbnails.png",
        "lively_t.jpg",
        "lively_t.png",
        "assets/reflection.png",
        "images/screenshot.jpg",
        "social.jpg",
        "lively_theme/background.jpg",
    ] {
        cands.push(c.to_string());
    }
    for c in cands {
        let p = dir.join(&c);
        if p.is_file() {
            if let Some(rgba) = decode_wic_file_cover(&p.display().to_string(), w, h) {
                return Some(rgba);
            }
        }
    }
    // Check subdirs like wallpapers/, media/, textures/, images/ or any root image
    for sub in ["", "wallpapers", "media", "textures", "images", "photos"] {
        let scan = if sub.is_empty() {
            dir.to_path_buf()
        } else {
            dir.join(sub)
        };
        if let Ok(rd) = fs::read_dir(&scan) {
            for e in rd.flatten() {
                let p = e.path();
                if p.is_file() {
                    let ext = p
                        .extension()
                        .and_then(|x| x.to_str())
                        .unwrap_or("")
                        .to_ascii_lowercase();
                    if matches!(ext.as_str(), "jpg" | "jpeg" | "png" | "webp" | "gif") {
                        if let Some(rgba) = decode_wic_file_cover(&p.display().to_string(), w, h) {
                            return Some(rgba);
                        }
                    }
                }
            }
        }
    }
    None
}

fn current_os_wallpaper_path() -> Option<String> {
    let mut buf = [0u16; 520];
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETDESKWALLPAPER,
            buf.len() as u32,
            Some(buf.as_mut_ptr() as *mut _),
            windows::Win32::UI::WindowsAndMessaging::SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    if ok.is_ok() {
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        let s = String::from_utf16_lossy(&buf[..len]);
        if !s.is_empty() && Path::new(&s).exists() {
            return Some(s);
        }
    }
    None
}

fn extract_shell_thumbnail_cover(path: &str, target_w: u32, target_h: u32) -> Option<Vec<u8>> {
    if !Path::new(path).exists() {
        return None;
    }
    let wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let factory: IShellItemImageFactory =
            SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None).ok()?;

        let req_dim = target_w.max(target_h).max(320) as i32;
        let size = SIZE {
            cx: req_dim,
            cy: req_dim,
        };
        let hbmp: HBITMAP = factory
            .GetImage(size, SIIGBF_THUMBNAILONLY | SIIGBF_BIGGERSIZEOK)
            .or_else(|_| factory.GetImage(size, SIIGBF_THUMBNAILONLY | SIIGBF_RESIZETOFIT))
            .ok()?;

        let mut bm = BITMAP::default();
        let got = GetObjectW(
            HGDIOBJ(hbmp.0),
            std::mem::size_of::<BITMAP>() as i32,
            Some(&mut bm as *mut BITMAP as *mut _),
        );
        if got == 0 || bm.bmWidth <= 0 || bm.bmHeight <= 0 {
            let _ = DeleteObject(HGDIOBJ(hbmp.0));
            return None;
        }

        let src_w = bm.bmWidth as u32;
        let src_h = bm.bmHeight as u32;
        let mut bi = BITMAPINFO::default();
        bi.bmiHeader = BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: src_w as i32,
            biHeight: -(src_h as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        };

        let mut bgra = vec![0u8; (src_w * src_h * 4) as usize];
        let hdc = GetDC(HWND::default());
        let scanlines = GetDIBits(
            hdc,
            hbmp,
            0,
            src_h,
            Some(bgra.as_mut_ptr() as *mut _),
            &mut bi,
            DIB_RGB_COLORS,
        );
        ReleaseDC(HWND::default(), hdc);
        let _ = DeleteObject(HGDIOBJ(hbmp.0));

        if scanlines == 0 {
            return None;
        }

        Some(cover_resize_bgra_to_rgba(
            &bgra, src_w, src_h, target_w, target_h,
        ))
    }
}

pub fn decode_wic_file_cover(path: &str, target_w: u32, target_h: u32) -> Option<Vec<u8>> {
    if !Path::new(path).exists() {
        return None;
    }
    let wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let wic: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let decoder = wic
            .CreateDecoderFromFilename(
                PCWSTR(wide.as_ptr()),
                None,
                windows::Win32::Foundation::GENERIC_READ,
                WICDecodeMetadataCacheOnLoad,
            )
            .ok()?;
        let frame = decoder.GetFrame(0).ok()?;
        wic_source_to_cover_rgba(&wic, &frame.into(), target_w, target_h)
    }
}

fn decode_wic_bytes_cover(bytes: &[u8], target_w: u32, target_h: u32) -> Option<Vec<u8>> {
    if bytes.is_empty() {
        return None;
    }
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let wic: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let stream = wic.CreateStream().ok()?;
        stream.InitializeFromMemory(bytes).ok()?;
        let decoder = wic
            .CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnLoad)
            .ok()?;
        let frame = decoder.GetFrame(0).ok()?;
        wic_source_to_cover_rgba(&wic, &frame.into(), target_w, target_h)
    }
}

unsafe fn wic_source_to_cover_rgba(
    wic: &IWICImagingFactory,
    source: &IWICBitmapSource,
    target_w: u32,
    target_h: u32,
) -> Option<Vec<u8>> {
    let mut src_w = 0u32;
    let mut src_h = 0u32;
    source.GetSize(&mut src_w, &mut src_h).ok()?;
    if src_w == 0 || src_h == 0 {
        return None;
    }

    let src_aspect = src_w as f32 / src_h as f32;
    let dst_aspect = target_w as f32 / target_h as f32;

    let (crop_x, crop_y, crop_w, crop_h) = if src_aspect > dst_aspect {
        let cw = ((src_h as f32) * dst_aspect).round().clamp(1.0, src_w as f32) as u32;
        ((src_w - cw) / 2, 0, cw, src_h)
    } else {
        let ch = ((src_w as f32) / dst_aspect).round().clamp(1.0, src_h as f32) as u32;
        (0, (src_h - ch) / 2, src_w, ch)
    };

    let clipper = wic.CreateBitmapClipper().ok()?;
    let rect = WICRect {
        X: crop_x as i32,
        Y: crop_y as i32,
        Width: crop_w as i32,
        Height: crop_h as i32,
    };
    clipper.Initialize(source, &rect).ok()?;

    let scaler = wic.CreateBitmapScaler().ok()?;
    scaler
        .Initialize(&clipper, target_w, target_h, WICBitmapInterpolationModeFant)
        .ok()?;

    let conv = wic.CreateFormatConverter().ok()?;
    conv.Initialize(
        &scaler,
        &GUID_WICPixelFormat32bppRGBA,
        WICBitmapDitherTypeNone,
        None,
        0.0,
        WICBitmapPaletteTypeCustom,
    )
    .ok()?;

    let stride = target_w * 4;
    let mut rgba = vec![0u8; (stride * target_h) as usize];
    conv.CopyPixels(std::ptr::null(), stride, &mut rgba).ok()?;
    for px in rgba.chunks_exact_mut(4) {
        let a = px[3] as u16;
        if a < 255 {
            let inv = 255 - a;
            px[0] = ((px[0] as u16 * a + 11 * inv) / 255) as u8;
            px[1] = ((px[1] as u16 * a + 16 * inv) / 255) as u8;
            px[2] = ((px[2] as u16 * a + 24 * inv) / 255) as u8;
            px[3] = 255;
        }
    }
    Some(rgba)
}

/// Fast bilinear center-crop cover resize from BGRA (`src_w × src_h`) to RGBA (`dst_w × dst_h`).
fn cover_resize_bgra_to_rgba(
    src: &[u8],
    src_w: u32,
    src_h: u32,
    dst_w: u32,
    dst_h: u32,
) -> Vec<u8> {
    let mut out = vec![0u8; (dst_w * dst_h * 4) as usize];
    let src_aspect = src_w as f32 / src_h.max(1) as f32;
    let dst_aspect = dst_w as f32 / dst_h.max(1) as f32;

    let (crop_x, crop_y, crop_w, crop_h) = if src_aspect > dst_aspect {
        let cw = (src_h as f32 * dst_aspect).min(src_w as f32);
        ((src_w as f32 - cw) * 0.5, 0.0, cw, src_h as f32)
    } else {
        let ch = (src_w as f32 / dst_aspect).min(src_h as f32);
        (0.0, (src_h as f32 - ch) * 0.5, src_w as f32, ch)
    };

    let max_x = (src_w - 1) as f32;
    let max_y = (src_h - 1) as f32;

    for y in 0..dst_h {
        let sy = (crop_y + ((y as f32 + 0.5) / dst_h as f32) * crop_h - 0.5).clamp(0.0, max_y);
        let y0 = sy.floor() as u32;
        let y1 = (y0 + 1).min(src_h - 1);
        let fy = sy - y0 as f32;

        for x in 0..dst_w {
            let sx = (crop_x + ((x as f32 + 0.5) / dst_w as f32) * crop_w - 0.5).clamp(0.0, max_x);
            let x0 = sx.floor() as u32;
            let x1 = (x0 + 1).min(src_w - 1);
            let fx = sx - x0 as f32;

            let i00 = ((y0 * src_w + x0) * 4) as usize;
            let i10 = ((y0 * src_w + x1) * 4) as usize;
            let i01 = ((y1 * src_w + x0) * 4) as usize;
            let i11 = ((y1 * src_w + x1) * 4) as usize;

            let dst = ((y * dst_w + x) * 4) as usize;
            // BGRA -> RGBA channels: src[2]=R, src[1]=G, src[0]=B
            for (dc, sc) in [(0usize, 2usize), (1, 1), (2, 0)] {
                let top = src[i00 + sc] as f32 * (1.0 - fx) + src[i10 + sc] as f32 * fx;
                let bot = src[i01 + sc] as f32 * (1.0 - fx) + src[i11 + sc] as f32 * fx;
                out[dst + dc] = (top * (1.0 - fy) + bot * fy).round().clamp(0.0, 255.0) as u8;
            }
            out[dst + 3] = 255;
        }
    }
    out
}

fn render_unique_fallback_rgba(seed_id: &str, w: u32, h: u32) -> Vec<u8> {
    let mut hash: u64 = 0xcbf29ce484222325;
    for b in seed_id.as_bytes() {
        hash ^= *b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    let phase = ((hash & 0xffff) as f32) / 65535.0 * 6.28;
    let tint = ((hash >> 16) % 4) as u8;
    let (ar, ag, ab) = match tint {
        0 => (0.22, 0.74, 0.97),
        1 => (0.20, 0.83, 0.60),
        2 => (0.65, 0.55, 0.98),
        _ => (0.98, 0.45, 0.52),
    };

    let mut out = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        let v = y as f32 / h as f32;
        for x in 0..w {
            let u = x as f32 / w as f32;
            let wave = 0.48 + 0.16 * (u * 3.8 + phase).sin() + 0.06 * (u * 8.1 - phase).cos();
            let glow = (-((v - wave).abs() * 8.5)).exp();
            let n = fbm(u * 3.0 + phase, v * 3.0);
            let r = (0.04 + ar * glow * (0.45 + 0.55 * n)).clamp(0.0, 1.0);
            let g = (0.055 + ag * glow * (0.45 + 0.55 * n)).clamp(0.0, 1.0);
            let b = (0.085 + ab * glow * (0.45 + 0.55 * n)).clamp(0.0, 1.0);
            let idx = ((y * w + x) * 4) as usize;
            out[idx] = (r * 255.0) as u8;
            out[idx + 1] = (g * 255.0) as u8;
            out[idx + 2] = (b * 255.0) as u8;
            out[idx + 3] = 255;
        }
    }
    out
}

fn hash21(x: f32, y: f32) -> f32 {
    let mut px = (x * 123.34).fract();
    let mut py = (y * 456.21).fract();
    if px < 0.0 {
        px += 1.0;
    }
    if py < 0.0 {
        py += 1.0;
    }
    let d = px * (py + 45.32) + py * (px + 45.32);
    px += d;
    py += d;
    let r = (px * py).fract();
    if r < 0.0 {
        r + 1.0
    } else {
        r
    }
}

fn noise(x: f32, y: f32) -> f32 {
    let ix = x.floor();
    let iy = y.floor();
    let fx = x - ix;
    let fy = y - iy;
    let ux = fx * fx * (3.0 - 2.0 * fx);
    let uy = fy * fy * (3.0 - 2.0 * fy);
    let a = hash21(ix, iy);
    let b = hash21(ix + 1.0, iy);
    let c = hash21(ix, iy + 1.0);
    let d = hash21(ix + 1.0, iy + 1.0);
    let ab = a + (b - a) * ux;
    let cd = c + (d - c) * ux;
    ab + (cd - ab) * uy
}

fn fbm(mut x: f32, mut y: f32) -> f32 {
    let mut v = 0.0;
    let mut a = 0.5;
    for _ in 0..4 {
        v += a * noise(x, y);
        x *= 2.02;
        y *= 2.02;
        a *= 0.5;
    }
    v
}

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn render_procedural_rgba(source: &str, w: u32, h: u32, phase: f32) -> Vec<u8> {
    let mut out = vec![0u8; (w * h * 4) as usize];
    let aspect = w as f32 / h.max(1) as f32;
    let mode = match source {
        "shader:topo_lines" => 1,
        "shader:obsidian_wave" => 2,
        "shader:grid_pulse" => 3,
        "shader:solar_eclipse" => 4,
        "shader:aurora_veil" => 5,
        _ => 0,
    };
    let drift = phase.sin() * 0.45;
    let drift2 = phase.cos() * 0.35;

    for y in 0..h {
        let v = y as f32 / h as f32;
        for x in 0..w {
            let u = x as f32 / w as f32;
            let px = (u - 0.5) * aspect;
            let py = v - 0.5;

            let (mut r, mut g, mut b) = match mode {
                0 => {
                    let sky = smoothstep(0.95, 0.0, v);
                    let mut r = 0.032 + (0.095 - 0.032) * sky * 0.85;
                    let mut g = 0.048 + (0.165 - 0.048) * sky * 0.85;
                    let mut b = 0.072 + (0.255 - 0.072) * sky * 0.85;

                    let horizon = (-((v - 0.52) * 4.5).powi(2)).exp();
                    r += 0.14 * horizon * 0.62;
                    g += 0.46 * horizon * 0.62;
                    b += 0.70 * horizon * 0.62;

                    let mist = fbm(u * 3.2 + 0.5 + drift, v * 4.5 + drift2 * 0.25);
                    let mband = (-((v - 0.54) * 3.4).powi(2)).exp();
                    r += 0.22 * mist * mband * 0.42;
                    g += 0.62 * mist * mband * 0.42;
                    b += 0.86 * mist * mband * 0.42;

                    let far_ridge =
                        0.45 - 0.07 * (u * 3.4 + 1.5).sin() - 0.035 * fbm(u * 4.5, 2.2);
                    let far_mask = smoothstep(far_ridge - 0.008, far_ridge + 0.008, v)
                        * (1.0 - smoothstep(0.555, 0.57, v));
                    r = r * (1.0 - far_mask * 0.34) + 0.038 * (far_mask * 0.34);
                    g = g * (1.0 - far_mask * 0.34) + 0.068 * (far_mask * 0.34);
                    b = b * (1.0 - far_mask * 0.34) + 0.105 * (far_mask * 0.34);

                    let ridge = 0.51 - 0.085 * (u * 4.2 + 0.6).sin() - 0.038 * fbm(u * 6.0, 1.0);
                    let ridge_mask = smoothstep(ridge - 0.006, ridge + 0.006, v)
                        * (1.0 - smoothstep(0.558, 0.572, v));
                    r = r * (1.0 - ridge_mask * 0.62) + 0.022 * (ridge_mask * 0.62);
                    g = g * (1.0 - ridge_mask * 0.62) + 0.034 * (ridge_mask * 0.62);
                    b = b * (1.0 - ridge_mask * 0.62) + 0.052 * (ridge_mask * 0.62);

                    let water = smoothstep(0.556, 0.572, v);
                    if water > 0.001 {
                        let depth = ((v - 0.56) / 0.44).clamp(0.0, 1.0);
                        let rip = (v * 88.0 + u * 5.0 - phase * 2.0 + mist * 3.0).sin()
                            * 0.011
                            * (1.0 - depth * 0.5);
                        let wr = r * 0.52 + 0.024 + rip;
                        let wg = g * 0.56 + 0.048 + rip;
                        let wb = b * 0.60 + 0.078 + rip;
                        r = r * (1.0 - water) + wr * water;
                        g = g * (1.0 - water) + wg * water;
                        b = b * (1.0 - water) + wb * water;
                    }
                    (r, g, b)
                }
                1 => {
                    let n = fbm(px * 2.1 + 0.4 + drift * 0.4, py * 2.1 + 0.25 + drift2 * 0.4);
                    let freq = 10.0;
                    let ph = (n * freq).fract();
                    let dist = (ph - 0.5).abs();
                    let line = 1.0 - smoothstep(0.015, 0.055, dist);
                    let major = 1.0 - smoothstep(0.015, 0.055, ((n * 2.5).fract() - 0.5).abs());
                    let glow = (1.0 - (px * px + py * py).sqrt() * 0.95).clamp(0.0, 1.0);
                    let m = (line * 0.65 + major * 0.55).clamp(0.0, 1.0);
                    (
                        0.036 + 0.10 * m + 0.03 * glow,
                        0.048 + 0.52 * m + 0.11 * glow,
                        0.068 + 0.46 * m + 0.16 * glow,
                    )
                }
                2 => {
                    let (mut r, mut g, mut b) = (0.04, 0.05, 0.078);
                    for k in 0..4 {
                        let fk = k as f32;
                        let wy =
                            0.5 + 0.16 * (u * (3.2 + fk * 0.6) + 0.8 + phase + fk * 1.4).sin();
                        let band = (-((v - wy).abs() * (20.0 - fk * 2.0))).exp();
                        let wgt = 0.28 + fk * 0.05;
                        r += 0.16 * band * wgt;
                        g += 0.48 * band * wgt;
                        b += 0.82 * band * wgt;
                    }
                    (r, g, b)
                }
                3 => {
                    let gx = ((px * 7.0).abs().fract() - 0.5).abs();
                    let gy = ((py * 7.0).abs().fract() - 0.5).abs();
                    let grid = 1.0 - smoothstep(0.018, 0.042, gx.min(gy));
                    let pulse_y = 0.5 + 0.28 * phase.sin();
                    let pulse = (-((v - pulse_y) * 5.5).powi(2)).exp();
                    let k = 0.13 + 0.42 * pulse;
                    (
                        0.042 + 0.22 * grid * k,
                        0.048 + 0.74 * grid * k,
                        0.064 + 0.97 * grid * k,
                    )
                }
                4 => {
                    let d = (px * px + py * py).sqrt();
                    let rad = 0.23;
                    let corona = (-((d - rad).abs() * 17.0)).exp() * 0.88
                        + (-((d - rad).abs() * 5.0)).exp() * 0.26;
                    let rays = 0.74 + 0.26 * noise(py.atan2(px) * 4.0 + phase * 0.6, d * 6.0);
                    let mut r = 0.03 + 0.68 * corona * rays;
                    let mut g = 0.04 + 0.88 * corona * rays;
                    let mut b = 0.055 + 1.0 * corona * rays;
                    if d < rad * 0.95 {
                        let m = smoothstep(rad * 0.95, rad * 0.88, d) * 0.04;
                        r *= m;
                        g *= m;
                        b *= m;
                    }
                    (r, g, b)
                }
                _ => {
                    let w1 = fbm(u * 2.6 + 0.7 + drift * 0.6, v * 1.4);
                    let curtain =
                        (-((v - 0.36 - 0.12 * (u * 4.0 + 0.5 + phase).sin()) * 4.0).powi(2)).exp();
                    let cr = 0.12 + (0.24 - 0.12) * u;
                    let cg = 0.82 + (0.64 - 0.82) * u;
                    let cb = 0.64 + (0.98 - 0.64) * u;
                    (
                        0.032 + cr * w1 * curtain * 0.85,
                        0.045 + cg * w1 * curtain * 0.85,
                        0.068 + cb * w1 * curtain * 0.85,
                    )
                }
            };

            r = r.clamp(0.0, 1.0);
            g = g.clamp(0.0, 1.0);
            b = b.clamp(0.0, 1.0);
            let idx = ((y * w + x) * 4) as usize;
            out[idx] = (r * 255.0) as u8;
            out[idx + 1] = (g * 255.0) as u8;
            out[idx + 2] = (b * 255.0) as u8;
            out[idx + 3] = 255;
        }
    }
    out
}

fn apply_color_grade(rgba: &mut [u8], g: PreviewGrade) {
    let identity = (g.saturation - 1.0).abs() < 0.005
        && g.hue_deg.abs() < 0.5
        && (g.brightness - 1.0).abs() < 0.005
        && (g.contrast - 1.0).abs() < 0.005
        && (g.gamma - 1.0).abs() < 0.005
        && g.dim < 0.005;
    if identity {
        return;
    }

    let angle = g.hue_deg.to_radians();
    let cos_a = angle.cos();
    let sin_a = angle.sin();
    let inv_gamma = 1.0 / g.gamma.max(0.2);
    let dim_mul = 1.0 - g.dim.clamp(0.0, 0.75);

    for px in rgba.chunks_exact_mut(4) {
        let mut r = px[0] as f32 / 255.0;
        let mut gr = px[1] as f32 / 255.0;
        let mut b = px[2] as f32 / 255.0;

        if g.hue_deg.abs() >= 0.5 {
            let k = 0.57735_f32;
            let dot = k * (r + gr + b);
            let cx = k * (b - gr);
            let cy = k * (r - b);
            let cz = k * (gr - r);
            r = r * cos_a + cx * sin_a + k * dot * (1.0 - cos_a);
            gr = gr * cos_a + cy * sin_a + k * dot * (1.0 - cos_a);
            b = b * cos_a + cz * sin_a + k * dot * (1.0 - cos_a);
        }

        let luma = 0.299 * r + 0.587 * gr + 0.114 * b;
        r = luma + (r - luma) * g.saturation;
        gr = luma + (gr - luma) * g.saturation;
        b = luma + (b - luma) * g.saturation;

        r = ((r - 0.5) * g.contrast + 0.5) * g.brightness;
        gr = ((gr - 0.5) * g.contrast + 0.5) * g.brightness;
        b = ((b - 0.5) * g.contrast + 0.5) * g.brightness;

        r = (r.clamp(0.0, 1.0).powf(inv_gamma) * dim_mul).clamp(0.0, 1.0);
        gr = (gr.clamp(0.0, 1.0).powf(inv_gamma) * dim_mul).clamp(0.0, 1.0);
        b = (b.clamp(0.0, 1.0).powf(inv_gamma) * dim_mul).clamp(0.0, 1.0);

        px[0] = (r * 255.0) as u8;
        px[1] = (gr * 255.0) as u8;
        px[2] = (b * 255.0) as u8;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_live_mp4_and_gif_animated_frames() {
        let mp4 = r"D:\WallpaperEngine\Live Wallpaers\2IQOH1gpFCXFBDI_Christmas LoFi_2_prob4.mp4";
        if Path::new(mp4).is_file() {
            let frames = extract_video_filmstrip_mf(mp4, ANIM_W, ANIM_H, 8).expect("mp4 frames");
            assert_eq!(frames.len(), 8);
            assert_eq!(frames[0].len(), (ANIM_W * ANIM_H * 4) as usize);
            // Verify frames actually change over time (not frozen on frame 0!)
            assert_ne!(frames[0], frames[4]);
        }
        let zip = r"D:\WallpaperEngine\Live Wallpaers\j85zBVaMCZ-yor-forger-broken-mirror-interactive-live-wallpaper.zip";
        if Path::new(zip).is_file() {
            let never = || false;
            let bytes = studio_core::library::extract_zip_animated_gif_bytes(Path::new(zip))
                .expect("zip gif bytes");
            let preview =
                decode_wic_gif_bytes_frames(&bytes, ANIM_W, ANIM_H, 10, &never).expect("gif frames");
            assert!(preview.frames.len() >= 2);
            assert_ne!(preview.frames[0], preview.frames[preview.frames.len() - 1]);
        }
    }

    #[test]
    #[ignore]
    fn optimize_live_wallpaers_in_place() {
        use crate::gif89a::encode_gif89a_bytes;
        use std::collections::HashMap;
        use std::io::{Read, Write};
        use studio_core::library::sanitize_relaxed_json;
        use zip::write::SimpleFileOptions;
        use zip::{CompressionMethod, ZipArchive, ZipWriter};

        let root = Path::new(r"D:\WallpaperEngine\Live Wallpaers");
        assert!(root.is_dir(), "Live Wallpaers directory missing");

        // 1. Repair & generate missing 480x270 preview GIFs across all web-* folders
        let mut web_dirs = 0usize;
        let mut generated_gifs = 0usize;
        for entry in fs::read_dir(root).expect("read root").flatten() {
            let dir = entry.path();
            if !dir.is_dir() {
                continue;
            }
            let dir_name = dir.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if !dir_name.starts_with("web-") {
                continue;
            }
            web_dirs += 1;
            let info_path = dir.join("LivelyInfo.json");
            let raw_info = fs::read_to_string(&info_path).expect("read LivelyInfo.json");
            let clean_info = sanitize_relaxed_json(&raw_info);
            let mut info_val: serde_json::Value =
                serde_json::from_str(&clean_info).unwrap_or_else(|e| {
                    panic!("Invalid LivelyInfo.json in {dir_name}: {e}");
                });

            let thumb_name = info_val
                .get("Thumbnail")
                .and_then(|v| v.as_str())
                .unwrap_or("thumbnail.jpg")
                .to_string();
            let preview_name = info_val
                .get("Preview")
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("preview.gif")
                .to_string();

            let preview_path = dir.join(&preview_name);
            let needs_gif = !preview_path.is_file()
                || fs::metadata(&preview_path).map(|m| m.len()).unwrap_or(0) < 4096;
            if needs_gif {
                let thumb_path = dir.join(&thumb_name);
                assert!(
                    thumb_path.is_file(),
                    "Missing thumbnail {thumb_name} in {dir_name}"
                );
                let f = decode_wic_file_cover(&thumb_path.display().to_string(), ANIM_W, ANIM_H)
                    .unwrap_or_else(|| panic!("Failed decoding {thumb_name} in {dir_name}"));
                let frames = vec![f];
                encode_gif89a_to_file(&preview_path, ANIM_W as u16, ANIM_H as u16, &frames, 9)
                    .unwrap_or_else(|e| panic!("GIF encode failed for {dir_name}: {e}"));
                generated_gifs += 1;
                println!("Generated GIF for {dir_name}/{preview_name}");
            }

            // Ensure Preview field is populated and JSON is strictly valid without trailing commas
            if let Some(obj) = info_val.as_object_mut() {
                obj.insert(
                    "Preview".into(),
                    serde_json::Value::String(preview_name.clone()),
                );
            }
            let pretty = serde_json::to_string_pretty(&info_val).unwrap();
            if raw_info.trim() != pretty.trim() {
                fs::write(&info_path, &pretty).expect("write cleaned LivelyInfo.json");
            }

            // Validate LivelyProperties.json if present
            let lp_path = dir.join("LivelyProperties.json");
            if lp_path.is_file() {
                let lp_raw = fs::read_to_string(&lp_path).expect("read LivelyProperties.json");
                let lp_clean = sanitize_relaxed_json(&lp_raw);
                serde_json::from_str::<serde_json::Value>(&lp_clean)
                    .unwrap_or_else(|e| panic!("Invalid LivelyProperties.json in {dir_name}: {e}"));
                if lp_clean != lp_raw {
                    fs::write(&lp_path, lp_clean).expect("write cleaned LivelyProperties.json");
                }
            }

            let html_name = info_val
                .get("FileName")
                .and_then(|v| v.as_str())
                .unwrap_or("index.html");
            assert!(
                dir.join(html_name).is_file(),
                "Missing HTML entry {html_name} in {dir_name}"
            );
            let gif_bytes = fs::read(&preview_path).expect("read preview gif");
            assert!(
                gif_bytes.len() > 10_000 && &gif_bytes[..4] == b"GIF8",
                "Invalid GIF in {dir_name}/{preview_name}"
            );
        }
        println!("Verified {web_dirs} web-* folders ({generated_gifs} preview GIFs generated)");

        // 2. Upgrade all 6 ZIP packages atomically in-place
        let upgrade_zip = |zip_name: &str,
                           thumb_entry: Option<&str>,
                           need_preview_gif: bool,
                           lively_info: serde_json::Value,
                           lively_props: Option<serde_json::Value>| {
            let zip_path = root.join(zip_name);
            assert!(zip_path.is_file(), "Missing ZIP {zip_name}");

            let mut additions: HashMap<String, Vec<u8>> = HashMap::new();
            additions.insert(
                "LivelyInfo.json".into(),
                serde_json::to_vec_pretty(&lively_info).unwrap(),
            );
            if let Some(lp) = lively_props {
                additions.insert(
                    "LivelyProperties.json".into(),
                    serde_json::to_vec_pretty(&lp).unwrap(),
                );
            }

            let mut thumb_bytes: Option<Vec<u8>> = None;
            {
                let f = fs::File::open(&zip_path).expect("open zip read");
                let mut archive = ZipArchive::new(f).expect("read zip archive");
                if need_preview_gif {
                    if let Some(te) = thumb_entry {
                        if let Ok(mut entry) = archive.by_name(te) {
                            let mut buf = Vec::new();
                            entry.read_to_end(&mut buf).expect("read thumb from zip");
                            thumb_bytes = Some(buf);
                        }
                    }
                }
            }

            if need_preview_gif {
                let tb = thumb_bytes
                    .unwrap_or_else(|| panic!("Missing thumb entry {thumb_entry:?} in {zip_name}"));
                let f = decode_wic_bytes_cover(&tb, ANIM_W, ANIM_H)
                    .unwrap_or_else(|| panic!("WIC decode failed for thumb in {zip_name}"));
                let frames = vec![f];
                let gif = encode_gif89a_bytes(ANIM_W as u16, ANIM_H as u16, &frames, 9)
                    .unwrap_or_else(|e| panic!("GIF encode failed for {zip_name}: {e}"));
                assert!(gif.len() > 10_000 && &gif[..6] == b"GIF89a");
                additions.insert("preview.gif".into(), gif);
            }

            let tmp_path = zip_path.with_extension("tmp.zip");
            {
                let src_f = fs::File::open(&zip_path).expect("open src zip");
                let mut src_arc = ZipArchive::new(src_f).expect("parse src zip");
                let dst_f = fs::File::create(&tmp_path).expect("create tmp zip");
                let mut writer = ZipWriter::new(dst_f);
                let opts = SimpleFileOptions::default()
                    .compression_method(CompressionMethod::Deflated);

                for i in 0..src_arc.len() {
                    let mut entry = src_arc.by_index(i).expect("zip entry");
                    let name = entry.name().to_string();
                    if additions.keys().any(|k| k.eq_ignore_ascii_case(&name)) {
                        continue;
                    }
                    if entry.is_dir() {
                        let _ = writer.add_directory(&name, opts);
                    } else {
                        let mut data = Vec::new();
                        entry.read_to_end(&mut data).expect("copy entry bytes");
                        writer.start_file(&name, opts).expect("start existing file");
                        writer.write_all(&data).expect("write existing file");
                    }
                }

                for (name, data) in &additions {
                    writer.start_file(name, opts).expect("start added file");
                    writer.write_all(data).expect("write added file");
                }
                writer.finish().expect("finish zip");
            }

            // Validate rewritten ZIP before replacing original
            {
                let vf = fs::File::open(&tmp_path).expect("open tmp zip verify");
                let mut va = ZipArchive::new(vf).expect("parse tmp zip verify");
                assert!(va.by_name("LivelyInfo.json").is_ok());
                if need_preview_gif {
                    assert!(va.by_name("preview.gif").is_ok());
                }
            }
            fs::remove_file(&zip_path).expect("remove old zip");
            fs::rename(&tmp_path, &zip_path).expect("rename tmp zip into place");
            println!("Upgraded ZIP {zip_name} (+{} files)", additions.len());
        };

        upgrade_zip(
            "hinata-hyuga-black-live-wallpaper.zip",
            None,
            false,
            serde_json::json!({
                "AppVersion": "0.3.0",
                "Title": "Hinata Hyuga",
                "Thumbnail": "thumbnail.jpg",
                "Preview": "original-preview.gif",
                "FileName": "preview.mp4",
                "Type": 3,
                "IsAbsolutePath": false
            }),
            None,
        );

        upgrade_zip(
            "j85zBVaMCZ-yor-forger-broken-mirror-interactive-live-wallpaper.zip",
            None,
            false,
            serde_json::json!({
                "AppVersion": "0.3.0",
                "Title": "Yor Forger Broken Mirror",
                "Thumbnail": "thumb.png",
                "Preview": "preview.gif",
                "FileName": "index.html",
                "Type": 1,
                "IsAbsolutePath": false
            }),
            None,
        );

        upgrade_zip(
            "pgbVr5SmC6-bleach-unohana-minazuki-live-wallpaper.zip",
            Some("preview.jpg"),
            true,
            serde_json::json!({
                "AppVersion": "0.3.0",
                "Title": "Bleach Unohana Minazuki",
                "Thumbnail": "preview.jpg",
                "Preview": "preview.gif",
                "FileName": "index.html",
                "Type": 1,
                "IsAbsolutePath": false
            }),
            None,
        );

        upgrade_zip(
            "pTK6Ej4Azk-pokemon-pikachu-live-wallpaper.zip",
            Some("preview.png"),
            true,
            serde_json::json!({
                "AppVersion": "0.3.0",
                "Title": "Pokemon Pikachu",
                "Thumbnail": "preview.png",
                "Preview": "preview.gif",
                "FileName": "index.html",
                "Type": 1,
                "IsAbsolutePath": false
            }),
            Some(serde_json::json!({
                "bg": { "type": "dropdown", "text": "Colour", "value": 0, "items": ["Yellow", "Midnight", "Electric", "Pink", "Black"] },
                "bolts": { "type": "slider", "text": "Flickering Bolts", "min": 0.0, "max": 2.0, "step": 0.05, "value": 1.0 },
                "sparks": { "type": "slider", "text": "Cheek Sparks", "min": 0.0, "max": 2.0, "step": 0.05, "value": 1.0 },
                "bob": { "type": "slider", "text": "Breathing Bob", "min": 0.0, "max": 2.0, "step": 0.05, "value": 1.0 },
                "dots": { "type": "slider", "text": "Halftone Shimmer", "min": 0.0, "max": 2.0, "step": 0.05, "value": 1.0 },
                "parallax": { "type": "slider", "text": "Parallax", "min": 0.0, "max": 1.5, "step": 0.05, "value": 0.6 },
                "clock": { "type": "checkbox", "text": "Show Clock", "value": true },
                "h24": { "type": "checkbox", "text": "24-Hour Time", "value": true },
                "vignette": { "type": "slider", "text": "Vignette", "min": 0.0, "max": 1.0, "step": 0.05, "value": 0.35 },
                "grain": { "type": "slider", "text": "Film Grain", "min": 0.0, "max": 1.0, "step": 0.05, "value": 0.2 }
            })),
        );

        upgrade_zip(
            "rwkcUZyoJ5-denim-katana-interactive-live-wallpaper.zip",
            Some("preview.png"),
            true,
            serde_json::json!({
                "AppVersion": "0.3.0",
                "Title": "Denim Katana",
                "Thumbnail": "preview.png",
                "Preview": "preview.gif",
                "FileName": "index.html",
                "Type": 1,
                "IsAbsolutePath": false
            }),
            Some(serde_json::json!({
                "theme": { "type": "dropdown", "text": "Theme", "value": 0, "items": ["Indigo", "Blood Moon", "Jade", "Dusk", "Steel"] },
                "motion": { "type": "dropdown", "text": "Sword Motion", "value": 0, "items": ["Float", "Spin", "Still"] },
                "speed": { "type": "slider", "text": "Motion Speed", "min": 0.0, "max": 2.0, "step": 0.05, "value": 1.0 },
                "follow": { "type": "slider", "text": "Mouse Follow", "min": 0.0, "max": 1.0, "step": 0.05, "value": 0.6 },
                "parallax": { "type": "slider", "text": "Parallax", "min": 0.0, "max": 1.0, "step": 0.05, "value": 0.6 },
                "slash": { "type": "checkbox", "text": "Click to Slash", "value": true },
                "particles": { "type": "dropdown", "text": "Particles", "value": 0, "items": ["Embers", "Sakura", "Dust", "Snow", "Off"] },
                "amount": { "type": "slider", "text": "Particle Amount", "min": 0.0, "max": 1.0, "step": 0.05, "value": 0.55 },
                "moon": { "type": "checkbox", "text": "Show Moon", "value": true },
                "rays": { "type": "slider", "text": "Light Rays", "min": 0.0, "max": 1.5, "step": 0.05, "value": 0.7 },
                "fog": { "type": "slider", "text": "Fog", "min": 0.0, "max": 1.5, "step": 0.05, "value": 0.7 },
                "clock": { "type": "checkbox", "text": "Show Clock", "value": true }
            })),
        );

        upgrade_zip(
            "w9dSBlPZ3V-bushido-samurai-red-sun-live-wallpaper.zip",
            Some("preview.png"),
            true,
            serde_json::json!({
                "AppVersion": "0.3.0",
                "Title": "Bushido Samurai Red Sun",
                "Thumbnail": "preview.png",
                "Preview": "preview.gif",
                "FileName": "index.html",
                "Type": 1,
                "IsAbsolutePath": false
            }),
            Some(serde_json::json!({
                "mood": { "type": "dropdown", "text": "Mood", "value": 0, "items": ["Blood Sun", "Gold", "Indigo", "Sumi Ink"] },
                "sun": { "type": "slider", "text": "Sun Glow", "min": 0.0, "max": 2.0, "step": 0.05, "value": 1.0 },
                "birds": { "type": "slider", "text": "Birds", "min": 0.0, "max": 2.0, "step": 0.05, "value": 1.0 },
                "ink": { "type": "slider", "text": "Floating Ink", "min": 0.0, "max": 2.0, "step": 0.05, "value": 1.0 },
                "water": { "type": "slider", "text": "Living Watercolour", "min": 0.0, "max": 2.0, "step": 0.05, "value": 1.0 },
                "glint": { "type": "slider", "text": "Blade Glint", "min": 0.0, "max": 2.0, "step": 0.05, "value": 1.0 },
                "parallax": { "type": "slider", "text": "Depth Parallax", "min": 0.0, "max": 1.5, "step": 0.05, "value": 0.8 },
                "clock": { "type": "checkbox", "text": "Show Clock", "value": true },
                "h24": { "type": "checkbox", "text": "24-Hour Time", "value": true },
                "vignette": { "type": "slider", "text": "Vignette", "min": 0.0, "max": 1.0, "step": 0.05, "value": 0.55 },
                "grain": { "type": "slider", "text": "Film Grain", "min": 0.0, "max": 1.0, "step": 0.05, "value": 0.3 }
            })),
        );

        assert_eq!(web_dirs, 13, "Expected all 13 web-* folders");
    }
}
