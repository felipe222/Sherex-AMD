//! Sherex AMD: the best Sherex release for this PC.
//!
//! `sherex-compat.json` at the root of the Sherex AMD repository says, rule by rule, which
//! release suits which PC (the card's maker and name, its memory, the PC's memory and
//! processors) and why. The first rule this PC meets names its release; no rule met, or no
//! manifest (offline, not published yet), leaves the latest release. The rules change on
//! GitHub as releases are tried on more PCs, without a new launcher. The manifest also
//! carries where the players' logs go (`logWebhook`, `logshare`).
//!
//! The last manifest read is kept beside the launcher's settings, so an offline start still
//! knows it.

use std::{fs, path::Path, time::Duration};

use anyhow::{Context, Result, ensure};
use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};

pub const MANIFEST_URL: &str =
    "https://raw.githubusercontent.com/lyrio4148-code/Sherex-AMD/main/sherex-compat.json";
const CACHE: &str = "sherex-compat.json";
const MAX_MANIFEST: usize = 256 * 1024;

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Manifest {
    pub schema: u32,
    /// Discord webhook the players' session logs are sent to (empty: none).
    pub log_webhook: String,
    pub rules: Vec<Rule>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Rule {
    pub when: When,
    /// The release for these PCs (its tag, `1.3.28`); empty: the latest.
    pub version: String,
    pub why_pt: String,
    pub why_en: String,
}

/// What a PC must have for a rule; an absent field asks nothing.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
pub struct When {
    /// "amd", "nvidia" or "intel".
    pub vendor: Option<String>,
    /// Any of these in the card's name (case ignored), e.g. "RX 76", "RX 66".
    pub gpu: Vec<String>,
    pub min_vram_gb: Option<f64>,
    pub max_vram_gb: Option<f64>,
    pub min_ram_gb: Option<f64>,
    pub max_ram_gb: Option<f64>,
    pub min_cores: Option<usize>,
    pub max_cores: Option<usize>,
}

/// The PC, as the rules see it.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Pc {
    pub gpu: String,
    pub vendor: String,
    pub vram_gb: f64,
    pub ram_gb: f64,
    pub cores: usize,
}

impl Pc {
    pub fn detect() -> Pc {
        let hardware = crate::hardware::detect();
        let gpu = hardware.gpu.clone().unwrap_or_default();
        Pc {
            vendor: vendor_of(&gpu, &crate::hardware::gpu_driver_identity()).to_owned(),
            gpu,
            vram_gb: hardware.vram() as f64 / (1u64 << 30) as f64,
            ram_gb: total_ram_gb(),
            cores: std::thread::available_parallelism().map_or(1, usize::from),
        }
    }
}

/// The card's maker from its name (the card games run on), else from the first adapter's
/// vendor id (`vendor:device:driver`).
fn vendor_of(gpu: &str, identity: &str) -> &'static str {
    let name = gpu.to_ascii_lowercase();
    if name.contains("radeon") || name.contains("amd") {
        "amd"
    } else if name.contains("nvidia") || name.contains("geforce") || name.contains("rtx") {
        "nvidia"
    } else if name.contains("intel") || name.contains("arc") {
        "intel"
    } else {
        match identity.split(':').next().unwrap_or("") {
            "1002" | "1022" => "amd",
            "10de" => "nvidia",
            "8086" => "intel",
            _ => "",
        }
    }
}

#[cfg(windows)]
fn total_ram_gb() -> f64 {
    use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut status = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: `dwLength` is set; Windows fills the structure.
    if unsafe { GlobalMemoryStatusEx(&mut status) }.is_ok() {
        status.ullTotalPhys as f64 / (1u64 << 30) as f64
    } else {
        0.0
    }
}

#[cfg(not(windows))]
fn total_ram_gb() -> f64 {
    0.0
}

impl When {
    fn met_by(&self, pc: &Pc) -> bool {
        let within = |value: f64, min: Option<f64>, max: Option<f64>| {
            // Memory is reported a little under its nominal size (8 GB cards give 7.98 GiB).
            min.is_none_or(|m| value + 0.5 >= m) && max.is_none_or(|m| value <= m + 0.5)
        };
        let gpu = pc.gpu.to_ascii_lowercase();
        self.vendor.as_deref().is_none_or(|v| v.eq_ignore_ascii_case(&pc.vendor))
            && (self.gpu.is_empty() || self.gpu.iter().any(|g| gpu.contains(&g.to_ascii_lowercase())))
            && within(pc.vram_gb, self.min_vram_gb, self.max_vram_gb)
            && within(pc.ram_gb, self.min_ram_gb, self.max_ram_gb)
            && self.min_cores.is_none_or(|m| pc.cores >= m)
            && self.max_cores.is_none_or(|m| pc.cores <= m)
    }
}

