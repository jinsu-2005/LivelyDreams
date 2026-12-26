use std::collections::{HashSet, VecDeque};
use std::time::Instant;
use studio_core::{ComponentUsage, MonitorSnapshot, TelemetrySnapshot};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, FILETIME};
use windows::Win32::NetworkManagement::IpHelper::{GetIfTable, MIB_IFTABLE};
use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Performance::{
    PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW,
    PdhOpenQueryW, PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE,
};
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX};
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentProcessId, GetProcessTimes, GetSystemTimes,
};

#[repr(C)]
#[derive(Default)]
struct ProcessMemoryCountersEx2 {
    cb: u32,
    page_fault_count: u32,
    peak_working_set_size: usize,
    working_set_size: usize,
    quota_peak_paged_pool_usage: usize,
    quota_paged_pool_usage: usize,
    quota_peak_non_paged_pool_usage: usize,
    quota_non_paged_pool_usage: usize,
    pagefile_usage: usize,
    peak_pagefile_usage: usize,
    private_usage: usize,
    private_working_set_size: usize,
    shared_commit_usage: u64,
}

fn ft_to_u64(ft: FILETIME) -> u64 {
    ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64)
}

/// Real Windows PDH `\GPU Engine(*)\Utilization Percentage` sampler (zero shell calls!).
struct PdhGpuMonitor {
    query: isize,
    counter: isize,
    primed: bool,
    last_collect: Instant,
    cached_proc_gpu: f32,
    cached_sys_gpu: u8,
}

impl PdhGpuMonitor {
    fn new() -> Option<Self> {
        unsafe {
            let mut query = 0isize;
            if PdhOpenQueryW(PCWSTR::null(), 0, &mut query) != 0 {
                return None;
            }
            let mut counter = 0isize;
            let status = PdhAddEnglishCounterW(
                query,
                w!("\\GPU Engine(*)\\Utilization Percentage"),
                0,
                &mut counter,
            );
            if status != 0 {
                let _ = PdhCloseQuery(query);
                return None;
            }
            let _ = PdhCollectQueryData(query);
            Some(Self {
                query,
                counter,
                primed: true,
                last_collect: Instant::now(),
                cached_proc_gpu: 0.0,
                cached_sys_gpu: 0,
            })
        }
    }

    fn sample(&mut self, tracked_pids: &HashSet<u32>) -> (f32, u8) {
        if self.last_collect.elapsed().as_millis() < 700 {
            return (self.cached_proc_gpu, self.cached_sys_gpu);
        }
        self.last_collect = Instant::now();
        unsafe {
            if PdhCollectQueryData(self.query) != 0 {
                return (self.cached_proc_gpu, self.cached_sys_gpu);
            }
            if !self.primed {
                self.primed = true;
                return (0.0, 0);
            }

            let mut buf_size = 0u32;
            let mut item_count = 0u32;
            let _ = PdhGetFormattedCounterArrayW(
                self.counter,
                PDH_FMT_DOUBLE,
                &mut buf_size,
                &mut item_count,
                None,
            );
            if buf_size == 0 || item_count == 0 {
                return (self.cached_proc_gpu, self.cached_sys_gpu);
            }

            let item_sz = std::mem::size_of::<PDH_FMT_COUNTERVALUE_ITEM_W>().max(1);
            let cap = (buf_size as usize + item_sz - 1) / item_sz + 1;
            let mut buf: Vec<PDH_FMT_COUNTERVALUE_ITEM_W> = vec![std::mem::zeroed(); cap];
            let status = PdhGetFormattedCounterArrayW(
                self.counter,
                PDH_FMT_DOUBLE,
                &mut buf_size,
                &mut item_count,
                Some(buf.as_mut_ptr()),
            );
            if status != 0 {
                return (self.cached_proc_gpu, self.cached_sys_gpu);
            }

            let mut proc_engine_max: f64 = 0.0;
            let mut proc_engine_sum: f64 = 0.0;
            let mut sys_3d_sum: f64 = 0.0;
            let mut sys_vd_sum: f64 = 0.0;

            for item in buf.iter().take(item_count as usize) {
                if item.FmtValue.CStatus != 0 || item.szName.is_null() {
                    continue;
                }
                let val = item.FmtValue.Anonymous.doubleValue;
                if !val.is_finite() || val <= 0.001 {
                    continue;
                }
                let name = item.szName.to_string().unwrap_or_default();
                let lower = name.to_ascii_lowercase();

                if lower.contains("engtype_3d") {
                    sys_3d_sum += val;
                } else if lower.contains("engtype_videodecode") {
                    sys_vd_sum += val;
                }

                // Instance format: `pid_12345_luid_..._engtype_3D`
                if let Some(rest) = lower.strip_prefix("pid_") {
                    if let Some(pid_str) = rest.split('_').next() {
                        if let Ok(pid) = pid_str.parse::<u32>() {
                            if tracked_pids.contains(&pid) {
                                // Task Manager displays the highest busy engine per process!
                                if val > proc_engine_max {
                                    proc_engine_max = val;
                                }
                                proc_engine_sum += val;
                            }
                        }
                    }
                }
            }

            // Use Task Manager's convention (max busy GPU engine for the process, falling back smoothly)
            let proc_gpu = proc_engine_max.max(proc_engine_sum * 0.5).clamp(0.0, 100.0) as f32;
            let sys_gpu = sys_3d_sum.max(sys_vd_sum).clamp(0.0, 100.0).round() as u8;
            self.cached_proc_gpu = proc_gpu;
            self.cached_sys_gpu = sys_gpu;
            (proc_gpu, sys_gpu)
        }
    }
}

