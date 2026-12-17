// SPDX-License-Identifier: GPL-3.0-only
use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;

use crate::{
    bindings,
    config::{self, Config, GAME_EXE, LaunchOptions},
    hardware::{self, Hardware},
    presets, settings, truekeys,
};

const NVIDIA_EXE: &str = "vodka-nvidia.exe";
const NVIDIA_SHADERS: &str = "shader-replace-nvidia";
const PIPELINE_SEED: &str = "pipeline-list/created-pipelines.bin";
const PRESET_APPLIED_MARK: &str = "sherex-preset-applied.txt";
const RT_BACKUP: &str = "sherex-rt-backup.json";

const RT_OFF_SETTINGS: &[(&str, &str)] = &[
    ("rt_directional_shadows", "low"),
    ("rt_local_shadows", "low"),
    ("rt_lod_light_shadows", "off"),
    ("rt_dynamic_shadows", "off"),
    ("bvh_quality", "low"),
];

const MANAGED_LARP_ENV_KEYS: &[&str] = &[
    "LARP_LIGHTING",
    "LARP_AMBIENT",
    "LARP_AMBIENT_LEVEL",
    "LARP_LOG",
    "LARP_GAME_DIR",
    "LARP_CACHE_DIR",
    "LARP_SHADER_REPLACE",
    "LARP_DATA_DIR",
    "LARP_DLSS_PATH",
    "LARP_FSR_PATH",
    "LARP_XESS_PATH",
    "LARP_STREAMLINE_DIR",
    "LARP_MNK_BINDINGS",
    "LARP_OVERLAY_THEME",
    "LARP_XESS_FG",
    "LARP_OPTISCALER",
    "LARP_MFG_UNLOCKER",
    "LARP_DLSS_PRESET",
    "LARP_DLSS_INT8",
    "LARP_DLSS_INT8_DIR",
    "LARP_OWNED",
    "LARP_RT",
    "LARP_SUBRENDER_WORKERS",
    "LARP_LAZY_PIPELINES",
    "LARP_PERF_OVERLAY",
    "LARP_ULTRAWIDE",
    "LARP_NO_TEARING",
    "LARP_VSYNC",
    "LARP_WEATHER_FIX",
    "LARP_DS_TRIGGERS",
    "LARP_DUALSENSE",
    "LARP_POOL_LIMIT",
    "LARP_POOL_LIMIT_MB",
    "LARP_DETAIL_GOVERNOR",
    "LARP_PIPELINE_SEED",
    "LARP_DS_HAPTICS",
    "LARP_DS_TRIGGER_STRENGTH",
    "LARP_DS_LIGHTBAR",
    "LARP_MIP_BIAS",
    "LARP_DSTORAGE_CACHE_GB",
    "LARP_MENU_LANG",
    "LARP_PROMPTS",
];

