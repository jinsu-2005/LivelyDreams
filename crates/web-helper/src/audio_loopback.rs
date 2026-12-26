//! Zero-overhead on-demand WASAPI Loopback 64-band stereo FFT audio bridge.
//! Spawned inside `LivelyDreamsWebHelper.exe` ONLY when the active wallpaper registers
//! `window.wallpaperRegisterAudioListener` or defines `window.livelyAudioListener`, and
//! torn down immediately on pause, suspend, mute-setting, or wallpaper exit (0 threads / 0% CPU).

use std::f32::consts::PI;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Media::Audio::{
    eConsole, eRender, IAudioCaptureClient, IAudioClient, IMMDeviceEnumerator, MMDeviceEnumerator,
    AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK, WAVEFORMATEX,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
    COINIT_MULTITHREADED,
};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

pub const FFT_SIZE: usize = 512;
const BANDS_PER_CH: usize = 64;
const TOTAL_BANDS: usize = BANDS_PER_CH * 2;
const WAVE_FORMAT_PCM: u16 = 1;
const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;
const WAVE_FORMAT_EXTENSIBLE: u16 = 0xFFFE;

pub struct AudioLoopbackBridge {
    stop_flag: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl AudioLoopbackBridge {
    pub fn start(
        host_hwnd: HWND,
        latest: Arc<Mutex<[f32; TOTAL_BANDS]>>,
        notify_msg: u32,
    ) -> Option<Self> {
        let stop_flag = Arc::new(AtomicBool::new(false));
        let stop_clone = stop_flag.clone();
        let hwnd_raw = host_hwnd.0 as usize;

        let handle = std::thread::Builder::new()
            .name("ld-audio-loopback".into())
            .stack_size(256 * 1024)
            .spawn(move || {
                run_loopback_thread(HWND(hwnd_raw as *mut _), notify_msg, latest, stop_clone);
            })
            .ok()?;

        Some(Self {
            stop_flag,
            join: Some(handle),
        })
    }

    pub fn stop(&mut self) {
        self.stop_flag.store(true, Ordering::SeqCst);
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

impl Drop for AudioLoopbackBridge {
    fn drop(&mut self) {
        self.stop();
    }
}

#[derive(Clone, Copy)]
enum SampleFmt {
    Float32,
    Pcm16,
    Unsupported,
}

unsafe fn detect_sample_fmt(wf: *const WAVEFORMATEX) -> SampleFmt {
    let tag = (*wf).wFormatTag;
    let bits = (*wf).wBitsPerSample;
    if tag == WAVE_FORMAT_IEEE_FLOAT && bits == 32 {
        return SampleFmt::Float32;
    }
    if tag == WAVE_FORMAT_PCM && bits == 16 {
        return SampleFmt::Pcm16;
    }
    if tag == WAVE_FORMAT_EXTENSIBLE && (*wf).cbSize >= 22 {
        // WAVEFORMATEXTENSIBLE::SubFormat sits at byte offset 24 (18 bytes WAVEFORMATEX + 6 bytes Samples/ChannelMask)
        let raw = wf as *const u8;
        let data1 = std::ptr::read_unaligned(raw.add(24) as *const u32);
        if data1 == 3 && bits == 32 {
            return SampleFmt::Float32;
        }
        if data1 == 1 && bits == 16 {
            return SampleFmt::Pcm16;
        }
    }
    SampleFmt::Unsupported
}

fn run_loopback_thread(
    host_hwnd: HWND,
    notify_msg: u32,
    latest: Arc<Mutex<[f32; TOTAL_BANDS]>>,
    stop_flag: Arc<AtomicBool>,
) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let _ = run_loopback_inner(host_hwnd, notify_msg, latest, stop_flag);
        CoUninitialize();
    }
}

unsafe fn run_loopback_inner(
    host_hwnd: HWND,
    notify_msg: u32,
    latest: Arc<Mutex<[f32; TOTAL_BANDS]>>,
    stop_flag: Arc<AtomicBool>,
) -> Result<(), ()> {
    let enumerator: IMMDeviceEnumerator =
        CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).map_err(|_| ())?;
    let device = enumerator
        .GetDefaultAudioEndpoint(eRender, eConsole)
        .map_err(|_| ())?;
    let client: IAudioClient = device.Activate(CLSCTX_ALL, None).map_err(|_| ())?;
    let mix_fmt = client.GetMixFormat().map_err(|_| ())?;

    let channels = (*mix_fmt).nChannels.max(1) as usize;
    let sample_rate = (*mix_fmt).nSamplesPerSec.max(8000) as f32;
    let fmt = detect_sample_fmt(mix_fmt);
    if matches!(fmt, SampleFmt::Unsupported) {
        CoTaskMemFree(Some(mix_fmt as *const _));
        return Err(());
    }

    let init_res = client.Initialize(
        AUDCLNT_SHAREMODE_SHARED,
        AUDCLNT_STREAMFLAGS_LOOPBACK,
        300_000, // 30ms buffer
        0,
        mix_fmt,
        None,
    );
    CoTaskMemFree(Some(mix_fmt as *const _));
    init_res.map_err(|_| ())?;

