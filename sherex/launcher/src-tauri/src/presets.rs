//! Sherex AMD: graphics presets (Máximo / Ultra / Alto / Médio / Baixo) of the title's F10 settings,
//! and the one each PC gets by its card ([`recommended`]): by its memory and, since 1.17, by the card
//! itself (a 16 GB RX 7600 XT is no RX 7900; the top cards get the sharper Máximo).
//!
//! Rule for whoever changes these (see CLAUDE.md, "Presets"): fps first, the picture kept good.
//! Médio is the configuration measured on the reference RX 6600 8 GB (fps held, the card inside
//! its budget); the others step from it. Before the game starts the recommended preset fills the
//! options the player has not set (`process::apply_sherex_settings`); a preset picked in the
//! launcher writes all of its options.

use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Tier {
    Maximo,
    Ultra,
    Alto,
    Medio,
    Baixo,
    Minimo,
    /// Sherex 2.5.28: os perfis do Radeon City 0.6.0 (Motatech2009, feitos numa RX 7600 8 GB), no F10 daqui.
    Cidade,
    Cidade30,
}

impl Tier {
    pub const ALL: [Tier; 8] =
        [Tier::Maximo, Tier::Ultra, Tier::Alto, Tier::Medio, Tier::Baixo, Tier::Minimo, Tier::Cidade, Tier::Cidade30];

    /// The preset's options, in the title's settings.ini names and values.
    pub fn settings(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Tier::Maximo => MAXIMO,
            Tier::Ultra => ULTRA,
            Tier::Alto => ALTO,
            Tier::Medio => MEDIO,
            Tier::Baixo => BAIXO,
            Tier::Minimo => MINIMO,
            Tier::Cidade => CIDADE,
            Tier::Cidade30 => CIDADE30,
        }
    }
}

/// Sherex AMD 1.17: the top cards (RX 6800 XT to 6950 XT, RX 7900, RX 9070; RTX 3090, 4080/4090,
/// 5080/5090): Ultra drawn at 77% of the output instead of 67% ("ultra quality"). The game is held
/// by the processor and its 30 fps cap well before such a card: what it has to spare goes to a
/// sharper picture, which costs the card only. The quality levels stay at "high": "ultra" is a
/// value no one has tested in this title.
const MAXIMO: &[(&str, &str)] = &[
    ("upscaler", "fsr"),
    ("upscaler_mode", "ultra quality"),
    ("texture_detail", "full"),
    ("directional_shadow_quality", "high"),
    ("local_shadow_quality", "high"),
    ("mirror_quality", "high"),
    ("particle_quality", "high"),
    ("reflection_quality", "high"),
    ("volumetrics_quality", "high"),
    ("water_quality", "high"),
    ("alpha_transmission", "high"),
    ("decal_quality", "high"),
    ("deepsurface_quality", "high"),
    ("grass_lod", "1"),
    ("lod_scale", "1"),
    ("rt_directional_shadows", "high"),
    ("rt_local_shadows", "high"),
    ("rt_lod_light_shadows", "on"),
    ("rt_dynamic_shadows", "on"),
    ("bvh_quality", "high"),
    ("reflex", "off"),
    // Sherex AMD 1.17: the frame generation the reference RX 6600 plays with (XeSS 2x; FSR's was
    // uglier and gave nothing, 11-12/12): base 30 -> 60 shown. Not on 4-6 GB cards (its memory).
    ("frame_generation", "2x"),
    ("frame_generator", "xess"),
];

/// Cards of 16 GB and more (RX 6800, RX 7800 XT): everything high, the upscaler at quality.
const ULTRA: &[(&str, &str)] = &[
    ("upscaler", "fsr"),
    ("upscaler_mode", "quality"),
    ("texture_detail", "full"),
    ("directional_shadow_quality", "high"),
    ("local_shadow_quality", "high"),
    ("mirror_quality", "high"),
    ("particle_quality", "high"),
    ("reflection_quality", "high"),
    ("volumetrics_quality", "high"),
    ("water_quality", "high"),
    ("alpha_transmission", "high"),
    ("decal_quality", "high"),
    ("deepsurface_quality", "high"),
    ("grass_lod", "1"),
    ("lod_scale", "1"),
    ("rt_directional_shadows", "high"),
    ("rt_local_shadows", "high"),
    ("rt_lod_light_shadows", "on"),
    ("rt_dynamic_shadows", "on"),
    ("bvh_quality", "high"),
    ("reflex", "off"),
    // Sherex AMD 1.17: the frame generation the reference RX 6600 plays with (XeSS 2x; FSR's was
    // uglier and gave nothing, 11-12/12): base 30 -> 60 shown. Not on 4-6 GB cards (its memory).
    ("frame_generation", "2x"),
    ("frame_generator", "xess"),
];

