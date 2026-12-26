//! Native Win32 `ReadDirectoryChangesW` library watcher + `SHOpenFolderAndSelectItems` Explorer reveal.
//! Zero polling, zero third-party watcher crates, 0% CPU while idle.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, WAIT_OBJECT_0};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, ReadDirectoryChangesW, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OVERLAPPED,
    FILE_LIST_DIRECTORY, FILE_NOTIFY_CHANGE_DIR_NAME, FILE_NOTIFY_CHANGE_FILE_NAME,
    FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    OPEN_EXISTING,
};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Threading::{CreateEventW, SetEvent, WaitForMultipleObjects, INFINITE};
use windows::Win32::UI::Shell::{ILCreateFromPathW, ILFree, SHOpenFolderAndSelectItems, ShellExecuteW};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

/// Opens Windows File Explorer directly at the wallpaper's real canonical location,
/// highlighting the exact file via `SHOpenFolderAndSelectItems` (never falling back to Documents!).
pub fn open_and_select_in_explorer(path: &Path) {
    let target = if path.exists() {
        fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
    } else if let Some(parent) = path.parent() {
        if parent.exists() {
            fs::canonicalize(parent).unwrap_or_else(|_| parent.to_path_buf())
        } else {
            return;
        }
    } else {
        return;
    };

    let raw_s = target.display().to_string();
    let clean = raw_s
        .strip_prefix(r"\\?\")
        .unwrap_or(&raw_s)
        .replace('/', "\\");
    let wide: Vec<u16> = clean.encode_utf16().chain(std::iter::once(0)).collect();

    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        if target.is_dir() {
            let _ = ShellExecuteW(
                HWND::default(),
                w!("open"),
                PCWSTR(wide.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                SW_SHOWNORMAL,
            );
            return;
        }

        let pidl = ILCreateFromPathW(PCWSTR(wide.as_ptr()));
        if !pidl.is_null() {
            let res = SHOpenFolderAndSelectItems(pidl, None, 0);
            ILFree(Some(pidl));
            if res.is_ok() {
                return;
            }
        }

        // Safe fallback: open parent directory directly (still exact library path, never Documents!)
        if let Some(parent) = Path::new(&clean).parent() {
            let pw: Vec<u16> = parent
                .display()
                .to_string()
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            let _ = ShellExecuteW(
                HWND::default(),
                w!("open"),
                PCWSTR(pw.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                SW_SHOWNORMAL,
            );
        }
    }
}

/// Event-driven Win32 directory watcher using `ReadDirectoryChangesW` with debounced callback.
/// Dropping or calling `stop()` signals the stop event immediately with zero leaked handles.
pub struct LibraryWatcher {
    stop_flag: Arc<AtomicBool>,
    stop_events: Vec<usize>,
}

impl LibraryWatcher {
    pub fn start(dirs: Vec<PathBuf>, on_change: Arc<dyn Fn() + Send + Sync>) -> Self {
        let stop_flag = Arc::new(AtomicBool::new(false));
        let mut stop_events = Vec::new();

        for dir in dirs {
            if !dir.is_dir() {
                continue;
            }
            let stop_evt = unsafe {
                match CreateEventW(None, true, false, PCWSTR::null()) {
                    Ok(h) if !h.is_invalid() => h,
                    _ => continue,
                }
            };
            let stop_evt_raw = stop_evt.0 as usize;
            stop_events.push(stop_evt_raw);

            let flag = stop_flag.clone();
            let cb = on_change.clone();
            let _ = std::thread::Builder::new()
                .name("lib-watcher".into())
                .stack_size(256 * 1024)
                .spawn(move || {
                    watch_single_dir(dir, HANDLE(stop_evt_raw as *mut _), flag, cb);
                    unsafe {
                        let _ = CloseHandle(HANDLE(stop_evt_raw as *mut _));
                    }
                });
        }

        Self {
            stop_flag,
            stop_events,
        }
    }

    pub fn stop(&mut self) {
        self.stop_flag.store(true, Ordering::SeqCst);
        for raw in self.stop_events.drain(..) {
            unsafe {
                let _ = SetEvent(HANDLE(raw as *mut _));
            }
        }
    }
}

impl Drop for LibraryWatcher {
    fn drop(&mut self) {
        self.stop();
    }
}

fn watch_single_dir(
    dir: PathBuf,
    stop_evt: HANDLE,
    stop_flag: Arc<AtomicBool>,
    on_change: Arc<dyn Fn() + Send + Sync>,
) {
    let raw_s = dir.display().to_string();
    let clean = raw_s.strip_prefix(r"\\?\").unwrap_or(&raw_s);
    let wide: Vec<u16> = clean.encode_utf16().chain(std::iter::once(0)).collect();

    unsafe {
        let Ok(hdir) = CreateFileW(
            PCWSTR(wide.as_ptr()),
            FILE_LIST_DIRECTORY.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED,
            HANDLE::default(),
        ) else {
            return;
        };
        if hdir.is_invalid() {
            return;
        }

        let Ok(io_evt) = CreateEventW(None, true, false, PCWSTR::null()) else {
            let _ = CloseHandle(hdir);
            return;
        };

        let mut buf = vec![0u8; 16 * 1024];
        let mut last_fire = Instant::now() - Duration::from_secs(5);
        let filter = FILE_NOTIFY_CHANGE_FILE_NAME
            | FILE_NOTIFY_CHANGE_DIR_NAME
            | FILE_NOTIFY_CHANGE_LAST_WRITE;

        while !stop_flag.load(Ordering::Relaxed) {
            let mut ov = OVERLAPPED {
                hEvent: io_evt,
                ..Default::default()
            };
            let ok = ReadDirectoryChangesW(
                hdir,
                buf.as_mut_ptr() as *mut _,
                buf.len() as u32,
                true,
                filter,
                None,
                Some(&mut ov),
                None,
            );
            if ok.is_err() {
                break;
            }

            let handles = [io_evt, stop_evt];
            let wait = WaitForMultipleObjects(&handles, false, INFINITE);
            if wait == WAIT_OBJECT_0 {
                let mut bytes = 0u32;
                let _ = GetOverlappedResult(hdir, &ov, &mut bytes, false);
                if stop_flag.load(Ordering::Relaxed) {
                    break;
                }
                if bytes > 0 && has_relevant_change(&buf[..(bytes as usize).min(buf.len())]) && last_fire.elapsed() >= Duration::from_millis(650) {
                    // Brief settle wait so Explorer finishes writing newly copied files
                    std::thread::sleep(Duration::from_millis(350));
                    if !stop_flag.load(Ordering::Relaxed) {
                        last_fire = Instant::now();
                        on_change();
                    }
                }
            } else {
                let _ = CancelIoEx(hdir, Some(&ov));
                break;
            }
        }

        let _ = CloseHandle(io_evt);
        let _ = CloseHandle(hdir);
    }
}

/// Filters out internal noisy writes (`settings.json`, staging dirs, write probes)
/// so dragging Customize sliders never triggers a full library rescan loop!
fn has_relevant_change(bytes: &[u8]) -> bool {
    let mut offset = 0usize;
    while offset + 12 <= bytes.len() {
        let next_off = u32::from_le_bytes([
            bytes[offset],
            bytes[offset + 1],
            bytes[offset + 2],
            bytes[offset + 3],
        ]) as usize;
        let name_len = u32::from_le_bytes([
            bytes[offset + 8],
            bytes[offset + 9],
            bytes[offset + 10],
            bytes[offset + 11],
        ]) as usize;
        let name_start = offset + 12;
        let name_end = (name_start + name_len).min(bytes.len());
        if name_end > name_start {
            let u16s: Vec<u16> = bytes[name_start..name_end]
                .chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect();
            let name = String::from_utf16_lossy(&u16s).to_ascii_lowercase();
            let noisy = name.ends_with("settings.json")
                || name.contains(".import-staging-")
                || name.ends_with(".ld_write_probe")
                || name.ends_with(".tmp")
                || name.ends_with(".part");
            if !noisy {
                return true;
            }
        }
        if next_off == 0 {
            break;
        }
        offset = offset.saturating_add(next_off);
    }
    false
}
