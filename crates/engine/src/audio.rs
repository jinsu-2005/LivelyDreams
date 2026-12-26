use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use windows::core::{GUID, PCWSTR, PROPVARIANT};
use windows::Win32::Media::Audio::{
    eConsole, eRender, IAudioClient, IAudioRenderClient, IMMDeviceEnumerator, MMDeviceEnumerator,
    AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
    AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, WAVEFORMATEX,
};
use windows::Win32::Media::MediaFoundation::{
    IMFMediaType, IMFSourceReader, MFAudioFormat_Float, MFCreateAttributes, MFCreateMediaType,
    MFCreateSourceReaderFromURL, MFMediaType_Audio, MFShutdown, MFStartup, MFSTARTUP_NOSOCKET,
    MF_MT_AUDIO_AVG_BYTES_PER_SECOND, MF_MT_AUDIO_BITS_PER_SAMPLE, MF_MT_AUDIO_BLOCK_ALIGNMENT,
    MF_MT_AUDIO_NUM_CHANNELS, MF_MT_AUDIO_SAMPLES_PER_SECOND, MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE,
    MF_SOURCE_READERF_ENDOFSTREAM, MF_SOURCE_READER_ALL_STREAMS,
    MF_SOURCE_READER_FIRST_AUDIO_STREAM, MF_VERSION,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
    COINIT_MULTITHREADED,
};

/// On-demand, zero-overhead video audio player (Media Foundation PCM Float32 -> WASAPI shared mode).
///
/// Only instantiated when `effective_volume > 0 && !paused`. When muted or paused, this struct is
/// dropped (`None`), terminating the audio thread and releasing all WASAPI/MF buffers so audio
/// consumes **0 threads and 0 MB RAM**.
pub struct VideoAudioPlayer {
    pub path: PathBuf,
    stop: Arc<AtomicBool>,
    volume_bits: Arc<AtomicU32>,
    speed_bits: Arc<AtomicU32>,
    pending_seek_100ns: Arc<AtomicI64>,
    thread: Option<JoinHandle<()>>,
}

impl VideoAudioPlayer {
    pub fn try_start(path: &Path, volume: f32, speed: f32, start_pos_100ns: i64) -> Option<Self> {
        let clamped_vol = volume.clamp(0.0, 1.0);
        if clamped_vol <= 0.001 || !path.is_file() {
            return None;
        }
        let clamped_speed = speed.clamp(0.25, 2.5);
        let stop = Arc::new(AtomicBool::new(false));
        let volume_bits = Arc::new(AtomicU32::new(clamped_vol.to_bits()));
        let speed_bits = Arc::new(AtomicU32::new(clamped_speed.to_bits()));
        let pending_seek_100ns = Arc::new(AtomicI64::new(-1));

        let path_buf = path.to_path_buf();
        let t_path = path_buf.clone();
        let t_stop = stop.clone();
        let t_vol = volume_bits.clone();
        let t_speed = speed_bits.clone();
        let t_seek = pending_seek_100ns.clone();

        let thread = std::thread::Builder::new()
            .name("ld-video-audio".into())
            .stack_size(192 * 1024)
            .spawn(move || {
                audio_worker_loop(t_path, start_pos_100ns, t_stop, t_vol, t_speed, t_seek);
            })
            .ok()?;

        Some(Self {
            path: path_buf,
            stop,
            volume_bits,
            speed_bits,
            pending_seek_100ns,
            thread: Some(thread),
        })
    }

