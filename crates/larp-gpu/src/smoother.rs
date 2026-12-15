//! Sherex AMD 2.0.31: the smoother — what the layer kept alive on the card
//! and in the PC's memory is let go a little at a time, instead of only when
//! an idle window happens to open.
//!
//! **What the reports show.** Playing for an hour or two, the frame rate
//! falls to 12-13 and only a restart brings it back. That is the shape of a
//! holder, not of a leak: nothing here grows without bound, but things that
//! are no longer needed keep their memory until something asks for it, and
//! the two things that ask are both weak:
//!
//! - `crate::shadow::let_go_idle` only takes a copy of title memory when
//!   nothing has asked for it for `IDLE_MS` (2, 5 or 10 s by free RAM) *and*
//!   the copy is named by nothing else (`Arc::strong_count == 1`,
//!   `references == 1`). A copy that one list or one slot still names is kept
//!   whole, for as long as that list lives.
//! - `crate::staging`'s arenas are 16 MiB each and are only released after
//!   `IDLE_MS` with no piece waiting; `MAX_IDLE_ARENAS` (4) are kept anyway.
//!   Two users, up to 128 MiB kept idle.
//!
//! A long session's titles are the worst case: the world streams for hours,
//! so the copies and the arenas keep being made, and the ones that are never
//! quite idle enough keep their bytes to the end.
//!
//! **What this does.** Once a second, from the same place the sweep already
//! runs, and only when the session has been going long enough and the card
//! (or the PC's memory) is not comfortably free, it asks for a little less:
//!
//! 1. the idle windows shrink — the copies go after [`TIGHT_MS`] instead of
//!    2-10 s, and the arenas after [`TIGHT_MS`] too;
//! 2. at the hard level the staging users drop their spare arenas at once,
//!    keeping only the one being cut from, and the empty card heaps of
//!    `crate::heaps` go after the same short wait;
//! 2b. and, from [`CALM_AFTER_S`] on, every copy of title memory nothing has
//!    asked for in [`SMOOTH_MS`] loses a share of what it holds every
//!    [`SMOOTH_EVERY`] sweeps (8, 4, 2, 1) and is let go at 1 — the release
//!    stops waiting for a window that may never open (the report: "o maior
//!    problema era soltar a memória — por algum motivo ele soltava em
//!    momentos específicos");
//! 3. and a note is left in the log every time the level changes, so the
//!    next report says whether it was the memory after all.
//!
//! The smooth path (2b) does not wait for the level: it is the answer to the
//! one-off windows, so it runs from [`CALM_AFTER_S`] on, whatever the card
//! says. A copy asked for again is put straight back to holding its whole
//! share.
//!
//! The squeeze ends when the card is back under its target less a sixteenth
//! for [`RELEASE_MS`], so it does not oscillate: the point is to stop
//! climbing, not to hold the pool empty.
//!
//! `LARP_SMOOTHER=0` turns it off; `LARP_SMOOTHER_AFTER_S` (default 1200,
//! twenty minutes) is when it may first act; `LARP_SMOOTHER_RAM_MB` (default
//! 1536) is how much of the PC's memory must be free for it to stay calm.
//!
//! Nothing here frees memory something still uses: it only shortens the
//! windows after which `crate::shadow` and `crate::staging` already let
//! things go, so every release they make is one they would have made on
//! their own, sooner.

use std::sync::atomic::{AtomicU8, Ordering};

/// The level, 0 to 2.
static LEVEL: AtomicU8 = AtomicU8::new(0);
/// Sherex AMD 2.0.29: since when (ms since the start) the card and the PC's memory have been
/// roomy without a break; 0: not roomy now. The squeeze ends only after [`RELEASE_MS`] of it
/// (Moon's first cut measured from the last level change, so one roomy second ended a squeeze
/// that had held for a while).
static ROOMY_SINCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Where the squeeze begins: this long into the session, and only when the
/// card is past its target less a sixteenth (or the PC's memory is short).
const CALM_AFTER_S: u64 = 1200;
/// How long nothing asked for a copy before the squeeze takes it, in place of
/// `crate::host::ram_idle_ms`'s 2-10 s.
pub(crate) const TIGHT_MS: u64 = 1_000;
/// At this level the staging users drop every spare arena at once.
const HARD_MS: u64 = 1_000;
/// The squeeze ends once the card has been back under its target less a
/// sixteenth for this long.
const RELEASE_MS: u64 = 5_000;
/// Free physical RAM the calm level wants: under this the squeeze begins
/// whatever the card says (the PC's memory is what the title's streaming
/// asks for next).
const CALM_RAM_MB: u64 = 1536;

