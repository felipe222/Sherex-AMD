//! Sherex AMD: luz de preenchimento dos interiores sem RT (`LARP_AMBIENT`).
//!
//! Sem RT, a luz indireta do jogo sai quase zero dentro de casa: nenhum raio acerta parede, e o jogo zera o céu nos
//! pixels de interior. O interior fica preto e a exposição automática estoura a porta e os reflexos. Logo depois de
//! cada `CS_ScreenProbes_TemporalResolve*` do jogo (a luz indireta da tela já resolvida), um passo nosso
//! (`ambient/fill.hlsl`) dá a cada pixel que o jogo marca como interior (bit 3 do stencil da cena) no mínimo uma luz de
//! preenchimento: a média da luz indireta dos pixels de fora no quadro anterior x `LARP_AMBIENT_LEVEL`, morna, com a
//! oclusão de contato e de canto. Pixel de fora: nada muda.
//!
//! Porte (GPL-3.0) da fase 1 do `ambient` do ReVIctory (ReTerryDavis/ReVIctory, `crates/victory-gpu/src/ambient/`):
//! o reconhecimento dos passos pelo nome no container, as posições das texturas nas tabelas do jogo, a máscara de
//! interior e as funções do shader (ver `ambient/fill.hlsl`). O que é do Sherex: o passo lê as texturas pelas listas
//! de tabelas do passo do jogo (`t252`/`t253`, as mesmas que os shaders traduzidos leem), guardadas no bind
//! ([`bound`]) e reaproveitadas logo depois do dispatch ([`after`]).
//!
//! `LARP_AMBIENT`: `0` desliga; `1` liga sempre; sem valor, liga quando o RT está desligado (`crate::rt::off`).
//! `LARP_AMBIENT_LEVEL` (1.0), `LARP_AMBIENT_AO` (0.8, força da oclusão), `LARP_AMBIENT_RADIUS` (1.5 m),
//! `LARP_AMBIENT_MOST` (3: o teto da luz indireta e do reflexo áspero do interior, em múltiplos do preenchimento).
//! A cada ~300 quadros o log ganha uma linha "ambient: contagem" com o que cada passo nosso viu e cortou.
//! No jogo, com a janela dele na frente: F7 baixa e F9 sobe o nível do preenchimento (de 0 a 4), com linha no log;
//! F3 percorre o que fica ligado ([`MODES`]), para achar na própria partida qual passo faz o quê.
//! `LARP_AMBIENT_MIRROR` (2): o teto do reflexo do chão e do vidro dos interiores (`ambient/mirror.hlsl`);
//! `LARP_AMBIENT_GLASS` (0,35): o reflexo mínimo do vidro do interior; `LARP_AMBIENT_ALPHA` (0: desligado) o teto da
//! névoa do vidro e das partículas; `LARP_AMBIENT_AIR` (2,5) o do ar.

use std::cell::Cell;
use std::sync::{Mutex, OnceLock};
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

use windows::Win32::Graphics::Direct3D12::*;

use crate::host::HostList;

/// O passo compilado (`dxc -T cs_6_6 -E main -O3 -Qstrip_reflect`), com a assinatura dentro.
const FILL: &[u8] = include_bytes!("ambient/fill.dxil");
/// A névoa e o ar dos interiores (`ambient/haze.hlsl`), porte de `bound_alpha_ext`/`clear_air_ext` do ReVIctory.
const HAZE: &[u8] = include_bytes!("ambient/haze.dxil");
/// O reflexo dos raios perdidos nos interiores (`ambient/raymiss.hlsl`), porte de `bound_raymiss` do ReVIctory.
const RAYMISS: &[u8] = include_bytes!("ambient/raymiss.dxil");
/// O reflexo do chão e do vidro dos interiores (`ambient/mirror.hlsl`), porte de `mirror_ext` do ReVIctory.
const MIRROR: &[u8] = include_bytes!("ambient/mirror.dxil");
/// A luz da cena em grade (`ambient/radiance.hlsl`), porte de `keep` do ReVIctory.
const RADIANCE: &[u8] = include_bytes!("ambient/radiance.dxil");
/// Os raios das sondas traçados na tela (`ambient/probetrace.hlsl`), sobre `clean_probe_raymiss` do ReVIctory.
const PROBETRACE: &[u8] = include_bytes!("ambient/probetrace.dxil");
/// O buffer nosso: o cabeçalho (256 bytes) e o mapa de interior, 8 bytes por tile de 8x8 pixels até 3840x2160.
/// Depois dele, a grade da luz da cena (`ambient/radiance.hlsl`, 48x27 x 16 bytes) e os três bancos da média dela.
/// E o que o traçado na tela lê (`ambient/cam.hlsli`): a câmera, a profundidade e a cor da tela em 320x180, os contadores.
/// Os contadores do traçado acabam em 1_518_768; depois, a memória de luz (`ambient/cam.hlsli`): 4 grades de N^3
/// cubos de 32 bytes (a cor e a soma do quadro), N pelo orçamento `LARP_AMBIENT_MEMORY_MB` (150 MB: N = 107), lido uma vez ao abrir.
const MEMORY_AT: u64 = 1_518_736 + 32;
const MEMORY_LEVELS: u32 = 4;

/// O lado N das grades da memória de luz, pelo orçamento (o buffer é feito uma vez).
fn memory_side() -> u32 {
    static SIDE: OnceLock<u32> = OnceLock::new();
    *SIDE.get_or_init(|| {
        let bytes = f64::from(number("LARP_AMBIENT_MEMORY_MB", 150.0).clamp(10.0, 600.0)) * 1024.0 * 1024.0;
        ((bytes / f64::from(MEMORY_LEVELS * 32)).cbrt().floor() as u32).clamp(32, 160)
    })
}

fn stats_bytes() -> u64 {
    let n = u64::from(memory_side());
    MEMORY_AT + u64::from(MEMORY_LEVELS) * n * n * n * 32
}

