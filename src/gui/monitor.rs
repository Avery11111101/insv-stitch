//! 零外部依賴的即時系統資源監控模組（CPU / RAM / GPU）。
//!
//! 在背景執行緒每 1.5 秒採樣一次，避免阻塞 GUI 畫面渲染；
//! 視窗關閉時透過 `AtomicBool` 通知執行緒安全結束。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// 單次資源佔用快照。
#[derive(Debug, Clone, Default)]
pub(crate) struct ResourceSnapshot {
    pub cpu_percent: Option<f32>,
    pub ram_used_gb: Option<f32>,
    pub ram_total_gb: Option<f32>,
    pub gpu_percent: Option<f32>,
    pub gpu_name: Option<String>,
    pub gpu_vram_used_mb: Option<u64>,
    pub gpu_vram_total_mb: Option<u64>,
}

/// 背景系統資源監控器。
pub(crate) struct ResourceMonitor {
    latest: Arc<Mutex<ResourceSnapshot>>,
    stop: Arc<AtomicBool>,
}

impl ResourceMonitor {
    pub(crate) fn start() -> Self {
        let latest = Arc::new(Mutex::new(ResourceSnapshot::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let latest_bg = Arc::clone(&latest);
        let stop_bg = Arc::clone(&stop);

        thread::spawn(move || {
            while !stop_bg.load(Ordering::Relaxed) {
                let snap = sample_system_resources();
                if let Ok(mut guard) = latest_bg.lock() {
                    *guard = snap;
                }
                for _ in 0..15 {
                    if stop_bg.load(Ordering::Relaxed) {
                        return;
                    }
                    thread::sleep(Duration::from_millis(100));
                }
            }
        });

        Self { latest, stop }
    }

    pub(crate) fn snapshot(&self) -> ResourceSnapshot {
        self.latest
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }
}

impl Drop for ResourceMonitor {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn sample_system_resources() -> ResourceSnapshot {
    let mut snap = ResourceSnapshot::default();
    #[cfg(target_os = "windows")]
    {
        sample_windows_cpu_ram(&mut snap);
        sample_nvidia_smi(&mut snap);
    }
    #[cfg(target_os = "macos")]
    {
        sample_macos_basic(&mut snap);
    }
    snap
}

#[cfg(target_os = "windows")]
fn sample_windows_cpu_ram(snap: &mut ResourceSnapshot) {
    let script = "$cpu = (Get-CimInstance Win32_Processor | Measure-Object -Property LoadPercentage -Average).Average; \
                  $os = Get-CimInstance Win32_OperatingSystem; \
                  $tot = [math]::Round($os.TotalVisibleMemorySize / 1MB, 2); \
                  $used = [math]::Round(($os.TotalVisibleMemorySize - $os.FreePhysicalMemory) / 1MB, 2); \
                  Write-Output \"$cpu,$used,$tot\"";
    let output = std::process::Command::new("powershell")
        .creation_flags(CREATE_NO_WINDOW)
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .output();
    if let Ok(out) = output {
        if out.status.success() {
            let text = String::from_utf8_lossy(&out.stdout);
            let parts: Vec<&str> = text.trim().split(',').collect();
            if parts.len() == 3 {
                snap.cpu_percent = parts[0].trim().parse::<f32>().ok();
                snap.ram_used_gb = parts[1].trim().parse::<f32>().ok();
                snap.ram_total_gb = parts[2].trim().parse::<f32>().ok();
            }
        }
    }
}

#[cfg(target_os = "windows")]
fn sample_nvidia_smi(snap: &mut ResourceSnapshot) {
    let output = std::process::Command::new("nvidia-smi")
        .creation_flags(CREATE_NO_WINDOW)
        .args([
            "--query-gpu=name,utilization.gpu,memory.used,memory.total",
            "--format=csv,noheader,nounits",
        ])
        .output();
    if let Ok(out) = output {
        if out.status.success() {
            let text = String::from_utf8_lossy(&out.stdout);
            if let Some(first_line) = text.lines().next() {
                let parts: Vec<&str> = first_line.split(',').collect();
                if parts.len() >= 4 {
                    snap.gpu_name = Some(parts[0].trim().to_string());
                    snap.gpu_percent = parts[1].trim().parse::<f32>().ok();
                    snap.gpu_vram_used_mb = parts[2].trim().parse::<u64>().ok();
                    snap.gpu_vram_total_mb = parts[3].trim().parse::<u64>().ok();
                }
            }
        }
    }
}

#[cfg(target_os = "macos")]
fn sample_macos_basic(snap: &mut ResourceSnapshot) {
    if let Ok(out) = std::process::Command::new("sysctl")
        .args(["-n", "hw.memsize"])
        .output()
    {
        if out.status.success() {
            if let Ok(bytes) = String::from_utf8_lossy(&out.stdout).trim().parse::<f64>() {
                snap.ram_total_gb = Some((bytes / (1024.0 * 1024.0 * 1024.0)) as f32);
            }
        }
    }
}
