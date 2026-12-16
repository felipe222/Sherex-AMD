//! Sherex AMD: "Limpeza total": every folder and file the Sherex keeps outside the game,
//! removed in one go, for a clean start after a bug (no hunting folder by folder).
//!
//! Removed: the shader and pipeline caches, the logs, the launcher's settings (the game folder
//! is kept), the title's settings.ini and temp files, and what the old Sherex scripts left
//! beside the program (logs, cache, jogo.txt, *.bak). Saves (the title's `saves`/`storage` and
//! the launcher's save library) stay unless `keep_saves` is false. The program's own files and
//! the game's files are never touched, nor `webview/` (the launcher's window uses it).

use std::{
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Result, bail};
use serde::Serialize;

use crate::config::Config;

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    /// What was removed (paths).
    pub removed: Vec<String>,
    /// What could not be removed, with the reason.
    pub failed: Vec<String>,
    /// Bytes freed.
    pub freed: u64,
}

/// Sherex AMD 2.0: the cache's generation: a launcher whose config has an older one asks to clean
/// the cache and prepare the shaders again (a new engine and translator: what the old ones left is
/// of no use and holds the disk), once.
pub const CACHE_EPOCH: u32 = 2;
/// Sherex AMD 2.0: left in the launcher's folder when an update was confirmed: the next start
/// cleans the cache and prepares the shaders without asking again.
const CLEAN_MARK: &str = "limpar-cache-pendente.txt";

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CacheCheck {
    /// An update confirmed with the clean: do it now, unasked.
    pub mark: bool,
    /// The config's cache generation is older than [`CACHE_EPOCH`].
    pub old_epoch: bool,
    /// The cache folder holds anything.
    pub has_cache: bool,
    pub epoch: u32,
}

/// Sherex AMD 2.0: an update was confirmed with the cache's clean ([`CLEAN_MARK`]).
pub fn mark_clean(base: &Path) -> Result<()> {
    fs::create_dir_all(base)?;
    fs::write(base.join(CLEAN_MARK), "O launcher do Sherex AMD apaga o cache e prepara os shaders na próxima abertura (atualização confirmada).\r\n")?;
    Ok(())
}

pub fn cache_check(config: &Config, base: &Path) -> CacheCheck {
    let has_cache = fs::read_dir(&config.paths.cache_dir).is_ok_and(|mut d| d.next().is_some());
    CacheCheck {
        mark: base.join(CLEAN_MARK).is_file(),
        old_epoch: config.launch.cache_epoch < CACHE_EPOCH,
        has_cache,
        epoch: CACHE_EPOCH,
    }
}

/// Sherex AMD 2.0: the shader and pipeline caches removed (the cache folder and the old leftovers
/// beside the program), and the update's mark; saves and settings stay.
pub fn clean_cache(config: &Config, base: &Path) -> Result<Report> {
    let running = crate::pcsetup::processes();
    if let Some(name) = BUSY.iter().find(|n| running.iter().any(|r| r == *n)) {
        bail!("Feche o jogo antes de limpar o cache ({name} ainda está aberto).");
    }
    let program = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_owned));
    let local = std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("sherex-amd"));
    let guarded: Vec<PathBuf> = [Some(config.paths.game_dir.clone()), program.clone()].into_iter().flatten().collect();
    let mut report = Report::default();
    let mut targets = vec![config.paths.cache_dir.clone()];
    if let Some(l) = &local {
        targets.push(l.join("cache"));
    }
    if let Some(p) = &program {
        targets.push(p.join("cache"));
    }
    targets.dedup();
    for target in targets {
        if target.as_os_str().is_empty()
            || target.parent().is_none_or(|p| p.parent().is_none())
            || guarded.iter().any(|g| !g.as_os_str().is_empty() && g.starts_with(&target))
        {
            continue;
        }
        let Ok(meta) = fs::symlink_metadata(&target) else { continue };
        let bytes = size_of(&target);
        let done = if meta.is_dir() { fs::remove_dir_all(&target) } else { fs::remove_file(&target) };
        match done {
            Ok(()) => {
                report.freed += bytes;
                report.removed.push(target.display().to_string());
            }
            Err(e) => report.failed.push(format!("{}: {e}", target.display())),
        }
    }
    let _ = fs::create_dir_all(&config.paths.cache_dir);
    let _ = fs::remove_file(base.join(CLEAN_MARK));
    Ok(report)
}

/// The processes that must not be running while their files go.
const BUSY: [&str; 4] = ["vodka.exe", "vodka-nvidia.exe", "game_scarlett_master.exe", "larp.exe"];

