//! Sherex AMD 2.0.29: TrueKeys (FiveNine/truekeys 0.4.4, GPL-3.0-only), native keyboard and mouse
//! controls: each key sends the game's own control action for the player's state (on foot, each
//! vehicle, menus, the map, the weapon wheel, the phone), the mouse turns the game's own cameras,
//! and button prompts show keycaps. Built here from its source (`downloads\truekeys-0.4.4-src`):
//! the stand-in DLL and the keycap icon library, shipped in the package's `truekeys\` folder.
//!
//! What its own installer does in the game folder, done here when the option is on (and undone when
//! it is off): the game's FidelityFX loader `amd_fidelityfx_loader_xbox.dll` is kept as
//! `amd_fidelityfx_loader_xbox_original.dll` and TrueKeys' DLL takes its place (every call goes on
//! to the original; the engine binds the upscaler calls to its own anyway), the icon library
//! beside it, and `truekeys.ini` (the keys) if there is none yet. The player's `truekeys.ini` is
//! never overwritten, nor removed when the option goes off.
//!
//! TrueKeys uses fixed code addresses of one build of the game: on any other `Game.exe` it is not
//! installed ([`SUPPORTED_GAME`]).

use std::fs;
use std::path::Path;

use anyhow::{Context, Result, bail};
use sha2::{Digest, Sha256};

/// The game's loader TrueKeys stands in for, and where the original is kept.
const LOADER: &str = "amd_fidelityfx_loader_xbox.dll";
const LOADER_ORIGINAL: &str = "amd_fidelityfx_loader_xbox_original.dll";
/// The package's folder and its files.
const FOLDER: &str = "truekeys";
const DLL: &str = "truekeys.dll";
const LIBRARY: &str = "input_icons_truekeys.gfx";
const INI: &str = "truekeys.ini";
/// The game build TrueKeys 0.4.4 supports (its README): SHA-256 of `Game.exe`.
const SUPPORTED_GAME: &str = "e95020b2fa4a721db3df59fdecf75621730ac559d8835252f6c3b658d5a08993";

fn sha256(path: &Path) -> Result<String> {
    let bytes = fs::read(path).with_context(|| format!("Reading {}", path.display()))?;
    Ok(Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect())
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (fs::metadata(a), fs::metadata(b)) {
        (Ok(ma), Ok(mb)) if ma.len() == mb.len() => fs::read(a).ok() == fs::read(b).ok(),
        _ => false,
    }
}

/// Puts TrueKeys in `game_dir` from the package at `root` (`on`), or takes it out (`!on`). Returns
/// what was done, for the session's log; nothing to do is `Ok` with what the folder holds.
pub fn sync(game_dir: &Path, root: &Path, game_exe: &str, on: bool) -> Result<String> {
    let loader = game_dir.join(LOADER);
    let original = game_dir.join(LOADER_ORIGINAL);
    let ours = root.join(FOLDER).join(DLL);
    if !on {
        if !original.is_file() {
            return Ok("off".to_owned());
        }
        // Only a loader that is TrueKeys' goes: if the game's files were verified since, the loader
        // is the game's own again and the kept original is the stale one.
        if loader.is_file() && !same_file(&loader, &original) {
            fs::remove_file(&loader).with_context(|| format!("Removing {}", loader.display()))?;
        }
        if loader.is_file() {
            fs::remove_file(&original).with_context(|| format!("Removing {}", original.display()))?;
        } else {
            fs::rename(&original, &loader).with_context(|| format!("Putting {} back", loader.display()))?;
        }
        let _ = fs::remove_file(game_dir.join(LIBRARY));
        return Ok("off: the game's FidelityFX loader put back (truekeys.ini kept)".to_owned());
    }
    if !ours.is_file() {
        bail!("This package has no {FOLDER}\\{DLL}: TrueKeys is not in this version");
    }
    let exe = game_dir.join(game_exe);
    let hash = sha256(&exe)?;
    if hash != SUPPORTED_GAME {
        bail!(
            "TrueKeys supports one build of the game only (Game.exe SHA-256 {SUPPORTED_GAME}); this one is {hash}: not installed"
        );
    }
    let mut done = Vec::new();
    if !original.is_file() {
        if !loader.is_file() {
            bail!("The game folder has no {LOADER} to stand in for");
        }
        fs::rename(&loader, &original).with_context(|| format!("Keeping {} as {LOADER_ORIGINAL}", loader.display()))?;
        done.push("the game's FidelityFX loader kept as the original");
    }
    if !same_file(&ours, &loader) {
        fs::copy(&ours, &loader).with_context(|| format!("Putting TrueKeys in {}", loader.display()))?;
        done.push("TrueKeys' DLL put in");
    }
    let library = root.join(FOLDER).join(LIBRARY);
    if library.is_file() && !same_file(&library, &game_dir.join(LIBRARY)) {
        fs::copy(&library, game_dir.join(LIBRARY)).context("Putting TrueKeys' icon library in")?;
        done.push("icon library put in");
    }
    let ini = game_dir.join(INI);
    if !ini.is_file() && root.join(FOLDER).join(INI).is_file() {
        fs::copy(root.join(FOLDER).join(INI), &ini).context("Putting TrueKeys' default keys in")?;
        done.push("default keys (truekeys.ini) put in");
    }
    Ok(if done.is_empty() { "on, installed and up to date".to_owned() } else { format!("on: {}", done.join(", ")) })
}