impl Drop for PdhGpuMonitor {
    fn drop(&mut self) {
        unsafe {
            let _ = PdhCloseQuery(self.query);
        }
    }
}

pub struct TelemetryCollector {
    pub enabled: bool,
    last_sample: Instant,
    last_proc_cpu_100ns: u64,
    last_sys_idle: u64,
    last_sys_kernel: u64,
    last_sys_user: u64,
    cpu_cores: f32,
    wakeup_counter: u64,
    last_wakeups_per_sec: f32,
    cached_proc_cpu: f32,
    cached_sys_cpu: u8,
    gpu_monitor: Option<PdhGpuMonitor>,
    last_net_in: u64,
    last_net_out: u64,
    last_net_time: Instant,
    cached_net_down_kbps: f32,
    cached_net_up_kbps: f32,
    ram_history: VecDeque<f32>,
    cpu_history: VecDeque<f32>,
    gpu_history: VecDeque<f32>,
    sys_cpu_history: VecDeque<f32>,
    last_history_push: Instant,
}

impl TelemetryCollector {
    pub fn new() -> Self {
        let now = Instant::now();
        let (nin, nout) = read_total_net_bytes();
        let mut this = Self {
            enabled: true,
            last_sample: now,
            last_proc_cpu_100ns: 0,
            last_sys_idle: 0,
            last_sys_kernel: 0,
            last_sys_user: 0,
            cpu_cores: std::thread::available_parallelism()
                .map(|n| n.get() as f32)
                .unwrap_or(4.0),
            wakeup_counter: 0,
            last_wakeups_per_sec: 0.0,
            cached_proc_cpu: 0.0,
            cached_sys_cpu: 0,
            gpu_monitor: PdhGpuMonitor::new(),
            last_net_in: nin,
            last_net_out: nout,
            last_net_time: now,
            cached_net_down_kbps: 0.0,
            cached_net_up_kbps: 0.0,
            ram_history: VecDeque::with_capacity(24),
            cpu_history: VecDeque::with_capacity(24),
            gpu_history: VecDeque::with_capacity(24),
            sys_cpu_history: VecDeque::with_capacity(24),
            last_history_push: now - std::time::Duration::from_secs(2),
        };
        let _ = this.refresh_cpu_counters();
        this
    }