const SHEREX_LARP_ENV_KEYS: &[&str] = &[
    "LARP_FSR_VERSION",
    "LARP_NO_MODS",
    "LARP_KEPT_MIPS_MB",
    "LARP_MEM_LOG",
    "LARP_SEND_AS_PREPARED",
    "LARP_SUN_TILE_PACK",
    "LARP_RT_FAST_TRACE",
    "LARP_ALIAS_DIRECT",
    "LARP_PLACE_MOVE",
    "LARP_ASYNC_COMPUTE",
    "LARP_DEFER_LISTS",
    "LARP_MNK",
    "LARP_ANTILAG",
    "LARP_RT_HOLD_FRAMES",
    "LARP_SEND_AS_PREPARED_MIN_WEIGHT",
    "LARP_ALIAS_OVERLAP_LIMIT",
    "LARP_RESIDENCY_ALIAS_POOL",
    "LARP_BORDERLESS_STRETCH",
    "LARP_BORDERLESS_CROP",
    "LARP_DSTORAGE_WORKERS",
    "LARP_DSTORAGE_RAM_MB",
    "LARP_VRAM_RESERVE_PCT",
    "LARP_AUTO_TEXTURES",
    "LARP_MOUSE_RAW_THREAD",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Play,
    Shaders,
    Profile,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Play => "play",
            Kind::Shaders => "shaders",
            Kind::Profile => "profile",
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Plan {
    pub schema_version: u32,
    pub sherex_version: String,
    pub kind: String,
    pub program: String,
    pub args: Vec<String>,
    pub cwd: String,
    pub env: BTreeMap<String, String>,
    pub unset: Vec<String>,
    pub notes: Vec<String>,
    pub hardware: Hardware,
}

pub fn to_wine_path(path: &Path) -> String {
    let raw = path.display().to_string();
    if raw.starts_with('/') {
        format!("Z:{}", raw.replace('/', "\\"))
    } else {
        raw
    }
}

fn format_path(path: &Path, wine: bool) -> String {
    if wine {
        to_wine_path(path)
    } else {
        path.display().to_string()
    }
}

pub fn runtime_dir(exe: &Path) -> Result<PathBuf> {
    exe.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .context("The LARP executable needs a parent directory")
}

fn nvidia_core(root: &Path) -> bool {
    let hw = hardware::detect();
    hw.gpu
        .as_deref()
        .is_some_and(|g| g.to_ascii_lowercase().contains("nvidia"))
        && root.join(NVIDIA_EXE).is_file()
}

fn core_exe(config: &Config, root: &Path) -> PathBuf {
    if nvidia_core(root) {
        root.join(NVIDIA_EXE)
    } else {
        config.paths.larp_exe.clone()
    }
}

fn shader_dir(config: &Config, root: &Path) -> Option<PathBuf> {
    if nvidia_core(root) {
        let dir = root.join(NVIDIA_SHADERS);
        return dir.is_dir().then_some(dir);
    }
    if root.join("sherex-076.marker").is_file() {
        let current = root.join("shader-replace");
        if current.is_dir() {
            return Some(current);
        }
    }
    [config.paths.shader_replace.clone(), root.join("shader-replace-amd-wide")]
        .into_iter()
        .find(|p| !p.as_os_str().is_empty() && p.is_dir())
}

fn resolve_runtime_dir(root: &Path, game_dir: &Path, folder: &str, marker: &str) -> Option<PathBuf> {
    [root.join(folder), game_dir.join(folder)]
        .into_iter()
        .find(|dir| dir.join(marker).is_file())
}

fn menu_lang(lang: &str) -> Option<&'static str> {
    let low = lang.trim().to_ascii_lowercase();
    if low.starts_with("pt") {
        Some("pt")
    } else if low.starts_with("en") {
        Some("en")
    } else {
        None
    }
}

fn small_card(vram: usize) -> bool {
    vram == 0 || vram < 10 << 30
}

fn tiny_card(vram: usize) -> bool {
    vram != 0 && vram < 6 << 30
}

fn fsr_version(vram: usize) -> &'static str {
    if tiny_card(vram) { "3" } else { "4" }
}

fn stream_budget(chosen: Option<u64>, vram: usize) -> Option<u64> {
    const GIB: usize = 1 << 30;
    chosen.or_else(|| match vram {
        v if v != 0 && v < 5 * GIB => Some(1200),
        v if v != 0 && v < 7 * GIB => Some(2000),
        v if small_card(v) => Some(2800),
        _ => None,
    })
}

fn card_budget(chosen: Option<u64>, vram: usize) -> Option<u64> {
    const GIB: usize = 1 << 30;
    chosen.or_else(|| (7 * GIB..9 * GIB).contains(&vram).then_some(6500))
}

fn kept_mips_mb(vram: usize) -> &'static str {
    const GIB: usize = 1 << 30;
    match vram {
        0 => "256",
        v if v < 7 * GIB => "128",
        v if v < 10 * GIB => "256",
        v if v < 14 * GIB => "512",
        _ => "1024",
    }
}

fn alias_limit_off(vram: usize, water_fix: bool, vram_saver: bool) -> bool {
    let big = vram >= 12 << 30;
    (small_card(vram) && !water_fix) || (vram_saver && !big)
}

fn dstorage_workers(logical: usize) -> usize {
    (logical / 2).clamp(2, 8)
}

fn prompts_style(choice: &str) -> Option<&'static str> {
    match choice.trim().to_ascii_lowercase().as_str() {
        "playstation" | "ps" => Some("playstation"),
        "xbox" => Some("xbox"),
        "keys" | "keyboard" => Some("keys"),
        _ => None,
    }
}