/// O papel de um programa do jogo nisto.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Role {
    /// `CS_ScreenProbes_TemporalResolve*`: a luz indireta difusa da tela resolvida (`cb`: a variante `_CB`).
    Resolve { cb: bool },
    /// `CS_AccumulateLocalLightInscatteringVolume`: o ar com a luz das lâmpadas (textura 3D em `(1, 32)`).
    Air,
    /// `CS_SpatialFilterAlpha`: a névoa, o vidro e as partículas (textura 3D em `(1, 24)`).
    Alpha,
    /// `CS_RayMiss`: o reflexo dos raios que não acharam a superfície na tela (`(1, 104)`).
    RayMiss,
    /// `CS_TemporalResolve*_Opaque` / `_Alpha`: o reflexo resolvido do chão e das paredes lisas, ou do vidro
    /// (`glass`); `out` a posição do reflexo na tabela 1 e `depth` a da profundidade na tabela 0, em bytes.
    Mirror { glass: bool, out: u32, depth: u32 },
    /// `CS_CacheScreenSpaceRadiance`: a cor iluminada da tela que o jogo guarda (`(1, 16)`).
    Radiance,
    /// `CS_ScreenProbe_RayMiss`: os raios das sondas de luz indireta que não acharam nada (`(1, 104)`/`(1, 112)`).
    ProbeMiss,
}