    pub fn set_enabled(&mut self, enabled: bool) {
        if self.enabled == enabled {
            return;
        }
        self.enabled = enabled;
        if !enabled {
            // Immediately release PDH query handle & cached ring buffers to reduce engine RAM & wakeups!
            self.gpu_monitor = None;
            self.ram_history.clear();
            self.cpu_history.clear();
            self.gpu_history.clear();
            self.sys_cpu_history.clear();
            self.cached_proc_cpu = 0.0;
            self.cached_sys_cpu = 0;
            self.cached_net_down_kbps = 0.0;
            self.cached_net_up_kbps = 0.0;
        } else if self.gpu_monitor.is_none() {
            self.gpu_monitor = PdhGpuMonitor::new();
        }
    }

    pub fn record_wakeup(&mut self) {
        if self.enabled {
            self.wakeup_counter = self.wakeup_counter.saturating_add(1);
        }
    }

    pub fn sample_gpu(&mut self, extra_pids: &[u32]) -> (f32, u8) {
        let mut pids = HashSet::with_capacity(extra_pids.len() + 1);
        pids.insert(unsafe { GetCurrentProcessId() });
        for &p in extra_pids {
            pids.insert(p);
        }
        if let Some(mon) = &mut self.gpu_monitor {
            mon.sample(&pids)
        } else {
            (0.0, 0)
        }
    }

    pub fn sample_network_kbps(&mut self) -> (f32, f32) {
        let elapsed = self.last_net_time.elapsed().as_secs_f32();
        if elapsed >= 0.9 {
            let (nin, nout) = read_total_net_bytes();
            let d_in = nin.saturating_sub(self.last_net_in) as f32;
            let d_out = nout.saturating_sub(self.last_net_out) as f32;
            self.cached_net_down_kbps = (d_in / 1024.0) / elapsed.max(0.1);
            self.cached_net_up_kbps = (d_out / 1024.0) / elapsed.max(0.1);
            self.last_net_in = nin;
            self.last_net_out = nout;
            self.last_net_time = Instant::now();
        }
        (self.cached_net_down_kbps, self.cached_net_up_kbps)
    }

    /// Reads `(private_working_set_mb, total_working_set_mb, committed_mb)` directly from Windows.
    pub fn read_process_memory_mb(&self) -> (f32, f32, f32) {
        unsafe {
            let mut ex2 = ProcessMemoryCountersEx2 {
                cb: std::mem::size_of::<ProcessMemoryCountersEx2>() as u32,
                ..Default::default()
            };
            if GetProcessMemoryInfo(GetCurrentProcess(), &mut ex2 as *mut _ as *mut _, ex2.cb)
                .is_ok()
                && ex2.private_working_set_size > 0
            {
                let mb = 1024.0 * 1024.0;
                return (
                    ex2.private_working_set_size as f32 / mb,
                    ex2.working_set_size as f32 / mb,
                    ex2.private_usage as f32 / mb,
                );
            }

            let mut pmc = PROCESS_MEMORY_COUNTERS_EX {
                cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
                ..Default::default()
            };
            if GetProcessMemoryInfo(GetCurrentProcess(), &mut pmc as *mut _ as *mut _, pmc.cb)
                .is_ok()
            {
                let mb = 1024.0 * 1024.0;
                let ws = pmc.WorkingSetSize as f32 / mb;
                let commit = pmc.PrivateUsage as f32 / mb;
                return (ws.min(commit), ws, commit);
            }
            (0.0, 0.0, 0.0)
        }
    }