fn ps_pad_mode(choice: &str) -> Option<&'static str> {
    match choice.trim().to_ascii_lowercase().as_str() {
        "direct" | "native" => Some("native"),
        "remapper" | "steam" | "ds4windows" | "off" => Some("0"),
        _ => None,
    }
}

fn vram_hold_mode(choice: &str, vram: usize) -> Option<&'static str> {
    match choice.trim().to_ascii_lowercase().as_str() {
        "off" => None,
        "scenes" => Some("cenas"),
        "game" => Some("1"),
        "total" => Some("total"),
        _ => (vram == 0 || vram < 9 << 30).then_some("1"),
    }
}

fn governor_on(choice: &str, vram: usize) -> bool {
    match choice.trim().to_ascii_lowercase().as_str() {
        "on" => true,
        "off" => false,
        _ => vram == 0 || vram < 9 << 30,
    }
}

fn use_native_workers(logical: usize, saved: u8, force: bool) -> bool {
    (1..=12).contains(&logical) && saved == 8 && !force
}

fn rt_back_value(key: &str) -> &'static str {
    match key {
        "rt_lod_light_shadows" | "rt_dynamic_shadows" => "on",
        _ => "medium",
    }
}

fn apply_sherex_settings(data_dir: &Path, launch: &LaunchOptions) {
    let saved = settings::load(data_dir).unwrap_or_default();
    let mut changes = settings::Values::new();
    let mark = data_dir.join(PRESET_APPLIED_MARK);
    if !mark.is_file() {
        let hw = hardware::detect();
        let tier = presets::recommended(hw.vram(), hw.gpu.as_deref().unwrap_or(""));
        for (key, value) in tier.settings() {
            if !saved.contains_key(*key) {
                changes.insert((*key).into(), (*value).into());
            }
        }
        let _ = fs::create_dir_all(data_dir);
        let _ = fs::write(&mark, format!("{tier:?}\r\n"));
    }
    let backup = data_dir.join(RT_BACKUP);
    if launch.rt_off {
        let mut kept = settings::Values::new();
        for (key, value) in RT_OFF_SETTINGS {
            if saved.get(*key).map(String::as_str) != Some(*value) {
                let own = saved.get(*key).cloned().unwrap_or_else(|| rt_back_value(key).to_owned());
                kept.insert((*key).into(), own);
                changes.insert((*key).into(), (*value).into());
            }
        }
        if !kept.is_empty() && !backup.exists()
            && let Ok(text) = serde_json::to_string_pretty(&kept)
        {
            let _ = fs::write(&backup, text);
        }
    } else if let Ok(text) = fs::read_to_string(&backup) {
        if let Ok(kept) = serde_json::from_str::<settings::Values>(&text) {
            for (key, value) in kept {
                if RT_OFF_SETTINGS.iter().any(|(k, _)| *k == key) {
                    changes.insert(key, value);
                }
            }
        }
        let _ = fs::remove_file(&backup);
    }
    for (key, value) in changes {
        let one = settings::Values::from([(key.clone(), value)]);
        let _ = settings::save(data_dir, &one);
    }
}

fn optiscaler_ini_for_xemfg(xess_dir: &Path, wine: bool) -> String {
    let fg_path = format_path(&xess_dir.join("libxess_fg.dll"), wine);
    let ll_path = format_path(&xess_dir.join("libxell.dll"), wine);
    format!(
        "[FrameGen]\r\n\
         Enabled=false\r\n\
         FGInput=nofg\r\n\
         FGOutput=nofg\r\n\
         \r\n\
         [Inputs]\r\n\
         EnableDlssInputs=false\r\n\
         EnableXeSSInputs=false\r\n\
         EnableFsr2Inputs=false\r\n\
         EnableFsr3Inputs=false\r\n\
         EnableFfxInputs=false\r\n\
         \r\n\
         [Libraries]\r\n\
         XeFGPath={fg_path}\r\n\
         XeLLPath={ll_path}\r\n\
         \r\n\
         [Menu]\r\n\
         OverlayMenu=false\r\n\
         DisableSplash=true\r\n\
         ShowFps=false\r\n\
         ShortcutKey=-1\r\n\
         FpsShortcutKey=-1\r\n\
         FpsCycleShortcutKey=-1\r\n\
         FGShortcutKey=-1\r\n\
         \r\n\
         [Spoofing]\r\n\
         Dxgi=false\r\n\
         DxgiFactoryWrapping=false\r\n\
         StreamlineSpoofing=false\r\n\
         \r\n\
         [Plugins]\r\n\
         LoadAsiPlugins=true\r\n\
         \r\n\
         [FSR]\r\n\
         Fsr4DoNotLoadAmdxc64=true\r\n\
         \r\n\
         [fakenvapi]\r\n\
         UseFakenvapi=false\r\n\
         \r\n\
         [Log]\r\n\
         LogToFile=true\r\n\
         LogLevel=2\r\n\
         SingleFile=true\r\n"
    )
}