impl Manifest {
    /// The first rule `pc` meets.
    pub fn rule_for(&self, pc: &Pc) -> Option<&Rule> {
        self.rules.iter().find(|rule| rule.when.met_by(pc))
    }
}

fn parse(text: &str) -> Result<Manifest> {
    let manifest: Manifest = serde_json::from_str(text).context("Reading sherex-compat.json")?;
    ensure!(manifest.schema == 1, "sherex-compat.json: schema {} is not known", manifest.schema);
    Ok(manifest)
}

/// The manifest from GitHub (kept in `base`), else the last one kept, else none.
pub fn load(base: &Path) -> Option<Manifest> {
    match fetch() {
        Ok(text) => {
            let manifest = parse(&text).ok()?;
            let _ = fs::write(base.join(CACHE), text);
            Some(manifest)
        }
        Err(_) => fs::read_to_string(base.join(CACHE)).ok().and_then(|text| parse(&text).ok()),
    }
}

fn fetch() -> Result<String> {
    let client = Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(15))
        .user_agent(format!("Sherex-AMD-Launcher/{}", crate::updater::CURRENT_VERSION))
        .build()?;
    let response = client.get(MANIFEST_URL).send().context("Downloading sherex-compat.json")?;
    ensure!(response.status().is_success(), "sherex-compat.json: HTTP {}", response.status());
    let text = response.text()?;
    ensure!(text.len() <= MAX_MANIFEST, "sherex-compat.json is too large");
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pc(gpu: &str, vendor: &str, vram: f64, ram: f64) -> Pc {
        Pc { gpu: gpu.into(), vendor: vendor.into(), vram_gb: vram, ram_gb: ram, cores: 12 }
    }

    const MANIFEST: &str = r#"{
        "schema": 1,
        "logWebhook": "",
        "rules": [
            { "when": { "vendor": "amd", "gpu": ["RX 76"], "maxVramGb": 8 }, "version": "1.2.28", "whyPt": "a", "whyEn": "a" },
            { "when": { "vendor": "amd", "maxRamGb": 16 }, "version": "1.3.28", "whyPt": "b", "whyEn": "b" },
            { "when": {}, "version": "", "whyPt": "c", "whyEn": "c" }
        ]
    }"#;

    #[test]
    fn the_first_rule_the_pc_meets_names_its_release() {
        let manifest = parse(MANIFEST).unwrap();
        let rx7600 = pc("AMD Radeon RX 7600", "amd", 7.98, 32.0);
        assert_eq!(manifest.rule_for(&rx7600).unwrap().version, "1.2.28");
        let rx6600_16 = pc("AMD Radeon RX 6600", "amd", 7.98, 15.9);
        assert_eq!(manifest.rule_for(&rx6600_16).unwrap().version, "1.3.28", "16 GB of RAM read as 15.9");
        let rx7600xt = pc("AMD Radeon RX 7600 XT", "amd", 15.98, 32.0);
        assert_eq!(manifest.rule_for(&rx7600xt).unwrap().why_en, "c", "16 GB card: not the 8 GB rule");
        let nvidia = pc("NVIDIA GeForce RTX 4070", "nvidia", 12.0, 16.0);
        assert_eq!(manifest.rule_for(&nvidia).unwrap().why_en, "c");
    }

    #[test]
    fn the_cards_maker_comes_from_its_name_first() {
        assert_eq!(vendor_of("AMD Radeon RX 6600", "1002:73ff:1.0.0.0"), "amd");
        assert_eq!(vendor_of("NVIDIA GeForce RTX 3060", "1002:164c:1.0.0.0"), "nvidia", "the iGPU listed first");
        assert_eq!(vendor_of("Intel(R) Arc(TM) A770", ""), "intel");
        assert_eq!(vendor_of("", "10de:2504:1.0.0.0"), "nvidia");
        assert_eq!(vendor_of("", ""), "");
    }

    #[test]
    fn an_unknown_schema_is_refused() {
        assert!(parse(r#"{"schema": 2, "rules": []}"#).is_err());
        assert!(parse("not json").is_err());
    }
}