    pub fn refresh_cpu_counters(&mut self) -> (f32, u8) {
        let now = Instant::now();
        let elapsed_s = now.duration_since(self.last_sample).as_secs_f32();

        unsafe {
            let mut create = FILETIME::default();
            let mut exit = FILETIME::default();
            let mut kernel = FILETIME::default();
            let mut user = FILETIME::default();
            let proc_now = if GetProcessTimes(
                GetCurrentProcess(),
                &mut create,
                &mut exit,
                &mut kernel,
                &mut user,
            )
            .is_ok()
            {
                ft_to_u64(kernel) + ft_to_u64(user)
            } else {
                self.last_proc_cpu_100ns
            };

            let mut sys_idle = FILETIME::default();
            let mut sys_kernel = FILETIME::default();
            let mut sys_user = FILETIME::default();
            let sys_ok = GetSystemTimes(
                Some(&mut sys_idle),
                Some(&mut sys_kernel),
                Some(&mut sys_user),
            )
            .is_ok();

            if elapsed_s >= 0.4 {
                let d_proc = proc_now.saturating_sub(self.last_proc_cpu_100ns) as f32;
                let wall_100ns = elapsed_s * 10_000_000.0 * self.cpu_cores;
                self.cached_proc_cpu = ((d_proc / wall_100ns.max(1.0)) * 100.0).clamp(0.0, 100.0);
                self.last_proc_cpu_100ns = proc_now;

                if sys_ok {
                    let i_now = ft_to_u64(sys_idle);
                    let k_now = ft_to_u64(sys_kernel);
                    let u_now = ft_to_u64(sys_user);
                    let di = i_now.saturating_sub(self.last_sys_idle);
                    let dt = k_now.saturating_sub(self.last_sys_kernel)
                        + u_now.saturating_sub(self.last_sys_user);
                    if dt > 0 {
                        let busy = dt.saturating_sub(di) as f32 / dt as f32;
                        self.cached_sys_cpu = (busy * 100.0).round().clamp(0.0, 100.0) as u8;
                    }
                    self.last_sys_idle = i_now;
                    self.last_sys_kernel = k_now;
                    self.last_sys_user = u_now;
                }

                self.last_wakeups_per_sec = self.wakeup_counter as f32 / elapsed_s;
                self.wakeup_counter = 0;
                self.last_sample = now;
            }
        }

        (self.cached_proc_cpu, self.cached_sys_cpu)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn sample(
        &mut self,
        paused: bool,
        suspended_reason: Option<String>,
        desktop_host_mode: String,
        active_backend: String,
        extra_gpu_pids: &[u32],
        _extra_ram_mb: f32,
        monitors: Vec<MonitorSnapshot>,
        components: Vec<ComponentUsage>,
    ) -> TelemetrySnapshot {
        if !self.enabled {
            return TelemetrySnapshot {
                running: true,
                paused,
                suspended_reason,
                desktop_host_mode,
                active_backend,
                monitors,
                ..Default::default()
            };
        }
        let (proc_cpu, sys_cpu) = self.refresh_cpu_counters();
        // Report strictly LivelyDreamsEngine.exe native OS memory — never fold in WebView2/Chromium RAM!
        let (private_ws_mb, ws_mb, committed_mb) = self.read_process_memory_mb();
        let (raw_proc_gpu, sys_gpu) = self.sample_gpu(extra_gpu_pids);
        let proc_gpu = if paused { 0.0 } else { raw_proc_gpu };
        let (net_down_kbps, net_up_kbps) = self.sample_network_kbps();
        let (disk_free_gb, disk_total_gb) = read_system_disk_gb();
        let (battery_percent, on_ac_power) = read_battery_status();

        if self.last_history_push.elapsed().as_millis() >= 900 {
            if self.ram_history.len() >= 24 {
                self.ram_history.pop_front();
            }
            if self.cpu_history.len() >= 24 {
                self.cpu_history.pop_front();
            }
            if self.gpu_history.len() >= 24 {
                self.gpu_history.pop_front();
            }
            if self.sys_cpu_history.len() >= 24 {
                self.sys_cpu_history.pop_front();
            }
            self.ram_history.push_back(private_ws_mb);
            self.cpu_history.push_back(proc_cpu);
            self.gpu_history.push_back(proc_gpu);
            self.sys_cpu_history.push_back(sys_cpu as f32);
            self.last_history_push = Instant::now();
        }

        let sys_ram = unsafe {
            let mut ms = MEMORYSTATUSEX {
                dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
                ..Default::default()
            };
            if GlobalMemoryStatusEx(&mut ms).is_ok() {
                ms.dwMemoryLoad as u8
            } else {
                0
            }
        };

        let (threads, competing_app) = inspect_processes();

        TelemetrySnapshot {
            running: true,
            paused,
            suspended_reason,
            competing_app,
            private_working_set_mb: private_ws_mb,
            working_set_mb: ws_mb,
            committed_mb,
            cpu_percent: proc_cpu,
            gpu_percent: proc_gpu,
            wakeups_per_sec: self.last_wakeups_per_sec,
            thread_count: threads,
            system_cpu_percent: sys_cpu,
            system_ram_percent: sys_ram,
            system_gpu_percent: sys_gpu,
            net_down_kbps,
            net_up_kbps,
            disk_free_gb,
            disk_total_gb,
            battery_percent,
            on_ac_power,
            desktop_host_mode,
            active_backend,
            monitors,
            components,
            ram_history: self.ram_history.iter().copied().collect(),
            cpu_history: self.cpu_history.iter().copied().collect(),
            gpu_history: self.gpu_history.iter().copied().collect(),
        }
    }
}

pub fn read_system_disk_gb() -> (f32, f32) {
    let mut avail = 0u64;
    let mut total = 0u64;
    let mut free = 0u64;
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            w!("C:\\"),
            Some(&mut avail),
            Some(&mut total),
            Some(&mut free),
        )
    };
    if ok.is_ok() && total > 0 {
        let gb = 1024.0 * 1024.0 * 1024.0;
        (avail as f32 / gb, total as f32 / gb)
    } else {
        (0.0, 0.0)
    }
}

