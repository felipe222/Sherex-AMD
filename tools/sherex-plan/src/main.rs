// SPDX-License-Identifier: GPL-3.0-only
#![allow(dead_code)]

use std::{
    env, fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::ExitCode,
};

use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;
use serde_json::{Value, json};

#[path = "../../../sherex/launcher/src-tauri/src/bindings.rs"]
pub mod bindings;
#[path = "../../../sherex/launcher/src-tauri/src/config.rs"]
pub mod config;
#[path = "../../../sherex/launcher/src-tauri/src/presets.rs"]
pub mod presets;
#[path = "../../../sherex/launcher/src-tauri/src/settings.rs"]
pub mod settings;
#[path = "../../../sherex/launcher/src-tauri/src/truekeys.rs"]
pub mod truekeys;

pub mod cleanup;
pub mod hardware;
pub mod heroic;
pub mod logshare;
pub mod plan;
pub mod runtimes;
pub mod updater;

const HELP_TEXT: &str = "\
sherex-plan 2.5.28 — headless launch planner & updater for Sherex AMD

USAGE:
    sherex-plan [COMMAND] [OPTIONS]

COMMAND (positional, default: play):
    play            the game launch plan (the launcher's Play button)
    shaders         prepare shaders (prepare-shaders <gameDir> --pipelines)
    profile         NVIDIA shader profile (nvprofile)
    check-update    check GitHub for Sherex AMD updates (emits UpdateInfo JSON)
    update          download, SHA-256 verify, and extract an update into --root
    list-releases   list available Sherex AMD / RDNA releases from GitHub
    add-heroic      create/update the optional Heroic Games Launcher sideload entry
    bootstrap       dump launcher metadata, config, definitions, presets, settings & hardware
    presets         dump graphics presets and the recommended tier for this PC
    settings        read or write the title's settings.ini (--preset / --set / --input)
    config          read or write launcher-config.json (--set key=value / --input)
    bindings        read, write, or reset bindings.ini (--input / --reset)
    runtimes        check verified runtime DLL packages under --root
    install-runtime download and SHA-256 verify runtime DLL packages into --root
    clean-cache     safely clear the shader cache folder (keeps saves & settings.ini)
";

#[derive(Default)]
struct CliArgs {
    command: String,
    config_file: Option<PathBuf>,
    base_dir: Option<PathBuf>,
    game_dir: Option<PathBuf>,
    vodka_exe: Option<PathBuf>,
    root_dir: Option<PathBuf>,
    data_dir: Option<PathBuf>,
    cache_dir: Option<PathBuf>,
    bindings_file: Option<PathBuf>,
    shader_replace: Option<PathBuf>,
    no_effects: bool,
    wine_paths: bool,
    lang: String,
    compact: bool,
    output: Option<PathBuf>,
    tag: Option<String>,
    channel: Option<String>,
    timeout: u64,
    current_version: Option<String>,
    edition: Option<String>,
    force: bool,
    allow_downgrade: bool,
    allow_edition_switch: bool,
    clean_cache: bool,
    progress: bool,
    notify: bool,
    platform: String,
    executable: Option<PathBuf>,
    title: String,
    app_name: String,
    heroic_config: Option<PathBuf>,
    cover: Option<String>,
    sets: Vec<String>,
    preset: Option<String>,
    input: Option<String>,
    reset: bool,
    runtime_id: Option<String>,
    gpu: Option<String>,
    vram_bytes: Option<String>,
    ram_bytes: Option<String>,
    logical_cores: Option<String>,
}

fn default_base_dir() -> PathBuf {
    if let Some(v) = env::var_os("SHEREX_BASE").filter(|s| !s.is_empty()) {
        return PathBuf::from(v);
    }
    if let Some(xdg) = env::var_os("XDG_CONFIG_HOME").filter(|s| !s.is_empty()) {
        return PathBuf::from(xdg).join("sherex-amd");
    }
    if let Some(home) = env::var_os("HOME").map(PathBuf::from) {
        return home.join(".config").join("sherex-amd");
    }
    PathBuf::from(".sherex-amd")
}

fn take_val(args: &[String], idx: &mut usize, flag: &str) -> Result<String> {
    *idx += 1;
    args.get(*idx)
        .cloned()
        .with_context(|| format!("missing value for {flag}"))
}

fn parse_cli(raw: &[String]) -> Result<Option<CliArgs>> {
    let mut out = CliArgs {
        command: "play".into(),
        lang: "pt".into(),
        timeout: 15,
        platform: "windows".into(),
        title: "Sherex AMD".into(),
        app_name: "sherex-amd".into(),
        ..Default::default()
    };
    let mut saw_cmd = false;
    let mut i = 1usize;
    while i < raw.len() {
        let arg = &raw[i];
        match arg.as_str() {
            "-h" | "--help" => {
                print!("{HELP_TEXT}");
                return Ok(None);
            }
            "-V" | "--version" => {
                println!("sherex-plan {}", updater::CURRENT_VERSION);
                return Ok(None);
            }
            "--config" => out.config_file = Some(PathBuf::from(take_val(raw, &mut i, arg)?)),
            "--base" => out.base_dir = Some(PathBuf::from(take_val(raw, &mut i, arg)?)),
            "--game-dir" => out.game_dir = Some(PathBuf::from(take_val(raw, &mut i, arg)?)),
            "--vodka" | "--larp-exe" => out.vodka_exe = Some(PathBuf::from(take_val(raw, &mut i, arg)?)),
            "--root" => out.root_dir = Some(PathBuf::from(take_val(raw, &mut i, arg)?)),
            "--data-dir" => out.data_dir = Some(PathBuf::from(take_val(raw, &mut i, arg)?)),
            "--cache-dir" => out.cache_dir = Some(PathBuf::from(take_val(raw, &mut i, arg)?)),
            "--bindings" => out.bindings_file = Some(PathBuf::from(take_val(raw, &mut i, arg)?)),
            "--shader-replace" => out.shader_replace = Some(PathBuf::from(take_val(raw, &mut i, arg)?)),
            "--no-effects" => out.no_effects = true,
            "--wine-paths" => out.wine_paths = true,
            "--lang" => out.lang = take_val(raw, &mut i, arg)?,
            "--json" => {}
            "--compact" => out.compact = true,
            "-o" | "--output" => out.output = Some(PathBuf::from(take_val(raw, &mut i, arg)?)),
            "--tag" => out.tag = Some(take_val(raw, &mut i, arg)?),
            "--test" => out.channel = Some("test".into()),
            "--channel" => out.channel = Some(take_val(raw, &mut i, arg)?),
            "--timeout" => {
                let v = take_val(raw, &mut i, arg)?;
                out.timeout = v.parse().context("--timeout must be a positive integer")?;
                ensure!(out.timeout >= 1, "--timeout must be at least 1 second");
            }
            "--current-version" => out.current_version = Some(take_val(raw, &mut i, arg)?),
            "--edition" => out.edition = Some(take_val(raw, &mut i, arg)?),
            "--force" => out.force = true,
            "--allow-downgrade" => out.allow_downgrade = true,
            "--allow-edition-switch" => out.allow_edition_switch = true,
            "--clean-cache" => out.clean_cache = true,
            "--progress" => out.progress = true,
            "--notify" => out.notify = true,
            "--platform" => out.platform = take_val(raw, &mut i, arg)?,
            "--executable" | "--wrapper" => out.executable = Some(PathBuf::from(take_val(raw, &mut i, arg)?)),
            "--proton" | "--prefix" => {
                let _ = take_val(raw, &mut i, arg)?;
            }
            "--fullscreen" | "--no-fullscreen" => {}
            "--title" => out.title = take_val(raw, &mut i, arg)?,
            "--app-name" => out.app_name = take_val(raw, &mut i, arg)?,
            "--heroic-config" => out.heroic_config = Some(PathBuf::from(take_val(raw, &mut i, arg)?)),
            "--cover" => out.cover = Some(take_val(raw, &mut i, arg)?),
            "--set" => out.sets.push(take_val(raw, &mut i, arg)?),
            "--preset" => out.preset = Some(take_val(raw, &mut i, arg)?),
            "--input" => out.input = Some(take_val(raw, &mut i, arg)?),
            "--reset" => out.reset = true,
            "--id" => out.runtime_id = Some(take_val(raw, &mut i, arg)?),
            "--gpu" => out.gpu = Some(take_val(raw, &mut i, arg)?),
            "--vram-bytes" => out.vram_bytes = Some(take_val(raw, &mut i, arg)?),
            "--ram-bytes" => out.ram_bytes = Some(take_val(raw, &mut i, arg)?),
            "--logical-cores" => out.logical_cores = Some(take_val(raw, &mut i, arg)?),
            other if !other.starts_with('-') && !saw_cmd => {
                out.command = other.to_owned();
                saw_cmd = true;
            }
            other => bail!("unknown argument: {other}"),
        }
        i += 1;
    }
    Ok(Some(out))
}

fn read_input_str(spec: &str) -> Result<String> {
    if spec == "-" {
        let mut s = String::new();
        io::stdin().read_to_string(&mut s)?;
        Ok(s)
    } else {
        fs::read_to_string(spec).with_context(|| format!("Reading {spec}"))
    }
}

fn load_config(cli: &CliArgs) -> Result<(config::Config, PathBuf, PathBuf)> {
    let base = cli.base_dir.clone().unwrap_or_else(default_base_dir);
    let cfg_path = cli.config_file.clone().unwrap_or_else(|| base.join("launcher-config.json"));
    let mut cfg = if let Some(ref explicit) = cli.config_file {
        if explicit.is_file() {
            let bytes = fs::read(explicit).with_context(|| format!("Reading {}", explicit.display()))?;
            serde_json::from_slice(&bytes).with_context(|| format!("parsing {}", explicit.display()))?
        } else if matches!(cli.command.as_str(), "config" | "settings" | "bindings") && (!cli.sets.is_empty() || cli.input.is_some() || cli.preset.is_some() || cli.reset) {
            bail!("config not found: {}", explicit.display());
        } else {
            config::Config::initial(&base)
        }
    } else if cfg_path.is_file() {
        let bytes = fs::read(&cfg_path).with_context(|| format!("Reading {}", cfg_path.display()))?;
        serde_json::from_slice(&bytes).with_context(|| format!("parsing {}", cfg_path.display()))?
    } else {
        config::Config::initial(&base)
    };

    if let Some(ref g) = cli.game_dir {
        cfg.paths.game_dir = g.clone();
    }
    if let Some(ref r) = cli.root_dir {
        if cli.vodka_exe.is_none() {
            cfg.paths.larp_exe = r.join("vodka.exe");
        }
    }
    if let Some(ref v) = cli.vodka_exe {
        cfg.paths.larp_exe = v.clone();
    }
    if let Some(ref d) = cli.data_dir {
        cfg.paths.data_dir = d.clone();
    }
    if let Some(ref c) = cli.cache_dir {
        cfg.paths.cache_dir = c.clone();
    }
    if let Some(ref b) = cli.bindings_file {
        cfg.paths.bindings = b.clone();
    }
    if let Some(ref s) = cli.shader_replace {
        cfg.paths.shader_replace = s.clone();
    }
    if cfg.paths.data_dir.as_os_str().is_empty() {
        cfg.paths.data_dir = base.join("data");
    }
    if cfg.paths.cache_dir.as_os_str().is_empty() {
        cfg.paths.cache_dir = base.join("cache");
    }
    Ok((cfg, cfg_path, base))
}

fn resolve_root(cli: &CliArgs, cfg: &config::Config) -> Result<PathBuf> {
    if let Some(ref r) = cli.root_dir {
        return Ok(r.clone());
    }
    if let Some(parent) = cfg.paths.larp_exe.parent().filter(|p| !p.as_os_str().is_empty()) {
        return Ok(parent.to_path_buf());
    }
    env::current_dir().map_err(Into::into)
}

fn emit_json<T: Serialize>(value: &T, compact: bool, output: Option<&Path>) -> Result<()> {
    let mut text = if compact {
        serde_json::to_string(value)?
    } else {
        serde_json::to_string_pretty(value)?
    };
    text.push('\n');
    if let Some(path) = output
        && path != Path::new("-")
    {
        if let Some(p) = path.parent() {
            fs::create_dir_all(p)?;
        }
        settings::atomic_write(path, text.as_bytes())?;
    } else {
        io::stdout().write_all(text.as_bytes())?;
    }
    Ok(())
}

fn set_dotted_json(root: &mut Value, dotted_key: &str, raw_val: &str) -> Result<()> {
    ensure!(!dotted_key.trim().is_empty(), "--set key cannot be empty");
    let parts: Vec<&str> = dotted_key.split('.').collect();
    let parsed_val: Value = match raw_val {
        "true" => Value::Bool(true),
        "false" => Value::Bool(false),
        "null" => Value::Null,
        other => {
            if let Ok(n) = other.parse::<i64>() {
                json!(n)
            } else if let Ok(f) = other.parse::<f64>()
                && other.contains('.')
            {
                json!(f)
            } else {
                Value::String(other.to_owned())
            }
        }
    };
    let mut cur = root;
    for (idx, part) in parts.iter().enumerate() {
        if idx + 1 == parts.len() {
            let obj = cur.as_object_mut().context("Target is not a JSON object")?;
            obj.insert((*part).to_owned(), parsed_val);
            return Ok(());
        }
        let obj = cur.as_object_mut().context("Target is not a JSON object")?;
        cur = obj.entry((*part).to_owned()).or_insert_with(|| json!({}));
    }
    Ok(())
}

fn parse_preset_tier(name: &str) -> Result<presets::Tier> {
    match name.trim().to_ascii_lowercase().as_str() {
        "maximo" | "máximo" => Ok(presets::Tier::Maximo),
        "ultra" => Ok(presets::Tier::Ultra),
        "alto" => Ok(presets::Tier::Alto),
        "medio" | "médio" => Ok(presets::Tier::Medio),
        "baixo" => Ok(presets::Tier::Baixo),
        "minimo" | "mínimo" => Ok(presets::Tier::Minimo),
        "cidade" => Ok(presets::Tier::Cidade),
        "cidade30" => Ok(presets::Tier::Cidade30),
        other => bail!("unknown preset tier '{other}'"),
    }
}

fn run(cli: CliArgs) -> Result<()> {
    if let Some(ref g) = cli.gpu {
        unsafe { env::set_var("SHEREX_GPU", g) };
    }
    if let Some(ref v) = cli.vram_bytes {
        unsafe { env::set_var("SHEREX_VRAM_BYTES", v) };
    }
    if let Some(ref r) = cli.ram_bytes {
        unsafe { env::set_var("SHEREX_RAM_BYTES", r) };
    }
    if let Some(ref c) = cli.logical_cores {
        unsafe { env::set_var("SHEREX_LOGICAL_CORES", c) };
    }

    let (cfg, cfg_path, base) = load_config(&cli)?;
    let root = resolve_root(&cli, &cfg)?;

    match cli.command.as_str() {
        "play" => {
            let p = plan::build_plan(&cfg, plan::Kind::Play, &cli.lang, cli.wine_paths, !cli.no_effects)?;
            emit_json(&p, cli.compact, cli.output.as_deref())
        }
        "shaders" => {
            let p = plan::build_plan(&cfg, plan::Kind::Shaders, &cli.lang, cli.wine_paths, !cli.no_effects)?;
            emit_json(&p, cli.compact, cli.output.as_deref())
        }
        "profile" => {
            let p = plan::build_plan(&cfg, plan::Kind::Profile, &cli.lang, cli.wine_paths, !cli.no_effects)?;
            emit_json(&p, cli.compact, cli.output.as_deref())
        }
        "presets" => emit_json(&presets::list(), cli.compact, cli.output.as_deref()),
        "runtimes" => emit_json(&runtimes::list(Some(&root)), cli.compact, cli.output.as_deref()),
        "install-runtime" => {
            runtimes::install(&root, cli.runtime_id.as_deref(), cli.progress)?;
            let out = json!({
                "installedId": cli.runtime_id,
                "runtimes": runtimes::list(Some(&root)),
            });
            emit_json(&out, cli.compact, cli.output.as_deref())
        }
        "clean-cache" => {
            let rep = cleanup::clean_cache(&cfg.paths.cache_dir, cli.no_effects)?;
            emit_json(&rep, cli.compact, cli.output.as_deref())
        }
        "bootstrap" => {
            let (inst_ver, inst_ed) = updater::detect_installed_version_edition(&root);
            let data_dir = cfg.paths.data_dir.clone();
            let s_path = settings::path(&data_dir);
            let s_vals = settings::load(&data_dir).unwrap_or_default();
            let b_path = bindings::resolve_path(&cfg.paths.bindings, &cfg.paths.game_dir, &data_dir);
            let b_payload = bindings::load(&b_path).unwrap_or(bindings::BindingsPayload {
                path: b_path,
                exists: false,
                bindings: bindings::Bindings::default(),
            });
            let out = json!({
                "appVersion": updater::CURRENT_VERSION,
                "installedVersion": inst_ver,
                "installedEdition": inst_ed,
                "configPath": cfg_path,
                "config": cfg,
                "defaultLaunch": config::LaunchOptions::default(),
                "definitions": settings::definitions(),
                "presets": presets::list(),
                "settings": s_vals,
                "settingsPath": s_path,
                "bindings": b_payload,
                "hardware": hardware::detect(),
                "runtimes": runtimes::list(Some(&root)),
                "windowsOnlyLaunchFields": ["antiLag", "exclusiveFullscreen"],
                "experimentalLinuxLaunchFields": [
                    "trueKeys", "lafyMusic", "kerosene", "useMfgUnlocker",
                    "xemfgFrames", "xemfgNvidia", "dlssInt8"
                ],
            });
            emit_json(&out, cli.compact, cli.output.as_deref())
        }
        "settings" => {
            let data_dir = cfg.paths.data_dir.clone();
            let mut changes = settings::Values::new();
            if let Some(ref tier_name) = cli.preset {
                let tier = parse_preset_tier(tier_name)?;
                for (k, v) in tier.settings() {
                    changes.insert((*k).to_owned(), (*v).to_owned());
                }
            }
            if let Some(ref inp) = cli.input {
                let raw = read_input_str(inp)?;
                let map: settings::Values = serde_json::from_str(&raw)?;
                changes.extend(map);
            }
            for item in &cli.sets {
                let (k, v) = item.split_once('=').with_context(|| format!("expected key=value, got '{item}'"))?;
                changes.insert(k.trim().to_owned(), v.trim().to_owned());
            }
            let vals = if changes.is_empty() {
                settings::load(&data_dir)?
            } else {
                settings::save(&data_dir, &changes)?
            };
            let out = json!({
                "path": settings::path(&data_dir),
                "values": vals,
            });
            emit_json(&out, cli.compact, cli.output.as_deref())
        }
        "config" => {
            let mut val: Value = if let Some(ref inp) = cli.input {
                serde_json::from_str(&read_input_str(inp)?)?
            } else {
                serde_json::to_value(&cfg)?
            };
            for item in &cli.sets {
                let (k, v) = item.split_once('=').with_context(|| format!("expected key=value, got '{item}'"))?;
                set_dotted_json(&mut val, k.trim(), v.trim())?;
            }
            let parsed: config::Config = serde_json::from_value(val)?;
            parsed.validate()?;
            if cli.input.is_some() || !cli.sets.is_empty() {
                let mut bytes = serde_json::to_vec_pretty(&parsed)?;
                bytes.push(b'\n');
                settings::atomic_write(&cfg_path, &bytes)?;
            }
            let out = json!({
                "path": cfg_path,
                "config": parsed,
            });
            emit_json(&out, cli.compact, cli.output.as_deref())
        }
        "bindings" => {
            let b_path = bindings::resolve_path(&cfg.paths.bindings, &cfg.paths.game_dir, &cfg.paths.data_dir);
            let payload = if cli.reset {
                bindings::save(&b_path, bindings::Bindings::default())?
            } else if let Some(ref inp) = cli.input {
                let b: bindings::Bindings = serde_json::from_str(&read_input_str(inp)?)?;
                bindings::save(&b_path, b)?
            } else {
                bindings::load(&b_path)?
            };
            emit_json(&payload, cli.compact, cli.output.as_deref())
        }
        "list-releases" => {
            let rels = updater::list_releases(
                &root,
                cli.timeout,
                cli.current_version.as_deref(),
                cli.edition.as_deref(),
            )?;
            emit_json(&rels, cli.compact, cli.output.as_deref())
        }
        "check-update" => {
            let ch = cli.channel.as_deref().unwrap_or(&cfg.launch.update_channel);
            let info = updater::check_update(
                &root,
                &base,
                ch,
                cli.timeout,
                cli.current_version.as_deref(),
                cli.edition.as_deref(),
                cli.notify,
                &cli.lang,
            )?;
            emit_json(&info, cli.compact, cli.output.as_deref())
        }
        "update" => {
            let ch = cli.channel.as_deref().unwrap_or(&cfg.launch.update_channel);
            let res = updater::install_update(&updater::UpdateOptions {
                root: &root,
                base: &base,
                cache_dir: Some(&cfg.paths.cache_dir),
                channel: ch,
                timeout_secs: cli.timeout,
                override_ver: cli.current_version.as_deref(),
                override_ed: cli.edition.as_deref(),
                tag: cli.tag.as_deref(),
                force: cli.force,
                allow_downgrade: cli.allow_downgrade,
                allow_edition_switch: cli.allow_edition_switch,
                clean_cache: cli.clean_cache,
                progress: cli.progress,
                notify: cli.notify,
                lang: &cli.lang,
            })?;
            emit_json(&res, cli.compact, cli.output.as_deref())
        }
        "add-heroic" => {
            let exe = cli.executable.clone().unwrap_or_else(|| {
                if cli.platform.eq_ignore_ascii_case("linux") {
                    root.join("sherex-linux.sh")
                } else {
                    root.join("vodka.exe")
                }
            });
            let res = heroic::add_heroic(&heroic::HeroicOptions {
                platform: &cli.platform,
                executable: &exe,
                root: &root,
                heroic_config: cli.heroic_config.as_deref(),
                title: &cli.title,
                app_name: &cli.app_name,
                cover: cli.cover.as_deref(),
                notify: cli.notify,
                lang: &cli.lang,
            })?;
            emit_json(&res, cli.compact, cli.output.as_deref())
        }
        other => bail!("unknown command '{other}'"),
    }
}

fn main() -> ExitCode {
    let raw: Vec<String> = env::args().collect();
    match parse_cli(&raw) {
        Ok(None) => ExitCode::SUCCESS,
        Ok(Some(cli)) => match run(cli) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("sherex-plan: {err:#}");
                ExitCode::FAILURE
            }
        },
        Err(err) => {
            eprintln!("sherex-plan: {err:#}");
            ExitCode::FAILURE
        }
    }
}