/// Cards of 10-12 GB (RX 6700 XT, RX 7700 XT, RX 6750 XT): full textures, the costly passes at
/// medium.
const ALTO: &[(&str, &str)] = &[
    ("upscaler", "fsr"),
    ("upscaler_mode", "quality"),
    ("texture_detail", "full"),
    ("directional_shadow_quality", "high"),
    ("local_shadow_quality", "medium"),
    ("mirror_quality", "medium"),
    ("particle_quality", "medium"),
    ("reflection_quality", "medium"),
    ("volumetrics_quality", "medium"),
    ("water_quality", "high"),
    ("alpha_transmission", "medium"),
    ("decal_quality", "high"),
    ("deepsurface_quality", "medium"),
    ("grass_lod", "0.75"),
    ("lod_scale", "1"),
    ("rt_directional_shadows", "medium"),
    ("rt_local_shadows", "medium"),
    ("rt_lod_light_shadows", "on"),
    ("rt_dynamic_shadows", "on"),
    ("bvh_quality", "medium"),
    ("reflex", "off"),
    // Sherex AMD 1.17: the frame generation the reference RX 6600 plays with (XeSS 2x; FSR's was
    // uglier and gave nothing, 11-12/12): base 30 -> 60 shown. Not on 4-6 GB cards (its memory).
    ("frame_generation", "2x"),
    ("frame_generator", "xess"),
];

/// Cards of 8 GB (RX 6600 / 6600 XT / 6650 XT / 7600): the configuration measured on the RX 6600
/// (what `process` wrote for unset options on 8 GB cards since 1.10.28). 1.16.28: full textures,
/// with the engine's streaming pressure thinning the far ones first while the card is past its
/// target and at the system's budget (one level down took the nearest ones too; RX 6600, 12/12
/// tests 25-30).
const MEDIO: &[(&str, &str)] = &[
    ("upscaler", "fsr"),
    ("upscaler_mode", "quality"),
    ("texture_detail", "full"),
    ("directional_shadow_quality", "medium"),
    ("mirror_quality", "low"),
    ("particle_quality", "low"),
    ("reflection_quality", "low"),
    ("volumetrics_quality", "medium"),
    ("water_quality", "medium"),
    ("alpha_transmission", "medium"),
    ("decal_quality", "medium"),
    ("deepsurface_quality", "medium"),
    ("grass_lod", "0.5"),
    // Aiming turns the depth-of-field blur on: its passes cost fps and hitch the first aims.
    ("depth_of_field", "off"),
    ("reflex", "off"),
    // Sherex AMD 1.17: the frame generation the reference RX 6600 plays with (XeSS 2x; FSR's was
    // uglier and gave nothing, 11-12/12): base 30 -> 60 shown. Not on 4-6 GB cards (its memory).
    ("frame_generation", "2x"),
    ("frame_generator", "xess"),
];

/// Sherex 2.5.28: "Cidade · Texturas próximas" do Radeon City 0.6.0: o Médio com a cidade (pedestres e tráfego) em
/// 75%, a distância de desenho em 80% (o F10 não tem 75), a textura um nível abaixo com a faixa perto da câmera inteira
/// enquanto há folga (o motor, `LARP_RC_NEAR_TEXTURES`) e sem geração de quadros (a meta dele é 30 fps de verdade).
const CIDADE: &[(&str, &str)] = &[
    ("upscaler", "fsr"),
    ("upscaler_mode", "quality"),
    ("texture_detail", "1 level down"),
    ("directional_shadow_quality", "medium"),
    ("mirror_quality", "low"),
    ("particle_quality", "low"),
    ("reflection_quality", "low"),
    ("volumetrics_quality", "medium"),
    ("water_quality", "medium"),
    ("alpha_transmission", "medium"),
    ("decal_quality", "medium"),
    ("deepsurface_quality", "medium"),
    ("grass_lod", "0.5"),
    ("depth_of_field", "off"),
    ("reflex", "off"),
    ("draw_scale", "80%"),
    ("crowd_density", "75%"),
    ("traffic_density", "75%"),
    ("frame_generation", "off"),
];