/// What to remove for `config`, with the launcher's folder `base` and the program's folder
/// `program` (where sherex-launcher.exe is).
pub fn targets(config: &Config, base: &Path, program: Option<&Path>, local: Option<&Path>, keep_saves: bool) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    let mut add = |p: PathBuf| {
        if !p.as_os_str().is_empty() && !out.contains(&p) {
            out.push(p);
        }
    };
    let data_dirs = {
        let mut d = vec![config.paths.data_dir.clone()];
        if let Some(l) = local {
            d.push(l.join("data"));
        }
        d
    };
    add(config.paths.cache_dir.clone());
    if let Some(l) = local {
        add(l.join("cache"));
        add(l.join("logs"));
        add(l.join("jogo.txt"));
    }
    for data in &data_dirs {
        if data.as_os_str().is_empty() {
            continue;
        }
        if keep_saves {
            add(crate::settings::path(data));
            add(data.join("7952987A").join("temp"));
        } else {
            add(data.clone());
        }
    }
    add(base.join("logs"));
    add(base.join("sherex-compat.json"));
    add(base.join("launcher-config.json"));
    if !keep_saves {
        add(base.join("saves-biblioteca"));
    }
    if let Some(p) = program {
        add(p.join("logs"));
        add(p.join("cache"));
        add(p.join("jogo.txt"));
        if !keep_saves {
            add(p.join("data"));
        }
        if let Ok(entries) = fs::read_dir(p) {
            for e in entries.flatten() {
                let name = e.file_name().to_string_lossy().to_ascii_lowercase();
                if name.ends_with(".bak") && e.path().is_file() {
                    add(e.path());
                }
            }
        }
    }
    out
}

fn size_of(path: &Path) -> u64 {
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => fs::read_dir(path)
            .map(|r| r.flatten().map(|e| size_of(&e.path())).sum())
            .unwrap_or(0),
        Ok(m) => m.len(),
        Err(_) => 0,
    }
}

/// Removes every target; the launcher's settings are written again with only the game folder
/// and the program kept, so the next start finds the game.
pub fn run(config: &Config, base: &Path, keep_saves: bool) -> Result<Report> {
    let running = crate::pcsetup::processes();
    if let Some(name) = BUSY.iter().find(|n| running.iter().any(|r| r == *n)) {
        bail!("Feche o jogo antes da limpeza ({name} ainda está aberto).");
    }
    let program = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_owned));
    let local = std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("sherex-amd"));
    let mut report = Report::default();
    // Never a folder that holds the game or the program, nor a drive's root.
    let guarded: Vec<PathBuf> = [Some(config.paths.game_dir.clone()), program.clone()].into_iter().flatten().collect();
    for target in targets(config, base, program.as_deref(), local.as_deref(), keep_saves) {
        if target.parent().is_none_or(|p| p.parent().is_none())
            || guarded.iter().any(|g| !g.as_os_str().is_empty() && g.starts_with(&target))
        {
            report.failed.push(format!("{}: protegido (pasta do jogo ou do programa)", target.display()));
            continue;
        }
        let Ok(meta) = fs::symlink_metadata(&target) else { continue };
        let bytes = size_of(&target);
        let done = if meta.is_dir() { fs::remove_dir_all(&target) } else { fs::remove_file(&target) };
        match done {
            Ok(()) => {
                report.freed += bytes;
                report.removed.push(target.display().to_string());
            }
            Err(e) => report.failed.push(format!("{}: {e}", target.display())),
        }
    }
    // A clean configuration, keeping where the game and the program are.
    let mut fresh = Config::initial(base);
    fresh.paths.game_dir = config.paths.game_dir.clone();
    if !config.paths.larp_exe.as_os_str().is_empty() {
        fresh.paths.larp_exe = config.paths.larp_exe.clone();
    }
    if let Err(e) = fresh.save(base) {
        report.failed.push(format!("launcher-config.json: {e:#}"));
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(root: &Path) -> Config {
        let mut c = Config::initial(root);
        c.paths.data_dir = root.join("local").join("data");
        c.paths.cache_dir = root.join("local").join("cache");
        c
    }

    #[test]
    fn saves_are_kept_unless_asked() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path();
        let c = config(root);
        let base = root.join("roaming");
        let local = root.join("local");
        let keep = targets(&c, &base, None, Some(&local), true);
        assert!(keep.contains(&local.join("cache")));
        assert!(keep.contains(&local.join("data").join("7952987A").join("settings.ini")));
        assert!(!keep.contains(&local.join("data")));
        assert!(!keep.contains(&base.join("saves-biblioteca")));
        assert!(!keep.iter().any(|p| p.ends_with("webview")));
        let all = targets(&c, &base, None, Some(&local), false);
        assert!(all.contains(&local.join("data")));
        assert!(all.contains(&base.join("saves-biblioteca")));
    }

    #[test]
    fn the_program_folder_loses_only_leftovers() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("prog");
        fs::create_dir_all(&p).unwrap();
        fs::write(p.join("vodka.exe"), b"x").unwrap();
        fs::write(p.join("vodka-old.exe.bak"), b"x").unwrap();
        let c = config(t.path());
        let list = targets(&c, &t.path().join("roaming"), Some(&p), None, true);
        assert!(list.contains(&p.join("vodka-old.exe.bak")));
        assert!(!list.contains(&p.join("vodka.exe")));
        assert!(!list.contains(&p.join("data")));
    }
}