fn enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("LARP_SMOOTHER")
            .map(|v| !matches!(v.trim(), "0" | "off" | "false"))
            .unwrap_or(true);
        tracing::info!(
            on,
            tight_ms = TIGHT_MS,
            hard_ms = HARD_MS,
            "memory smoother: long sessions let go a little at a time (LARP_SMOOTHER)"
        );
        on
    })
}

fn after_s() -> u64 {
    static AFTER: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *AFTER.get_or_init(|| {
        std::env::var("LARP_SMOOTHER_AFTER_S")
            .ok()
            .and_then(|v| v.trim().parse::<u64>().ok())
            .unwrap_or(CALM_AFTER_S)
    })
}

fn ram_floor() -> u64 {
    static FLOOR: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *FLOOR.get_or_init(|| {
        std::env::var("LARP_SMOOTHER_RAM_MB")
            .ok()
            .and_then(|v| v.trim().parse::<u64>().ok())
            .unwrap_or(CALM_RAM_MB)
    })
}

/// The level now: 0 calm, 1 tight, 2 hard.
pub(crate) fn level() -> u8 {
    LEVEL.load(Ordering::Relaxed)
}

/// Whether the smooth path is taken: the session is old enough that the
/// release may not be left to a one-off window (`smooth()`).
pub(crate) fn smoothing() -> bool {
    enabled() && crate::host::now_ms() / 1000 >= after_s()
}

/// How long after the last ask a copy may still be taken on the smooth path:
/// long enough that a copy a draw asked for this second is never taken from
/// under it, short enough that a world that streams for hours cannot pile
/// copies up.
pub(crate) const SMOOTH_MS: u64 = 20_000;

/// The shares, every [`SMOOTH_EVERY`] asks, of what has been asked for at
/// least [`SMOOTH_MS`]: 8 then 4 then 2 then 1. The fraction shrinks as a
/// copy stays; a copy asked for again goes back to 8.
pub(crate) const SMOOTH_FIRST: u8 = 8;
/// How many asks between one share and the next.
pub(crate) const SMOOTH_EVERY: u32 = 8;

/// The share of `asked` copies a copy that has not been asked for in
/// [`SMOOTH_MS`] is worth now, from the asks it has survived: 8, 4, 2, 1.
/// 0: not yet on the smooth path (the ordinary idle window holds it).
pub(crate) fn share(asks: u32) -> u8 {
    match asks / SMOOTH_EVERY {
        0 => SMOOTH_FIRST,
        1 => 4,
        2 => 2,
        _ => 1,
    }
}

/// Whether `share` is 1: the copy is to be let go at the next sweep, in place
/// of waiting for a window that may never come.
pub(crate) fn let_go(share: u8) -> bool {
    share <= 1
}

/// How long nothing may ask for a copy before the sweep takes it. The
/// caller's own answer (`crate::host::ram_idle_ms`) stands while calm.
pub(crate) fn idle_ms(caller: u64) -> u64 {
    match level() {
        0 => caller,
        _ => caller.min(TIGHT_MS),
    }
}

/// Whether the staging users should drop every spare arena now, keeping only
/// the one being cut from.
pub(crate) fn drop_spares() -> bool {
    level() >= 2
}

/// The free space, as a count of what the card has left over its target, and
/// the PC's free memory: the two the level is decided on.
pub(crate) fn tick() {
    if !enabled() {
        return;
    }
    let now = crate::host::now_ms();
    if now / 1000 < after_s() {
        return;
    }
    let (level, since) = step(level(), roomy(), ROOMY_SINCE.load(Ordering::Relaxed), now);
    ROOMY_SINCE.store(since, Ordering::Relaxed);
    if level != LEVEL.load(Ordering::Relaxed) {
        LEVEL.store(level, Ordering::Relaxed);
        let (used, target, ram) = figures();
        tracing::info!(
            level,
            used_mb = used >> 20,
            target_mb = target >> 20,
            ram_mb = ram >> 20,
            "memory smoother: level changed (0 calm, 1 tight, 2 hard)"
        );
    }
}

