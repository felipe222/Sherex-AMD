//! Sherex VRAM pressure. Sample once per second; reclaim only unreferenced resources.
//! LARP_SMOOTHER=0 leaves native streaming and idle timeouts intact.
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, Ordering::Relaxed};

static STATE: AtomicU8 = AtomicU8::new(0);

fn next(prev: u8, used: u64, target: u64, budget: u64) -> u8 {
    if budget == 0 {
        return 0;
    }
    // Enter emergency on a real overrun. Retain effort through brief dips.
    if used > budget {
        return match prev {
            0..=5 => 6,
            6..=7 => 8,
            _ => (prev + 2).min(12),
        };
    }
    let floor = if budget - used <= 128 << 20 {
        8
    } else if target != 0 && used >= target {
        3
    } else if target != 0 && target - used <= 224 << 20 {
        1
    } else {
        0
    };
    if prev < floor {
        (prev + 3).min(floor)
    } else {
        prev.saturating_sub(1).max(floor)
    }
}

pub(crate) fn copy_idle_ms(normal: u64) -> u64 {
    match level_now() {
        4 => normal.min(1_000),
        3 => normal.min(2_000),
        _ => normal,
    }
}

// Only adjust the Sherex 2800 MiB preset on small discrete AMD adapters.
// Keep the native required-load pool intact. Never rewrite live counters.
pub(crate) fn preset(asked: u64, process: u64, physical: u64, amd: bool) -> u64 {
    if amd
        && stream_preset_on()
        && asked == 2800 << 20
        && (4 << 30..=8 << 30).contains(&physical)
        && (4 << 30..=8 << 30).contains(&process)
        && enabled()
    {
        return asked.min((process / 3) & !0xffff);
    }
    asked
}

/// Sherex 2.5.28: o corte do orçamento de streaming (2800 MB -> um terço da placa) fica fora quando o governador de detalhe
/// nosso cuida da VRAM (`LARP_DETAIL_GOVERNOR=1`, o launcher liga em 8 GB): com o orçamento menor as texturas entram
/// atrasadas (a "massinha"). `LARP_SMOOTHER_PRESET=1` força o corte, `=0` tira sempre.
fn stream_preset_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| match std::env::var("LARP_SMOOTHER_PRESET").ok().as_deref().map(str::trim) {
        Some("1" | "on") => true,
        Some("0" | "off") => false,
        _ => !std::env::var("LARP_DETAIL_GOVERNOR").is_ok_and(|v| matches!(v.trim(), "1" | "on" | "true")),
    })
}

pub(crate) fn level_now() -> u8 {
    if !enabled() {
        return 0;
    }
    level(STATE.load(Relaxed))
}

/// 0 calm, 1 tight, 2..4 the harder levels (25% steps for the HUD).
fn level(state: u8) -> u8 {
    match state {
        0 => 0,
        1 => 1,
        2..=4 => 2,
        5..=7 => 3,
        _ => 4,
    }
}

pub(crate) fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("LARP_SMOOTHER")
            .map(|v| !matches!(v.trim(), "0" | "off" | "false"))
            .unwrap_or(true);
        tracing::info!(
            on,
            "host memory: the pressure levels are live (LARP_SMOOTHER)"
        );
        on
    })
}

/// The plain cadence, in ms (`LARP_SMOOTHER_BASE_MS`), 100 to 10000.
fn base_ms() -> u64 {
    static BASE: OnceLock<u64> = OnceLock::new();
    *BASE.get_or_init(|| {
        std::env::var("LARP_SMOOTHER_BASE_MS")
            .ok()
            .and_then(|v| v.trim().parse::<u64>().ok())
            .map_or(1000, |ms| ms.clamp(100, 10_000))
    })
}

pub(crate) fn sample() {
    if !enabled() {
        STATE.store(0, Relaxed);
        return;
    }
    let prev = STATE.load(Relaxed);
    let state = crate::cardmem::figures().map_or(0, |f| next(prev, f.used, f.target(), f.system));
    STATE.store(state, Relaxed);
    if level(prev) != level(state) || (prev == 12) != (state == 12) {
        tracing::info!(level = level(state), state = state, "Sherex Smoother 2x");
    }
}