/// Sherex 2.5.28: "Cidade · Meta de 30 FPS" do Radeon City 0.6.0: o de cima com o FSR em equilibrado (58% no dele).
const CIDADE30: &[(&str, &str)] = &[
    ("upscaler", "fsr"),
    ("upscaler_mode", "balanced"),
    ("texture_detail", "1 level down"),
    ("directional_shadow_quality", "medium"),
    ("mirror_quality", "low"),
    ("particle_quality", "low"),
    ("reflection_quality", "low"),
    ("volumetrics_quality", "medium"),
    ("water_quality", "medium"),
    ("alpha_transmission", "medium"),
    ("decal_quality", "medium"),
    ("deepsurface_quality", "medium"),
    ("grass_lod", "0.5"),
    ("depth_of_field", "off"),
    ("reflex", "off"),
    ("draw_scale", "80%"),
    ("crowd_density", "75%"),
    ("traffic_density", "75%"),
    ("frame_generation", "off"),
];

/// Cards under 8 GB or older ones (RX 5000, RX 400/500, RX 6500 XT): everything low, the upscaler
/// at performance; textures two levels down so the card stays inside its memory.
const BAIXO: &[(&str, &str)] = &[
    ("upscaler", "fsr"),
    ("upscaler_mode", "performance"),
    ("texture_detail", "2 levels down"),
    ("directional_shadow_quality", "low"),
    ("local_shadow_quality", "low"),
    ("mirror_quality", "low"),
    ("particle_quality", "low"),
    ("reflection_quality", "low"),
    ("volumetrics_quality", "low"),
    ("water_quality", "low"),
    ("alpha_transmission", "low"),
    ("decal_quality", "low"),
    ("deepsurface_quality", "low"),
    ("grass_lod", "0.25"),
    ("lod_scale", "0.75"),
    ("rt_directional_shadows", "low"),
    ("rt_local_shadows", "low"),
    ("rt_lod_light_shadows", "off"),
    ("rt_dynamic_shadows", "off"),
    ("bvh_quality", "low"),
    ("depth_of_field", "off"),
    ("reflex", "off"),
    ("frame_generation", "off"),
];

/// Sherex AMD 1.17: what a card is beside its memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Class {
    /// The fastest of each family: the sharper Máximo.
    Top,
    /// Much memory on a modest chip (RX 7600 XT, RX 9060 XT, RTX 4060 Ti / 5060 Ti 16 GB): Alto, not Ultra.
    Modest,
    Other,
}

fn class(gpu: &str) -> Class {
    let gpu = gpu.to_ascii_lowercase();
    let has = |names: &[&str]| names.iter().any(|n| gpu.contains(n));
    if has(&["rx 9070", "rx 7900", "rx 6950", "rx 6900", "rx 6800 xt", "rtx 3090", "rtx 4080", "rtx 4090", "rtx 5080", "rtx 5090"]) {
        Class::Top
    } else if has(&["rx 7600 xt", "rx 9060", "rtx 4060 ti", "rtx 5060 ti", "rtx 3060"]) {
        Class::Modest
    } else {
        Class::Other
    }
}

/// Sherex AMD 1.17: 4 GB cards (RX 6500 XT, RX 5500 XT 4 GB, GTX 1650...): Baixo with the nearer
/// object detail (fewer objects drawn and kept) and the game's distant shadows off, so the card
/// stays inside its memory: on an RX 6500 XT (x4 link) what spills stalls everything. "Massinha"
/// is the price; the launcher also gives these cards a 1,200 MB streaming budget, FSR 3.1 and the
/// automatic texture levels (`process`). Not tested on such a card.
const MINIMO: &[(&str, &str)] = &[
    ("upscaler", "fsr"),
    ("upscaler_mode", "performance"),
    ("texture_detail", "2 levels down"),
    ("directional_shadow_quality", "low"),
    ("local_shadow_quality", "low"),
    ("mirror_quality", "low"),
    ("particle_quality", "low"),
    ("reflection_quality", "low"),
    ("volumetrics_quality", "low"),
    ("water_quality", "low"),
    ("alpha_transmission", "low"),
    ("decal_quality", "low"),
    ("deepsurface_quality", "low"),
    ("grass_lod", "0.25"),
    ("lod_scale", "0.5"),
    ("rt_directional_shadows", "low"),
    ("rt_local_shadows", "low"),
    ("rt_lod_light_shadows", "off"),
    ("rt_dynamic_shadows", "off"),
    ("bvh_quality", "low"),
    ("depth_of_field", "off"),
    ("reflex", "off"),
    ("frame_generation", "off"),
];