/// Sherex AMD 2.1.28: one key line of `truekeys.ini`, for the launcher's key editor.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyLine {
    /// The section's name (`foot`, `aim`, `car`...), without its parent.
    pub section: String,
    /// The line's number in the file (1-based), what [`set_key`] names it by.
    pub line: usize,
    pub key: String,
    /// What the key does (the line's value, its comment left out).
    pub actions: String,
    /// The line's own comment, or the comment lines just above it.
    pub note: String,
}

/// The sections that hold settings, not keys.
const NOT_KEYS: &[&str] = &["options", "native", "mouse", "groups"];

/// TrueKeys' key names besides single letters and digits and F1-F24 (`crates/controls/src/config.rs`).
const KEY_NAMES: &[&str] = &[
    "Mouse1", "Mouse2", "Mouse3", "Mouse4", "Mouse5", "WheelUp", "WheelDown", "Backspace", "Tab", "Enter", "Pause",
    "CapsLock", "Esc", "Escape", "Space", "PageUp", "PageDown", "End", "Home", "Left", "Up", "Right", "Down", "Insert",
    "Delete", "Num0", "Num1", "Num2", "Num3", "Num4", "Num5", "Num6", "Num7", "Num8", "Num9", "NumMul", "NumAdd",
    "NumSub", "NumDecimal", "NumDiv", "LShift", "RShift", "LCtrl", "RCtrl", "LAlt", "RAlt", "Semicolon", "Equals",
    "Comma", "Minus", "Period", "Slash", "Grave", "LBracket", "Backslash", "RBracket", "Quote",
];

/// Whether TrueKeys reads `name` as a key (case does not matter).
pub fn key_name_ok(name: &str) -> bool {
    let n = name.trim();
    let b = n.as_bytes();
    (b.len() == 1 && b[0].is_ascii_alphanumeric())
        || n.strip_prefix(['F', 'f']).and_then(|x| x.parse::<u16>().ok()).is_some_and(|f| (1..=24).contains(&f))
        || KEY_NAMES.iter().any(|k| k.eq_ignore_ascii_case(n))
}

/// The key lines of `text` ([`KeyLine`]), in the file's order.
pub fn key_lines(text: &str) -> Vec<KeyLine> {
    let mut out = Vec::new();
    let mut section = String::new();
    let mut above: Vec<String> = Vec::new();
    for (i, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if let Some(head) = line.strip_prefix('[').and_then(|l| l.split(']').next()) {
            section = head.split(':').next().unwrap_or("").trim().to_owned();
            above.clear();
            continue;
        }
        if let Some(comment) = line.strip_prefix('#') {
            above.push(comment.trim().to_owned());
            continue;
        }
        if line.is_empty() {
            above.clear();
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            above.clear();
            continue;
        };
        if section.is_empty() || NOT_KEYS.contains(&section.as_str()) {
            above.clear();
            continue;
        }
        let (actions, own) = value.split_once('#').map_or((value, ""), |(a, c)| (a, c));
        let note = if own.trim().is_empty() { above.join(" ") } else { own.trim().to_owned() };
        out.push(KeyLine {
            section: section.clone(),
            line: i + 1,
            key: key.trim().to_owned(),
            actions: actions.trim().to_owned(),
            note,
        });
        above.clear();
    }
    out
}