/// O papel do programa pelo nome no container (como o ReVIctory).
pub(crate) fn role(container: &[u8]) -> Option<Role> {
    let has = |name: &[u8]| container.windows(name.len()).any(|w| w == name);
    if has(b"CS_ScreenProbes_TemporalResolve_CB") {
        Some(Role::Resolve { cb: true })
    } else if has(b"CS_ScreenProbes_TemporalResolve") {
        Some(Role::Resolve { cb: false })
    } else if has(b"CS_AccumulateLocalLightInscatteringVolume") {
        Some(Role::Air)
    } else if has(b"CS_SpatialFilterAlpha") {
        Some(Role::Alpha)
    } else if has(b"CS_RayMiss") && !has(b"CS_RayMiss_Volumetrics") {
        Some(Role::RayMiss)
    } else if has(b"CS_ScreenProbe_RayMiss") {
        Some(Role::ProbeMiss)
    } else if has(b"CS_CacheScreenSpaceRadiance") {
        Some(Role::Radiance)
    } else if has(b"CS_TemporalResolve2_Opaque") {
        Some(Role::Mirror { glass: false, out: 128 * 4, depth: 752 * 4 })
    } else if has(b"CS_TemporalResolve1_Opaque") {
        Some(Role::Mirror { glass: false, out: 136 * 4, depth: 752 * 4 })
    } else if has(b"CS_TemporalResolveOpaque") {
        Some(Role::Mirror { glass: false, out: 120 * 4, depth: 752 * 4 })
    } else if has(b"CS_TemporalResolve1_Alpha") {
        Some(Role::Mirror { glass: true, out: 136 * 4, depth: 936 * 4 })
    } else if has(b"CS_TemporalResolveAlpha") {
        Some(Role::Mirror { glass: true, out: 80 * 4, depth: 936 * 4 })
    } else {
        None
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Setting {
    Off,
    On,
    Auto,
}

fn setting() -> Setting {
    static SET: OnceLock<Setting> = OnceLock::new();
    *SET.get_or_init(|| match std::env::var("LARP_AMBIENT").ok().as_deref().map(str::trim) {
        Some("0" | "off" | "false") => Setting::Off,
        Some("1" | "on" | "true") => Setting::On,
        _ => Setting::Auto,
    })
}

/// Se o preenchimento roda: ligado, ou automático com o RT desligado.
pub(crate) fn on() -> bool {
    match setting() {
        Setting::Off => false,
        Setting::On => true,
        Setting::Auto => crate::rt::off(),
    }
}

/// Os ajustes do painel F10 (página "Luzes"), pelo nome da variável que cada um já tinha: o índice é o de
/// `larp_game::settings` (`Target::SherexLight`). `LARP_AMBIENT_FILL`, `_ROUGH`, `_REF_SPEED`, `_RADIANCE` e
/// `_TRACE_KNEE` são novos (16/12): antes eram fixos no código ou nos shaders.
pub const KNOBS: [&str; 37] = [
    "LARP_AMBIENT_FILL",
    "LARP_AMBIENT_LEVEL",
    "LARP_AMBIENT_MOST",
    "LARP_AMBIENT_AO",
    "LARP_AMBIENT_RADIUS",
    "LARP_AMBIENT_ROOM",
    "LARP_AMBIENT_ROUGH",
    "LARP_AMBIENT_REF_SPEED",
    "LARP_AMBIENT_AIR",
    "LARP_AMBIENT_ALPHA",
    "LARP_AMBIENT_REFLECT",
    "LARP_AMBIENT_RADIANCE",
    "LARP_AMBIENT_TRACE",
    "LARP_AMBIENT_TRACE_OUT",
    "LARP_AMBIENT_TRACE_GAIN",
    "LARP_AMBIENT_TRACE_KNEE",
    "LARP_AMBIENT_TRACE_DIST",
    "LARP_AMBIENT_TRACE_STEPS",
    "LARP_AMBIENT_MIRROR",
    "LARP_AMBIENT_MIRROR_GLASS",
    "LARP_AMBIENT_GLASS",
    "LARP_AMBIENT_DEBUG",
    // A memória de luz (`ambient/probetrace.hlsl`) e a espessura do acerto na tela.
    "LARP_AMBIENT_MEMORY",
    "LARP_AMBIENT_MEMORY_CELL",
    "LARP_AMBIENT_MEMORY_SECONDS",
    "LARP_AMBIENT_MEMORY_BLEND",
    "LARP_AMBIENT_MEMORY_STEPS",
    "LARP_AMBIENT_TRACE_THICK",
    "LARP_AMBIENT_TRACE_THICK_FAR",
    "LARP_AMBIENT_MEMORY_MB",
    // Painel 3 (16/12): o resto do que era fixo.
    "LARP_AMBIENT_REF_MIN",
    "LARP_AMBIENT_REF_MAX",
    "LARP_AMBIENT_WARMTH",
    "LARP_AMBIENT_HEMI",
    "LARP_AMBIENT_TRACE_JITTER",
    "LARP_AMBIENT_TRACE_NEAR",
    "LARP_AMBIENT_MEMORY_SEEN",
];
/// O valor escolhido no painel (bits do f32), ou `u32::MAX`: o da variável de ambiente ou o padrão.
static PANEL: [AtomicU32; KNOBS.len()] = [const { AtomicU32::new(u32::MAX) }; KNOBS.len()];

/// O painel F10 mudou o ajuste `knob` (`None`: de volta ao padrão). Vale no quadro seguinte.
pub fn ask(knob: usize, value: Option<f64>) {
    let Some(slot) = PANEL.get(knob) else {
        return;
    };
    let bits = value.filter(|v| v.is_finite() && *v >= 0.0).map_or(u32::MAX, |v| (v as f32).to_bits());
    if slot.swap(bits, Relaxed) != bits {
        tracing::info!(ajuste = KNOBS[knob], valor = ?value, "ambient: painel F10 (Luzes) mudou");
    }
    if KNOBS[knob] == "LARP_AMBIENT_LEVEL" {
        LEVEL.store(bits, Relaxed);
    }
}

/// Se a luz própria roda nesta partida (para o painel dizer quando os ajustes não valem).
pub fn active() -> bool {
    on()
}

/// Os passos do jogo depois dos quais os nossos leem as texturas pelas listas das tabelas (preenchimento, névoa, raio do
/// céu, cor da tela). Na 2.5.28 (VODKA 0.7.6) eles vinham com as vistas promovidas, sem lista, e os nossos não rodavam
/// nenhuma vez (16/12): com a luz ligada, o pipeline deles é feito sem promoção (`pipeline::host`, o caminho `lean`).
pub(crate) fn wants_lists(shaders: &[std::sync::Arc<crate::pipeline::Shader>]) -> bool {
    on() && matches!(shaders, [cs] if cs.stage == "compute"
        && matches!(cs.ambient, Some(Role::Resolve { .. } | Role::Air | Role::Alpha | Role::RayMiss | Role::Radiance)))
}

fn number(name: &str, default: f32) -> f32 {
    if let Some(i) = KNOBS.iter().position(|k| *k == name) {
        let bits = PANEL[i].load(Relaxed);
        if bits != u32::MAX {
            return f32::from_bits(bits);
        }
    }
    std::env::var(name)
        .ok()
        .and_then(|v| v.trim().parse::<f32>().ok())
        .filter(|v| v.is_finite() && *v >= 0.0)
        .unwrap_or(default)
}

static FRAME: AtomicU32 = AtomicU32::new(0);
/// Os quadros do jogo, contados pelas resoluções da luz indireta ([`after`]).
static GAME_FRAME: AtomicU32 = AtomicU32::new(0);
static RAN: AtomicU32 = AtomicU32::new(0);

/// A cada quadro apresentado (`crate::host`).
pub(crate) fn frame() {
    FRAME.fetch_add(1, Relaxed);
    keys();
}

/// A primeira vez que um programa do jogo é usado, com `LARP_AMBIENT_NAMES=1`: uma linha no log com o estágio, o hash
/// e os nomes de passo do container (para achar quem faz o quê na tela).
pub(crate) fn first_use(shader: &crate::pipeline::Shader) {
    static ON: OnceLock<bool> = OnceLock::new();
    shader.told.store(true, Relaxed);
    if !*ON.get_or_init(|| std::env::var("LARP_AMBIENT_NAMES").is_ok_and(|v| v.trim() == "1")) {
        return;
    }
    let names = names(shader.container());
    tracing::info!(
        stage = shader.stage,
        hash = %shader.hash,
        quadro = FRAME.load(Relaxed),
        nomes = %names.join(" "),
        "ambient: primeiro uso de um programa do jogo"
    );
}

/// Os nomes de passo num container: os textos que começam por `CS_`, `PS_`, `VS_`, `MS_` ou `AS_` (sem repetir).
fn names(container: &[u8]) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    let mut i = 0;
    while i + 3 < container.len() {
        let w = &container[i..i + 3];
        let start = matches!(w, b"CS_" | b"PS_" | b"VS_" | b"MS_" | b"AS_") && (i == 0 || !container[i - 1].is_ascii_alphanumeric());
        if start {
            let end = container[i..]
                .iter()
                .position(|c| !(c.is_ascii_alphanumeric() || *c == b'_'))
                .map_or(container.len(), |n| i + n);
            if end - i >= 6 && end - i <= 96 {
                let name = String::from_utf8_lossy(&container[i..end]).into_owned();
                if !found.contains(&name) {
                    found.push(name);
                }
            }
            i = end.max(i + 1);
        } else {
            i += 1;
        }
        if found.len() >= 6 {
            break;
        }
    }
    found
}

/// O que F3 percorre: o que fica desligado em cada estado.
const MODES: [&str; 5] = [
    "1 tudo ligado",
    "2 sem o tracado na tela",
    "3 tracado so nos interiores",
    "4 sem os cortes de reflexo (chao e reflexo perdido)",
    "5 tudo desligado (o jogo puro)",
];
/// O estado de F3 agora (o índice em [`MODES`]).
static MODE: AtomicU32 = AtomicU32::new(0);

/// Se o estado de F3 deixa o passo de `role` rodar.
fn allowed(role: Role) -> bool {
    match MODE.load(Relaxed) {
        1 => !matches!(role, Role::ProbeMiss),
        3 => !matches!(role, Role::Mirror { .. } | Role::RayMiss),
        4 => false,
        _ => true,
    }
}

/// A luz do próprio cômodo (a grade da cena) no preenchimento e no raio de interior sem destino: desligada por padrão
/// (o usuário escolheu assim no teste 13); `LARP_AMBIENT_ROOM` liga.
fn room_level() -> f32 {
    number("LARP_AMBIENT_ROOM", 0.0)
}

/// Os raios das sondas estão sendo traçados na tela (o preenchimento então não corta a luz indireta).
fn traced() -> bool {
    number("LARP_AMBIENT_TRACE", 1.0) > 0.0 && MODE.load(Relaxed) != 1
}

/// Os níveis que F7/F9 percorrem.
const LEVELS: [f32; 12] = [0.0, 0.05, 0.1, 0.25, 0.35, 0.5, 0.75, 1.0, 1.5, 2.0, 3.0, 4.0];
/// O nível do preenchimento agora (bits do f32; `u32::MAX`: ainda o de `LARP_AMBIENT_LEVEL`).
static LEVEL: AtomicU32 = AtomicU32::new(u32::MAX);

/// O nível do preenchimento: 0,25 por padrão (com o traçado na tela, entre o claro do teste 14 e o escuro do 15).
fn level() -> f32 {
    match LEVEL.load(Relaxed) {
        u32::MAX => number("LARP_AMBIENT_LEVEL", 0.25),
        bits => f32::from_bits(bits),
    }
}

/// O nível seguinte de `LEVELS` a partir de `now`, para cima (`up`) ou para baixo.
fn step(now: f32, up: bool) -> f32 {
    if up {
        LEVELS.iter().copied().find(|l| *l > now + 1e-3).unwrap_or(LEVELS[LEVELS.len() - 1])
    } else {
        LEVELS.iter().rev().copied().find(|l| *l < now - 1e-3).unwrap_or(LEVELS[0])
    }
}

/// F7 baixa e F9 sobe o nível, só com a janela do jogo na frente.
fn keys() {
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_F3, VK_F7, VK_F9};
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    static WAS: AtomicU32 = AtomicU32::new(0);
    if !on() {
        return;
    }
    // SAFETY: chamadas do Win32; o `pid` vive durante a chamada.
    let (front, down) = unsafe {
        let mut pid = 0u32;
        GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut pid));
        let f7 = u32::from(GetAsyncKeyState(i32::from(VK_F7.0)) < 0);
        let f9 = u32::from(GetAsyncKeyState(i32::from(VK_F9.0)) < 0);
        let f3 = u32::from(GetAsyncKeyState(i32::from(VK_F3.0)) < 0);
        (pid == std::process::id(), f7 | f9 << 1 | f3 << 2)
    };
    let pressed = down & !WAS.swap(down, Relaxed);
    if !front || pressed == 0 {
        return;
    }
    if pressed & 4 != 0 {
        let next = (MODE.load(Relaxed) + 1) % MODES.len() as u32;
        MODE.store(next, Relaxed);
        tracing::info!(estado = MODES[next as usize], "ambient: F3 trocou o que fica ligado");
        if pressed & 3 == 0 {
            return;
        }
    }
    let to = step(level(), pressed & 2 != 0);
    LEVEL.store(to.to_bits(), Relaxed);
    tracing::info!(nivel = to, "ambient: nível do preenchimento agora (F7 baixa, F9 sobe)");
}

