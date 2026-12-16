//! Sherex AMD: the launcher's shortcut on the desktop. Made the first time the launcher opens
//! (after the zip is extracted), moved to the new place when the launcher is extracted elsewhere,
//! and never made again once the player removes it in the launcher (rail: "Atalho na área de
//! trabalho"). The choice is kept in `desktop-shortcut.txt` in the launcher's folder of settings.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

const STATE: &str = "desktop-shortcut.txt";

fn name() -> &'static str {
    if crate::updater::rdna_edition() { "Sherex RDNA.lnk" } else { "Sherex AMD.lnk" }
}

/// The desktop folder (OneDrive's when Windows moved it there). Read as UTF-8: in the console's own
/// code page a Portuguese Windows' "Área de Trabalho" came back broken and no shortcut was made.
fn desktop() -> Option<PathBuf> {
    let out = crate::process::command("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", "[Console]::OutputEncoding=[Text.Encoding]::UTF8; [Environment]::GetFolderPath('Desktop')"])
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    (!text.is_empty()).then(|| PathBuf::from(text)).filter(|p| p.is_dir())
}

fn ps_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

fn make(link: &Path, exe: &Path) -> Result<()> {
    let dir = exe.parent().context("The launcher has no folder")?;
    let script = format!(
        "$s=(New-Object -ComObject WScript.Shell).CreateShortcut({}); $s.TargetPath={}; $s.WorkingDirectory={}; $s.IconLocation={}; $s.Description='Sherex'; $s.Save()",
        ps_quote(&link.to_string_lossy()),
        ps_quote(&exe.to_string_lossy()),
        ps_quote(&dir.to_string_lossy()),
        ps_quote(&format!("{},0", exe.to_string_lossy())),
    );
    let status = crate::process::command("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .status()
        .context("Starting PowerShell")?;
    if !status.success() || !link.is_file() {
        bail!("Não deu para criar o atalho na área de trabalho.");
    }
    Ok(())
}

/// At start: the shortcut made the first time, and pointed at this launcher when it was
/// extracted to another folder; nothing once the player removed it.
pub fn at_start(base: &Path) {
    let Ok(exe) = std::env::current_exe() else { return };
    let state = std::fs::read_to_string(base.join(STATE)).unwrap_or_default();
    let state = state.trim();
    if state == "off" {
        return;
    }
    let made_for = state.strip_prefix("on ").map(PathBuf::from);
    let Some(desktop) = desktop() else { return };
    let link = desktop.join(name());
    if made_for.as_deref() == Some(exe.as_path()) && link.is_file() {
        return;
    }
    // Removed by hand on the desktop after it was made: the player's choice, kept.
    if made_for.as_deref() == Some(exe.as_path()) && !link.is_file() {
        let _ = std::fs::write(base.join(STATE), "off");
        return;
    }
    if make(&link, &exe).is_ok() {
        let _ = std::fs::write(base.join(STATE), format!("on {}", exe.display()));
    }
}

/// Whether the shortcut is on the desktop.
pub fn exists() -> bool {
    desktop().is_some_and(|d| d.join(name()).is_file())
}

/// Puts the shortcut on the desktop (`on`) or takes it away, and keeps the choice.
pub fn set(base: &Path, on: bool) -> Result<bool> {
    let desktop = desktop().context("Não achei a pasta da área de trabalho.")?;
    let link = desktop.join(name());
    if on {
        let exe = std::env::current_exe().context("Locating the launcher")?;
        make(&link, &exe)?;
        std::fs::write(base.join(STATE), format!("on {}", exe.display())).ok();
    } else {
        if link.is_file() {
            std::fs::remove_file(&link).context("Removendo o atalho")?;
        }
        std::fs::write(base.join(STATE), "off").ok();
    }
    Ok(link.is_file())
}