fn mfg_universal_json_for_xemfg(existing: &str, frames: u32, standalone: bool) -> String {
    let mut obj = serde_json::from_str::<serde_json::Value>(existing)
        .ok()
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();
    let mult = frames.clamp(2, 6);
    obj.insert("multiplier".into(), serde_json::json!(mult));
    if standalone {
        obj.insert("standalone".into(), serde_json::json!(true));
    }
    let mut s = serde_json::to_string_pretty(&serde_json::Value::Object(obj)).unwrap_or_default();
    s.push('\n');
    s
}

fn effective_profile(config: &Config) -> Config {
    let mut result = config.clone();
    let force_custom = env::var("SHEREX_PROFILE")
        .map(|v| v.eq_ignore_ascii_case("custom"))
        .unwrap_or(false);
    if !result.launch.sherex_custom && !force_custom {
        result.launch.resolution = "1920x1080".into();
        result.launch.ultrawide = false;
        result.launch.use_mfg_unlocker = false;
        result.launch.xemfg_nvidia = false;
    }
    result
}

pub fn build_plan(
    raw_config: &Config,
    kind: Kind,
    lang: &str,
    wine_paths: bool,
    apply_effects: bool,
) -> Result<Plan> {
    let hw = hardware::detect();
    let root = runtime_dir(&raw_config.paths.larp_exe)?;
    let effective = effective_profile(raw_config);
    let config = &effective;
    let paths = &config.paths;

    ensure!(
        !config::is_launcher_exe(&paths.larp_exe),
        "VODKA Executable is set to the launcher itself. Select vodka.exe."
    );

    let exe = core_exe(config, &root);
    let program = format_path(&exe, wine_paths);
    let cwd = format_path(&root, wine_paths);

    let mut unset_set: BTreeSet<String> = BTreeSet::new();
    for k in MANAGED_LARP_ENV_KEYS {
        unset_set.insert((*k).to_owned());
    }
    for k in SHEREX_LARP_ENV_KEYS {
        unset_set.insert((*k).to_owned());
    }
    for def in settings::SETTINGS {
        if let Some(env_k) = def.env {
            unset_set.insert(env_k.to_ascii_uppercase());
        }
    }

    let mut env_map: BTreeMap<String, String> = BTreeMap::new();
    let mut notes: Vec<String> = Vec::new();
    env_map.insert("LARP_LOG".into(), "info".into());
    env_map.insert("NO_COLOR".into(), "1".into());

    if kind == Kind::Profile {
        return Ok(Plan {
            schema_version: 1,
            sherex_version: crate::updater::CURRENT_VERSION.to_owned(),
            kind: kind.as_str().to_owned(),
            program,
            args: Vec::new(),
            cwd,
            env: env_map,
            unset: unset_set.into_iter().collect(),
            notes,
            hardware: hw,
        });
    }

    config::validate_path("gameDir", &paths.game_dir)?;
    config::validate_path("cacheDir", &paths.cache_dir)?;
    config::validate_path("shaderReplace", &paths.shader_replace)?;
    config::validate_path("bindings", &paths.bindings)?;
    let data = config::data_dir(&paths.data_dir)?;

    if apply_effects {
        fs::create_dir_all(&paths.cache_dir).context("Creating the shader cache directory")?;
        fs::create_dir_all(data.join("7952987A")).ok();
    }

    let is_nvidia = nvidia_core(&root);
    let Some(sdir) = shader_dir(config, &root) else {
        let wanted = if is_nvidia { NVIDIA_SHADERS } else { "shader-replace-amd-wide" };
        bail!("Missing '{wanted}' folder beside vodka.exe ({})", root.join(wanted).display());
    };

    env_map.insert("LARP_GAME_DIR".into(), format_path(&paths.game_dir, wine_paths));
    env_map.insert("LARP_CACHE_DIR".into(), format_path(&paths.cache_dir, wine_paths));
    env_map.insert("LARP_SHADER_REPLACE".into(), format_path(&sdir, wine_paths));
    env_map.insert("LARP_DATA_DIR".into(), format_path(&data, wine_paths));
    env_map.insert(
        "SHEREX_PROFILE".into(),
        if config.launch.sherex_custom || env::var("SHEREX_PROFILE").is_ok_and(|v| v.eq_ignore_ascii_case("custom")) {
            "custom".into()
        } else {
            "standard".into()
        },
    );

    if apply_effects && kind == Kind::Play && (config.launch.sherex_custom || env::var("SHEREX_PROFILE").is_ok_and(|v| v.eq_ignore_ascii_case("custom"))) {
        apply_sherex_settings(&data, &config.launch);
    }

    let dlss_dir = resolve_runtime_dir(&root, &paths.game_dir, "dlss", "nvngx_dlss.dll")
        .unwrap_or_else(|| root.join("dlss"));
    let fsr_dir = resolve_runtime_dir(&root, &paths.game_dir, "fsr", "amd_fidelityfx_loader_dx12.dll")
        .unwrap_or_else(|| root.join("fsr"));
    let xess_dir = resolve_runtime_dir(&root, &paths.game_dir, "xess", "libxess.dll")
        .unwrap_or_else(|| root.join("xess"));
    let streamline_dir = resolve_runtime_dir(&root, &paths.game_dir, "streamline", "sl.interposer.dll")
        .unwrap_or_else(|| root.join("streamline"));

    env_map.insert("LARP_DLSS_PATH".into(), format_path(&dlss_dir, wine_paths));
    env_map.insert("LARP_FSR_PATH".into(), format_path(&fsr_dir, wine_paths));
    env_map.insert("LARP_XESS_PATH".into(), format_path(&xess_dir, wine_paths));
    env_map.insert("LARP_STREAMLINE_DIR".into(), format_path(&streamline_dir, wine_paths));

    let bindings_path = bindings::resolve_path(&paths.bindings, &paths.game_dir, &data);
    if apply_effects && !bindings_path.exists() {
        let _ = bindings::save(&bindings_path, bindings::Bindings::default());
    }
    env_map.insert("LARP_MNK_BINDINGS".into(), format_path(&bindings_path, wine_paths));
    if !config.theme.preset.is_empty() {
        env_map.insert("LARP_OVERLAY_THEME".into(), config.theme.preset.clone());
    }
    if let Some(ml) = menu_lang(lang) {
        env_map.insert("LARP_MENU_LANG".into(), ml.into());
    }

    let launch = &config.launch;
    if apply_effects && !launch.true_keys {
        if let Ok(tk) = truekeys::sync(&paths.game_dir, &root, GAME_EXE, false)
            && tk != "off"
        {
            notes.push(format!("TrueKeys: {tk}"));
        }
    } else if apply_effects && launch.true_keys {
        match truekeys::sync(&paths.game_dir, &root, GAME_EXE, true) {
            Ok(tk) => notes.push(format!("TrueKeys: {tk}")),
            Err(err) => notes.push(format!("TrueKeys warning: {err}")),
        }
    }

    let mut saved_settings = settings::load(&data).unwrap_or_default();
    if !launch.sherex_custom && !env::var("SHEREX_PROFILE").is_ok_and(|v| v.eq_ignore_ascii_case("custom")) {
        saved_settings.insert("upscaler".into(), "fsr".into());
        saved_settings.insert("upscaler_mode".into(), "quality".into());
        saved_settings.insert("frame_generator".into(), "xess".into());
        saved_settings.insert("frame_generation".into(), "2x".into());
    }

    let fg_gen = saved_settings.get("frame_generator").map(String::as_str).unwrap_or("default");
    let fg_mode = saved_settings.get("frame_generation").map(String::as_str).unwrap_or("default");
    let xess_fg_active = fg_gen.eq_ignore_ascii_case("xess") && !fg_mode.eq_ignore_ascii_case("off") && !fg_mode.eq_ignore_ascii_case("default");
    let xemfg_wanted = launch.use_mfg_unlocker && (xess_fg_active || launch.xemfg_nvidia);

    if xess_fg_active {
        let fg_num = match fg_mode {
            "3x" => "3",
            "4x" => "4",
            _ => "2",
        };
        env_map.insert("LARP_XESS_FG".into(), fg_num.into());
    }

    if xemfg_wanted {
        let opti_dir = root.join("optiscaler");
        let opti_asi = opti_dir.join("OptiScaler.asi");
        let mfg_asi = opti_dir.join("OptiScaler").join("MFGUnlocker.asi");
        if opti_asi.is_file() && mfg_asi.is_file() {
            if apply_effects {
                let _ = fs::write(opti_dir.join("OptiScaler.ini"), optiscaler_ini_for_xemfg(&xess_dir, wine_paths));
                let json_path = opti_dir.join("RTXMFG-Universal.json");
                let existing = fs::read_to_string(&json_path).unwrap_or_default();
                let _ = fs::write(json_path, mfg_universal_json_for_xemfg(&existing, launch.xemfg_frames, true));
            }
            env_map.insert("LARP_OPTISCALER".into(), format_path(&opti_asi, wine_paths));
        }
    }

    if !launch.mfg_unlocker.as_os_str().is_empty() && launch.use_mfg_unlocker {
        env_map.insert("LARP_MFG_UNLOCKER".into(), format_path(&launch.mfg_unlocker, wine_paths));
    }

    if launch.resolution != settings::DEFAULT && !launch.resolution.is_empty() {
        env_map.insert("LARP_RESOLUTION".into(), launch.resolution.clone());
    }
    if launch.dlss_preset != settings::DEFAULT && !launch.dlss_preset.is_empty() {
        env_map.insert("LARP_DLSS_PRESET".into(), launch.dlss_preset.clone());
    }
    if launch.dlss_int8 != "off" && !launch.dlss_int8.is_empty() {
        env_map.insert("LARP_DLSS_INT8".into(), launch.dlss_int8.clone());
        let int8_dir = root.join("dlss-int8");
        if int8_dir.is_dir() {
            env_map.insert("LARP_DLSS_INT8_DIR".into(), format_path(&int8_dir, wine_paths));
        }
    }

    let mut owned = Vec::new();
    if launch.ultimate_edition {
        owned.push("ultimate");
    }
    if launch.vice_city_pack {
        owned.push("vice_city");
    }
    if !owned.is_empty() {
        env_map.insert("LARP_OWNED".into(), owned.join(","));
    }

    if launch.rt_off {
        env_map.insert("LARP_LIGHTING".into(), "own".into());
        env_map.insert("LARP_AMBIENT".into(), "1".into());
        env_map.insert("LARP_AMBIENT_LEVEL".into(), "2.0".into());
        env_map.insert("LARP_RT".into(), "off".into());
    } else {
        env_map.insert("LARP_RT".into(), "hardware".into());
    }

    env_map.insert("LARP_SUBRENDER_WORKERS".into(), launch.subrender_workers.to_string());
    env_map.insert("LARP_LAZY_PIPELINES".into(), if launch.lazy_pipelines { "1" } else { "0" }.into());
    env_map.insert("LARP_PERF_OVERLAY".into(), if launch.perf_overlay { "1" } else { "0" }.into());
    env_map.insert("LARP_ULTRAWIDE".into(), if launch.ultrawide { "1" } else { "0" }.into());
    if !launch.allow_tearing {
        env_map.insert("LARP_NO_TEARING".into(), "1".into());
    }
    if launch.vsync {
        env_map.insert("LARP_VSYNC".into(), "1".into());
    }
    if launch.weather_fix {
        env_map.insert("LARP_WEATHER_FIX".into(), "1".into());
    }
    if !launch.ds_triggers {
        env_map.insert("LARP_DS_TRIGGERS".into(), "0".into());
    }
    if !launch.ds_haptics {
        env_map.insert("LARP_DS_HAPTICS".into(), "0".into());
    }
    if matches!(launch.ds_trigger_strength.as_str(), "strong" | "medium" | "weak" | "off") {
        env_map.insert("LARP_DS_TRIGGER_STRENGTH".into(), launch.ds_trigger_strength.clone());
    }
    if launch.ds_lightbar != "dynamic" && !launch.ds_lightbar.is_empty() {
        env_map.insert("LARP_DS_LIGHTBAR".into(), launch.ds_lightbar.clone());
    }
    if let Some(bias) = launch.mip_bias {
        env_map.insert("LARP_MIP_BIAS".into(), bias.to_string());
    }
    if let Some(cap) = launch.dstorage_cache_gb {
        env_map.insert("LARP_DSTORAGE_CACHE_GB".into(), cap.to_string());
    }
    if let Some(style) = prompts_style(&launch.prompts) {
        env_map.insert("LARP_PROMPTS".into(), style.into());
    }
    if let Some(mode) = ps_pad_mode(&launch.ps_pad) {
        env_map.insert("LARP_DUALSENSE".into(), mode.into());
    }

    let vram = hw.vram();
    if governor_on(&launch.detail_governor, vram) {
        env_map.insert("LARP_DETAIL_GOVERNOR".into(), "1".into());
    }
    if let Some(mode) = vram_hold_mode(&launch.vram_hold, vram) {
        env_map.insert("LARP_POOL_LIMIT".into(), mode.into());
        if let Some(mb) = launch.vram_hold_mb.filter(|mb| *mb >= 1024) {
            env_map.insert("LARP_POOL_LIMIT_MB".into(), mb.to_string());
        }
    }

    // sherex_amd_env
    if !is_nvidia {
        env_map.insert("LARP_FSR_VERSION".into(), fsr_version(vram).into());
    }
    env_map.insert("LARP_NO_MODS".into(), if launch.kerosene && launch.lafy_music { "0" } else { "1" }.into());
    env_map.insert("LARP_KEPT_MIPS_MB".into(), kept_mips_mb(vram).into());
    env_map.insert("LARP_MEM_LOG".into(), "1".into());
    env_map.insert("LARP_SEND_AS_PREPARED".into(), "1".into());
    env_map.insert("LARP_SEND_AS_PREPARED_MIN_WEIGHT".into(), "256".into());
    env_map.insert("LARP_ASYNC_COMPUTE".into(), if launch.async_compute { "1" } else { "0" }.into());
    env_map.insert("LARP_DEFER_LISTS".into(), if launch.defer_lists { "1" } else { "0" }.into());
    env_map.insert("LARP_MNK".into(), if launch.keyboard_mouse { "1" } else { "0" }.into());
    if !is_nvidia {
        env_map.insert("LARP_RT_FAST_TRACE".into(), "0".into());
        env_map.insert("LARP_ALIAS_DIRECT".into(), "0".into());
        env_map.insert("LARP_PLACE_MOVE".into(), "0".into());
        env_map.insert("LARP_ANTILAG".into(), if launch.anti_lag { "1" } else { "0" }.into());
    }
    let small = small_card(vram);
    if small {
        env_map.insert("LARP_RESIDENCY_ALIAS_POOL".into(), "0".into());
    }
    if alias_limit_off(vram, launch.water_fix, launch.vram_saver) {
        env_map.insert("LARP_ALIAS_OVERLAP_LIMIT".into(), "0".into());
    }
    env_map.insert(
        "LARP_DSTORAGE_WORKERS".into(),
        env::var("LARP_DSTORAGE_WORKERS").unwrap_or_else(|_| dstorage_workers(hw.logical_cores()).to_string()),
    );
    if hw.ram_bytes != 0 && hw.ram_bytes < 20 << 30 {
        env_map.insert("LARP_DSTORAGE_RAM_MB".into(), "0".into());
    }
    if small {
        env_map.insert("LARP_VRAM_RESERVE_PCT".into(), "85".into());
        if !tiny_card(vram) {
            env_map.insert("LARP_AUTO_TEXTURES".into(), "0".into());
        }
    }
    env_map.insert("LARP_RT_HOLD_FRAMES".into(), launch.rt_hold_frames.unwrap_or(300).to_string());
    let fill = launch.fill_screen.trim().to_ascii_lowercase();
    env_map.insert("LARP_BORDERLESS_STRETCH".into(), if fill == "stretch" { "1" } else { "0" }.into());
    env_map.insert("LARP_BORDERLESS_CROP".into(), if fill == "crop" { "1" } else { "0" }.into());
    if launch.exclusive_fullscreen {
        env_map.insert("LARP_DISPLAY_MODE".into(), "exclusive".into());
    }

    // Sherex AMD 2.5.28 (VODKA 0.7.6) overrides
    if !is_nvidia && root.join("sherex-076.marker").is_file() {
        let force = env::var("SHEREX_KEEP_WORKERS").as_deref() == Ok("1");
        if use_native_workers(hw.logical_cores(), launch.subrender_workers, force) {
            env_map.remove("LARP_SUBRENDER_WORKERS");
        }
        env_map.insert("LARP_LAZY_PIPELINES".into(), "0".into());
        for key in [
            "LARP_DSTORAGE_WORKERS",
            "LARP_SEND_AS_PREPARED_MIN_WEIGHT",
            "LARP_SEND_AS_PREPARED",
            "LARP_FSR_VERSION",
            "LARP_RT_FAST_TRACE",
        ] {
            env_map.remove(key);
        }

        // stable_light
        env_map.insert("LARP_SUN_TILE_PACK".into(), "0".into());
        if (4 << 30..9 << 30).contains(&vram) {
            let draw = saved_settings.get("draw_scale").map(String::as_str);
            let pct = draw
                .and_then(|s| s.strip_suffix('%'))
                .and_then(|s| s.parse::<u32>().ok());
            if pct.is_none() || pct == Some(50) {
                env_map.insert("LARP_DRAW_SCALE".into(), "40%".into());
            }
        }
    }

    if kind == Kind::Shaders {
        let seed = root.join(PIPELINE_SEED);
        if seed.is_file() {
            env_map.insert("LARP_PIPELINE_SEED".into(), format_path(&seed, wine_paths));
        }
        let args = vec![
            "prepare-shaders".into(),
            format_path(&paths.game_dir, wine_paths),
            "--pipelines".into(),
        ];
        return Ok(Plan {
            schema_version: 1,
            sherex_version: crate::updater::CURRENT_VERSION.to_owned(),
            kind: kind.as_str().to_owned(),
            program,
            args,
            cwd,
            env: env_map,
            unset: unset_set.into_iter().collect(),
            notes,
            hardware: hw,
        });
    }

    let mut args = vec![
        "run".into(),
        format_path(&paths.game_dir.join(GAME_EXE), wine_paths),
        "--execute".into(),
        "--console".into(),
        launch.console.clone(),
    ];
    if let Some(sb) = stream_budget(launch.stream_budget, vram) {
        args.push("--stream-budget".into());
        args.push(sb.to_string());
    }
    if let Some(cb) = card_budget(launch.card_budget, vram) {
        args.push("--card-budget".into());
        args.push(cb.to_string());
    }
    args.push("--".into());
    if launch.skip_intro {
        args.push("-skipToIIS".into());
    }

    Ok(Plan {
        schema_version: 1,
        sherex_version: crate::updater::CURRENT_VERSION.to_owned(),
        kind: kind.as_str().to_owned(),
        program,
        args,
        cwd,
        env: env_map,
        unset: unset_set.into_iter().collect(),
        notes,
        hardware: hw,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worker_policy_matches_upstream() {
        assert!(use_native_workers(12, 8, false));
        assert!(!use_native_workers(12, 8, true));
        assert!(!use_native_workers(12, 5, false));
        assert!(!use_native_workers(16, 8, false));
        assert!(!use_native_workers(0, 8, false));
    }

    #[test]
    fn wine_path_formats_posix_paths() {
        assert_eq!(to_wine_path(Path::new("/mnt/games/vodka.exe")), r"Z:\mnt\games\vodka.exe");
    }
}
