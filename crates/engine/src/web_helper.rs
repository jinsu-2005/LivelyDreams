use std::collections::HashSet;
use std::io::Write;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use studio_core::webview_data_dir;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
    SetInformationJobObject, TerminateJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};
use windows::Win32::System::ProcessStatus::{
    GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX,
};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_VM_READ,
};

/// Manages the optional, isolated `LivelyDreamsWebHelper.exe` process.
/// When no HTML/CSS wallpaper is active, no instance exists (0 MB WebView2 RAM).
/// On Windows 11 24H2+/26H2 and Windows 10, `LivelyDreamsWebHelper.exe` attaches its OWN window
/// directly behind `SHELLDLL_DefView` in `Progman` (just like Lively Wallpaper).
pub struct WebHelperManager {
    child: Option<Child>,
    stdin: Option<ChildStdin>,
    job: Option<HANDLE>,
    pub active_id: String,
    pub active_dir: PathBuf,
    pub active_entry: String,
    pub suspended: bool,
    pub last_dim: u8,
    pub last_volume: u8,
    pub last_mouse: bool,
    pub last_disk_cache: bool,
    pub last_fps: u32,
    pub last_speed: f32,
    pub last_audio_reactive: bool,
    pub last_rect: (i32, i32, i32, i32),
    pub last_filter: String,
    pub last_props_json: String,
}

impl WebHelperManager {
    pub fn new() -> Self {
        Self {
            child: None,
            stdin: None,
            job: None,
            active_id: String::new(),
            active_dir: PathBuf::new(),
            active_entry: String::new(),
            suspended: false,
            last_dim: 0,
            last_volume: 0,
            last_mouse: true,
            last_disk_cache: false,
            last_fps: 30,
            last_speed: 1.0,
            last_audio_reactive: true,
            last_rect: (0, 0, 0, 0),
            last_filter: String::new(),
            last_props_json: "{}".into(),
        }
    }

    pub fn is_running(&mut self) -> bool {
        if let Some(child) = &mut self.child {
            match child.try_wait() {
                Ok(None) => return true,
                _ => {
                    self.stop();
                    return false;
                }
            }
        }
        false
    }

    pub fn is_showing_id(&mut self, id: &str) -> bool {
        self.is_running() && self.active_id == id
    }