    let capture: IAudioCaptureClient = client.GetService().map_err(|_| ())?;
    client.Start().map_err(|_| ())?;

    let mut ring_l = [0.0f32; FFT_SIZE];
    let mut ring_r = [0.0f32; FFT_SIZE];
    let mut ring_pos = 0usize;
    let mut prev_bands = [0.0f32; TOTAL_BANDS];
    let mut last_post = Instant::now();
    let mut silent_ticks: u32 = 0;
    let mut sent_zero = true;

    while !stop_flag.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(12));
        if stop_flag.load(Ordering::Relaxed) {
            break;
        }

        while let Ok(pkt_len) = capture.GetNextPacketSize() {
            if pkt_len == 0 {
                break;
            }
            let mut data_ptr: *mut u8 = std::ptr::null_mut();
            let mut frames: u32 = 0;
            let mut flags: u32 = 0;
            if capture
                .GetBuffer(&mut data_ptr, &mut frames, &mut flags, None, None)
                .is_err()
            {
                break;
            }
            let is_silent = (flags & 0x2) != 0; // AUDCLNT_BUFFERFLAGS_SILENT
            if is_silent || data_ptr.is_null() {
                for _ in 0..frames {
                    ring_l[ring_pos] = 0.0;
                    ring_r[ring_pos] = 0.0;
                    ring_pos = (ring_pos + 1) % FFT_SIZE;
                }
            } else {
                match fmt {
                    SampleFmt::Float32 => {
                        let samples = std::slice::from_raw_parts(
                            data_ptr as *const f32,
                            frames as usize * channels,
                        );
                        for frame in samples.chunks_exact(channels) {
                            let l = frame[0];
                            let r = if channels >= 2 { frame[1] } else { l };
                            ring_l[ring_pos] = l;
                            ring_r[ring_pos] = r;
                            ring_pos = (ring_pos + 1) % FFT_SIZE;
                        }
                    }
                    SampleFmt::Pcm16 => {
                        let samples = std::slice::from_raw_parts(
                            data_ptr as *const i16,
                            frames as usize * channels,
                        );
                        for frame in samples.chunks_exact(channels) {
                            let l = frame[0] as f32 / 32768.0;
                            let r = if channels >= 2 {
                                frame[1] as f32 / 32768.0
                            } else {
                                l
                            };
                            ring_l[ring_pos] = l;
                            ring_r[ring_pos] = r;
                            ring_pos = (ring_pos + 1) % FFT_SIZE;
                        }
                    }
                    SampleFmt::Unsupported => {}
                }
            }
            let _ = capture.ReleaseBuffer(frames);
        }

        if last_post.elapsed() >= Duration::from_millis(33) {
            last_post = Instant::now();
            let mut lin_l = [0.0f32; FFT_SIZE];
            let mut lin_r = [0.0f32; FFT_SIZE];
            let mut energy_sq = 0.0f32;
            for i in 0..FFT_SIZE {
                let idx = (ring_pos + i) % FFT_SIZE;
                let sl = ring_l[idx];
                let sr = ring_r[idx];
                lin_l[i] = sl;
                lin_r[i] = sr;
                energy_sq += sl * sl + sr * sr;
            }
            let rms = (energy_sq / (FFT_SIZE as f32 * 2.0)).sqrt();
            if rms < 0.0008 {
                silent_ticks = silent_ticks.saturating_add(1);
                if silent_ticks >= 15 {
                    if !sent_zero {
                        prev_bands = [0.0f32; TOTAL_BANDS];
                        if let Ok(mut guard) = latest.lock() {
                            *guard = prev_bands;
                        }
                        let _ = PostMessageW(host_hwnd, notify_msg, WPARAM(0), LPARAM(0));
                        sent_zero = true;
                    }
                    continue;
                }
            } else {
                silent_ticks = 0;
                sent_zero = false;
            }

            let bands = compute_stereo_64_bands(&lin_l, &lin_r, sample_rate, &mut prev_bands);
            if let Ok(mut guard) = latest.lock() {
                *guard = bands;
            }
            let _ = PostMessageW(host_hwnd, notify_msg, WPARAM(0), LPARAM(0));
        }
    }

    let _ = client.Stop();
    Ok(())
}

