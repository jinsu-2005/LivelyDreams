use crate::d3d11::{ColorGradeParams, D3dWallpaperRenderer};
use std::path::{Path, PathBuf};
use studio_core::{FitMode, VideoResolutionCap};
use windows::core::{GUID, Interface, PCWSTR, PROPVARIANT};
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11Texture2D};
use windows::Win32::Media::MediaFoundation::{
    IMF2DBuffer, IMFDXGIBuffer, IMFDXGIDeviceManager, IMFMediaType, IMFSourceReader,
    MFCreateAttributes, MFCreateDXGIDeviceManager, MFCreateMediaType, MFCreateSourceReaderFromURL,
    MFShutdown, MFStartup, MFVideoFormat_H264, MFVideoFormat_NV12, MFVideoFormat_P010,
    MFMediaType_Video, MFSTARTUP_NOSOCKET, MF_LOW_LATENCY, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE,
    MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE, MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS,
    MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED, MF_SOURCE_READERF_ENDOFSTREAM,
    MF_SOURCE_READER_ALL_STREAMS, MF_SOURCE_READER_D3D_MANAGER,
    MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, MF_SOURCE_READER_FIRST_VIDEO_STREAM, MF_VERSION,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoStepResult {
    Skipped,
    PresentedDirect,
    UploadedForShader,
}
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};

/// Ultra-lightweight, zero-copy Hardware DXVA `IMFSourceReader` video player (inspired by `lite-wallpaper`).
///
/// Why this crushes `IMFMediaEngine` (which spiked to 788–812 MB RAM & 16–22% CPU):
/// - **No HTML5 Media Session / Audio Renderer / 40 background worker threads!**
/// - **Decodes ONE hardware DXVA NV12 `ID3D11Texture2D` frame on demand** (`1.5 bytes/px` vs `4 bytes/px` RGBA!).
/// - **Zero CPU readback on hardware GPUs** (`IMFDXGIBuffer::GetResource` -> GPU-to-GPU copy -> DirectComposition).
/// - **Respects exact video FPS + user FPS cap** with zero wasted decode ticks!
pub struct VideoWallpaperPlayer {
    reader: IMFSourceReader,
    _dxgi_mgr: Option<IMFDXGIDeviceManager>,
    pub path: PathBuf,
    pub paused: bool,
    pub speed: f32,
    pub active_width: u32,
    pub active_height: u32,
    pub scaled_width: u32,
    pub scaled_height: u32,
    pub source_fps: f32,
    pub has_first_frame: bool,
    pub is_hardware: bool,
    pub is_p010: bool,
    pub last_pos_100ns: i64,
    pub looped_this_tick: bool,
    pub loop_count: u32,
    last_frame_time: std::time::Instant,
    accum_sec: f32,
    src_frame_accum: f32,
}

const MAX_DECODE_PX_PER_SEC: f32 = 360_000_000.0;

unsafe fn open_configured_reader(
    path_wide: &[u16],
    d3d_device: &ID3D11Device,
    hardware_decode: bool,
    subtype: &GUID,
) -> Result<(IMFSourceReader, Option<IMFDXGIDeviceManager>, bool), String> {
    let mut attrs = None;
    MFCreateAttributes(&mut attrs, 4)
        .map_err(|e| format!("MFCreateAttributes failed: {e}"))?;
    let attrs = attrs.unwrap();

    let dxgi_mgr = if hardware_decode {
        let mut reset_token = 0u32;
        let mut mgr: Option<IMFDXGIDeviceManager> = None;
        if MFCreateDXGIDeviceManager(&mut reset_token, &mut mgr).is_ok() {
            if let Some(m) = mgr {
                if m.ResetDevice(d3d_device, reset_token).is_ok() {
                    let _ = attrs.SetUnknown(&MF_SOURCE_READER_D3D_MANAGER, &m);
                    let _ = attrs.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1);
                    Some(m)
                } else {
                    None
                }
            } else {
                None
            }
        } else {
            None
        }
    } else {
        let _ = attrs.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 0);
        None
    };
    let _ = attrs.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 0);
    // Keep Media Foundation's internal DXVA decode queue bounded to minimal reference frames
    // so 4K streams don't hoard 120+ MB of lookahead surfaces or spawn excess worker threads.
    let _ = attrs.SetUINT32(&MF_LOW_LATENCY, 1);

    let reader = MFCreateSourceReaderFromURL(PCWSTR(path_wide.as_ptr()), &attrs)
        .map_err(|e| format!("MFCreateSourceReaderFromURL failed: {e}"))?;

    // Disable audio & metadata streams so zero audio/WASAPI decoders or threads spawn!
    let _ = reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false);
    reader
        .SetStreamSelection(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32, true)
        .map_err(|e| format!("Select video stream failed: {e}"))?;

    let is_h264 = reader
        .GetNativeMediaType(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32, 0)
        .ok()
        .and_then(|mt| mt.GetGUID(&MF_MT_SUBTYPE).ok())
        .map(|g| g == MFVideoFormat_H264)
        .unwrap_or(false);

    let out_type: IMFMediaType =
        MFCreateMediaType().map_err(|e| format!("MFCreateMediaType failed: {e}"))?;
    let _ = out_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video);
    let _ = out_type.SetGUID(&MF_MT_SUBTYPE, subtype);
    reader
        .SetCurrentMediaType(
            MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32,
            None,
            &out_type,
        )
        .map_err(|e| format!("SetCurrentMediaType failed: {e}"))?;

    Ok((reader, dxgi_mgr, is_h264))
}

