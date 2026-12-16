//! Sherex AMD: the players' logs, kept one file a session and sent to the Sherex developer.
//!
//! Each Play or shader preparation writes its own log in `logs/sessoes/` (the latest
//! `KEEP` stay), besides `launcher.log`. When it ends, and while `share_logs` is on (the
//! rail's switch, on by default), the log goes with a summary of the PC (card, memory,
//! processors, Windows, driver, Sherex version, how it ended) to the Discord webhook
//! `sherex-compat.json` names (`logWebhook`), or the one this build was made with
//! (`SHEREX_LOG_WEBHOOK`). The Windows user and computer names are taken out first; an
//! install is told apart by a random id, not by anything about its owner.

use std::{
    fs::{self, File, OpenOptions},
    io::{Cursor, Write as _},
    path::{Path, PathBuf},
    thread,
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use reqwest::blocking::Client;
use sha2::{Digest, Sha256};

const DIR: &str = "sessoes";
const KEEP: usize = 30;
/// Discord takes 10 MB a message from a webhook; the zip stays under it.
const MAX_ZIP: usize = 9 * 1024 * 1024;

/// A session's own log: `logs/sessoes/<date>-<time>-<what>.log`.
pub fn begin(logs: &Path, what: &str) -> Option<(PathBuf, File)> {
    let dir = logs.join(DIR);
    fs::create_dir_all(&dir).ok()?;
    prune(&dir);
    let path = dir.join(format!("{}-{what}.log", local_stamp()));
    let file = OpenOptions::new().create(true).append(true).open(&path).ok()?;
    Some((path, file))
}

/// Keeps the latest `KEEP` session logs.
fn prune(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    let mut logs: Vec<PathBuf> =
        entries.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.extension().is_some_and(|x| x == "log")).collect();
    logs.sort();
    let extra = logs.len().saturating_sub(KEEP - 1);
    for old in &logs[..extra] {
        let _ = fs::remove_file(old);
    }
}

#[cfg(windows)]
pub(crate) fn local_stamp() -> String {
    // SAFETY: GetLocalTime fills the structure it returns.
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    format!("{:04}{:02}{:02}-{:02}{:02}{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond)
}

#[cfg(not(windows))]
pub(crate) fn local_stamp() -> String {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()).to_string()
}

/// Where logs go: this build's webhook, else the manifest's; none when neither is a Discord webhook.
fn webhook(base: &Path) -> Option<String> {
    let built = option_env!("SHEREX_LOG_WEBHOOK").unwrap_or("").trim().to_owned();
    let url = if built.is_empty() { crate::compat::load(base)?.log_webhook.trim().to_owned() } else { built };
    is_discord_webhook(&url).then_some(url)
}

fn is_discord_webhook(url: &str) -> bool {
    ["https://discord.com/api/webhooks/", "https://discordapp.com/api/webhooks/", "https://ptb.discord.com/api/webhooks/"]
        .iter()
        .any(|prefix| url.starts_with(prefix) && url.len() > prefix.len() + 10)
}

/// This install's random id (kept beside the launcher's settings).
fn install_id(base: &Path) -> String {
    let path = base.join("sherex-install-id.txt");
    if let Ok(id) = fs::read_to_string(&path)
        && id.trim().len() == 12
    {
        return id.trim().to_owned();
    }
    let mut hasher = Sha256::new();
    hasher.update(format!("{:?}{}{:p}", std::time::SystemTime::now(), std::process::id(), &path));
    let id: String = hasher.finalize().iter().take(6).map(|b| format!("{b:02x}")).collect();
    let _ = fs::write(&path, &id);
    id
}

/// `text` without the Windows user's folder, user name and computer name.
pub(crate) fn anonymize(text: &str) -> String {
    let mut text = text.to_owned();
    for (var, stand_in) in [("USERPROFILE", "%USERPROFILE%"), ("USERNAME", "<user>"), ("COMPUTERNAME", "<pc>")] {
        if let Ok(value) = std::env::var(var)
            && value.len() >= 3
        {
            text = text.replace(&value, stand_in);
            if var == "USERPROFILE" {
                text = text.replace(&value.replace('\\', "/"), stand_in);
            }
        }
    }
    text
}