pub fn read_battery_status() -> (u8, bool) {
    let mut ps = SYSTEM_POWER_STATUS::default();
    if unsafe { GetSystemPowerStatus(&mut ps) }.is_ok() {
        let pct = if ps.BatteryLifePercent <= 100 {
            ps.BatteryLifePercent
        } else {
            100
        };
        let on_ac = ps.ACLineStatus != 0;
        (pct, on_ac)
    } else {
        (100, true)
    }
}

fn read_total_net_bytes() -> (u64, u64) {
    unsafe {
        let mut size = 0u32;
        let _ = GetIfTable(None, &mut size, false);
        if size == 0 || size > 4 * 1024 * 1024 {
            return (0, 0);
        }
        let mut buf = vec![0u8; size as usize];
        let table = buf.as_mut_ptr() as *mut MIB_IFTABLE;
        if GetIfTable(Some(table), &mut size, false) != 0 {
            return (0, 0);
        }
        let count = (*table).dwNumEntries as usize;
        let rows = std::slice::from_raw_parts((*table).table.as_ptr(), count);
        let mut in_b = 0u64;
        let mut out_b = 0u64;
        for r in rows {
            // Skip loopback (MIB_IF_TYPE_LOOPBACK = 24)
            if r.dwType == 24 {
                continue;
            }
            in_b = in_b.saturating_add(r.dwInOctets as u64);
            out_b = out_b.saturating_add(r.dwOutOctets as u64);
        }
        (in_b, out_b)
    }
}

/// Returns `(current_process_threads, competing_wallpaper_app_name)` in a single ToolHelp snapshot.
fn inspect_processes() -> (u32, Option<String>) {
    unsafe {
        let pid = GetCurrentProcessId();
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return (1, None);
        };
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut count = 1u32;
        let mut competing: Option<String> = None;
        if Process32FirstW(snap, &mut entry).is_ok() {
            loop {
                if entry.th32ProcessID == pid {
                    count = entry.cntThreads;
                } else if competing.is_none() {
                    let end = entry
                        .szExeFile
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(entry.szExeFile.len());
                    let exe = String::from_utf16_lossy(&entry.szExeFile[..end]);
                    if exe.eq_ignore_ascii_case("Lively.exe") {
                        competing = Some("Lively Wallpaper".into());
                    } else if exe.eq_ignore_ascii_case("wallpaper32.exe")
                        || exe.eq_ignore_ascii_case("wallpaper64.exe")
                    {
                        competing = Some("Wallpaper Engine".into());
                    }
                }
                if Process32NextW(snap, &mut entry).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
        (count, competing)
    }
}