/// The preset for a card with `vram` bytes of its own memory (0: unknown) named `gpu`.
pub fn recommended(vram: usize, gpu: &str) -> Tier {
    const GIB: usize = 1 << 30;
    if vram != 0 && vram < 5 * GIB {
        return Tier::Minimo;
    }
    if crate::updater::older_amd(gpu) {
        return Tier::Baixo;
    }
    // DXGI gives a little under the card's size (an 8 GB card: ~7.9 GiB).
    match vram {
        0 => Tier::Medio,
        v if v >= 15 * GIB => match class(gpu) {
            Class::Top => Tier::Maximo,
            Class::Modest => Tier::Alto,
            Class::Other => Tier::Ultra,
        },
        v if v >= 10 * GIB => Tier::Alto,
        v if v >= 7 * GIB => Tier::Medio,
        _ => Tier::Baixo,
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Presets {
    pub recommended: Tier,
    pub presets: Vec<(Tier, Vec<(String, String)>)>,
}

/// Every preset and the one for this PC, for the launcher's Play page.
pub fn list() -> Presets {
    let hw = crate::hardware::detect();
    Presets {
        recommended: recommended(hw.vram(), hw.gpu.as_deref().unwrap_or("")),
        presets: Tier::ALL
            .iter()
            .map(|t| (*t, t.settings().iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect()))
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const GIB: usize = 1 << 30;

    #[test]
    fn each_card_gets_its_preset() {
        assert_eq!(recommended(16 * GIB - (200 << 20), "AMD Radeon RX 6800 XT"), Tier::Maximo);
        assert_eq!(recommended(16 * GIB - (200 << 20), "AMD Radeon RX 9070 XT"), Tier::Maximo);
        assert_eq!(recommended(24 * GIB - (200 << 20), "AMD Radeon RX 7900 XTX"), Tier::Maximo);
        assert_eq!(recommended(16 * GIB - (200 << 20), "AMD Radeon RX 6800"), Tier::Ultra);
        assert_eq!(recommended(16 * GIB - (200 << 20), "AMD Radeon RX 7800 XT"), Tier::Ultra);
        assert_eq!(recommended(16 * GIB - (200 << 20), "AMD Radeon RX 7600 XT"), Tier::Alto);
        assert_eq!(recommended(16 * GIB - (200 << 20), "AMD Radeon RX 9060 XT"), Tier::Alto);
        assert_eq!(recommended(8 * GIB - (200 << 20), "AMD Radeon RX 9060 XT"), Tier::Medio);
        assert_eq!(recommended(8 * GIB - (200 << 20), "AMD Radeon RX 7600"), Tier::Medio);
        assert_eq!(recommended(12 * GIB - (200 << 20), "AMD Radeon RX 7700 XT"), Tier::Alto);
        assert_eq!(recommended(12 * GIB - (200 << 20), "AMD Radeon RX 6700 XT"), Tier::Alto);
        assert_eq!(recommended(8146 << 20, "AMD Radeon RX 6600"), Tier::Medio);
        assert_eq!(recommended(4 * GIB - (200 << 20), "AMD Radeon RX 6500 XT"), Tier::Minimo);
        assert_eq!(recommended(4 * GIB, "NVIDIA GeForce GTX 1650"), Tier::Minimo);
        assert_eq!(recommended(6 * GIB - (200 << 20), "AMD Radeon RX 5600 XT"), Tier::Baixo);
        assert_eq!(recommended(8 * GIB, "AMD Radeon RX 5700 XT"), Tier::Baixo);
        assert_eq!(recommended(0, ""), Tier::Medio);
    }

    #[test]
    fn every_preset_uses_known_options_with_known_values() {
        let defs = larp_game_values();
        for tier in Tier::ALL {
            for (key, value) in tier.settings() {
                let choices = defs.iter().find(|(k, _)| k == key).map(|(_, c)| c.clone());
                let choices = choices.unwrap_or_else(|| panic!("{tier:?}: {key} is no setting"));
                assert!(choices.iter().any(|c| c == value), "{tier:?}: {key}={value} is no choice of {choices:?}");
            }
        }
    }

    fn larp_game_values() -> Vec<(String, Vec<String>)> {
        crate::settings::definitions()
            .into_iter()
            .map(|d| (d.key.to_string(), d.choices.iter().map(|c| c.to_string()).collect()))
            .collect()
    }
}
