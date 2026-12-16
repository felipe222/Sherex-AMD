//! Fase 0 (Sherex iluminação própria): inventário somente leitura dos programas
//! que lançam raios (`LARP_RT_INVENTORY=1`), sem alterar imagem nem chave de cache.
//!
//! Registra em `INFO`:
//! - 1× por `(hash, shape)`: estágio, fila, flags RT, contagem de RTAS e assinatura
//!   de entradas/saídas (UAVs, SRVs, CBVs, RTVs/DSV com resolução e formato DXGI).
//! - A cada janela periódica de FPS: todos os shaders de RT que rodaram na janela
//!   (chamadas/quadro, total, dimensões observadas).
//! - Com `LARP_CARD_TIMES=1`: linha dedicada em `cardzones::report()` somando e
//!   listando o custo em `ms/quadro` de cada shader de RT conhecido (mesmo fora do top 40).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_BUFFER, D3D12_RESOURCE_DIMENSION_TEXTURE1D,
    D3D12_RESOURCE_DIMENSION_TEXTURE2D, D3D12_RESOURCE_DIMENSION_TEXTURE3D,
};

use crate::descriptor::View;
use crate::object::This;
use crate::pipeline::host::Stage;

/// Maximum distinct dispatch/draw shapes tracked per RT shader.
const MAX_SHAPES: usize = 8;

fn enabled_for(raw: Option<&str>) -> bool {
    raw.is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "on" | "true" | "yes"))
}

/// Whether Fase 0 RT inventory measurement is active (`LARP_RT_INVENTORY=1`).
pub(crate) fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| enabled_for(std::env::var("LARP_RT_INVENTORY").ok().as_deref()))
}

/// Whether `stage` touches ray tracing (host structures, heap structures,
/// listed walks, or unbuilt console-structure memory walks).
#[inline]
pub(crate) fn is_rt_stage(stage: &Stage) -> bool {
    stage.plan.structures
        || stage.heap_structures
        || stage.walks_listed
        || (stage.plan.memory && !stage.plan.structures)
}

