// SPDX-License-Identifier: GPL-3.0-only
use std::{
    collections::{BTreeSet, HashMap},
    fs,
    io::{Read, Write},
    path::{Component, Path},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tempfile::{NamedTempFile, TempDir};
use zip::ZipArchive;

pub const REPO: &str = "lyrio4148-code/Sherex-AMD";
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

const MAX_ARCHIVE_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const MAX_MEMBER_BYTES: u64 = 512 * 1024 * 1024;

const ALLOWED_DOWNLOAD_HOSTS: &[&str] = &[
    "github.com",
    "api.github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
    "raw.githubusercontent.com",
];

const PROTECTED_LINUX_FILES: &[&str] = &[
    "sherex-launcher-linux.py",
    "sherex-launcher-linux.sh",
    "sherex-linux.sh",
    "sherex-updater-linux.py",
    "sherex-plan",
    "sherex-fullscreen.py",
    "sherex-heroic-fullscreen.sh",
    "d3dcompiler_47.dll",
    "jogo.txt",
    "heroic-cover.jpg",
    "heroic-square.jpg",
    "leia-me-linux.md",
    "rtxmfg-universal.json",
    "linux-launcher-sync.json",
];

const PRESERVED_USER_FILES: &[&str] = &[
    "bindings.ini",
    "vise.ini",
    "plugins/vise-menu-settings.json",
    "plugins/vise-mnk.ini",
];

pub fn older_amd(gpu: &str) -> bool {
    let gpu = gpu.to_ascii_lowercase();
    if !(gpu.contains("radeon") || gpu.contains("amd")) {
        return false;
    }
    if gpu.contains("vega") || gpu.contains("radeon vii") || gpu.contains("r9 ") || gpu.contains("r7 ") {
        return true;
    }
    let Some(at) = gpu.find("rx ") else { return false };
    let number: String = gpu[at + 3..].chars().take_while(char::is_ascii_digit).collect();
    match number.parse::<u32>() {
        Ok(n) if number.len() == 3 => (400..600).contains(&n),
        Ok(n) if number.len() == 4 => (5000..6000).contains(&n),
        _ => false,
    }
}

#[derive(Clone, Debug, Deserialize)]
struct GitHubAsset {
    name: String,
    browser_download_url: String,
    size: Option<u64>,
}

#[derive(Clone, Debug, Deserialize)]
struct GitHubRelease {
    tag_name: String,
    name: Option<String>,
    html_url: String,
    body: Option<String>,
    prerelease: bool,
    draft: bool,
    published_at: Option<String>,
    assets: Vec<GitHubAsset>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseEntry {
    pub tag: String,
    pub version: String,
    pub edition: String,
    pub prerelease: bool,
    pub name: String,
    pub published: String,
    pub notes: String,
    pub url: String,
    pub asset_url: String,
    pub asset_name: String,
    pub asset_size: Option<u64>,
    pub checksums_url: String,
    pub installed: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateInfo {
    pub current_version: String,
    pub latest_version: String,
    pub update_available: bool,
    pub release_name: String,
    pub release_url: String,
    pub notes: String,
    pub asset_url: String,
    pub asset_name: String,
    pub asset_size: Option<u64>,
    pub checksums_url: String,
    pub source: String,
    pub recommended: bool,
    pub downgrade: bool,
    pub why_pt: String,
    pub why_en: String,
    pub edition: String,
    pub current_edition: String,
    pub prerelease: bool,
    pub suggest_rdna: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateResult {
    pub info: UpdateInfo,
    pub updated: bool,
    pub skipped_reason: Option<String>,
    pub installed_vodka_exe: bool,
    pub installed_launcher_exe: bool,
    pub pruned_files: usize,
    pub cache_cleaned: bool,
    pub cache_freed_bytes: u64,
    pub planner_version: String,
    pub planner_outdated: bool,
}

fn is_windows_launcher_only(tag: &str, asset_name: &str) -> bool {
    let t = tag.trim().to_ascii_lowercase();
    let a = asset_name.trim().to_ascii_lowercase();
    t.ends_with("-launcher") || a.contains("-launcher-win64.zip") || a.contains("-launcher-")
}

fn parse_tag_edition_version(tag: &str) -> (String, String) {
    let t = tag.trim();
    if let Some(rest) = t.strip_prefix("rdna-").or_else(|| t.strip_prefix("RDNA-")) {
        return ("rdna".into(), rest.trim_start_matches(['v', 'V']).to_owned());
    }
    ("amd".into(), t.trim_start_matches(['v', 'V']).to_owned())
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
struct VerKey {
    nums: Vec<u64>,
    stable: u8,
    suffix: String,
}

fn version_key(ver: &str) -> VerKey {
    let mut s = ver.trim();
    if let Some(rest) = s.strip_prefix("rdna-").or_else(|| s.strip_prefix("RDNA-")) {
        s = rest;
    }
    s = s.trim_start_matches(['v', 'V']);
    let (core, suffix, stable) = if let Some((c, suf)) = s.split_once('-') {
        (c, suf.to_ascii_lowercase(), 0)
    } else {
        (s, String::new(), 1)
    };
    let nums = core
        .split('.')
        .map(|p| {
            let digits: String = p.chars().take_while(|c| c.is_ascii_digit()).collect();
            digits.parse::<u64>().unwrap_or(0)
        })
        .collect();
    VerKey { nums, stable, suffix }
}

pub fn detect_installed_version_edition(root: &Path) -> (String, String) {
    let ver_file = root.join(".sherex-version");
    if let Ok(text) = fs::read_to_string(&ver_file)
        && let Some(line) = text.lines().map(str::trim).find(|l| !l.is_empty())
    {
        let (ed, v) = parse_tag_edition_version(line);
        if !v.is_empty() {
            return (v, ed);
        }
    }
    let files_txt = root.join("sherex-files.txt");
    if let Ok(text) = fs::read_to_string(&files_txt)
        && let Some(first) = text.lines().next()
    {
        let trimmed = first.trim().trim_start_matches('#').trim();
        let mut parts = trimmed.split_whitespace();
        if let (Some(w1), Some(w2), Some(w3)) = (parts.next(), parts.next(), parts.next())
            && w1.eq_ignore_ascii_case("Sherex")
            && (w2.eq_ignore_ascii_case("AMD") || w2.eq_ignore_ascii_case("RDNA"))
        {
            let ver = w3.trim_end_matches(':').to_owned();
            if ver.chars().next().is_some_and(|c| c.is_ascii_digit()) {
                return (ver, w2.to_ascii_lowercase());
            }
        }
    }
    (CURRENT_VERSION.to_owned(), "amd".to_owned())
}

fn validate_download_url(url: &str) -> Result<()> {
    let parsed = reqwest::Url::parse(url).with_context(|| format!("Invalid URL: {url}"))?;
    let host = parsed.host_str().unwrap_or("").to_ascii_lowercase();
    let allow_local = std::env::var("SHEREX_ALLOW_LOCAL_UPDATE_URL").as_deref() == Ok("1");
    if allow_local && matches!(parsed.scheme(), "http" | "https") && matches!(host.as_str(), "127.0.0.1" | "localhost") {
        return Ok(());
    }
    ensure!(parsed.scheme() == "https", "Disallowed URL scheme: {url}");
    ensure!(
        ALLOWED_DOWNLOAD_HOSTS.contains(&host.as_str()),
        "Disallowed download host: {host}"
    );
    Ok(())
}

fn http_client(timeout_secs: u64) -> Result<Client> {
    Client::builder()
        .connect_timeout(Duration::from_secs(timeout_secs.min(15).max(1)))
        .timeout(Duration::from_secs(timeout_secs.max(1)))
        .user_agent(format!("Sherex-AMD-Launcher/{CURRENT_VERSION}"))
        .build()
        .map_err(Into::into)
}

fn release_to_entry(rel: &GitHubRelease, cur_ver: &str, cur_ed: &str) -> Option<ReleaseEntry> {
    if rel.draft {
        return None;
    }
    let tag = rel.tag_name.trim();
    if tag.is_empty() {
        return None;
    }
    let (edition, version) = parse_tag_edition_version(tag);
    let mut chosen: Option<&GitHubAsset> = None;
    let mut checksum: Option<&GitHubAsset> = None;
    for asset in &rel.assets {
        let low = asset.name.to_ascii_lowercase();
        if low == "sha256sums.txt" {
            checksum = Some(asset);
        } else if low.ends_with("-win64.zip") {
            chosen = Some(asset);
        }
    }
    if chosen.is_none() {
        chosen = rel
            .assets
            .iter()
            .find(|a| {
                let low = a.name.to_ascii_lowercase();
                low.ends_with(".zip") && !low.contains("-update.zip")
            });
    }
    let asset = chosen?;
    if is_windows_launcher_only(tag, &asset.name) {
        return None;
    }
    Some(ReleaseEntry {
        tag: tag.to_owned(),
        installed: edition == cur_ed && version == cur_ver,
        version,
        edition,
        prerelease: rel.prerelease,
        name: rel.name.clone().unwrap_or_else(|| format!("Sherex {tag}")),
        published: rel.published_at.clone().unwrap_or_default(),
        notes: rel.body.clone().unwrap_or_default(),
        url: rel.html_url.clone(),
        asset_url: asset.browser_download_url.clone(),
        asset_name: asset.name.clone(),
        asset_size: asset.size,
        checksums_url: checksum.map(|c| c.browser_download_url.clone()).unwrap_or_default(),
    })
}

pub fn list_releases(root: &Path, timeout_secs: u64, cur_ver: Option<&str>, cur_ed: Option<&str>) -> Result<Vec<ReleaseEntry>> {
    let (det_ver, det_ed) = detect_installed_version_edition(root);
    let cv = cur_ver.unwrap_or(&det_ver);
    let ce = cur_ed.unwrap_or(&det_ed).to_ascii_lowercase();
    let client = http_client(timeout_secs.max(15))?;
    let url = format!("https://api.github.com/repos/{REPO}/releases?per_page=100");
    let resp = client
        .get(&url)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .send()
        .context("Could not check for updates on GitHub")?;
    ensure!(resp.status().is_success(), "GitHub responded HTTP {}", resp.status());
    let body = resp.text()?;
    let releases: Vec<GitHubRelease> = serde_json::from_str(&body)?;
    Ok(releases
        .iter()
        .filter_map(|r| release_to_entry(r, cv, &ce))
        .collect())
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct CompatManifest {
    rules: Vec<CompatRule>,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct CompatRule {
    when: CompatWhen,
    version: String,
    why_pt: String,
    why_en: String,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct CompatWhen {
    vendor: Option<String>,
    gpu: Vec<String>,
    min_vram_gb: Option<f64>,
    max_vram_gb: Option<f64>,
    min_ram_gb: Option<f64>,
    max_ram_gb: Option<f64>,
    min_cores: Option<usize>,
    max_cores: Option<usize>,
    max_launcher_version: Option<String>,
}

fn match_compat(base: &Path) -> Option<CompatRule> {
    let text = fs::read_to_string(base.join("sherex-compat.json")).ok()?;
    let manifest: CompatManifest = serde_json::from_str(&text).ok()?;
    let hw = crate::hardware::detect();
    let gpu = hw.gpu.clone().unwrap_or_default();
    let gpu_low = gpu.to_ascii_lowercase();
    let vendor = if gpu_low.contains("amd") || gpu_low.contains("radeon") || gpu_low.contains("radv") {
        "amd"
    } else if gpu_low.contains("nvidia") || gpu_low.contains("geforce") || gpu_low.contains("rtx") {
        "nvidia"
    } else if gpu_low.contains("intel") || gpu_low.contains("arc") {
        "intel"
    } else {
        ""
    };
    let vram_gb = hw.vram() as f64 / (1u64 << 30) as f64;
    let ram_gb = hw.ram_bytes as f64 / (1u64 << 30) as f64;
    let cores = hw.logical_cores();

    for rule in manifest.rules {
        if rule.when.max_launcher_version.is_some() {
            continue;
        }
        let target_v = rule.when.gpu.first().map(|_| ()).map_or(rule.version.trim(), |_| rule.version.trim());
        if !target_v.is_empty() && is_windows_launcher_only(target_v, "") {
            continue;
        }
        if let Some(ref req_v) = rule.when.vendor
            && !req_v.is_empty()
            && !req_v.eq_ignore_ascii_case(vendor)
        {
            continue;
        }
        if !rule.when.gpu.is_empty() && !rule.when.gpu.iter().any(|g| gpu_low.contains(&g.to_ascii_lowercase())) {
            continue;
        }
        if rule.when.min_vram_gb.is_some_and(|m| vram_gb <= 0.0 || vram_gb < m) {
            continue;
        }
        if rule.when.max_vram_gb.is_some_and(|m| vram_gb <= 0.0 || vram_gb > m) {
            continue;
        }
        if rule.when.min_ram_gb.is_some_and(|m| ram_gb <= 0.0 || ram_gb < m) {
            continue;
        }
        if rule.when.max_ram_gb.is_some_and(|m| ram_gb <= 0.0 || ram_gb > m) {
            continue;
        }
        if rule.when.min_cores.is_some_and(|m| cores < m) {
            continue;
        }
        if rule.when.max_cores.is_some_and(|m| cores > m) {
            continue;
        }
        return Some(rule);
    }
    None
}

pub fn check_update(
    root: &Path,
    base: &Path,
    channel: &str,
    timeout_secs: u64,
    override_ver: Option<&str>,
    override_ed: Option<&str>,
    notify: bool,
    lang: &str,
) -> Result<UpdateInfo> {
    let (det_ver, det_ed) = detect_installed_version_edition(root);
    let cur_ver = override_ver.unwrap_or(&det_ver).to_owned();
    let cur_ed = override_ed.unwrap_or(&det_ed).to_ascii_lowercase();
    ensure!(matches!(cur_ed.as_str(), "amd" | "rdna"), "--edition must be 'amd' or 'rdna' (got '{cur_ed}')");

    let releases = list_releases(root, timeout_secs, Some(&cur_ver), Some(&cur_ed))?;
    let mut candidates: Vec<&ReleaseEntry> = releases
        .iter()
        .filter(|r| r.edition == cur_ed && (channel == "test" || !r.prerelease))
        .collect();
    if candidates.is_empty() {
        candidates = releases.iter().filter(|r| r.edition == cur_ed).collect();
    }
    if candidates.is_empty() {
        candidates = releases.iter().collect();
    }
    ensure!(!candidates.is_empty(), "No release found on GitHub");

    let matched = match_compat(base);
    let (why_pt, why_en, rec_tag) = match matched {
        Some(r) => (r.why_pt, r.why_en, r.version.trim().to_owned()),
        None => (String::new(), String::new(), String::new()),
    };

    let mut recommended = false;
    let target = if !rec_tag.is_empty()
        && let Some(found) = releases.iter().find(|r| r.tag == rec_tag)
    {
        recommended = true;
        found
    } else {
        candidates
            .into_iter()
            .max_by_key(|r| version_key(&r.version))
            .context("No release candidate")?
    };

    let ck = version_key(&cur_ver);
    let lk = version_key(&target.version);
    let downgrade = lk < ck;
    let update_available = lk > ck || (recommended && target.version != cur_ver);

    let info = UpdateInfo {
        current_version: cur_ver,
        latest_version: target.version.clone(),
        update_available,
        release_name: target.name.clone(),
        release_url: target.url.clone(),
        notes: target.notes.clone(),
        asset_url: target.asset_url.clone(),
        asset_name: target.asset_name.clone(),
        asset_size: target.asset_size,
        checksums_url: target.checksums_url.clone(),
        source: "GitHub".into(),
        recommended,
        downgrade,
        why_pt,
        why_en,
        edition: target.edition.clone(),
        current_edition: cur_ed,
        prerelease: target.prerelease,
        suggest_rdna: false,
    };

    if notify && info.update_available {
        let ed = info.edition.to_ascii_uppercase();
        let (title, body) = if lang.starts_with("en") {
            (
                format!("Sherex {ed} update available"),
                format!("Version v{} is available (installed: v{}).", info.latest_version, info.current_version),
            )
        } else {
            (
                format!("Atualização Sherex {ed} disponível"),
                format!("Versão v{} disponível (instalada: v{}).", info.latest_version, info.current_version),
            )
        };
        let _ = std::process::Command::new("notify-send")
            .args(["--app-name=Sherex AMD", "--expire-time=10000", &title, &body])
            .status();
    }

    Ok(info)
}

fn normalize_rel(raw: &str) -> String {
    let s = raw.replace('\\', "/");
    let mut s = s.trim().trim_start_matches("./");
    while let Some(rest) = s.strip_prefix("./") {
        s = rest;
    }
    s.trim_start_matches('/').to_owned()
}

fn is_protected_linux(rel: &str) -> bool {
    let low = normalize_rel(rel).to_ascii_lowercase();
    if low.is_empty() {
        return true;
    }
    if PROTECTED_LINUX_FILES.contains(&low.as_str()) {
        return true;
    }
    if low == "__pycache__" || low.starts_with("__pycache__/") {
        return true;
    }
    if low == "pr-linux-launcher" || low.starts_with("pr-linux-launcher/") {
        return true;
    }
    if low == "tools" || low.starts_with("tools/sherex-plan/") {
        return true;
    }
    !low.contains('/') && low.ends_with(".log")
}

fn is_preserved_user(rel: &str) -> bool {
    let low = normalize_rel(rel).to_ascii_lowercase();
    PRESERVED_USER_FILES.contains(&low.as_str()) || low.starts_with("data/") || low.starts_with("plugins/locales/")
}

fn parse_checksum(text: &str, asset_name: &str) -> Option<String> {
    let target = asset_name.to_ascii_lowercase();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.splitn(2, char::is_whitespace);
        let Some(hash) = parts.next() else { continue };
        let Some(rest) = parts.next() else { continue };
        let fname = rest.trim().trim_start_matches('*');
        if hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            let base = Path::new(fname).file_name().and_then(|n| n.to_str()).unwrap_or(fname);
            if base.eq_ignore_ascii_case(&target) || fname.eq_ignore_ascii_case(&target) {
                return Some(hash.to_ascii_lowercase());
            }
        }
    }
    None
}

fn read_manifest_lines(path: &Path) -> BTreeSet<String> {
    let Ok(text) = fs::read_to_string(path) else {
        return BTreeSet::new();
    };
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(normalize_rel)
        .filter(|s| !s.is_empty())
        .collect()
}

pub struct UpdateOptions<'a> {
    pub root: &'a Path,
    pub base: &'a Path,
    pub cache_dir: Option<&'a Path>,
    pub channel: &'a str,
    pub timeout_secs: u64,
    pub override_ver: Option<&'a str>,
    pub override_ed: Option<&'a str>,
    pub tag: Option<&'a str>,
    pub force: bool,
    pub allow_downgrade: bool,
    pub allow_edition_switch: bool,
    pub clean_cache: bool,
    pub progress: bool,
    pub notify: bool,
    pub lang: &'a str,
}

pub fn install_update(opts: &UpdateOptions<'_>) -> Result<UpdateResult> {
    let (det_ver, det_ed) = detect_installed_version_edition(opts.root);
    let cur_ver = opts.override_ver.unwrap_or(&det_ver).to_owned();
    let cur_ed = opts.override_ed.unwrap_or(&det_ed).to_ascii_lowercase();

    let info = if let Some(tag) = opts.tag {
        ensure!(
            !is_windows_launcher_only(tag, ""),
            "Release '{tag}' is Windows-only (launcher bridge) and does not apply to Linux."
        );
        let releases = list_releases(opts.root, opts.timeout_secs, Some(&cur_ver), Some(&cur_ed))?;
        let chosen = releases
            .into_iter()
            .find(|r| r.tag == tag)
            .with_context(|| format!("No release '{tag}' found on GitHub"))?;
        let downgrade = version_key(&chosen.version) < version_key(&cur_ver);
        UpdateInfo {
            current_version: cur_ver,
            latest_version: chosen.version,
            update_available: true,
            release_name: chosen.name,
            release_url: chosen.url,
            notes: chosen.notes,
            asset_url: chosen.asset_url,
            asset_name: chosen.asset_name,
            asset_size: chosen.asset_size,
            checksums_url: chosen.checksums_url,
            source: "GitHub".into(),
            recommended: false,
            downgrade,
            why_pt: String::new(),
            why_en: String::new(),
            edition: chosen.edition,
            current_edition: cur_ed,
            prerelease: chosen.prerelease,
            suggest_rdna: false,
        }
    } else {
        let info = check_update(
            opts.root,
            opts.base,
            opts.channel,
            opts.timeout_secs,
            opts.override_ver,
            opts.override_ed,
            false,
            opts.lang,
        )?;
        let skipped = if !info.update_available && !opts.force {
            Some("up-to-date".to_owned())
        } else if info.downgrade && !opts.allow_downgrade {
            Some("downgrade-requires-flag".to_owned())
        } else if info.edition != info.current_edition && !opts.allow_edition_switch {
            Some("edition-switch-requires-flag".to_owned())
        } else {
            None
        };
        if let Some(reason) = skipped {
            return Ok(UpdateResult {
                info,
                updated: false,
                skipped_reason: Some(reason),
                installed_vodka_exe: false,
                installed_launcher_exe: false,
                pruned_files: 0,
                cache_cleaned: false,
                cache_freed_bytes: 0,
                planner_version: CURRENT_VERSION.to_owned(),
                planner_outdated: false,
            });
        }
        info
    };

    ensure!(!info.asset_url.is_empty(), "Release v{} has no downloadable asset", info.latest_version);
    validate_download_url(&info.asset_url)?;

    let client = http_client(opts.timeout_secs.max(60))?;
    let expected_sha = if !info.checksums_url.is_empty() {
        validate_download_url(&info.checksums_url)?;
        if opts.progress {
            eprintln!("[checking] Fetching checksums for v{}… (0%)", info.latest_version);
        }
        let csum_text = client.get(&info.checksums_url).send()?.text()?;
        Some(
            parse_checksum(&csum_text, &info.asset_name)
                .with_context(|| format!("SHA256SUMS.txt missing hash for {}", info.asset_name))?,
        )
    } else {
        None
    };

    fs::create_dir_all(opts.root)?;
    let stage_parent = opts.root.join(".sherex-update-tmp");
    fs::create_dir_all(&stage_parent)?;
    let tmp_dir = TempDir::new_in(&stage_parent)?;
    let archive_path = tmp_dir.path().join(&info.asset_name);

    {
        let mut resp = client.get(&info.asset_url).send()?;
        ensure!(resp.status().is_success(), "HTTP {} downloading {}", resp.status(), info.asset_url);
        let total = resp.content_length().or(info.asset_size).unwrap_or(0);
        ensure!(total <= MAX_ARCHIVE_BYTES, "Update archive exceeds size limit");

        let mut out_file = fs::File::create(&archive_path)?;
        let mut hasher = Sha256::new();
        let mut downloaded = 0u64;
        let mut buf = [0u8; 256 * 1024];
        let mut last_emit = Instant::now() - Duration::from_secs(1);

        loop {
            let n = resp.read(&mut buf)?;
            if n == 0 {
                break;
            }
            downloaded += n as u64;
            ensure!(downloaded <= MAX_ARCHIVE_BYTES, "Update archive exceeds size limit");
            hasher.update(&buf[..n]);
            out_file.write_all(&buf[..n])?;
            if opts.progress && last_emit.elapsed() >= Duration::from_millis(350) {
                last_emit = Instant::now();
                if total > 0 {
                    let pct = ((downloaded * 100) / total).min(100);
                    eprintln!("[downloading] Downloading Sherex v{}… ({pct}%)", info.latest_version);
                }
            }
        }
        out_file.flush()?;
        let actual: String = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect();
        if let Some(exp) = expected_sha {
            ensure!(actual == exp, "SHA-256 mismatch for {}: expected {exp}, got {actual}", info.asset_name);
        }
    }

    let manifest_path = opts.root.join("sherex-files.txt");
    let old_manifest = read_manifest_lines(&manifest_path);

    let file = fs::File::open(&archive_path)?;
    let mut archive = ZipArchive::new(file)?;
    let mut file_indices = Vec::new();
    let mut first_segments = BTreeSet::new();
    let mut has_root_level_file = false;

    for i in 0..archive.len() {
        let entry = archive.by_index(i)?;
        if entry.is_dir() {
            continue;
        }
        let norm = entry.name().replace('\\', "/");
        let trimmed = norm.trim_start_matches('/');
        if let Some((top, _)) = trimmed.split_once('/') {
            first_segments.insert(top.to_owned());
        } else {
            has_root_level_file = true;
        }
        file_indices.push(i);
    }

    let prefix = if !has_root_level_file && first_segments.len() == 1 {
        format!("{}/", first_segments.iter().next().unwrap())
    } else {
        String::new()
    };

    let mut installed_vodka = false;
    let mut installed_launcher = false;
    let root_canon = opts.root.canonicalize()?;

    for (pos, idx) in file_indices.iter().enumerate() {
        let mut entry = archive.by_index(*idx)?;
        ensure!(entry.size() <= MAX_MEMBER_BYTES, "Archive member {} exceeds size limit", entry.name());
        if let Some(mode) = entry.unix_mode() {
            ensure!((mode & 0o170000) != 0o120000, "Symlink not allowed in ZIP: {}", entry.name());
        }
        let raw = entry.name().replace('\\', "/");
        let stripped = raw.trim_start_matches('/');
        let rel = stripped.strip_prefix(&prefix).unwrap_or(stripped);
        let rel = normalize_rel(rel);
        ensure!(!rel.is_empty(), "Invalid ZIP entry");
        for comp in Path::new(&rel).components() {
            ensure!(matches!(comp, Component::Normal(_)), "Unsafe ZIP entry path: {}", entry.name());
        }
        if is_protected_linux(&rel) {
            continue;
        }
        let dest = opts.root.join(&rel);
        if dest.exists() && is_preserved_user(&rel) {
            continue;
        }
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        let parent = dest.parent().unwrap_or(opts.root);
        ensure!(parent.canonicalize()?.starts_with(&root_canon), "Path escapes root: {rel}");
        let mut tmp_out = NamedTempFile::new_in(parent)?;
        std::io::copy(&mut entry, &mut tmp_out)?;
        tmp_out.flush()?;
        tmp_out.persist(&dest).map_err(|e| e.error)?;

        let rel_low = rel.to_ascii_lowercase();
        if rel_low == "vodka.exe" {
            installed_vodka = true;
        } else if rel_low == "sherex-launcher.exe" {
            installed_launcher = true;
        }
        if opts.progress && (pos + 1 == file_indices.len() || pos % 50 == 0) {
            let pct = ((pos + 1) * 100) / file_indices.len().max(1);
            eprintln!("[extracting] Extracting files… ({pct}%)");
        }
    }

    drop(archive);
    drop(tmp_dir);
    let _ = fs::remove_dir(&stage_parent);

    let new_manifest = read_manifest_lines(&manifest_path);
    let mut pruned_files = 0usize;
    if !old_manifest.is_empty() && !new_manifest.is_empty() {
        let new_low: HashMap<String, ()> = new_manifest.iter().map(|p| (p.to_ascii_lowercase(), ())).collect();
        for old_rel in &old_manifest {
            if new_low.contains_key(&old_rel.to_ascii_lowercase())
                || is_protected_linux(old_rel)
                || is_preserved_user(old_rel)
            {
                continue;
            }
            let cand = opts.root.join(old_rel);
            if cand.is_file() && fs::remove_file(&cand).is_ok() {
                pruned_files += 1;
            }
        }
    }

    let ver_file = opts.root.join(".sherex-version");
    if ver_file.is_file() || !manifest_path.is_file() {
        let _ = fs::write(&ver_file, format!("{}\n", info.latest_version));
    }

    let (cache_cleaned, cache_freed_bytes) = if opts.clean_cache
        && let Some(cd) = opts.cache_dir
        && let Ok(rep) = crate::cleanup::clean_cache(cd, false)
    {
        (rep.cleaned, rep.freed_bytes)
    } else {
        (false, 0)
    };

    if opts.notify {
        let ed = info.edition.to_ascii_uppercase();
        let (title, body) = if opts.lang.starts_with("en") {
            ("Sherex AMD updated".to_owned(), format!("Updated to Sherex {ed} v{}.", info.latest_version))
        } else {
            ("Sherex AMD atualizado".to_owned(), format!("Atualizado para Sherex {ed} v{}.", info.latest_version))
        };
        let _ = std::process::Command::new("notify-send")
            .args(["--app-name=Sherex AMD", "--expire-time=10000", &title, &body])
            .status();
    }

    Ok(UpdateResult {
        info,
        updated: true,
        skipped_reason: None,
        installed_vodka_exe: installed_vodka,
        installed_launcher_exe: installed_launcher,
        pruned_files,
        cache_cleaned,
        cache_freed_bytes,
        planner_version: CURRENT_VERSION.to_owned(),
        planner_outdated: false,
    })
}