/// O que o bind do passo do jogo deixou para o nosso: o papel, a lista das tabelas (`t252`) e a base de cada tabela.
#[derive(Clone, Copy)]
pub(crate) struct Bound {
    role: Role,
    lists: D3D12_GPU_DESCRIPTOR_HANDLE,
    bases: [u32; 2],
}

thread_local! {
    static BOUND: Cell<Option<Bound>> = const { Cell::new(None) };
}

/// No bind de um passo de compute: guarda o que o nosso passo precisa se `role` é um dos nossos, senão esquece.
/// `made`: (parâmetro raiz da tabela, o dword de dados do usuário que a aponta nas listas).
pub(crate) fn bound(role: Option<Role>, lists: Option<D3D12_GPU_DESCRIPTOR_HANDLE>, made: &[(u8, u32)]) {
    let keep = match (role, lists) {
        (Some(role), Some(lists)) if on() => {
            let base = |slot: u8| made.iter().find(|m| m.0 == slot).map(|m| m.1);
            // A névoa, o ar e o reflexo perdido leem só a tabela 1.
            let needs0 = matches!(role, Role::Resolve { .. } | Role::Mirror { .. } | Role::ProbeMiss);
            match (base(0).or((!needs0).then_some(0)), base(1)) {
                (Some(b0), Some(b1)) => Some(Bound { role, lists, bases: [b0, b1] }),
                _ => {
                    static SAID: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
                    if !SAID.swap(true, Relaxed) {
                        tracing::warn!(
                            ?made,
                            "ambient: o passo de resolução do jogo não tem as tabelas 0 e 1 nas listas; sem preenchimento"
                        );
                    }
                    None
                }
            }
        }
        (Some(role), None) if on() => {
            static SAID: AtomicU32 = AtomicU32::new(0);
            let bit = role_bit(role);
            if SAID.fetch_or(bit, Relaxed) & bit == 0 {
                tracing::warn!(?role, "ambient: o passo do jogo veio sem as listas das tabelas; o nosso depois dele não roda");
            }
            None
        }
        _ => None,
    };
    BOUND.with(|b| b.set(keep));
}

/// O que o último bind deixou, esquecido.
pub(crate) fn take() -> Option<Bound> {
    BOUND.with(Cell::take)
}

struct Pass {
    root: ID3D12RootSignature,
    pso: ID3D12PipelineState,
    haze_root: ID3D12RootSignature,
    haze: ID3D12PipelineState,
    raymiss_root: ID3D12RootSignature,
    raymiss: ID3D12PipelineState,
    mirror_root: ID3D12RootSignature,
    mirror: ID3D12PipelineState,
    radiance_root: ID3D12RootSignature,
    radiance: ID3D12PipelineState,
    probetrace_root: ID3D12RootSignature,
    probetrace: ID3D12PipelineState,
    stats: ID3D12Resource,
    /// Cópias dos contadores (`COUNTERS` bytes a partir de `COUNTERS_AT`), `SLOTS` vezes, mapeadas para leitura.
    readback: ID3D12Resource,
    mapped: usize,
}

/// Onde ficam os contadores no buffer (`ambient/fill.hlsl`) e quantos bytes são copiados para o log.
const COUNTERS_AT: u64 = 128;
const COUNTERS: u64 = 128;
/// Os contadores do traçado na tela (`ambient/cam.hlsli` `PCTR`), copiados para depois dos outros.
const PROBE_COUNTERS_AT: u64 = 1_518_736;
const PROBE_COUNTERS: u64 = 32;
const SLOT_BYTES: u64 = 256;
const SLOTS: u64 = 4;
/// A cada quantos quadros os contadores vão para o log.
const COUNT_EVERY: u32 = 300;

fn pass(device: &ID3D12Device) -> Option<&'static Pass> {
    static PASS: OnceLock<Option<Pass>> = OnceLock::new();
    PASS.get_or_init(|| match make(device) {
        Ok(pass) => {
            MADE.store(true, Relaxed);
            tracing::info!(
                level = level(),
                ao = number("LARP_AMBIENT_AO", 0.8),
                radius = number("LARP_AMBIENT_RADIUS", 1.5),
                memoria_lado = memory_side(),
                memoria_mb = (stats_bytes() - MEMORY_AT) / (1024 * 1024),
                "ambient: luz de preenchimento dos interiores sem RT pronta (porte do ReVIctory; LARP_AMBIENT=0 desliga)"
            );
            Some(pass)
        }
        Err(error) => {
            tracing::warn!(%error, "ambient: o passo de preenchimento não foi feito; sem preenchimento");
            None
        }
    })
    .as_ref()
}