/// The key lines of the game folder's `truekeys.ini`.
pub fn load_keys(game_dir: &Path) -> Result<Vec<KeyLine>> {
    let path = game_dir.join(INI);
    let text = fs::read_to_string(&path).with_context(|| format!("Reading {} (turn TrueKeys on and Play once)", path.display()))?;
    Ok(key_lines(&text))
}

/// `text` with the key of line `line` (1-based), which must be `old`, changed to `new`. Refused
/// when `new` is not a key TrueKeys reads, or is on another line of the same section already (one
/// key, one function: TrueKeys' own rule).
pub fn with_key(text: &str, line: usize, old: &str, new: &str) -> Result<String> {
    let new = new.trim();
    if !key_name_ok(new) {
        bail!("{new} is not a key TrueKeys reads");
    }
    let lines = key_lines(text);
    let Some(at) = lines.iter().find(|l| l.line == line) else {
        bail!("Line {line} of truekeys.ini is no key line");
    };
    if !at.key.eq_ignore_ascii_case(old.trim()) {
        bail!("Line {line} of truekeys.ini changed since (it is {}): reload", at.key);
    }
    if let Some(other) = lines.iter().find(|l| l.section == at.section && l.line != line && l.key.eq_ignore_ascii_case(new)) {
        bail!("{new} is already on line {} of [{}] ({}): change that one first", other.line, at.section, other.actions);
    }
    let crlf = text.contains("\r\n");
    let mut out: Vec<String> = text.lines().map(str::to_owned).collect();
    let raw = &out[line - 1];
    let indent = &raw[..raw.len() - raw.trim_start().len()];
    let (_, rest) = raw.split_once('=').expect("a key line");
    let pad = at.key.len().saturating_sub(new.len());
    out[line - 1] = format!("{indent}{new}{} ={rest}", " ".repeat(pad));
    let sep = if crlf { "\r\n" } else { "\n" };
    let mut joined = out.join(sep);
    if text.ends_with('\n') {
        joined.push_str(sep);
    }
    Ok(joined)
}

/// Changes the key of line `line` in the game folder's `truekeys.ini` ([`with_key`]); TrueKeys reads
/// it again within a second while the game runs.
pub fn set_key(game_dir: &Path, line: usize, old: &str, new: &str) -> Result<Vec<KeyLine>> {
    let path = game_dir.join(INI);
    let text = fs::read_to_string(&path).with_context(|| format!("Reading {}", path.display()))?;
    let changed = with_key(&text, line, old, new)?;
    crate::settings::atomic_write(&path, changed.as_bytes())?;
    Ok(key_lines(&changed))
}