    pub fn set_volume(&self, volume: f32) {
        self.volume_bits
            .store(volume.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
    }

    pub fn set_speed(&self, speed: f32) {
        self.speed_bits
            .store(speed.clamp(0.25, 2.5).to_bits(), Ordering::Relaxed);
    }

    pub fn seek_100ns(&self, pos_100ns: i64) {
        self.pending_seek_100ns
            .store(pos_100ns.max(0), Ordering::Release);
    }
}

impl Drop for VideoAudioPlayer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

fn audio_worker_loop(
    path: PathBuf,
    start_pos_100ns: i64,
    stop: Arc<AtomicBool>,
    volume_bits: Arc<AtomicU32>,
    speed_bits: Arc<AtomicU32>,
    pending_seek_100ns: Arc<AtomicI64>,
) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        if MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET).is_err() {
            CoUninitialize();
            return;
        }

        let clean_path = path.display().to_string();
        let wide: Vec<u16> = clean_path
            .strip_prefix(r"\\?\")
            .unwrap_or(&clean_path)
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();

        let _ = run_audio_session(
            &wide,
            start_pos_100ns,
            &stop,
            &volume_bits,
            &speed_bits,
            &pending_seek_100ns,
        );

        let _ = MFShutdown();
        CoUninitialize();
    }
}