/// The first `head` and the last `tail` bytes of `text` (on char boundaries), with a note between.
fn ends(text: &str, head: usize, tail: usize) -> String {
    if text.len() <= head + tail {
        return text.to_owned();
    }
    let mut a = head;
    while !text.is_char_boundary(a) {
        a -= 1;
    }
    let mut b = text.len() - tail;
    while !text.is_char_boundary(b) {
        b += 1;
    }
    format!("{}\n[... {} MB do meio do log omitidos ...]\n{}", &text[..a], (b - a) >> 20, &text[b..])
}

fn zip(log: &str, name: &str, text: &str, pipelines: Option<&[u8]>) -> Result<Vec<u8>> {
    use zip::write::SimpleFileOptions;
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    writer.start_file(name, options)?;
    writer.write_all(text.as_bytes())?;
    writer.start_file("sessao.log", options)?;
    writer.write_all(log.as_bytes())?;
    // Sherex AMD 1.17: the game's pipelines this game added to the list (`pipeshare`).
    if let Some(bytes) = pipelines {
        writer.start_file("pipelines-novos.bin", options)?;
        writer.write_all(bytes)?;
    }
    Ok(writer.finish()?.into_inner())
}

/// The session's log and a text beside it (`name`: its summary, or a crash report), zipped under
/// `MAX_ZIP` (the middle of a long log left out).
pub(crate) fn package(log: &str, name: &str, text: &str) -> Result<Vec<u8>> {
    package_with(log, name, text, None)
}

/// As [`package`], with the game's new pipelines (`pipeshare`) beside the log where they fit.
fn package_with(log: &str, name: &str, text: &str, pipelines: Option<&[u8]>) -> Result<Vec<u8>> {
    let mut keep = 64usize << 20;
    loop {
        let bytes = zip(&ends(log, keep / 8, keep - keep / 8), name, text, pipelines)?;
        if bytes.len() <= MAX_ZIP || keep < (1 << 20) {
            return Ok(bytes);
        }
        keep /= 2;
    }
}

pub struct Ended<'a> {
    pub what: &'a str,
    pub outcome: &'a str,
    pub failed: bool,
}

pub(crate) fn summary(base: &Path, ended: &Ended) -> String {
    let pc = crate::compat::Pc::detect();
    let hardware = crate::hardware::detect();
    let os = serde_json::to_value(&hardware).ok().and_then(|v| v["os"].as_str().map(str::to_owned)).unwrap_or_default();
    anonymize(&format!(
        "Sherex AMD {version} · {what} · {state}\n\
         {gpu} ({vram:.0} GB) · RAM {ram:.0} GB · {cores} threads · {os}\n\
         driver {driver} · instalação {id}\n\
         {outcome}",
        version = crate::updater::CURRENT_VERSION,
        what = ended.what,
        state = if ended.failed { "ERRO" } else { "ok" },
        gpu = if pc.gpu.is_empty() { "placa desconhecida" } else { &pc.gpu },
        vram = pc.vram_gb,
        ram = pc.ram_gb,
        cores = pc.cores,
        driver = crate::hardware::gpu_driver_identity(),
        id = install_id(base),
        outcome = ended.outcome,
    ))
}

/// Sends the session log at `path` in the background, when sharing is on and there is a webhook.
/// Sherex AMD 1.17: with `pipelines` (the cache's list of the game's pipelines, after a game), what
/// the game added to it goes too (`pipeshare`).
pub fn share(base: PathBuf, share_logs: bool, path: PathBuf, what: String, outcome: String, failed: bool, pipelines: Option<PathBuf>) {
    if !share_logs {
        return;
    }
    thread::spawn(move || {
        let ended = Ended { what: &what, outcome: &outcome, failed };
        let result = send(&base, &path, &ended, pipelines.as_deref());
        if let Err(error) = result {
            let _ = OpenOptions::new()
                .append(true)
                .open(&path)
                .and_then(|mut f| writeln!(f, "[launcher] log não enviado: {error:#}"));
        }
    });
}

