// SPDX-License-Identifier: GPL-3.0-only
use std::{
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HeroicResult {
    pub action: String,
    pub platform: String,
    pub heroic_config_dir: PathBuf,
    pub library_path: PathBuf,
    pub backup_path: Option<PathBuf>,
    pub game_config_path: Option<PathBuf>,
    pub game_config_backup_path: Option<PathBuf>,
    pub app_name: String,
    pub title: String,
    pub executable: PathBuf,
    pub folder: PathBuf,
    pub note: String,
}

pub fn default_heroic_config_dir() -> PathBuf {
    let xdg = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    if let Some(dir) = xdg {
        let p = dir.join("heroic");
        if p.is_dir() {
            return p;
        }
    }
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        let native = home.join(".config").join("heroic");
        if native.is_dir() {
            return native;
        }
        let flatpak = home.join(".var/app/com.heroicgameslauncher.hgl/config/heroic");
        if flatpak.is_dir() {
            return flatpak;
        }
        return native;
    }
    PathBuf::from(".config/heroic")
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct SideloadLibrary {
    games: Vec<Value>,
}

pub struct HeroicOptions<'a> {
    pub platform: &'a str,
    pub executable: &'a Path,
    pub root: &'a Path,
    pub heroic_config: Option<&'a Path>,
    pub title: &'a str,
    pub app_name: &'a str,
    pub cover: Option<&'a str>,
    pub notify: bool,
    pub lang: &'a str,
}

pub fn add_heroic(opts: &HeroicOptions<'_>) -> Result<HeroicResult> {
    let heroic_dir = opts
        .heroic_config
        .map(Path::to_path_buf)
        .unwrap_or_else(default_heroic_config_dir);
    let sideload_dir = heroic_dir.join("sideload_apps");
    fs::create_dir_all(&sideload_dir).with_context(|| format!("Creating {}", sideload_dir.display()))?;
    let lib_path = sideload_dir.join("library.json");

    let mut backup_path: Option<PathBuf> = None;
    let mut lib_val: Value = if lib_path.is_file() {
        let bak = lib_path.with_extension("json.bak");
        fs::copy(&lib_path, &bak).ok();
        backup_path = Some(bak);
        let raw = fs::read_to_string(&lib_path)
            .with_context(|| format!("Reading {}", lib_path.display()))?;
        serde_json::from_str(&raw).unwrap_or_else(|_| json!({"games": []}))
    } else {
        json!({"games": []})
    };

    if !lib_val.is_object() {
        lib_val = json!({"games": []});
    }
    let games = lib_val
        .as_object_mut()
        .unwrap()
        .entry("games")
        .or_insert_with(|| json!([]))
        .as_array_mut()
        .context("Heroic sideload library 'games' is not an array")?;

    let mut entry = Map::new();
    entry.insert("runner".into(), json!("sideload"));
    entry.insert("app_name".into(), json!(opts.app_name));
    entry.insert("title".into(), json!(opts.title));
    entry.insert("folder_name".into(), json!(opts.root.display().to_string()));
    entry.insert("is_installed".into(), json!(true));
    entry.insert("canRunOffline".into(), json!(true));
    if let Some(cov) = opts.cover.filter(|s| !s.is_empty()) {
        entry.insert("art_cover".into(), json!(cov));
        entry.insert("art_square".into(), json!(cov));
    }

    let plat = if opts.platform.eq_ignore_ascii_case("windows") {
        "Windows"
    } else {
        "linux"
    };
    let mut install = Map::new();
    install.insert("executable".into(), json!(opts.executable.display().to_string()));
    install.insert("platform".into(), json!(plat));
    entry.insert("install".into(), Value::Object(install));

    let mut action = "created".to_owned();
    let mut replaced = false;
    for existing in games.iter_mut() {
        if existing.get("app_name").and_then(Value::as_str) == Some(opts.app_name) {
            if let Some(obj) = existing.as_object_mut() {
                for (k, v) in entry.clone() {
                    obj.insert(k, v);
                }
            } else {
                *existing = Value::Object(entry.clone());
            }
            action = "updated".to_owned();
            replaced = true;
            break;
        }
    }
    if !replaced {
        games.push(Value::Object(entry));
    }

    let mut bytes = serde_json::to_vec_pretty(&lib_val)?;
    bytes.push(b'\n');
    crate::settings::atomic_write(&lib_path, &bytes)?;

    if opts.notify {
        let msg = if opts.lang.starts_with("en") {
            format!("Added '{}' to Heroic. Reopen Heroic if it is currently open.", opts.title)
        } else {
            format!("'{}' adicionado ao Heroic. Reabra o Heroic se estiver aberto.", opts.title)
        };
        let _ = std::process::Command::new("notify-send")
            .args(["--app-name=Sherex AMD", "--expire-time=10000", "Sherex AMD", &msg])
            .status();
    }

    let note = if opts.lang.starts_with("en") {
        "Reopen Heroic Games Launcher if it is currently open to see the entry."
    } else {
        "Se o Heroic Games Launcher já estiver aberto, recarregue ou reabra o Heroic para ver o jogo."
    };

    Ok(HeroicResult {
        action,
        platform: plat.to_ascii_lowercase(),
        heroic_config_dir: heroic_dir,
        library_path: lib_path,
        backup_path,
        game_config_path: None,
        game_config_backup_path: None,
        app_name: opts.app_name.to_owned(),
        title: opts.title.to_owned(),
        executable: opts.executable.to_path_buf(),
        folder: opts.root.to_path_buf(),
        note: note.to_owned(),
    })
}