    pub fn helper_exe_path() -> Option<PathBuf> {
        let exe = std::env::current_exe().ok()?;
        let dir = exe.parent()?;
        for name in ["LivelyDreamsWebHelper.exe", "studio-web-helper.exe"] {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
        None
    }

    #[allow(clippy::too_many_arguments)]
    pub fn start_or_update(
        &mut self,
        id: &str,
        dir: &Path,
        entry: &str,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        dim: u8,
        volume: u8,
        mouse_input: bool,
        disk_cache: bool,
        target_fps: u32,
        speed: f32,
        audio_reactive: bool,
        css_filter: &str,
        props_json: &str,
    ) -> Result<(), String> {
        let fps = target_fps.clamp(10, 60);
        let spd = speed.clamp(0.25, 8.0);
        let rect_tuple = (x, y, width.max(64), height.max(64));
        let same_wp = self.is_running()
            && self.active_id == id
            && self.active_dir == dir
            && self.active_entry == entry
            && self.last_disk_cache == disk_cache;

        if same_wp {
            self.resume();
            if self.last_rect != rect_tuple {
                self.last_rect = rect_tuple;
                self.send_line(&format!("MOVE {x} {y} {} {}", rect_tuple.2, rect_tuple.3));
            }
            if self.last_fps != fps {
                self.set_fps(fps);
            }
            if (self.last_speed - spd).abs() > 0.01 {
                self.set_speed(spd);
            }
            if self.last_audio_reactive != audio_reactive {
                self.set_audio_reactive(audio_reactive);
            }
            if self.last_dim != dim {
                self.set_dim(dim);
            }
            if self.last_volume != volume.min(100) {
                self.set_volume(volume);
            }
            if self.last_mouse != mouse_input {
                self.set_mouse(mouse_input);
            }
            if self.last_filter != css_filter {
                self.set_filter(css_filter);
            }
            if self.last_props_json != props_json {
                self.set_props(props_json);
            }
            return Ok(());
        }

        // Tear down any previous WebView2 helper completely before spawning the new one.
        self.stop();

        let Some(helper_exe) = Self::helper_exe_path() else {
            return Err("LivelyDreamsWebHelper.exe not found next to LivelyDreamsEngine.exe".into());
        };

        let data_dir = webview_data_dir();
        let _ = std::fs::create_dir_all(&data_dir);

        let mut child = Command::new(&helper_exe)
            .arg("--desktop")
            .arg("--dir")
            .arg(dir)
            .arg("--entry")
            .arg(entry)
            .arg("--data-dir")
            .arg(&data_dir)
            .arg("--x")
            .arg(x.to_string())
            .arg("--y")
            .arg(y.to_string())
            .arg("--width")
            .arg(rect_tuple.2.to_string())
            .arg("--height")
            .arg(rect_tuple.3.to_string())
            .arg("--fps")
            .arg(fps.to_string())
            .arg("--speed")
            .arg(format!("{spd:.2}"))
            .arg("--audio-reactive")
            .arg(if audio_reactive { "1" } else { "0" })
            .arg("--dim")
            .arg(dim.min(80).to_string())
            .arg("--mute")
            .arg(if volume == 0 { "1" } else { "0" })
            .arg("--volume")
            .arg(volume.min(100).to_string())
            .arg("--mouse")
            .arg(if mouse_input { "1" } else { "0" })
            .arg("--disk-cache")
            .arg(if disk_cache { "1" } else { "0" })
            .arg("--filter")
            .arg(css_filter)
            .arg("--props-json")
            .arg(props_json)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("Failed to spawn LivelyDreamsWebHelper.exe: {e}"))?;

        let job = unsafe {
            CreateJobObjectW(None, None).ok().and_then(|j| {
                let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
                info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                let ok = SetInformationJobObject(
                    j,
                    JobObjectExtendedLimitInformation,
                    &info as *const _ as *const _,
                    std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                )
                .is_ok();
                if ok {
                    let proc_handle = HANDLE(child.as_raw_handle() as *mut _);
                    let _ = AssignProcessToJobObject(j, proc_handle);
                    Some(j)
                } else {
                    let _ = CloseHandle(j);
                    None
                }
            })
        };

        self.stdin = child.stdin.take();
        self.child = Some(child);
        self.job = job;
        self.active_id = id.into();
        self.active_dir = dir.to_path_buf();
        self.active_entry = entry.into();
        self.suspended = false;
        self.last_dim = dim;
        self.last_volume = volume.min(100);
        self.last_mouse = mouse_input;
        self.last_disk_cache = disk_cache;
        self.last_fps = fps;
        self.last_speed = spd;
        self.last_audio_reactive = audio_reactive;
        self.last_rect = rect_tuple;
        self.last_filter = css_filter.into();
        self.last_props_json = props_json.into();
        Ok(())
    }

    pub fn suspend(&mut self) {
        if self.is_running() && !self.suspended {
            self.send_line("PAUSE");
            self.suspended = true;
        }
    }

    pub fn resume(&mut self) {
        if self.is_running() && self.suspended {
            self.send_line("RESUME");
            self.suspended = false;
        }
    }

    pub fn set_fps(&mut self, fps: u32) {
        if self.is_running() {
            self.last_fps = fps.clamp(10, 60);
            self.send_line(&format!("FPS {}", self.last_fps));
        }
    }

    pub fn set_speed(&mut self, speed: f32) {
        if self.is_running() {
            let s = speed.clamp(0.25, 8.0);
            self.last_speed = s;
            self.send_line(&format!("SPEED {s:.2}"));
        }
    }

    pub fn set_audio_reactive(&mut self, on: bool) {
        if self.is_running() {
            self.last_audio_reactive = on;
            self.send_line(&format!("AUDIO_REACTIVE {}", if on { 1 } else { 0 }));
        }
    }

    pub fn trigger_button(&mut self, key: &str) {
        if self.is_running() {
            let safe = key.replace(['\r', '\n', ' '], "");
            self.send_line(&format!("TRIGGER {safe}"));
        }
    }

    pub fn set_dim(&mut self, dim: u8) {
        if self.is_running() {
            self.last_dim = dim.min(80);
            self.send_line(&format!("DIM {}", self.last_dim));
        }
    }