fn send(base: &Path, path: &Path, ended: &Ended, pipelines: Option<&Path>) -> Result<()> {
    let Some(url) = webhook(base) else { return Ok(()) };
    let log = anonymize(&String::from_utf8_lossy(&fs::read(path).context("Reading the session log")?));
    let delta = pipelines.and_then(|list| crate::pipeshare::delta(base, list));
    let mut summary = summary(base, ended);
    if let Some(d) = &delta {
        summary.push_str(&format!("\npipelines novos: {} ({} KB)", d.records, d.bytes.len() >> 10));
    }
    let zip = package_with(&log, "resumo.txt", &summary, delta.as_ref().map(|d| d.bytes.as_slice()))?;
    let name = path.file_stem().and_then(|s| s.to_str()).unwrap_or("sessao").to_owned() + ".zip";
    let mut content = summary.clone();
    if content.chars().count() > 1900 {
        content = content.chars().take(1900).collect::<String>() + "…";
    }
    let payload = serde_json::json!({
        "username": "Sherex logs",
        "content": format!("```\n{content}\n```"),
        "allowed_mentions": { "parse": [] },
    });

    let boundary = format!("sherex{}", install_id(base));
    let mut body = Vec::with_capacity(zip.len() + 4096);
    write!(
        body,
        "--{boundary}\r\nContent-Disposition: form-data; name=\"payload_json\"\r\nContent-Type: application/json\r\n\r\n{payload}\r\n"
    )?;
    write!(
        body,
        "--{boundary}\r\nContent-Disposition: form-data; name=\"files[0]\"; filename=\"{name}\"\r\nContent-Type: application/zip\r\n\r\n"
    )?;
    body.extend_from_slice(&zip);
    write!(body, "\r\n--{boundary}--\r\n")?;

    let client = Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(120))
        .user_agent(format!("Sherex-AMD-Launcher/{}", crate::updater::CURRENT_VERSION))
        .build()?;
    let response = client
        .post(format!("{url}?wait=true"))
        .header("Content-Type", format!("multipart/form-data; boundary={boundary}"))
        .body(body)
        .send()
        .context("Sending the log")?;
    ensure!(response.status().is_success(), "Discord answered HTTP {}", response.status());
    if let Some(d) = delta {
        crate::pipeshare::sent(base, d.upto);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_discord_webhooks_are_used() {
        assert!(is_discord_webhook("https://discord.com/api/webhooks/123456789/abcdefghij"));
        assert!(!is_discord_webhook("https://example.com/api/webhooks/123456789/abcdefghij"));
        assert!(!is_discord_webhook("http://discord.com/api/webhooks/123456789/abcdefghij"));
        assert!(!is_discord_webhook("https://discord.com/api/webhooks/"));
        assert!(!is_discord_webhook(""));
    }

    #[test]
    fn a_long_log_keeps_its_ends() {
        let log = format!("{}{}{}", "a".repeat(100), "b".repeat(1000), "c".repeat(100));
        let kept = ends(&log, 100, 100);
        assert!(kept.starts_with(&"a".repeat(100)) && kept.ends_with(&"c".repeat(100)));
        assert!(!kept.contains('b') && kept.contains("omitidos"));
        assert_eq!(ends("curto", 100, 100), "curto");
    }

    #[test]
    fn the_package_stays_under_discords_limit() {
        // Bytes that do not compress: the middle has to go.
        let mut x = 1u64;
        let log: String = (0..20 << 20)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                char::from(b'!' + (x % 90) as u8)
            })
            .collect();
        assert!(package(&log, "resumo.txt", "resumo").unwrap().len() <= MAX_ZIP);
    }

    #[test]
    fn the_user_name_is_taken_out() {
        let Ok(user) = std::env::var("USERNAME") else { return };
        if user.len() < 3 {
            return;
        }
        let text = format!(r"C:\Users\{user}\AppData\Local\sherex-amd e {user}");
        let clean = anonymize(&text);
        assert!(!clean.contains(&user), "{clean}");
    }
}