/// Pure-Rust in-place radix-2 Cooley-Tukey FFT on `FFT_SIZE` (512) samples.
pub fn fft_512_magnitude(input: &[f32; FFT_SIZE]) -> [f32; FFT_SIZE / 2] {
    let mut re = [0.0f32; FFT_SIZE];
    let mut im = [0.0f32; FFT_SIZE];
    let denom = (FFT_SIZE - 1) as f32;
    for i in 0..FFT_SIZE {
        let hann = 0.5 * (1.0 - (2.0 * PI * i as f32 / denom).cos());
        re[i] = input[i] * hann;
    }

    // Bit-reversal permutation
    let mut j = 0usize;
    for i in 1..FFT_SIZE {
        let mut bit = FFT_SIZE >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            re.swap(i, j);
        }
    }

    // Iterative butterflies
    let mut len = 2usize;
    while len <= FFT_SIZE {
        let half = len / 2;
        let angle = -2.0 * PI / len as f32;
        let wlen_re = angle.cos();
        let wlen_im = angle.sin();
        let mut start = 0usize;
        while start < FFT_SIZE {
            let mut w_re = 1.0f32;
            let mut w_im = 0.0f32;
            for k in 0..half {
                let u_re = re[start + k];
                let u_im = im[start + k];
                let v_re = re[start + k + half] * w_re - im[start + k + half] * w_im;
                let v_im = re[start + k + half] * w_im + im[start + k + half] * w_re;
                re[start + k] = u_re + v_re;
                im[start + k] = u_im + v_im;
                re[start + k + half] = u_re - v_re;
                im[start + k + half] = u_im - v_im;
                let next_re = w_re * wlen_re - w_im * wlen_im;
                w_im = w_re * wlen_im + w_im * wlen_re;
                w_re = next_re;
            }
            start += len;
        }
        len <<= 1;
    }

    let mut mag = [0.0f32; FFT_SIZE / 2];
    let norm = 2.0 / FFT_SIZE as f32;
    for k in 0..(FFT_SIZE / 2) {
        mag[k] = (re[k] * re[k] + im[k] * im[k]).sqrt() * norm;
    }
    mag
}

/// Maps Left & Right 512-point FFT spectra onto Wallpaper Engine / Lively's 128-float format
/// (`0..64` = Left log-spaced bands, `64..128` = Right log-spaced bands) with smooth attack/decay.
pub fn compute_stereo_64_bands(
    left: &[f32; FFT_SIZE],
    right: &[f32; FFT_SIZE],
    sample_rate: f32,
    prev: &mut [f32; TOTAL_BANDS],
) -> [f32; TOTAL_BANDS] {
    let mag_l = fft_512_magnitude(left);
    let mag_r = fft_512_magnitude(right);
    let nyquist = (sample_rate * 0.5).max(8000.0);
    let f_min = 45.0f32;
    let f_max = 15500.0f32.min(nyquist);
    let ratio = (f_max / f_min).max(10.0);
    let bin_hz = nyquist / (FFT_SIZE / 2) as f32;

    for b in 0..BANDS_PER_CH {
        let t0 = b as f32 / BANDS_PER_CH as f32;
        let t1 = (b + 1) as f32 / BANDS_PER_CH as f32;
        let hz0 = f_min * ratio.powf(t0);
        let hz1 = f_min * ratio.powf(t1);
        let b0 = ((hz0 / bin_hz).floor() as usize).clamp(1, FFT_SIZE / 2 - 2);
        let b1 = ((hz1 / bin_hz).ceil() as usize).clamp(b0 + 1, FFT_SIZE / 2 - 1);

        let mut sl = 0.0f32;
        let mut sr = 0.0f32;
        let count = (b1 - b0).max(1) as f32;
        for k in b0..b1 {
            if mag_l[k] > sl {
                sl = mag_l[k];
            }
            if mag_r[k] > sr {
                sr = mag_r[k];
            }
        }
        // Slight high-frequency tilt compensation so trebles stay lively alongside bass
        let tilt = 1.0 + (b as f32 / BANDS_PER_CH as f32) * 1.4;
        let _ = count;
        let raw_l = (sl * 4.2 * tilt).clamp(0.0, 1.0);
        let raw_r = (sr * 4.2 * tilt).clamp(0.0, 1.0);

        let coef_l = if raw_l > prev[b] { 0.68 } else { 0.22 };
        let coef_r = if raw_r > prev[b + BANDS_PER_CH] { 0.68 } else { 0.22 };
        prev[b] += (raw_l - prev[b]) * coef_l;
        prev[b + BANDS_PER_CH] += (raw_r - prev[b + BANDS_PER_CH]) * coef_r;
    }
    *prev
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fft_peaks_at_440hz_and_silence_stays_zero() {
        let sr = 48000.0f32;
        let mut sine = [0.0f32; FFT_SIZE];
        for i in 0..FFT_SIZE {
            sine[i] = (2.0 * PI * 440.0 * i as f32 / sr).sin() * 0.5;
        }
        let mag = fft_512_magnitude(&sine);
        let peak_bin = mag
            .iter()
            .enumerate()
            .skip(1)
            .max_by(|a, b| a.1.partial_cmp(b.1).unwrap())
            .map(|(i, _)| i)
            .unwrap();
        let expected = (440.0 / (sr / FFT_SIZE as f32)).round() as usize;
        assert!((peak_bin as isize - expected as isize).abs() <= 1);

        let zero = [0.0f32; FFT_SIZE];
        let mut prev = [0.0f32; TOTAL_BANDS];
        let out = compute_stereo_64_bands(&zero, &zero, sr, &mut prev);
        assert!(out.iter().all(|&v| v == 0.0));
    }
}