fn make(device: &ID3D12Device) -> windows::core::Result<Pass> {
    // SAFETY: o binário compilado vive o programa todo; as descrições apontam para dados vivos.
    unsafe {
        let root: ID3D12RootSignature = device.CreateRootSignature(0, FILL)?;
        let pso: ID3D12PipelineState = device.CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
            pRootSignature: std::mem::transmute_copy(&root),
            CS: D3D12_SHADER_BYTECODE { pShaderBytecode: FILL.as_ptr().cast(), BytecodeLength: FILL.len() },
            ..Default::default()
        })?;
        let haze_root: ID3D12RootSignature = device.CreateRootSignature(0, HAZE)?;
        let haze: ID3D12PipelineState = device.CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
            pRootSignature: std::mem::transmute_copy(&haze_root),
            CS: D3D12_SHADER_BYTECODE { pShaderBytecode: HAZE.as_ptr().cast(), BytecodeLength: HAZE.len() },
            ..Default::default()
        })?;
        let raymiss_root: ID3D12RootSignature = device.CreateRootSignature(0, RAYMISS)?;
        let raymiss: ID3D12PipelineState = device.CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
            pRootSignature: std::mem::transmute_copy(&raymiss_root),
            CS: D3D12_SHADER_BYTECODE { pShaderBytecode: RAYMISS.as_ptr().cast(), BytecodeLength: RAYMISS.len() },
            ..Default::default()
        })?;
        let mirror_root: ID3D12RootSignature = device.CreateRootSignature(0, MIRROR)?;
        let mirror: ID3D12PipelineState = device.CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
            pRootSignature: std::mem::transmute_copy(&mirror_root),
            CS: D3D12_SHADER_BYTECODE { pShaderBytecode: MIRROR.as_ptr().cast(), BytecodeLength: MIRROR.len() },
            ..Default::default()
        })?;
        let radiance_root: ID3D12RootSignature = device.CreateRootSignature(0, RADIANCE)?;
        let radiance: ID3D12PipelineState = device.CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
            pRootSignature: std::mem::transmute_copy(&radiance_root),
            CS: D3D12_SHADER_BYTECODE { pShaderBytecode: RADIANCE.as_ptr().cast(), BytecodeLength: RADIANCE.len() },
            ..Default::default()
        })?;
        let probetrace_root: ID3D12RootSignature = device.CreateRootSignature(0, PROBETRACE)?;
        let probetrace: ID3D12PipelineState = device.CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
            pRootSignature: std::mem::transmute_copy(&probetrace_root),
            CS: D3D12_SHADER_BYTECODE { pShaderBytecode: PROBETRACE.as_ptr().cast(), BytecodeLength: PROBETRACE.len() },
            ..Default::default()
        })?;
        let mut stats: Option<ID3D12Resource> = None;
        device.CreateCommittedResource(
            &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
            D3D12_HEAP_FLAG_NONE,
            &D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                Width: stats_bytes(),
                Height: 1,
                DepthOrArraySize: 1,
                MipLevels: 1,
                SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
                ..Default::default()
            },
            D3D12_RESOURCE_STATE_COMMON,
            None,
            &mut stats,
        )?;
        let stats = stats.ok_or_else(windows::core::Error::empty)?;
        crate::host::name(&stats, || "ambient: média da luz de fora e mapa de interior".to_owned());
        let mut readback: Option<ID3D12Resource> = None;
        device.CreateCommittedResource(
            &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() },
            D3D12_HEAP_FLAG_NONE,
            &D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                Width: SLOT_BYTES * SLOTS,
                Height: 1,
                DepthOrArraySize: 1,
                MipLevels: 1,
                SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                ..Default::default()
            },
            D3D12_RESOURCE_STATE_COPY_DEST,
            None,
            &mut readback,
        )?;
        let readback = readback.ok_or_else(windows::core::Error::empty)?;
        let mut mapped = std::ptr::null_mut();
        readback.Map(0, None, Some(&mut mapped))?;
        Ok(Pass {
            root,
            pso,
            haze_root,
            haze,
            raymiss_root,
            raymiss,
            mirror_root,
            mirror,
            radiance_root,
            radiance,
            probetrace_root,
            probetrace,
            stats,
            readback,
            mapped: mapped as usize,
        })
    }
}

/// Uma barreira global de `sync`/`access` antes para os de depois.
fn barrier(list: &HostList, before: (D3D12_BARRIER_SYNC, D3D12_BARRIER_ACCESS), after: (D3D12_BARRIER_SYNC, D3D12_BARRIER_ACCESS)) {
    let global = D3D12_GLOBAL_BARRIER { SyncBefore: before.0, SyncAfter: after.0, AccessBefore: before.1, AccessAfter: after.1 };
    let group = D3D12_BARRIER_GROUP {
        Type: D3D12_BARRIER_TYPE_GLOBAL,
        NumBarriers: 1,
        Anonymous: D3D12_BARRIER_GROUP_0 { pGlobalBarriers: &global },
    };
    // SAFETY: uma lista aberta; a barreira vive durante a chamada.
    unsafe { list.list7.Barrier(&[group]) };
}