unsafe fn probe_reader_has_dxgi_surface(reader: &IMFSourceReader) -> bool {
    let mut is_dxgi = false;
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
        if (flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32) != 0 {
            break;
        }
        if let Some(sample) = sample {
            if let Ok(buf) = sample.GetBufferByIndex(0) {
                is_dxgi = buf.cast::<IMFDXGIBuffer>().is_ok();
            }
            break;
        }
    }
    let zero = PROPVARIANT::from(0i64);
    let _ = reader.SetCurrentPosition(&GUID::zeroed(), &zero);
    is_dxgi
}

impl VideoWallpaperPlayer {
    pub fn new(
        d3d_device: &ID3D11Device,
        path: &Path,
        _mute: bool,
        speed: f32,
        hardware_decode: bool,
    ) -> Result<Self, String> {
        if !path.is_file() {
            return Err(format!("Video file missing: {}", path.display()));
        }

        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET)
                .map_err(|e| format!("MFStartup failed: {e}"))?;

            let wide: Vec<u16> = path
                .display()
                .to_string()
                .strip_prefix(r"\\?\")
                .unwrap_or(&path.display().to_string())
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();

            let (mut reader, mut dxgi_mgr, is_h264) =
                open_configured_reader(&wide, d3d_device, hardware_decode, &MFVideoFormat_NV12)?;
            let mut is_p010 = false;
            let mut is_hw = dxgi_mgr.is_some();

            // For non-H.264 streams (AV1 10-bit / HEVC 10-bit / VP9), verify NV12 actually yields a
            // hardware DXVA IMFDXGIBuffer. If Media Foundation silently dropped to CPU software decode
            // (because 10-bit hardware AV1/HEVC outputs P010), switch cleanly to hardware P010!
            if hardware_decode && !is_h264 && dxgi_mgr.is_some() {
                if !probe_reader_has_dxgi_surface(&reader) {
                    let _ = reader.Flush(MF_SOURCE_READER_ALL_STREAMS.0 as u32);
                    drop(reader);
                    drop(dxgi_mgr);
                    if let Ok((p010_reader, p010_mgr, _)) = open_configured_reader(
                        &wide,
                        d3d_device,
                        true,
                        &MFVideoFormat_P010,
                    ) {
                        if probe_reader_has_dxgi_surface(&p010_reader) {
                            reader = p010_reader;
                            dxgi_mgr = p010_mgr;
                            is_p010 = true;
                            is_hw = true;
                        } else {
                            let _ = p010_reader.Flush(MF_SOURCE_READER_ALL_STREAMS.0 as u32);
                            drop(p010_reader);
                            drop(p010_mgr);
                            let (r2, m2, _) = open_configured_reader(
                                &wide,
                                d3d_device,
                                false,
                                &MFVideoFormat_NV12,
                            )?;
                            reader = r2;
                            dxgi_mgr = m2;
                            is_p010 = false;
                            is_hw = false;
                        }
                    } else {
                        let (r2, m2, _) = open_configured_reader(
                            &wide,
                            d3d_device,
                            false,
                            &MFVideoFormat_NV12,
                        )?;
                        reader = r2;
                        dxgi_mgr = m2;
                        is_p010 = false;
                        is_hw = false;
                    }
                }
            }

            let (active_width, active_height, source_fps) = query_media_metrics(&reader);

            Ok(Self {
                reader,
                _dxgi_mgr: dxgi_mgr,
                path: path.to_path_buf(),
                paused: false,
                speed: speed.clamp(0.25, 8.0),
                active_width,
                active_height,
                scaled_width: active_width,
                scaled_height: active_height,
                source_fps,
                has_first_frame: false,
                is_hardware: is_hw,
                is_p010,
                last_pos_100ns: 0,
                looped_this_tick: false,
                loop_count: 0,
                last_frame_time: std::time::Instant::now(),
                accum_sec: 0.0,
                src_frame_accum: 0.0,
            })
        }
    }

    pub fn seek_100ns(&mut self, pos_100ns: i64) {
        if pos_100ns > 0 {
            unsafe {
                let pv = PROPVARIANT::from(pos_100ns);
                let _ = self.reader.SetCurrentPosition(&GUID::zeroed(), &pv);
            }
            self.last_pos_100ns = pos_100ns;
            self.src_frame_accum = 0.0;
        }
    }

    /// Reads one frame onto the BGRA swapchain via the NV12 shader so manual pause keeps a
    /// sharp frozen desktop frame even after dropping `IMFSourceReader` & releasing ~100 MB VRAM.
    pub fn freeze_to_swapchain(
        &mut self,
        d3d: &mut D3dWallpaperRenderer,
        res_cap: VideoResolutionCap,
        fit: FitMode,
        grade: ColorGradeParams,
    ) {
        unsafe {
            let mut flags = 0u32;
            let mut sample = None;
            if self
                .reader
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
                return;
            }
            let Some(sample) = sample else { return };
            let Ok(buf) = sample.GetBufferByIndex(0) else { return };
            if let Ok(dxgi_buf) = buf.cast::<IMFDXGIBuffer>() {
                let mut raw_tex: *mut core::ffi::c_void = std::ptr::null_mut();
                if dxgi_buf
                    .GetResource(&ID3D11Texture2D::IID, &mut raw_tex)
                    .is_ok()
                    && !raw_tex.is_null()
                {
                    let tex = ID3D11Texture2D::from_raw(raw_tex);
                    let sub_idx = dxgi_buf.GetSubresourceIndex().unwrap_or(0);
                    if let Some((sw, sh)) = d3d.upload_dxva_nv12(
                        &tex,
                        sub_idx,
                        self.active_width,
                        self.active_height,
                        res_cap,
                    ) {
                        d3d.render_nv12_frame(sw, sh, fit, grade);
                    }
                }
            }
        }
    }

    pub fn set_muted(&mut self, _mute: bool) {
        // Video-only stream selection guarantees zero audio decoder RAM/CPU.
    }

    pub fn set_speed(&mut self, speed: f32) {
        self.speed = speed.clamp(0.25, 8.0);
        self.src_frame_accum = 0.0;
        self.accum_sec = 0.0;
    }

    pub fn pause(&mut self) {
        self.paused = true;
    }

    pub fn play(&mut self) {
        if self.paused {
            self.paused = false;
            self.last_frame_time = std::time::Instant::now();
            self.accum_sec = 0.0;
            self.src_frame_accum = 0.0;
        }
    }

    fn budgeted_src_fps(&self) -> f32 {
        let px = (self.active_width.max(1) as f32) * (self.active_height.max(1) as f32);
        let max_decode_fps = (MAX_DECODE_PX_PER_SEC / px).clamp(15.0, 240.0);
        (self.source_fps * self.speed).min(max_decode_fps).clamp(1.0, 240.0)
    }

    pub fn render_interval_ms(&self, max_fps: u32) -> u32 {
        let target_fps = self
            .budgeted_src_fps()
            .min(max_fps.max(1) as f32)
            .clamp(4.0, 120.0);
        ((1000.0 / target_fps).floor() as u32).clamp(8, 250)
    }

    /// Reads and presents/uploads the next DXVA NV12 frame according to `max_fps` & `speed`.
    /// Uses fractional source-frame accumulation with a resolution-aware pixel decode budget
    /// so even 4K at `8x` never saturates the hardware decoder or bloats DXVA surface pools.
    pub fn step_frame(
        &mut self,
        d3d: &mut D3dWallpaperRenderer,
        max_fps: u32,
        res_cap: VideoResolutionCap,
        fit: FitMode,
        grade: ColorGradeParams,
    ) -> VideoStepResult {
        self.looped_this_tick = false;
        if self.paused {
            return VideoStepResult::Skipped;
        }

        let now = std::time::Instant::now();
        let dt = now.duration_since(self.last_frame_time).as_secs_f32().min(0.25);
        self.last_frame_time = now;

        let pixels_per_frame = (self.active_width.max(1) as u64) * (self.active_height.max(1) as u64);
        let effective_src_fps = self.budgeted_src_fps();
        let present_fps = effective_src_fps.min(max_fps.max(1) as f32).clamp(1.0, 120.0);
        let frame_interval = 1.0 / present_fps;

        let mut frames_to_advance: u32 = 1;
        if self.has_first_frame {
            self.accum_sec += dt;
            self.src_frame_accum += dt * effective_src_fps;
            if self.accum_sec < frame_interval || self.src_frame_accum < 1.0 {
                return VideoStepResult::Skipped;
            }
            let max_advance = if pixels_per_frame > 2_500_000 { 2 } else { 6 };
            frames_to_advance = (self.src_frame_accum.floor() as u32).clamp(1, max_advance);
            self.src_frame_accum = (self.src_frame_accum - frames_to_advance as f32).clamp(0.0, 1.0);
            self.accum_sec = (self.accum_sec - frame_interval).clamp(0.0, frame_interval * 0.5);
        }

        unsafe {
            let mut latest_sample = None;
            let mut decoded_count = 0u32;
            let max_reads = frames_to_advance + 2;

            for _ in 0..max_reads {
                let mut flags = 0u32;
                let mut ts_100ns = 0i64;
                let mut sample = None;
                let hr = self.reader.ReadSample(
                    MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32,
                    0,
                    None,
                    Some(&mut flags),
                    Some(&mut ts_100ns),
                    Some(&mut sample),
                );
                if hr.is_err() {
                    break;
                }

                if (flags & MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32) != 0 {
                    let (w, h, fps) = query_media_metrics(&self.reader);
                    if w > 0 && h > 0 {
                        self.active_width = w;
                        self.active_height = h;
                    }
                    if fps > 0.5 {
                        self.source_fps = fps;
                    }
                }

                if (flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32) != 0 {
                    // Release held DXVA surface and flush MF pool before rewinding so rapid
                    // looping at high speed never allocates duplicate 4K buffer pools.
                    latest_sample = None;
                    let _ = self.reader.Flush(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32);
                    let zero = PROPVARIANT::from(0i64);
                    let _ = self.reader.SetCurrentPosition(&GUID::zeroed(), &zero);
                    self.last_pos_100ns = 0;
                    self.looped_this_tick = true;
                    self.loop_count = self.loop_count.wrapping_add(1);
                    continue;
                }

                if let Some(s) = sample {
                    if ts_100ns > 0 {
                        self.last_pos_100ns = ts_100ns;
                    }
                    decoded_count += 1;
                    if decoded_count >= frames_to_advance {
                        latest_sample = Some(s);
                        break;
                    }
                    // Drop intermediate skipped frame immediately so its DXVA surface returns
                    // to the decoder pool before the next ReadSample call.
                    drop(s);
                }
            }

            let Some(sample) = latest_sample else {
                return VideoStepResult::Skipped;
            };

            let Ok(buf) = sample.GetBufferByIndex(0) else {
                return VideoStepResult::Skipped;
            };

            // Fastest path: Zero-Copy DirectComposition Hardware DecodeSwapChain (MPO Overlay)!
            // Zero VideoProcessorBlt, zero 3D pixel shader, zero extra VRAM copy!
            if let Ok(dxgi_buf) = buf.cast::<IMFDXGIBuffer>() {
                let mut raw_tex: *mut core::ffi::c_void = std::ptr::null_mut();
                if dxgi_buf
                    .GetResource(&ID3D11Texture2D::IID, &mut raw_tex)
                    .is_ok()
                    && !raw_tex.is_null()
                {
                    let tex = ID3D11Texture2D::from_raw(raw_tex);
                    let sub_idx = dxgi_buf.GetSubresourceIndex().unwrap_or(0);
                    if grade.is_neutral()
                        && d3d.try_present_decode_swapchain(
                            &tex,
                            sub_idx,
                            self.active_width,
                            self.active_height,
                            fit,
                        )
                    {
                        self.scaled_width = self.active_width;
                        self.scaled_height = self.active_height;
                        self.has_first_frame = true;
                        self.is_hardware = true;
                        return VideoStepResult::PresentedDirect;
                    }

                    if let Some((sw, sh)) = d3d.upload_dxva_nv12(
                        &tex,
                        sub_idx,
                        self.active_width,
                        self.active_height,
                        res_cap,
                    ) {
                        self.scaled_width = sw;
                        self.scaled_height = sh;
                        self.has_first_frame = true;
                        self.is_hardware = true;
                        return VideoStepResult::UploadedForShader;
                    }
                }
            }

            // Fallback path: CPU NV12/P010 buffer upload via dynamic R8/R8G8 planes
            if let Ok(contig) = sample.ConvertToContiguousBuffer() {
                let total_len = contig.GetCurrentLength().unwrap_or(0) as usize;
                let mut uploaded = None;
                if let Ok(buf2d) = contig.cast::<IMF2DBuffer>() {
                    let mut ptr = std::ptr::null_mut();
                    let mut pitch = 0i32;
                    if buf2d.Lock2D(&mut ptr, &mut pitch).is_ok() && !ptr.is_null() && pitch > 0 {
                        let min_len = (pitch as usize) * (self.active_height as usize) * 3 / 2;
                        let len = total_len.max(min_len);
                        let slice = std::slice::from_raw_parts(ptr, len);
                        uploaded = d3d.upload_cpu_yuv(
                            slice,
                            self.active_width,
                            self.active_height,
                            pitch as u32,
                            self.is_p010,
                            res_cap,
                        );
                        let _ = buf2d.Unlock2D();
                    }
                } else {
                    let mut ptr = std::ptr::null_mut();
                    let mut cur_len = 0u32;
                    if contig.Lock(&mut ptr, None, Some(&mut cur_len)).is_ok() && !ptr.is_null() {
                        let pitch = self.active_width * if self.is_p010 { 2 } else { 1 };
                        let slice = std::slice::from_raw_parts(ptr, cur_len as usize);
                        uploaded = d3d.upload_cpu_yuv(
                            slice,
                            self.active_width,
                            self.active_height,
                            pitch,
                            self.is_p010,
                            res_cap,
                        );
                        let _ = contig.Unlock();
                    }
                }
                if let Some((sw, sh)) = uploaded {
                    self.scaled_width = sw;
                    self.scaled_height = sh;
                    self.has_first_frame = true;
                    self.is_hardware = false;
                    return VideoStepResult::UploadedForShader;
                }
            }
        }
        VideoStepResult::Skipped
    }
}

impl Drop for VideoWallpaperPlayer {
    fn drop(&mut self) {
        unsafe {
            let _ = self.reader.Flush(MF_SOURCE_READER_ALL_STREAMS.0 as u32);
            let _ = MFShutdown();
        }
    }
}

unsafe fn query_media_metrics(reader: &IMFSourceReader) -> (u32, u32, f32) {
    let mut w = 1920u32;
    let mut h = 1080u32;
    let mut fps = 30.0f32;
    if let Ok(mt) = reader.GetCurrentMediaType(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32) {
        if let Ok(packed) = mt.GetUINT64(&MF_MT_FRAME_SIZE) {
            let mw = (packed >> 32) as u32;
            let mh = (packed & 0xFFFF_FFFF) as u32;
            if mw > 0 && mh > 0 {
                w = mw;
                h = mh;
            }
        }
        if let Ok(packed) = mt.GetUINT64(&MF_MT_FRAME_RATE) {
            let num = (packed >> 32) as u32;
            let den = (packed & 0xFFFF_FFFF) as u32;
            if num > 0 && den > 0 {
                let f = num as f32 / den as f32;
                if (1.0..=120.0).contains(&f) {
                    fps = f;
                }
            }
        }
    }
    (w, h, fps)
}