/// The cadence of the empty-heap pass: the plain one at level 0, a quarter of
/// it at the top.
pub(crate) fn interval() -> u64 {
    let base = base_ms();
    if !enabled() {
        return base;
    }
    match level(STATE.load(Relaxed)) {
        4 => (base / 4).max(50),
        3 => (base * 2 / 5).max(75),
        2 => (base * 3 / 5).max(100),
        1 => (base * 4 / 5).max(125),
        _ => base,
    }
}

pub(crate) fn hud(used: u64, budget: u64) -> (u8, bool) {
    if !enabled() {
        return (0, false);
    }
    let state = STATE.load(Relaxed);
    (
        level(state) * 25,
        state == 12 && budget != 0 && used > budget,
    )
}

/// A heap empty this long may go, shortened by the level: `crate::heaps`'
/// five seconds become one at the top level, so a card at or over its target
/// gets the room back in the second it needs it, not five later.
pub(crate) fn spare_idle_ms(caller: u64) -> u64 {
    if !enabled() {
        return caller;
    }
    spare_idle_for(level(STATE.load(Relaxed)), caller)
}

fn spare_idle_for(level: u8, caller: u64) -> u64 {
    match level {
        4 => caller.min(1_000),
        3 => caller.min(2_000),
        _ => caller,
    }
}

#[test]
fn pressure_climbs_fast_and_gives_up_slowly() {
    let budget = 6000 << 20;
    // Over the budget: 0 -> 6 (75%) -> 8, the top level, in two samples.
    let mut s = next(0, budget + 1, budget - 1, budget);
    assert_eq!(s, 6);
    assert_eq!(level(s), 3);
    s = next(s, budget + 1, budget - 1, budget);
    assert_eq!(s, 8);
    assert_eq!(level(s), 4);
    // And 12 (the "offlimit" mark) in four.
    let mut s = 8;
    for _ in 0..2 {
        s = next(s, budget + 1, 0, budget);
    }
    assert_eq!(s, 12);
    // Room back: one step a sample, the top level kept for four samples.
    let mut s = 12;
    let mut levels = Vec::new();
    for _ in 0..12 {
        s = next(s, 0, 0, budget);
        levels.push(level(s));
    }
    assert_eq!(&levels[..4], &[4, 4, 4, 4]);
    assert_eq!(&levels[4..6], &[3, 3]);
    assert_eq!(levels[11], 0);
}

#[test]
fn target_and_unknown_figures() {
    let budget = 6000 << 20;
    assert_eq!(next(12, 0, 0, 0), 0);
    assert_eq!(next(0, 100 << 20, 500 << 20, budget), 0);
    assert_eq!(
        next(0, budget - (300 << 20), budget - (200 << 20), budget),
        1
    );
    assert_eq!(
        next(0, budget - (200 << 20), budget - (200 << 20), budget),
        3
    );
    assert_eq!(next(0, budget - 1, 0, budget), 3);
    assert_eq!(next(12, budget - 1, 0, budget), 11);
    assert_eq!(next(8, budget - 1, 0, budget), 8);
    assert_eq!(next(0, budget / 2, 0, budget), 0);
    assert_eq!(preset(1800 << 20, budget, 8 << 30, true), 1800 << 20);
    assert_eq!(preset(2800 << 20, budget, 8 << 30, false), 2800 << 20);
    assert_eq!(preset(2800 << 20, 0, 8 << 30, true), 2800 << 20);
    if enabled() && stream_preset_on() {
        assert_eq!(preset(2800 << 20, budget, 8 << 30, true), 2000 << 20);
    }
    // The squeeze shortens the empty-heap age as it climbs.
    assert_eq!(spare_idle_for(4, 5_000), 1_000);
    assert_eq!(spare_idle_for(3, 5_000), 2_000);
    assert_eq!(spare_idle_for(2, 5_000), 5_000);
    assert_eq!(spare_idle_for(4, 500), 500);
}