/// Compact tag describing how `stage` interacts with RT structures.
pub(crate) fn stage_kind(stage: &Stage) -> String {
    let mut parts = Vec::with_capacity(4);
    if stage.plan.structures {
        parts.push("struct");
    }
    if stage.heap_structures {
        parts.push("heap_struct");
    }
    if stage.walks_listed {
        parts.push("walks");
    }
    if stage.plan.memory && !stage.plan.structures {
        parts.push("unbuilt_mem");
    }
    if parts.is_empty() {
        "rt".to_owned()
    } else {
        parts.join("+")
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Key {
    hash: String,
    stage: &'static str,
    compute: bool,
}

#[derive(Default)]
struct Entry {
    replaced: bool,
    kind: String,
    window_calls: u64,
    total_calls: u64,
    shapes: BTreeSet<String>,
    io_logged: BTreeSet<String>,
}

#[derive(Default)]
struct State {
    entries: BTreeMap<Key, Entry>,
    hashes: BTreeSet<String>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

fn state() -> std::sync::MutexGuard<'static, Option<State>> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Records one execution of an RT stage; invokes `describe_io` at most once
/// per unique `(hash, stage, compute, shape)` to log inputs & outputs cleanly.
pub(crate) fn record(
    stage: &Stage,
    compute: bool,
    shape: &str,
    describe_io: impl FnOnce() -> String,
) {
    if !enabled() {
        return;
    }
    let key = Key {
        hash: stage.shader.hash.clone(),
        stage: stage.shader.stage,
        compute,
    };
    let replaced = stage.translated().replaced;
    let kind = stage_kind(stage);
    let need_io = {
        let mut g = state();
        let s = g.get_or_insert_with(State::default);
        s.hashes.insert(key.hash.clone());
        let e = s.entries.entry(key.clone()).or_insert_with(|| Entry {
            replaced,
            kind: kind.clone(),
            ..Entry::default()
        });
        e.window_calls = e.window_calls.saturating_add(1);
        e.total_calls = e.total_calls.saturating_add(1);
        if e.shapes.len() < MAX_SHAPES {
            e.shapes.insert(shape.to_owned());
        }
        if e.io_logged.len() < MAX_SHAPES && !e.io_logged.contains(shape) {
            e.io_logged.insert(shape.to_owned());
            true
        } else {
            false
        }
    };
    if need_io {
        let io = describe_io();
        let queue = if compute { "compute" } else { "graphics" };
        tracing::info!(
            "rt inventory io (LARP_RT_INVENTORY): hash={} stage={} queue={} shape={} replaced={} kind={} | {}",
            key.hash,
            key.stage,
            queue,
            shape,
            if replaced { "yes" } else { "no" },
            kind,
            io,
        );
    }
}

/// Snapshot of all RT shader hashes seen so far in this session, for
/// `cardzones::report()` to emit a dedicated per-RT-shader GPU timing line.
pub(crate) fn known_hashes() -> Vec<String> {
    if !enabled() {
        return Vec::new();
    }
    let g = state();
    let mut set: BTreeSet<String> = g
        .as_ref()
        .map(|s| s.hashes.iter().cloned().collect())
        .unwrap_or_default();
    for h in crate::shader_replace::own_lighting_hashes() {
        set.insert(h);
    }
    set.into_iter().collect()
}

/// Logs the per-frame RT shader summary on the periodic frame-rate cadence.
pub(crate) fn report(frames: f64) {
    if !enabled() {
        return;
    }
    let frames = frames.max(1.0);
    let rows = {
        let mut g = state();
        let Some(s) = g.as_mut() else {
            return;
        };
        let mut rows: Vec<(u64, u64, String)> = Vec::with_capacity(s.entries.len());
        for (k, e) in &mut s.entries {
            let win = std::mem::take(&mut e.window_calls);
            if win == 0 && e.total_calls == 0 {
                continue;
            }
            let queue = if k.compute { "cs" } else { "gfx" };
            let shapes: Vec<&str> = e.shapes.iter().map(String::as_str).collect();
            rows.push((
                win,
                e.total_calls,
                format!(
                    "{} ({}/{}/{}, repl={}, {:.2}/f, tot={}, shapes=[{}])",
                    k.hash,
                    k.stage,
                    queue,
                    e.kind,
                    if e.replaced { "y" } else { "n" },
                    win as f64 / frames,
                    e.total_calls,
                    shapes.join(","),
                ),
            ));
        }
        rows
    };
    if rows.is_empty() {
        return;
    }
    let mut rows = rows;
    rows.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
    let active = rows.iter().filter(|r| r.0 > 0).count();
    let list: Vec<String> = rows.into_iter().map(|(_, _, line)| line).collect();
    tracing::info!(
        "rt inventory (LARP_RT_INVENTORY), over {frames:.0} frames ({active} active / {} total RT shaders): {}",
        list.len(),
        list.join(" | "),
    );
}

/// Formats a human-readable DXGI format name for common RT/GBuffer formats.
pub(crate) fn fmt_name(fmt: u32) -> String {
    match fmt {
        0 => "UNKNOWN".to_owned(),
        2 => "R32G32B32A32_FLOAT".to_owned(),
        3 => "R32G32B32A32_UINT".to_owned(),
        6 => "R32G32B32_FLOAT".to_owned(),
        10 => "R16G16B16A16_FLOAT".to_owned(),
        11 => "R16G16B16A16_UNORM".to_owned(),
        12 => "R16G16B16A16_UINT".to_owned(),
        16 => "R32G32_FLOAT".to_owned(),
        17 => "R32G32_UINT".to_owned(),
        24 => "R10G10B10A2_UNORM".to_owned(),
        26 => "R11G11B10_FLOAT".to_owned(),
        28 => "R8G8B8A8_UNORM".to_owned(),
        29 => "R8G8B8A8_UNORM_SRGB".to_owned(),
        30 => "R8G8B8A8_UINT".to_owned(),
        34 => "R16G16_FLOAT".to_owned(),
        35 => "R16G16_UNORM".to_owned(),
        36 => "R16G16_UINT".to_owned(),
        40 => "D32_FLOAT".to_owned(),
        41 => "R32_FLOAT".to_owned(),
        42 => "R32_UINT".to_owned(),
        45 => "D24_UNORM_S8_UINT".to_owned(),
        49 => "R8G8_UNORM".to_owned(),
        54 => "R16_FLOAT".to_owned(),
        56 => "R16_UNORM".to_owned(),
        57 => "R16_UINT".to_owned(),
        61 => "R8_UNORM".to_owned(),
        62 => "R8_UINT".to_owned(),
        87 => "B8G8R8A8_UNORM".to_owned(),
        98 => "BC7_UNORM".to_owned(),
        other => format!("fmt={other}"),
    }
}

/// Formats a `D3D12_RESOURCE_DESC` into a compact `Tex2D(960x540 m=1 R16G16B16A16_FLOAT)` or `Buf(...)`.
pub(crate) fn describe_d3d_desc(d: &D3D12_RESOURCE_DESC) -> String {
    match d.Dimension {
        D3D12_RESOURCE_DIMENSION_BUFFER => format!("Buf({}B)", d.Width),
        D3D12_RESOURCE_DIMENSION_TEXTURE1D => {
            format!("Tex1D({} a={} m={} {})", d.Width, d.DepthOrArraySize, d.MipLevels, fmt_name(d.Format.0 as u32))
        }
        D3D12_RESOURCE_DIMENSION_TEXTURE2D => {
            let arr = if d.DepthOrArraySize > 1 { format!("x{}", d.DepthOrArraySize) } else { String::new() };
            format!("Tex2D({}x{}{} m={} {})", d.Width, d.Height, arr, d.MipLevels, fmt_name(d.Format.0 as u32))
        }
        D3D12_RESOURCE_DIMENSION_TEXTURE3D => {
            format!("Tex3D({}x{}x{} m={} {})", d.Width, d.Height, d.DepthOrArraySize, d.MipLevels, fmt_name(d.Format.0 as u32))
        }
        other => format!("Dim{}({}x{} {})", other.0, d.Width, d.Height, fmt_name(d.Format.0 as u32)),
    }
}

/// Decodes a `View::Placed` `[u32; 14]` resource description (`D3D12_RESOURCE_DESC` C layout).
pub(crate) fn describe_placed_words(words: &[u32; 14]) -> String {
    const _: () = assert!(size_of::<D3D12_RESOURCE_DESC>() == size_of::<[u32; 14]>());
    // SAFETY: `words` is a 56-byte `D3D12_RESOURCE_DESC`-compatible layout copied by `descriptor`.
    let d: D3D12_RESOURCE_DESC = unsafe { std::ptr::read_unaligned(words.as_ptr().cast()) };
    describe_d3d_desc(&d)
}

/// Formats a single bound `View` as `(category, label)` where category is:
/// `0` = output (UAV), `1` = input (SRV), `2` = CBV, `3` = ignore (sampler).
pub(crate) fn describe_view(tag: &str, view: &View) -> Option<(u8, String)> {
    match view {
        View::Constant(_, size) => Some((2, format!("{tag}:CBV({size}B)"))),
        View::Shader(r, _) => {
            let desc = describe_title_resource(*r);
            Some((1, format!("{tag}:{desc}")))
        }
        View::Unordered(r, _, _) => {
            let desc = describe_title_resource(*r);
            Some((0, format!("{tag}:{desc}")))
        }
        View::Placed(unordered, rwords, _) => {
            let desc = describe_placed_words(rwords);
            let cat = if *unordered { 0 } else { 1 };
            Some((cat, format!("{tag}:P:{desc}")))
        }
        View::Sampler(_) | View::ConsoleSampler(_) => None,
    }
}

fn describe_title_resource(r: usize) -> String {
    if r == 0 {
        return "null".to_owned();
    }
    if let Some((_base, size)) = crate::resource::buffer_bytes(r as This) {
        return format!("Buf({size}B)");
    }
    if let Some(copy) = crate::resource::host_copy(r as This) {
        // SAFETY: a live D3D12 resource held by `copy`.
        let d = unsafe { copy.texture.GetDesc() };
        return describe_d3d_desc(&d);
    }
    format!("Res({r:#x})")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enabled_parses_truthy_and_falsy_values() {
        for v in ["1", "on", "ON", "true", " yes "] {
            assert!(enabled_for(Some(v)), "{v}");
        }
        for v in [None, Some(""), Some("0"), Some("off"), Some("false")] {
            assert!(!enabled_for(v), "{v:?}");
        }
    }

    #[test]
    fn describe_placed_words_decodes_2d_and_buffer_layouts() {
        let mut tex = D3D12_RESOURCE_DESC::default();
        tex.Dimension = D3D12_RESOURCE_DIMENSION_TEXTURE2D;
        tex.Width = 960;
        tex.Height = 540;
        tex.DepthOrArraySize = 1;
        tex.MipLevels = 1;
        tex.Format = windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT(10);
        // SAFETY: both types are 56-byte POD representations.
        let words: [u32; 14] = unsafe { std::mem::transmute(tex) };
        assert_eq!(describe_placed_words(&words), "Tex2D(960x540 m=1 R16G16B16A16_FLOAT)");

        let mut buf = D3D12_RESOURCE_DESC::default();
        buf.Dimension = D3D12_RESOURCE_DIMENSION_BUFFER;
        buf.Width = 65536;
        let words: [u32; 14] = unsafe { std::mem::transmute(buf) };
        assert_eq!(describe_placed_words(&words), "Buf(65536B)");
    }
}