/// A cada `COUNT_EVERY` quadros: copia os contadores para uma das cópias mapeadas e põe no log a de duas cópias
/// atrás (o GPU já terminou com ela), a diferença para a anterior.
fn counters(list: &HostList, pass: &Pass, frame: u32) {
    static LAST: AtomicU32 = AtomicU32::new(u32::MAX);
    static BEFORE: Mutex<Option<[u32; 40]>> = Mutex::new(None);
    if frame % COUNT_EVERY != 0 || LAST.swap(frame, Relaxed) == frame {
        return;
    }
    let n = u64::from(frame / COUNT_EVERY);
    let slot = n % SLOTS;
    barrier(
        list,
        (D3D12_BARRIER_SYNC_COMPUTE_SHADING, D3D12_BARRIER_ACCESS_UNORDERED_ACCESS),
        (D3D12_BARRIER_SYNC_COPY, D3D12_BARRIER_ACCESS_COPY_SOURCE),
    );
    list.keep(&pass.readback);
    // SAFETY: os dois buffers são nossos e vivem o programa todo; os bytes estão dentro dos dois.
    unsafe {
        list.list.CopyBufferRegion(&pass.readback, slot * SLOT_BYTES, &pass.stats, COUNTERS_AT, COUNTERS);
        list.list.CopyBufferRegion(&pass.readback, slot * SLOT_BYTES + COUNTERS, &pass.stats, PROBE_COUNTERS_AT, PROBE_COUNTERS);
    }
    barrier(
        list,
        (D3D12_BARRIER_SYNC_COPY, D3D12_BARRIER_ACCESS_COPY_SOURCE),
        (D3D12_BARRIER_SYNC_COMPUTE_SHADING, D3D12_BARRIER_ACCESS_UNORDERED_ACCESS),
    );
    if n < 2 {
        return;
    }
    let old = (n - 2) % SLOTS;
    let mut now = [0u32; 40];
    // SAFETY: a cópia mapeada vive o programa todo; a de duas cópias atrás (600 quadros) o GPU já escreveu.
    unsafe {
        std::ptr::copy_nonoverlapping((pass.mapped as *const u8).add((old * SLOT_BYTES) as usize).cast::<u32>(), now.as_mut_ptr(), 40);
    }
    // Uma cópia que o GPU ainda não escreveu (o tamanho da luz é sempre gravado): fica para a próxima.
    if now[18] == 0 {
        return;
    }
    let Ok(mut before) = BEFORE.lock() else {
        return;
    };
    if let Some(b) = *before {
        let d = |i: usize| now[i].wrapping_sub(b[i]);
        let size2 = |v: u32| format!("{}x{}", v & 0xffff, v >> 16);
        let size3 = |v: u32| format!("{}x{}x{}", v & 0x3ff, (v >> 10) & 0x3ff, v >> 20);
        tracing::info!(
            nivel = level(),
            estado = MODES[MODE.load(Relaxed) as usize],
            interior = d(0),
            luz_cortada = d(1),
            aspero = d(2),
            aspero_cortado = d(3),
            luz = %size2(now[18]),
            aspero_tam = %size2(now[19]),
            ar_colunas = d(4),
            ar_interior = d(5),
            ar_cortado = d(6),
            ar_tam = %size3(now[7]),
            nevoa_colunas = d(8),
            nevoa_interior = d(9),
            nevoa_cortada = d(10),
            nevoa_tam = %size3(now[11]),
            reflexo_visto = d(12),
            reflexo_perdido = d(13),
            reflexo_interior = d(14),
            reflexo_cortado = d(15),
            reflexo_tam = %size2(now[16]),
            chao_visto = d(20),
            chao_interior = d(21),
            chao_cortado = d(22),
            chao_tam = %size2(now[23]),
            vidro_visto = d(24),
            vidro_interior = d(25),
            vidro_cortado = d(26),
            vidro_tam = %size2(now[27]),
            cena_celulas = d(28),
            cena_interior = d(29),
            cena_tam = %size2(now[30]),
            raios = d(32),
            raios_perdidos = d(33),
            raios_interior = d(34),
            raios_acertaram = d(35),
            raios_comodo = d(36),
            raios_max = now[39],
            memoria_acertos = d(37),
            memoria_escritas = d(38),
            "ambient: contagem desde a anterior (pixels: um em 16; névoa: colunas e uma fatia em 8)"
        );
        for (i, at) in [33, 35, 37, 38].into_iter().enumerate() {
            SEEN[i].store(d(at), Relaxed);
        }
    }
    *before = Some(now);
}

/// O que o overlay F9 mostra da Luzes Sherex: os raios perdidos, os que acharam algo, os que acharam na memória e os
/// cubos gravados, nos últimos `COUNT_EVERY` quadros do jogo.
static SEEN: [AtomicU32; 4] = [const { AtomicU32::new(0) }; 4];
static MADE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// As linhas da Luzes Sherex no overlay F9 (vazio sem a luz ligada ou antes do primeiro passo nosso).
pub fn overlay_rows() -> Vec<(&'static str, String)> {
    if !on() || !MADE.load(Relaxed) {
        return Vec::new();
    }
    let [missed, hits, mem_hits, writes] = SEEN.each_ref().map(|a| a.load(Relaxed) as f32);
    let pct = |a: f32| if missed > 0.0 { a * 100.0 / missed } else { 0.0 };
    let per_frame = |a: f32| a / COUNT_EVERY as f32;
    let mb = (stats_bytes() - MEMORY_AT) / (1024 * 1024);
    let mode = number("LARP_AMBIENT_MEMORY", 1.0).round() as u32;
    vec![
        ("Luzes mem", if mode == 0 { "desligada".to_owned() } else { format!("{mb} MB x{MEMORY_LEVELS}") }),
        ("mem acerta", format!("{:.0}% dos raios", pct(mem_hits))),
        ("mem grava", format!("{:.0}k cubos/q", per_frame(writes) / 1000.0)),
        ("tracado", format!("{:.0}% acerta", pct(hits))),
        ("raios", format!("{:.0}k/q", per_frame(missed) / 1000.0)),
    ]
}

/// Uma barreira de tudo o que é escrito por compute antes do que vem depois.
fn uav_barrier(list: &HostList) {
    let global = D3D12_GLOBAL_BARRIER {
        SyncBefore: D3D12_BARRIER_SYNC_COMPUTE_SHADING,
        SyncAfter: D3D12_BARRIER_SYNC_COMPUTE_SHADING,
        AccessBefore: D3D12_BARRIER_ACCESS_UNORDERED_ACCESS,
        AccessAfter: D3D12_BARRIER_ACCESS_UNORDERED_ACCESS,
    };
    let group = D3D12_BARRIER_GROUP {
        Type: D3D12_BARRIER_TYPE_GLOBAL,
        NumBarriers: 1,
        Anonymous: D3D12_BARRIER_GROUP_0 { pGlobalBarriers: &global },
    };
    // SAFETY: uma lista aberta; a barreira vive durante a chamada.
    unsafe { list.list7.Barrier(&[group]) };
}

