// SPDX-License-Identifier: GPL-3.0-only
use std::{env, fs, path::Path};

use serde::Serialize;

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Hardware {
    pub gpu: Option<String>,
    pub vram_bytes: Option<usize>,
    pub ram_bytes: u64,
    pub logical_cores: usize,
    pub os: String,
}

impl Hardware {
    pub fn vram(&self) -> usize {
        self.vram_bytes.unwrap_or(0)
    }

    pub fn logical_cores(&self) -> usize {
        self.logical_cores
    }
}

pub fn total_ram() -> u64 {
    if let Ok(v) = env::var("SHEREX_RAM_BYTES")
        && let Ok(parsed) = v.trim().parse::<u64>()
    {
        return parsed;
    }
    if let Ok(meminfo) = fs::read_to_string("/proc/meminfo") {
        for line in meminfo.lines() {
            if let Some(rest) = line.strip_prefix("MemTotal:") {
                let kb = rest
                    .split_whitespace()
                    .next()
                    .and_then(|s| s.parse::<u64>().ok())
                    .unwrap_or(0);
                if kb > 0 {
                    return kb * 1024;
                }
            }
        }
    }
    0
}

fn read_os_name() -> String {
    if let Ok(text) = fs::read_to_string("/etc/os-release") {
        for prefix in ["PRETTY_NAME=", "NAME="] {
            for line in text.lines() {
                if let Some(raw) = line.strip_prefix(prefix) {
                    let clean = raw.trim().trim_matches('"').trim_matches('\'').trim();
                    if !clean.is_empty() {
                        return clean.to_owned();
                    }
                }
            }
        }
    }
    std::env::consts::OS.to_owned()
}

fn parse_hex_id(path: &Path) -> Option<String> {
    let raw = fs::read_to_string(path).ok()?;
    let trimmed = raw.trim().trim_start_matches("0x").trim_start_matches("0X");
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_ascii_lowercase())
    }
}

fn read_driver_from_uevent(dev_dir: &Path) -> String {
    if let Ok(uevent) = fs::read_to_string(dev_dir.join("uevent")) {
        for line in uevent.lines() {
            if let Some(drv) = line.strip_prefix("DRIVER=") {
                return drv.trim().to_owned();
            }
        }
    }
    String::new()
}

fn vendor_label(vendor_hex: &str, driver: &str) -> &'static str {
    match vendor_hex {
        "1002" => "AMD",
        "10de" => "NVIDIA",
        "8086" => "Intel",
        _ => {
            let d = driver.to_ascii_lowercase();
            if d.contains("amd") || d.contains("radeon") {
                "AMD"
            } else if d.contains("nvidia") || d.contains("nouveau") {
                "NVIDIA"
            } else if d.contains("i915") || d.contains("xe") {
                "Intel"
            } else {
                "GPU"
            }
        }
    }
}

struct GpuCandidate {
    name: String,
    vram_bytes: Option<usize>,
    identity: String,
    score: u8,
}

fn scan_linux_gpus() -> Vec<GpuCandidate> {
    let Ok(entries) = fs::read_dir("/sys/class/drm") else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let fname = entry.file_name();
        let fname = fname.to_string_lossy();
        if !fname.starts_with("card") || fname.contains('-') {
            continue;
        }
        let dev = entry.path().join("device");
        if !dev.is_dir() {
            continue;
        }
        let vendor = parse_hex_id(&dev.join("vendor")).unwrap_or_default();
        let device = parse_hex_id(&dev.join("device")).unwrap_or_default();
        if vendor.is_empty() && device.is_empty() {
            continue;
        }
        let driver = read_driver_from_uevent(&dev);
        let vram = fs::read_to_string(dev.join("mem_info_vram_total"))
            .ok()
            .and_then(|s| s.trim().parse::<usize>().ok())
            .filter(|&v| v > 0);
        let vlabel = vendor_label(&vendor, &driver);
        let drv_part = if driver.is_empty() {
            format!("{vendor}:{device}")
        } else {
            format!("{driver} {vendor}:{device}")
        };
        let name = format!("{vlabel} ({drv_part})");
        let score = if matches!(vendor.as_str(), "1002" | "10de") && vram.unwrap_or(0) >= 2 << 30 {
            3
        } else if vram.is_some() {
            2
        } else {
            1
        };
        out.push(GpuCandidate {
            name,
            vram_bytes: vram,
            identity: format!("{vendor}:{device}:{driver}"),
            score,
        });
    }
    out.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| b.vram_bytes.unwrap_or(0).cmp(&a.vram_bytes.unwrap_or(0)))
    });
    out
}

pub fn gpu_driver_identity() -> String {
    scan_linux_gpus()
        .into_iter()
        .next()
        .map(|g| g.identity)
        .unwrap_or_default()
}

pub fn detect() -> Hardware {
    let gpus = scan_linux_gpus();
    let best = gpus.into_iter().next();

    let gpu = env::var("SHEREX_GPU")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .or_else(|| best.as_ref().map(|g| g.name.clone()));

    let vram_bytes = env::var("SHEREX_VRAM_BYTES")
        .ok()
        .and_then(|s| s.trim().parse::<usize>().ok())
        .or_else(|| best.and_then(|g| g.vram_bytes));

    let logical_cores = env::var("SHEREX_LOGICAL_CORES")
        .ok()
        .and_then(|s| s.trim().parse::<usize>().ok())
        .filter(|&n| n > 0)
        .unwrap_or_else(|| std::thread::available_parallelism().map_or(1, usize::from));

    Hardware {
        gpu,
        vram_bytes,
        ram_bytes: total_ram(),
        logical_cores,
        os: read_os_name(),
    }
}