unsafe fn run_audio_session(
    path_wide: &[u16],
    start_pos_100ns: i64,
    stop: &AtomicBool,
    volume_bits: &AtomicU32,
    speed_bits: &AtomicU32,
    pending_seek_100ns: &AtomicI64,
) -> Result<(), ()> {
    let mut attrs = None;
    MFCreateAttributes(&mut attrs, 2).map_err(|_| ())?;
    let attrs = attrs.ok_or(())?;

    let reader: IMFSourceReader =
        MFCreateSourceReaderFromURL(PCWSTR(path_wide.as_ptr()), &attrs).map_err(|_| ())?;

    let _ = reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false);
    if reader
        .SetStreamSelection(MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32, true)
        .is_err()
    {
        // Video has no audio track — exit quietly with 0 overhead.
        return Ok(());
    }

    // Open default WASAPI shared-mode render endpoint.
    let enumerator: IMMDeviceEnumerator =
        CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).map_err(|_| ())?;
    let device = enumerator
        .GetDefaultAudioEndpoint(eRender, eConsole)
        .map_err(|_| ())?;
    let audio_client: IAudioClient = device.Activate(CLSCTX_ALL, None).map_err(|_| ())?;
    let mix_ptr: *mut WAVEFORMATEX = audio_client.GetMixFormat().map_err(|_| ())?;
    if mix_ptr.is_null() {
        return Err(());
    }

    let sample_rate = (*mix_ptr).nSamplesPerSec.max(44_100);
    let channels = ((*mix_ptr).nChannels as usize).clamp(1, 2) as u16;
    CoTaskMemFree(Some(mix_ptr as *const _));

    // Request IEEE Float32 stereo/mono matching the WASAPI endpoint sample rate.
    let block_align = channels * 4;
    let avg_bytes = sample_rate * block_align as u32;
    let out_mt: IMFMediaType = MFCreateMediaType().map_err(|_| ())?;
    let _ = out_mt.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio);
    let _ = out_mt.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_Float);
    let _ = out_mt.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, channels as u32);
    let _ = out_mt.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, sample_rate);
    let _ = out_mt.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 32);
    let _ = out_mt.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, block_align as u32);
    let _ = out_mt.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, avg_bytes);
    reader
        .SetCurrentMediaType(MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32, None, &out_mt)
        .map_err(|_| ())?;

    // WAVE_FORMAT_IEEE_FLOAT = 3
    let wfx = WAVEFORMATEX {
        wFormatTag: 3,
        nChannels: channels,
        nSamplesPerSec: sample_rate,
        nAvgBytesPerSec: avg_bytes,
        nBlockAlign: block_align,
        wBitsPerSample: 32,
        cbSize: 0,
    };

    let hns_buffer_duration: i64 = 1_200_000; // 120 ms shared-mode ring buffer
    audio_client
        .Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
            hns_buffer_duration,
            0,
            &wfx,
            None,
        )
        .map_err(|_| ())?;

    let buffer_frames = audio_client.GetBufferSize().map_err(|_| ())?;
    let render_client: IAudioRenderClient = audio_client.GetService().map_err(|_| ())?;

    if start_pos_100ns > 0 {
        let pv = PROPVARIANT::from(start_pos_100ns);
        let _ = reader.SetCurrentPosition(&GUID::zeroed(), &pv);
    }

    audio_client.Start().map_err(|_| ())?;

    let ch = channels as usize;
    let mut pcm_queue: Vec<f32> = Vec::with_capacity(sample_rate as usize * ch / 2);
    let mut read_cursor: f64 = 0.0;

    while !stop.load(Ordering::Relaxed) {
        let seek_req = pending_seek_100ns.swap(-1, Ordering::AcqRel);
        if seek_req >= 0 {
            pcm_queue.clear();
            read_cursor = 0.0;
            let _ = reader.Flush(MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32);
            let pv = PROPVARIANT::from(seek_req);
            let _ = reader.SetCurrentPosition(&GUID::zeroed(), &pv);
        }

        // Keep at least ~80 ms of decoded float32 PCM queued so speed resampling never starves.
        let min_queued_frames = (sample_rate as usize) / 12;
        while (pcm_queue.len() / ch) < min_queued_frames && !stop.load(Ordering::Relaxed) {
            let mut flags = 0u32;
            let mut sample = None;
            if reader
                .ReadSample(
                    MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32,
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
                let zero = PROPVARIANT::from(0i64);
                let _ = reader.SetCurrentPosition(&GUID::zeroed(), &zero);
                continue;
            }
            if let Some(s) = sample {
                if let Ok(contig) = s.ConvertToContiguousBuffer() {
                    let mut ptr = std::ptr::null_mut();
                    let mut len = 0u32;
                    if contig.Lock(&mut ptr, None, Some(&mut len)).is_ok() && !ptr.is_null() {
                        let byte_len = len as usize;
                        let f32_len = byte_len / 4;
                        let slice = std::slice::from_raw_parts(ptr as *const f32, f32_len);
                        pcm_queue.extend_from_slice(slice);
                        let _ = contig.Unlock();
                    }
                }
            }
        }

        let padding = audio_client.GetCurrentPadding().unwrap_or(0);
        let avail_frames = buffer_frames.saturating_sub(padding) as usize;
        if avail_frames == 0 || (pcm_queue.len() / ch) < 4 {
            std::thread::sleep(std::time::Duration::from_millis(10));
            continue;
        }

        let vol = f32::from_bits(volume_bits.load(Ordering::Relaxed)).clamp(0.0, 1.0);
        let speed = f32::from_bits(speed_bits.load(Ordering::Relaxed)).clamp(0.25, 2.5) as f64;
        let queued_frames = pcm_queue.len() / ch;
        let max_out = (((queued_frames as f64 - 2.0 - read_cursor) / speed).floor() as isize)
            .max(0) as usize;
        let frames_to_write = avail_frames.min(max_out);
        if frames_to_write == 0 {
            std::thread::sleep(std::time::Duration::from_millis(8));
            continue;
        }

        if let Ok(dst_ptr) = render_client.GetBuffer(frames_to_write as u32) {
            let dst = std::slice::from_raw_parts_mut(dst_ptr as *mut f32, frames_to_write * ch);
            for f in 0..frames_to_write {
                let idx0 = read_cursor.floor() as usize;
                let frac = (read_cursor - idx0 as f64) as f32;
                let idx1 = (idx0 + 1).min(queued_frames - 1);
                for c in 0..ch {
                    let s0 = pcm_queue[idx0 * ch + c];
                    let s1 = pcm_queue[idx1 * ch + c];
                    dst[f * ch + c] = (s0 + (s1 - s0) * frac) * vol;
                }
                read_cursor += speed;
            }
            let _ = render_client.ReleaseBuffer(frames_to_write as u32, 0);

            let consumed_frames = (read_cursor.floor() as usize).min(queued_frames);
            if consumed_frames > 0 {
                let drain_samples = consumed_frames * ch;
                pcm_queue.drain(0..drain_samples);
                read_cursor -= consumed_frames as f64;
            }
        } else {
            std::thread::sleep(std::time::Duration::from_millis(8));
        }
    }

    let _ = audio_client.Stop();
    let _ = reader.Flush(MF_SOURCE_READER_ALL_STREAMS.0 as u32);
    Ok(())
}