/// Puts the package's default `truekeys.ini` in the game folder, the player's kept beside it as
/// `truekeys.ini.antes-<stamp>`.
pub fn reset_keys(game_dir: &Path, root: &Path) -> Result<Vec<KeyLine>> {
    let path = game_dir.join(INI);
    let default = root.join(FOLDER).join(INI);
    if !default.is_file() {
        bail!("This package has no {FOLDER}\\{INI}");
    }
    if path.is_file() {
        let kept = game_dir.join(format!("{INI}.antes-{}", crate::logshare::local_stamp()));
        fs::copy(&path, &kept).with_context(|| format!("Keeping {}", kept.display()))?;
    }
    fs::copy(&default, &path).with_context(|| format!("Putting the default keys in {}", path.display()))?;
    load_keys(game_dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    const INI_TEXT: &str = "[options]\naim_key = Mouse2\n\n[foot]\nW = @LS_UP\n# Doors and grabs.\nR = MELEE_ATTACK   # melee\n\n[aim : -]\nMouse1 = ATTACK\n";

    #[test]
    fn key_lines_take_the_key_sections_only_with_their_notes() {
        let lines = key_lines(INI_TEXT);
        assert_eq!(lines.len(), 3);
        assert_eq!((lines[0].section.as_str(), lines[0].key.as_str(), lines[0].actions.as_str()), ("foot", "W", "@LS_UP"));
        assert_eq!(lines[1].note, "melee");
        assert_eq!(lines[1].line, 7);
        assert_eq!(lines[2].section, "aim");
    }

    #[test]
    fn a_key_changes_in_place_and_a_taken_or_unknown_key_is_refused() {
        let changed = with_key(INI_TEXT, 7, "R", "F").unwrap();
        assert!(changed.contains("F = MELEE_ATTACK   # melee"));
        assert!(changed.contains("W = @LS_UP"));
        assert!(with_key(INI_TEXT, 7, "R", "W").is_err(), "W is on another line of [foot]");
        assert!(with_key(INI_TEXT, 7, "R", "Mouse1").is_ok(), "Mouse1 is in [aim], another section");
        assert!(with_key(INI_TEXT, 7, "R", "NotAKey").is_err());
        assert!(with_key(INI_TEXT, 7, "Q", "F").is_err(), "the line changed since");
        assert!(key_name_ok("lshift") && key_name_ok("F12") && key_name_ok("7") && !key_name_ok("F25"));
    }

    fn package(root: &Path) {
        fs::create_dir_all(root.join(FOLDER)).unwrap();
        fs::write(root.join(FOLDER).join(DLL), b"truekeys dll").unwrap();
        fs::write(root.join(FOLDER).join(LIBRARY), b"icons").unwrap();
        fs::write(root.join(FOLDER).join(INI), b"[keys]\n").unwrap();
    }

    #[test]
    fn an_unsupported_game_is_left_alone() {
        let temp = tempfile::tempdir().unwrap();
        let (game, root) = (temp.path().join("game"), temp.path().join("pkg"));
        fs::create_dir_all(&game).unwrap();
        package(&root);
        fs::write(game.join("Game.exe"), b"another build").unwrap();
        fs::write(game.join(LOADER), b"the game's loader").unwrap();
        assert!(sync(&game, &root, "Game.exe", true).is_err());
        assert_eq!(fs::read(game.join(LOADER)).unwrap(), b"the game's loader");
        assert!(!game.join(LOADER_ORIGINAL).exists());
    }

    #[test]
    fn off_puts_the_games_loader_back_and_keeps_the_keys() {
        let temp = tempfile::tempdir().unwrap();
        let (game, root) = (temp.path().join("game"), temp.path().join("pkg"));
        fs::create_dir_all(&game).unwrap();
        package(&root);
        // As `sync(on)` leaves it (the hash check is the only part a test cannot reach).
        fs::write(game.join(LOADER_ORIGINAL), b"the game's loader").unwrap();
        fs::write(game.join(LOADER), b"truekeys dll").unwrap();
        fs::write(game.join(LIBRARY), b"icons").unwrap();
        fs::write(game.join(INI), b"my keys").unwrap();
        sync(&game, &root, "Game.exe", false).unwrap();
        assert_eq!(fs::read(game.join(LOADER)).unwrap(), b"the game's loader");
        assert!(!game.join(LOADER_ORIGINAL).exists());
        assert!(!game.join(LIBRARY).exists());
        assert_eq!(fs::read(game.join(INI)).unwrap(), b"my keys");
        // Off again: nothing to do.
        assert_eq!(sync(&game, &root, "Game.exe", false).unwrap(), "off");
    }

    #[test]
    fn off_after_the_games_files_were_verified_keeps_the_games_loader() {
        let temp = tempfile::tempdir().unwrap();
        let (game, root) = (temp.path().join("game"), temp.path().join("pkg"));
        fs::create_dir_all(&game).unwrap();
        package(&root);
        fs::write(game.join(LOADER_ORIGINAL), b"the game's loader").unwrap();
        fs::write(game.join(LOADER), b"the game's loader").unwrap();
        sync(&game, &root, "Game.exe", false).unwrap();
        assert_eq!(fs::read(game.join(LOADER)).unwrap(), b"the game's loader");
        assert!(!game.join(LOADER_ORIGINAL).exists());
    }
}
