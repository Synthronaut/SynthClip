//! Optional 1 Hz hardware telemetry collector (`nvml.dll` + Win32 RAM/CPU).
//!
//! Zero DirectX hooks, zero live in-game overlays. Loads `nvml.dll` dynamically
//! from System32 / DriverStore and falls back cleanly if unavailable.

use chrono::Utc;
use libloading::Library;
use std::collections::VecDeque;
use std::ffi::c_void;
use std::io::{BufRead, BufReader};
use std::os::windows::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use synthclip_common::{find_presentmon, TelemetrySample};
use tracing::{info, warn};
use windows::Win32::Foundation::FILETIME;
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::GetSystemTimes;

const NVML_SUCCESS: i32 = 0;
const NVML_TEMPERATURE_GPU: u32 = 0;

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct NvmlMemory {
    total: u64,
    free: u64,
    used: u64,
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct NvmlUtilization {
    gpu: u32,
    memory: u32,
}

type PfnInit = unsafe extern "C" fn() -> i32;
type PfnShutdown = unsafe extern "C" fn() -> i32;
type PfnGetHandleByIndex = unsafe extern "C" fn(u32, *mut *mut c_void) -> i32;
type PfnGetMemoryInfo = unsafe extern "C" fn(*mut c_void, *mut NvmlMemory) -> i32;
type PfnGetUtilizationRates = unsafe extern "C" fn(*mut c_void, *mut NvmlUtilization) -> i32;
type PfnGetTemperature = unsafe extern "C" fn(*mut c_void, u32, *mut u32) -> i32;

pub struct TelemetryCollector {
    nvml_lib: Option<Library>,
    nvml_device: *mut c_void,
    last_idle: u64,
    last_kernel: u64,
    last_user: u64,
    frame_probe: Option<FrameProbe>,
}

struct FrameProbe {
    pid: u32,
    child: Child,
    receiver: Receiver<f32>,
    samples: VecDeque<f32>,
}

fn parse_presentmon_frame_time(header: &str, row: &str) -> Option<f32> {
    let column = header
        .split(',')
        .position(|value| value.trim().eq_ignore_ascii_case("msbetweenpresents"))?;
    let value = row.split(',').nth(column)?.trim().parse::<f32>().ok()?;
    (value.is_finite() && (0.0..=1000.0).contains(&value)).then_some(value)
}

impl FrameProbe {
    fn start(pid: u32) -> Option<Self> {
        let executable = find_presentmon()?;
        let mut child = Command::new(&executable)
            .creation_flags(0x0800_0000)
            .args([
                "--process_id",
                &pid.to_string(),
                "--output_stdout",
                "--no_console_stats",
                "--v1_metrics",
                "--session_name",
                &format!("synthclip-{pid}"),
                "--stop_existing_session",
            ])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .stdin(Stdio::null())
            .spawn()
            .map_err(|error| warn!("Could not start PresentMon ETW capture: {error}"))
            .ok()?;
        let stdout = child.stdout.take()?;
        let (sender, receiver) = mpsc::channel();
        thread::Builder::new()
            .name("synthclip-presentmon-reader".to_string())
            .spawn(move || {
                let mut header = None;
                for line in BufReader::new(stdout).lines().map_while(|line| line.ok()) {
                    if header.is_none() {
                        if line.to_ascii_lowercase().contains("msbetweenpresents") {
                            header = Some(line);
                        }
                        continue;
                    }
                    if let Some(value) = header
                        .as_deref()
                        .and_then(|header| parse_presentmon_frame_time(header, &line))
                    {
                        if sender.send(value).is_err() {
                            break;
                        }
                    }
                }
            })
            .ok()?;
        info!(
            "PresentMon ETW frame timing active for pid={pid} ({})",
            executable.display()
        );
        Some(Self {
            pid,
            child,
            receiver,
            samples: VecDeque::new(),
        })
    }

    fn sample(&mut self) -> Option<f32> {
        if !self.is_running() {
            return None;
        }
        while let Ok(value) = self.receiver.try_recv() {
            self.samples.push_back(value);
        }
        while self.samples.len() > 1000 {
            self.samples.pop_front();
        }
        if self.samples.is_empty() {
            None
        } else {
            let average = self.samples.iter().sum::<f32>() / self.samples.len() as f32;
            self.samples.clear();
            Some((average * 10.0).round() / 10.0)
        }
    }

    fn is_running(&mut self) -> bool {
        match self.child.try_wait() {
            Ok(None) => true,
            Ok(Some(status)) => {
                warn!("PresentMon ETW collector exited (status={status})");
                false
            }
            Err(error) => {
                warn!("Could not query PresentMon ETW collector: {error}");
                false
            }
        }
    }
}

impl Drop for FrameProbe {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

unsafe impl Send for TelemetryCollector {}

fn ft_to_u64(ft: FILETIME) -> u64 {
    ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64)
}

impl TelemetryCollector {
    pub fn new() -> Self {
        let mut nvml_lib = None;
        let mut nvml_device: *mut c_void = std::ptr::null_mut();

        let lib_attempt = unsafe { Library::new("nvml.dll") };
        if let Ok(lib) = lib_attempt {
            let init_ok = unsafe {
                lib.get::<PfnInit>(b"nvmlInit_v2\0")
                    .or_else(|_| lib.get::<PfnInit>(b"nvmlInit\0"))
                    .map(|f| f() == NVML_SUCCESS)
                    .unwrap_or(false)
            };
            if init_ok {
                let dev_ok = unsafe {
                    lib.get::<PfnGetHandleByIndex>(b"nvmlDeviceGetHandleByIndex_v2\0")
                        .or_else(|_| {
                            lib.get::<PfnGetHandleByIndex>(b"nvmlDeviceGetHandleByIndex\0")
                        })
                        .map(|f| f(0, &mut nvml_device) == NVML_SUCCESS)
                        .unwrap_or(false)
                };
                if dev_ok && !nvml_device.is_null() {
                    info!("NVML telemetry active (1 Hz VRAM/GPU/temp polling, zero hooks)");
                    nvml_lib = Some(lib);
                } else {
                    warn!("NVML device handle lookup failed; GPU metrics disabled");
                }
            }
        } else {
            warn!("nvml.dll not found; falling back to CPU/RAM-only telemetry");
        }

        let (mut idle, mut kernel, mut user) = (
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
        );
        unsafe {
            let _ = GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user));
        }

        Self {
            nvml_lib,
            nvml_device,
            last_idle: ft_to_u64(idle),
            last_kernel: ft_to_u64(kernel),
            last_user: ft_to_u64(user),
            frame_probe: None,
        }
    }

    pub fn set_frame_target(&mut self, pid: Option<u32>) {
        if self
            .frame_probe
            .as_mut()
            .is_some_and(|probe| Some(probe.pid) == pid && probe.is_running())
        {
            return;
        }
        self.frame_probe = pid.and_then(FrameProbe::start);
    }

    pub fn sample(&mut self, offset_seconds: f64, encode_latency_ms: f32) -> TelemetrySample {
        let (mut vram_used_mb, mut vram_total_mb) = (0.0, 0.0);
        let (mut gpu_util_pct, mut gpu_temp_c) = (0.0f32, 0.0f32);

        if let Some(ref lib) = self.nvml_lib {
            unsafe {
                if let Ok(get_mem) = lib.get::<PfnGetMemoryInfo>(b"nvmlDeviceGetMemoryInfo\0") {
                    let mut mem = NvmlMemory::default();
                    if get_mem(self.nvml_device, &mut mem) == NVML_SUCCESS {
                        vram_used_mb = mem.used as f64 / (1024.0 * 1024.0);
                        vram_total_mb = mem.total as f64 / (1024.0 * 1024.0);
                    }
                }
                if let Ok(get_util) =
                    lib.get::<PfnGetUtilizationRates>(b"nvmlDeviceGetUtilizationRates\0")
                {
                    let mut u = NvmlUtilization::default();
                    if get_util(self.nvml_device, &mut u) == NVML_SUCCESS {
                        gpu_util_pct = u.gpu as f32;
                    }
                }
                if let Ok(get_temp) = lib.get::<PfnGetTemperature>(b"nvmlDeviceGetTemperature\0") {
                    let mut t: u32 = 0;
                    if get_temp(self.nvml_device, NVML_TEMPERATURE_GPU, &mut t) == NVML_SUCCESS {
                        gpu_temp_c = t as f32;
                    }
                }
            }
        }

        // System RAM usage
        let mut ram_used_mb = 0.0;
        unsafe {
            let mut ms = MEMORYSTATUSEX {
                dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
                ..Default::default()
            };
            if GlobalMemoryStatusEx(&mut ms).is_ok() {
                ram_used_mb = (ms.ullTotalPhys - ms.ullAvailPhys) as f64 / (1024.0 * 1024.0);
            }
        }

        // System CPU usage delta
        let mut cpu_pct = 0.0f32;
        unsafe {
            let (mut idle, mut kernel, mut user) = (
                FILETIME::default(),
                FILETIME::default(),
                FILETIME::default(),
            );
            if GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)).is_ok() {
                let i = ft_to_u64(idle);
                let k = ft_to_u64(kernel);
                let u = ft_to_u64(user);
                let di = i.saturating_sub(self.last_idle);
                let dk = k.saturating_sub(self.last_kernel);
                let du = u.saturating_sub(self.last_user);
                let total = dk + du;
                if total > 0 {
                    cpu_pct = ((total.saturating_sub(di)) as f64 / total as f64 * 100.0) as f32;
                }
                self.last_idle = i;
                self.last_kernel = k;
                self.last_user = u;
            }
        }

        TelemetrySample {
            ts: Utc::now(),
            offset_seconds,
            vram_used_mb: (vram_used_mb * 10.0).round() / 10.0,
            vram_total_mb: (vram_total_mb * 10.0).round() / 10.0,
            gpu_util_pct,
            gpu_temp_c,
            cpu_pct: (cpu_pct * 10.0).round() / 10.0,
            ram_used_mb: (ram_used_mb * 10.0).round() / 10.0,
            game_frame_time_ms: self.frame_probe.as_mut().and_then(FrameProbe::sample),
            encode_latency_ms: (encode_latency_ms * 100.0).round() / 100.0,
        }
    }
}

impl Drop for TelemetryCollector {
    fn drop(&mut self) {
        if let Some(ref lib) = self.nvml_lib {
            unsafe {
                if let Ok(shutdown) = lib.get::<PfnShutdown>(b"nvmlShutdown\0") {
                    let _ = shutdown();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::parse_presentmon_frame_time;

    #[test]
    fn parses_presentmon_v1_frame_intervals() {
        let header = "Application,ProcessID,msInPresentAPI,msBetweenPresents,PresentMode";
        let row = "game.exe,100,0.1,16.67,Hardware: Independent Flip";
        assert_eq!(parse_presentmon_frame_time(header, row), Some(16.67));
        assert_eq!(
            parse_presentmon_frame_time(header, "game.exe,100,0.1,NA,Flip"),
            None
        );
        assert_eq!(
            parse_presentmon_frame_time("Application,ProcessID", row),
            None
        );
    }
}
