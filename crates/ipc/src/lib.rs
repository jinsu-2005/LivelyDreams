use serde::{Deserialize, Serialize};
use studio_core::{
    AppConfig, PerformanceProfile, TelemetrySnapshot, WallpaperCustomSettings, WallpaperEntry,
    IPC_PIPE_NAME,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum EngineCommand {
    Ping,
    GetTelemetry,
    GetConfig,
    ApplyFullConfig(AppConfig),
    SetPaused(bool),
    SetGlobalFps(u32),
    SetProfile(PerformanceProfile),
    ApplyWallpaper {
        monitor_index: u32,
        wallpaper_id: String,
    },
    StopWallpaper {
        monitor_index: u32,
    },
    UpdateWallpaperSettings {
        wallpaper_id: String,
        settings: WallpaperCustomSettings,
    },
    TriggerLivelyButton {
        wallpaper_id: String,
        key: String,
    },
    DeleteWallpaper(String),
    ImportWallpaper(WallpaperEntry),
    ApplyLayout(String),
    NextPlaylistWallpaper,
    RescanLibrary,
    TrimMemory,
    Shutdown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum EngineResponse {
    Pong { version: String },
    Ok,
    Telemetry(TelemetrySnapshot),
    Config(AppConfig),
    Error(String),
}

pub const MAX_FRAME_BYTES: usize = 512 * 1024;

pub fn encode_frame<T: Serialize>(msg: &T) -> Result<Vec<u8>, String> {
    let payload = postcard::to_stdvec(msg).map_err(|e| e.to_string())?;
    if payload.len() > MAX_FRAME_BYTES {
        return Err("IPC message exceeds maximum frame size".into());
    }
    let mut out = Vec::with_capacity(4 + payload.len());
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(&payload);
    Ok(out)
}

pub fn decode_payload<T: for<'de> Deserialize<'de>>(bytes: &[u8]) -> Result<T, String> {
    postcard::from_bytes(bytes).map_err(|e| e.to_string())
}

#[cfg(windows)]
pub mod pipe {
    use super::*;
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{
        CloseHandle, GetLastError, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, GENERIC_READ,
        GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE,
    };
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, FlushFileBuffers, ReadFile, WriteFile, FILE_FLAGS_AND_ATTRIBUTES,
        FILE_SHARE_NONE, OPEN_EXISTING, PIPE_ACCESS_DUPLEX,
    };
    use windows::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, WaitNamedPipeW,
        PIPE_READMODE_BYTE, PIPE_TYPE_BYTE, PIPE_WAIT,
    };

    fn to_wide(s: &str) -> Vec<u16> {
        OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
    }

    fn write_exact(handle: HANDLE, mut data: &[u8]) -> Result<(), String> {
        while !data.is_empty() {
            let mut written = 0u32;
            unsafe {
                WriteFile(handle, Some(data), Some(&mut written), None)
                    .map_err(|e| format!("WriteFile failed: {e}"))?;
            }
            if written == 0 {
                return Err("WriteFile wrote 0 bytes".into());
            }
            data = &data[written as usize..];
        }
        Ok(())
    }

    fn read_exact(handle: HANDLE, mut buf: &mut [u8]) -> Result<(), String> {
        while !buf.is_empty() {
            let mut read = 0u32;
            unsafe {
                ReadFile(handle, Some(buf), Some(&mut read), None)
                    .map_err(|e| format!("ReadFile failed: {e}"))?;
            }
            if read == 0 {
                return Err("Pipe closed".into());
            }
            buf = &mut buf[read as usize..];
        }
        Ok(())
    }

    fn read_frame<T: for<'de> Deserialize<'de>>(handle: HANDLE) -> Result<T, String> {
        let mut len_buf = [0u8; 4];
        read_exact(handle, &mut len_buf)?;
        let len = u32::from_le_bytes(len_buf) as usize;
        if len == 0 || len > MAX_FRAME_BYTES {
            return Err(format!("Invalid IPC frame length: {len}"));
        }
        let mut payload = vec![0u8; len];
        read_exact(handle, &mut payload)?;
        decode_payload(&payload)
    }

    /// Synchronous low-latency client call from Studio (or CLI) to Background Engine.
    pub fn send_command(cmd: &EngineCommand) -> Result<EngineResponse, String> {
        let wide = to_wide(IPC_PIPE_NAME);
        let mut handle = INVALID_HANDLE_VALUE;

        for attempt in 0..4 {
            let opened = unsafe {
                CreateFileW(
                    PCWSTR(wide.as_ptr()),
                    GENERIC_READ.0 | GENERIC_WRITE.0,
                    FILE_SHARE_NONE,
                    None,
                    OPEN_EXISTING,
                    FILE_FLAGS_AND_ATTRIBUTES(0),
                    HANDLE::default(),
                )
            };
            match opened {
                Ok(h) => {
                    handle = h;
                    break;
                }
                Err(_) => {
                    let err = unsafe { GetLastError() };
                    if err == ERROR_PIPE_BUSY && attempt < 3 {
                        let _ = unsafe { WaitNamedPipeW(PCWSTR(wide.as_ptr()), 400) };
                        continue;
                    }
                    return Err("Background Engine not reachable on IPC pipe".into());
                }
            }
        }

        if handle == INVALID_HANDLE_VALUE {
            return Err("Failed to connect to Engine IPC pipe".into());
        }

        let res = (|| {
            let frame = encode_frame(cmd)?;
            write_exact(handle, &frame)?;
            let _ = unsafe { FlushFileBuffers(handle) };
            read_frame::<EngineResponse>(handle)
        })();

        let _ = unsafe { CloseHandle(handle) };
        res
    }

    /// Blocking single-instance Named Pipe accept loop for the Background Engine's dedicated tiny IPC listener.
    pub fn serve_forever<F>(mut handler: F)
    where
        F: FnMut(EngineCommand) -> EngineResponse,
    {
        let wide = to_wide(IPC_PIPE_NAME);
        loop {
            let pipe = unsafe {
                CreateNamedPipeW(
                    PCWSTR(wide.as_ptr()),
                    PIPE_ACCESS_DUPLEX,
                    PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                    4,
                    64 * 1024,
                    64 * 1024,
                    0,
                    None,
                )
            };
            if pipe == INVALID_HANDLE_VALUE {
                std::thread::sleep(std::time::Duration::from_millis(250));
                continue;
            }

            let connected = unsafe {
                match ConnectNamedPipe(pipe, None) {
                    Ok(()) => true,
                    Err(_) => GetLastError() == ERROR_PIPE_CONNECTED,
                }
            };

            if connected {
                if let Ok(cmd) = read_frame::<EngineCommand>(pipe) {
                    let is_shutdown = matches!(cmd, EngineCommand::Shutdown);
                    let resp = handler(cmd);
                    if let Ok(frame) = encode_frame(&resp) {
                        let _ = write_exact(pipe, &frame);
                        let _ = unsafe { FlushFileBuffers(pipe) };
                    }
                    let _ = unsafe { DisconnectNamedPipe(pipe) };
                    let _ = unsafe { CloseHandle(pipe) };
                    if is_shutdown {
                        break;
                    }
                    continue;
                }
            }

            let _ = unsafe { DisconnectNamedPipe(pipe) };
            let _ = unsafe { CloseHandle(pipe) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_roundtrip() {
        let cmd = EngineCommand::SetProfile(PerformanceProfile::UltraLightweight);
        let bytes = encode_frame(&cmd).unwrap();
        let len = u32::from_le_bytes(bytes[0..4].try_into().unwrap()) as usize;
        let decoded: EngineCommand = decode_payload(&bytes[4..4 + len]).unwrap();
        assert!(matches!(
            decoded,
            EngineCommand::SetProfile(PerformanceProfile::UltraLightweight)
        ));
    }
}