/// Sherex AMD 2.0.29: one second of [`tick`]: the new level and since when it has been roomy
/// (0: not roomy). Short of room the squeeze goes up a level a second, to 2 at most (Moon's
/// first cut had no arm for level 2, so it did not compile); with room it goes back to calm only
/// after [`RELEASE_MS`] of room without a break.
fn step(level: u8, roomy: bool, roomy_since: u64, now: u64) -> (u8, u64) {
    if !roomy {
        return (level.saturating_add(1).min(2), 0);
    }
    let since = if roomy_since == 0 { now.max(1) } else { roomy_since };
    let level = if now.saturating_sub(since) >= RELEASE_MS { 0 } else { level };
    (level, since)
}

/// Whether the card and the PC's memory are comfortable: the card under its
/// target less a sixteenth, and the PC with its floor of free RAM.
pub(crate) fn roomy() -> bool {
    let (used, target, ram) = figures();
    roomy_with(used, target, ram, ram_floor())
}

/// [`roomy`] with the figures given. A card whose figures are not known yet (target 0) counts as
/// roomy: with nothing to go on the squeeze does not start (Moon's first cut read 0 < 0 there
/// and squeezed from the first look).
fn roomy_with(used: u64, target: u64, ram: u64, floor_mb: u64) -> bool {
    let under = target == 0 || used.saturating_add(target / 16) < target;
    under && (ram == 0 || (ram >> 20) >= floor_mb)
}

/// The card's use and target, and the PC's free physical memory, in bytes
/// (0 for what is not known).
fn figures() -> (u64, u64, u64) {
    let (used, target) = crate::cardmem::figures().map_or((0, 0), |f| (f.used, f.target()));
    let ram = crate::host::available_physical_ram().unwrap_or(0);
    (used, target, ram)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_squeeze_only_shortens_windows_and_never_holds() {
        // The caller's own idle window stands while calm; the squeeze only
        // ever makes it shorter, never longer.
        for caller in [0u64, 500, 2_000, 10_000] {
            assert!(idle_ms(caller) <= caller || caller == 0);
        }
    }

    #[test]
    fn roomy_wants_both_the_card_and_the_ram() {
        let floor = CALM_RAM_MB;
        // Under the target less a sixteenth, and the RAM floor met.
        assert!(roomy_with(900, 1_000, 4 << 30, floor));
        // A card at its target, or within a sixteenth of it, is not roomy.
        assert!(!roomy_with(1_000, 1_000, 4 << 30, floor));
        assert!(!roomy_with(940, 1_000, 4 << 30, floor));
        // A short PC is not roomy however free the card is.
        assert!(!roomy_with(0, 1_000, 1 << 20, floor));
        // No card figures yet: the card does not start the squeeze.
        assert!(roomy_with(0, 0, 4 << 30, floor));
    }

    #[test]
    fn the_level_climbs_to_two_and_calms_only_after_lasting_room() {
        // Short of room: one level a second, never past 2.
        assert_eq!(step(0, false, 0, 1_000), (1, 0));
        assert_eq!(step(1, false, 0, 2_000), (2, 0));
        assert_eq!(step(2, false, 0, 3_000), (2, 0));
        // Room comes back: the level holds until it has lasted RELEASE_MS.
        let (level, since) = step(2, true, 0, 10_000);
        assert_eq!((level, since), (2, 10_000));
        assert_eq!(step(2, true, since, 10_000 + RELEASE_MS - 1), (2, since));
        assert_eq!(step(2, true, since, 10_000 + RELEASE_MS), (0, since));
        // A second short of room in between starts the count again.
        assert_eq!(step(2, false, since, 12_000), (2, 0));
        assert_eq!(step(2, true, 0, 13_000), (2, 13_000));
    }
}