    pub fn set_volume(&mut self, volume: u8) {
        if self.is_running() {
            let v = volume.min(100);
            self.last_volume = v;
            self.send_line(&format!("VOLUME {v}"));
        }
    }

    pub fn set_mouse(&mut self, on: bool) {
        if self.is_running() {
            self.last_mouse = on;
            self.send_line(&format!("MOUSE {}", if on { 1 } else { 0 }));
        }
    }

    pub fn set_filter(&mut self, css_filter: &str) {
        if self.is_running() {
            self.last_filter = css_filter.into();
            self.send_line(&format!("FILTER {css_filter}"));
        }
    }

    pub fn set_props(&mut self, props_json: &str) {
        if self.is_running() {
            let single_line = props_json.replace(['\r', '\n'], " ");
            self.last_props_json = single_line.clone();
            self.send_line(&format!("PROPS {single_line}"));
        }
    }

    /// Gracefully closes WebView2 (allowing COM/GPU teardown) and kills any lingering child
    /// processes via the Job Object so zero WebView2 processes, textures, or threads ever leak.
    pub fn stop(&mut self) {
        if self.child.is_some() {
            self.send_line("QUIT");
        }
        // Close stdin first so helper's control thread also observes EOF immediately.
        self.stdin = None;
        if let Some(child) = &mut self.child {
            // Give WebView2 up to 160ms to execute ctrl.Close() cleanly before force-terminating the Job.
            for _ in 0..8 {
                if matches!(child.try_wait(), Ok(Some(_))) {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        }
        if let Some(job) = self.job.take() {
            unsafe {
                let _ = TerminateJobObject(job, 0);
                let _ = CloseHandle(job);
            }
        }
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        self.active_id.clear();
        self.active_dir.clear();
        self.active_entry.clear();
        self.last_filter.clear();
        self.last_props_json = "{}".into();
        self.suspended = false;
    }

    /// Collects all PIDs belonging to the WebView2 helper process tree (for PDH GPU & RAM attribution).
    #[allow(dead_code)]
    pub fn get_tree_pids(&mut self) -> Vec<u32> {
        let Some(root_pid) = self.child.as_ref().map(|c| c.id()) else {
            return Vec::new();
        };
        if !self.is_running() {
            return Vec::new();
        }
        collect_pid_tree(root_pid)
    }

    /// Measures total Private Working Set MB across `LivelyDreamsWebHelper.exe` and all its
    /// WebView2 child processes (renderer, GPU, utility). Returns 0.0 when inactive.
    #[allow(dead_code)]
    pub fn measure_tree_ram_mb(&mut self) -> f32 {
        let pids = self.get_tree_pids();
        if pids.is_empty() {
            return 0.0;
        }
        unsafe {
            let mut total_bytes: usize = 0;
            for pid in pids {
                if let Ok(h) = OpenProcess(
                    PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ,
                    false,
                    pid,
                ) {
                    let mut pmc = PROCESS_MEMORY_COUNTERS_EX::default();
                    pmc.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
                    if GetProcessMemoryInfo(h, &mut pmc as *mut _ as *mut _, pmc.cb).is_ok() {
                        total_bytes += pmc.PrivateUsage;
                    }
                    let _ = CloseHandle(h);
                }
            }
            total_bytes as f32 / (1024.0 * 1024.0)
        }
    }

    fn send_line(&mut self, line: &str) {
        if let Some(stdin) = &mut self.stdin {
            let _ = writeln!(stdin, "{line}");
            let _ = stdin.flush();
        }
    }
}

#[allow(dead_code)]
pub fn collect_pid_tree(root_pid: u32) -> Vec<u32> {
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return vec![root_pid];
        };
        let mut procs: Vec<(u32, u32)> = Vec::new();
        let mut pe = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        if Process32FirstW(snap, &mut pe).is_ok() {
            loop {
                procs.push((pe.th32ProcessID, pe.th32ParentProcessID));
                if Process32NextW(snap, &mut pe).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);

        let mut tree = HashSet::new();
        tree.insert(root_pid);
        let mut changed = true;
        while changed {
            changed = false;
            for &(pid, ppid) in &procs {
                if tree.contains(&ppid) && tree.insert(pid) {
                    changed = true;
                }
            }
        }
        tree.into_iter().collect()
    }
}

impl Drop for WebHelperManager {
    fn drop(&mut self) {
        self.stop();
    }
}