/// Logo depois do dispatch do passo do jogo que [`bound`] guardou: o nosso passo, com a mesma lista de tabelas.
/// `shifts`: o endereço da tabela de deslocamentos das vistas cruas (`t253`). Se gravou algo (a assinatura e o
/// pipeline do jogo precisam ser postos de novo).
pub(crate) fn after(list: &HostList, b: &Bound, shifts: u64) -> bool {
    // Os descritores do heap de vistas, como os shaders traduzidos os contam: o slot nulo do fim vem depois da vista
    // da memória do jogo, das vistas avulsas (2^17) e das preparadas (2^18).
    let heap_size = larp_shader::emit::heap_view_slot() + (1 << 17) + (1 << 18) + 1;
    let Some(host) = crate::host::host() else {
        return false;
    };
    let Some(pass) = pass(&host.device) else {
        return false;
    };
    if !allowed(b.role) {
        return false;
    }
    // O relógio dos passos é o quadro do jogo, não o apresentado: com a geração de quadros metade dos quadros
    // apresentados é inventada e o jogo não roda passo nenhum neles, e os bancos por quadro e as conferências de
    // "guardado há pouco" piscavam (teste 13). Avança uma vez a cada resolução da luz indireta do jogo (uma por quadro);
    // os passos antes dela no mesmo quadro veem o número da anterior.
    let frame = if matches!(b.role, Role::Resolve { .. }) {
        GAME_FRAME.fetch_add(1, Relaxed).wrapping_add(1)
    } else {
        GAME_FRAME.load(Relaxed)
    };
    // `LARP_AMBIENT_DEBUG=1`: o preenchimento verde, a névoa de interior vermelha, o reflexo perdido de interior azul.
    let debug = u32::from(number("LARP_AMBIENT_DEBUG", 0.0) > 0.0);
    // O passo do interior desligado no painel leva junto o traçado (que usa a profundidade guardada por ele).
    let fill_on = number("LARP_AMBIENT_FILL", 1.0) > 0.0;
    if !fill_on && matches!(b.role, Role::Resolve { .. } | Role::ProbeMiss) {
        return false;
    }
    if matches!(b.role, Role::Radiance) && number("LARP_AMBIENT_RADIANCE", 1.0) <= 0.0 {
        return false;
    }
    let (root, pso, set, groups) = match b.role {
        Role::Resolve { cb } => (
            &pass.root,
            &pass.pso,
            [
                b.bases[0],
                b.bases[1],
                heap_size,
                frame,
                level().to_bits(),
                u32::from(cb) | debug << 1 | u32::from(traced()) << 2,
                number("LARP_AMBIENT_AO", 0.8).to_bits(),
                number("LARP_AMBIENT_RADIUS", 1.5).max(0.1).to_bits(),
                number("LARP_AMBIENT_REF_MIN", 0.02).min(100.0).to_bits(),
                number("LARP_AMBIENT_REF_MAX", 8.0).max(number("LARP_AMBIENT_REF_MIN", 0.02) + 0.01).to_bits(),
                // O painel guarda a cor de 0 (fria) a 2,5 (bem quente), 1 neutra; o shader quer -1 a 1,5.
                (number("LARP_AMBIENT_WARMTH", 1.5).min(3.0) - 1.0).to_bits(),
                number("LARP_AMBIENT_MOST", 3.0).max(0.5).to_bits(),
                room_level().to_bits(),
                number("LARP_AMBIENT_HEMI", 0.35).min(1.0).to_bits(),
                number("LARP_AMBIENT_ROUGH", 1.5).to_bits(),
                number("LARP_AMBIENT_REF_SPEED", 0.03).clamp(0.001, 1.0).to_bits(),
            ],
            // Até 3840x2160 em grupos de 8x8: o passo sai dos grupos fora da imagem.
            [3840 / 8, 2160 / 8, 1],
        ),
        Role::Air | Role::Alpha => {
            let (at, most, ctr) = match b.role {
                Role::Air => (32 * 4, number("LARP_AMBIENT_AIR", 2.5), 144),
                // A névoa do vidro e das partículas tem células grandes (32x16 na tela toda): cortada, pixela (teste 10).
                // Desligada por padrão; `LARP_AMBIENT_ALPHA=2` liga.
                _ => (24 * 4, number("LARP_AMBIENT_ALPHA", 0.0), 160),
            };
            if most <= 0.0 {
                return false;
            }
            (
                &pass.haze_root,
                &pass.haze,
                [b.bases[0], b.bases[1], heap_size, frame, at, most.to_bits(), debug, ctr, 0, 0, 0, 0, 0, 0, 0, 0],
                // Volumes até 320x192x128 em grupos de 8x8x2: o passo sai do que está fora.
                [320 / 8, 192 / 8, 128 / 2],
            )
        }
        Role::RayMiss => {
            let most = number("LARP_AMBIENT_REFLECT", 3.0);
            if most <= 0.0 {
                return false;
            }
            (
                &pass.raymiss_root,
                &pass.raymiss,
                [b.bases[0], b.bases[1], heap_size, frame, most.to_bits(), debug, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
                // Até 3840x2160 em grupos de 8x8.
                [3840 / 8, 2160 / 8, 1],
            )
        }
        Role::Radiance => (
            &pass.radiance_root,
            &pass.radiance,
            [b.bases[0], b.bases[1], heap_size, frame, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
            // A cor da tela em 320x180 (e as 48x27 células nas primeiras linhas) em grupos de 8x8.
            [40, 23, 1],
        ),
        Role::ProbeMiss => {
            if number("LARP_AMBIENT_TRACE", 1.0) <= 0.0 {
                return false;
            }
            let room = room_level();
            let outside = u32::from(MODE.load(Relaxed) != 2 && number("LARP_AMBIENT_TRACE_OUT", 1.0) > 0.0);
            (
                &pass.probetrace_root,
                &pass.probetrace,
                [
                    b.bases[0],
                    b.bases[1],
                    heap_size,
                    frame,
                    number("LARP_AMBIENT_TRACE_GAIN", 1.0).to_bits(),
                    outside,
                    room.to_bits(),
                    number("LARP_AMBIENT_TRACE_DIST", 8.0).clamp(1.0, 300.0).to_bits(),
                    number("LARP_AMBIENT_TRACE_STEPS", 16.0).clamp(4.0, 128.0) as u32,
                    number("LARP_AMBIENT_TRACE_KNEE", 2.0).clamp(0.25, 8.0).to_bits(),
                    memory_flags(),
                    number("LARP_AMBIENT_MEMORY_CELL", 0.25).clamp(0.05, 4.0).to_bits(),
                    number("LARP_AMBIENT_MEMORY_BLEND", 0.2).clamp(0.01, 1.0).to_bits(),
                    number("LARP_AMBIENT_TRACE_THICK", 0.25).clamp(0.01, 10.0).to_bits(),
                    number("LARP_AMBIENT_TRACE_THICK_FAR", 0.06).clamp(0.0, 1.0).to_bits(),
                    memory_side() | MEMORY_LEVELS << 16,
                ],
                // Até 2.097.152 raios (128 por sonda) em grupos de 64: o passo sai dos que passam do que há.
                [32768, 1, 1],
            )
        }
        Role::Mirror { glass, out, depth } => {
            // O corte do vidro fazia as vitrines piscarem com a câmera (teste 12, estado 3 melhor): desligado por padrão;
            // `LARP_AMBIENT_MIRROR_GLASS=2` liga.
            let most = if glass { number("LARP_AMBIENT_MIRROR_GLASS", 0.0) } else { number("LARP_AMBIENT_MIRROR", 2.0) };
            if most <= 0.0 {
                return false;
            }
            let ctr = if glass { 224 } else { 208 };
            (
                &pass.mirror_root,
                &pass.mirror,
                [
                    b.bases[0],
                    b.bases[1],
                    heap_size,
                    frame,
                    most.to_bits(),
                    debug,
                    u32::from(glass),
                    out,
                    depth,
                    ctr,
                    if glass { number("LARP_AMBIENT_GLASS", 0.35) } else { 0.0 }.to_bits(),
                    0,
                    0,
                    0,
                    0,
                    0,
                ],
                [3840 / 8, 2160 / 8, 1],
            )
        }
    };
    list.keep(&pass.stats);
    uav_barrier(list);
    let l = &list.list;
    // SAFETY: uma lista aberta com o heap de vistas do jogo posto; a lista guarda o buffer; a assinatura e o pipeline
    // são nossos e vivem o programa todo.
    unsafe {
        l.SetComputeRootSignature(root);
        l.SetComputeRootDescriptorTable(1, b.lists);
        l.SetComputeRootShaderResourceView(2, shifts);
        l.SetComputeRootUnorderedAccessView(3, pass.stats.GetGPUVirtualAddress());
        l.SetPipelineState(pso);
    }
    // A memória de luz: antes do traçado, os 320x180 pixels guardados vão para os cubos do mundo (bit 0).
    if matches!(b.role, Role::ProbeMiss) && set[10] & 6 != 0 {
        // Dois despachos: a soma da cor dos pixels de cada cubo, e depois a média dela na cor do cubo (bit 31).
        for resolve in [0u32, 1 << 31] {
            let mut fill = set;
            fill[10] |= 1 | resolve;
            // SAFETY: como abaixo.
            unsafe {
                l.SetComputeRoot32BitConstants(0, 16, fill.as_ptr().cast(), 0);
                l.Dispatch(320 * 180 / 64, 1, 1);
            }
            uav_barrier(list);
        }
    }
    // SAFETY: a lista e o que está posto, acima.
    unsafe {
        l.SetComputeRoot32BitConstants(0, 16, set.as_ptr().cast(), 0);
        l.Dispatch(groups[0], groups[1], groups[2]);
    }
    uav_barrier(list);
    if matches!(b.role, Role::Resolve { .. }) {
        counters(list, pass, frame);
    }
    let cb = matches!(b.role, Role::Resolve { cb: true });
    let bit = role_bit(b.role);
    if RAN.fetch_or(bit, Relaxed) & bit == 0 {
        tracing::info!(cb, role = ?b.role, "ambient: primeiro passo nosso gravado depois deste passo do jogo");
    }
    true
}

/// As chaves da memória de luz para o traçado (`flags` de `ambient/probetrace.hlsl`): o modo (0 sem, 1 depois da
/// tela, 2 só ela), os passos do raio nela e os quadros que um cubo vale (segundos x 30).
fn memory_flags() -> u32 {
    let mode = (number("LARP_AMBIENT_MEMORY", 1.0).round() as u32).min(2);
    let steps = number("LARP_AMBIENT_MEMORY_STEPS", 24.0).clamp(4.0, 128.0) as u32;
    let frames = (number("LARP_AMBIENT_MEMORY_SECONDS", 4.0) * 30.0).clamp(1.0, 32767.0) as u32;
    let jitter = u32::from(number("LARP_AMBIENT_TRACE_JITTER", 1.0) > 0.0);
    let near = u32::from(number("LARP_AMBIENT_TRACE_NEAR", 1.0) > 0.0);
    let seen = (number("LARP_AMBIENT_MEMORY_SEEN", 1.0).round() as u32).clamp(1, 8) - 1;
    mode << 1 | jitter << 3 | near << 4 | seen << 5 | steps << 8 | frames << 16
}

/// Um bit por papel (para as linhas "primeiro passo" e "veio sem listas", uma vez cada).
fn role_bit(role: Role) -> u32 {
    match role {
        Role::Resolve { cb: false } => 1,
        Role::Resolve { cb: true } => 2,
        Role::Air => 4,
        Role::Alpha => 8,
        Role::RayMiss => 16,
        Role::Mirror { glass: false, .. } => 32,
        Role::Mirror { glass: true, .. } => 64,
        Role::Radiance => 128,
        Role::ProbeMiss => 256,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_is_known_by_its_name_in_the_container() {
        assert_eq!(role(b"..CS_ScreenProbes_TemporalResolve_CB_1a2b3c4d.."), Some(Role::Resolve { cb: true }));
        assert_eq!(role(b"..CS_ScreenProbes_TemporalResolve_9f8e7d6c.."), Some(Role::Resolve { cb: false }));
        assert_eq!(role(b"..CS_AccumulateLocalLightInscatteringVolume_11223344.."), Some(Role::Air));
        assert_eq!(role(b"..CS_SpatialFilterAlpha_55667788.."), Some(Role::Alpha));
        assert_eq!(role(b"..CS_RayMiss_0a0b0c0d.."), Some(Role::RayMiss));
        assert_eq!(role(b"..CS_RayMiss_Volumetrics_0a0b0c0d.."), None);
        assert_eq!(role(b"..CS_TemporalResolve2_Opaque.."), Some(Role::Mirror { glass: false, out: 512, depth: 3008 }));
        assert_eq!(role(b"..CS_TemporalResolveAlpha.."), Some(Role::Mirror { glass: true, out: 320, depth: 3744 }));
        assert_eq!(role(b"..CS_CacheScreenSpaceRadiance_9.."), Some(Role::Radiance));
        assert_eq!(role(b"..CS_ScreenProbe_RayMiss_80a88544.."), Some(Role::ProbeMiss));
        assert_eq!(role(b"..CS_ScreenProbes_TemporalResolve_11.."), Some(Role::Resolve { cb: false }));
    }

    #[test]
    fn the_pass_names_are_read_from_the_container() {
        assert_eq!(names(b"\0\0CS_RayMiss_12ab\0xyzPS_Foo\0CS_RayMiss_12ab\0"), vec!["CS_RayMiss_12ab".to_owned()]);
        assert_eq!(names(b"\0PS_DeferredLight\0"), vec!["PS_DeferredLight".to_owned()]);
    }

    #[test]
    fn the_keys_walk_the_levels() {
        assert_eq!(step(1.0, true), 1.5);
        assert_eq!(step(1.0, false), 0.75);
        assert_eq!(step(0.0, false), 0.0);
        assert_eq!(step(0.0, true), 0.05);
        assert_eq!(step(4.0, true), 4.0);
        assert_eq!(step(0.9, true), 1.0);
        assert_eq!(step(0.9, false), 0.75);
    }
}
