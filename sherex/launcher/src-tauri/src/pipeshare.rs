//! Sherex AMD 1.17: the game's pipelines a player's runs listed, sent with the session's log.
//!
//! The engine lists every pipeline the game creates (`created-pipelines.bin` in the cache's
//! `pipelines` folder: the game's descriptions and its shaders' hashes, no shader, nothing about
//! the player), and the package carries the list of runs of ours (`process::PIPELINE_SEED`), which
//! the shader preparation merges in. What a player's games add past it is sent with the session's
//! log (`logshare`), where sharing is on, so the developer can merge it into the next list and
//! every player's first preparation makes more of the game's pipelines before the game.
//!
//! Only what was added since the last send goes: the launcher keeps how far the list was sent
//! ([`STATE`]). A preparation moves the mark to the list's end without sending (what it adds came
//! from the package's list), and so does the first look at a list with no mark (a list of earlier
//! runs is not sent whole). A list shorter than the mark (cleaned) starts a new mark.

use std::{fs, path::Path};

/// The list's file tag (the engine's `created::TAG`).
const TAG: &[u8; 8] = b"VICPSOS1";
/// Where the launcher keeps how far the list was sent, in its own folder.
const STATE: &str = "pipelines-enviados.txt";
/// The most bytes of records one send takes (the log shares Discord's 10 MB a message); the rest
/// goes with the next.
const MOST: u64 = 4 << 20;

/// What a game added to the list: a list of its own (the tag and the records), and the list's
/// offset it reaches.
pub(crate) struct Delta {
    pub bytes: Vec<u8>,
    pub records: usize,
    pub upto: u64,
}

/// The end of the last complete record of `bytes` (a list), and the records between `from` and
/// there, at most `most` bytes of them, with the offset they reach.
fn records(bytes: &[u8], from: u64, most: u64) -> (u64, Vec<(usize, usize)>, u64) {
    if !bytes.starts_with(TAG) {
        return (0, Vec::new(), 0);
    }
    let (mut at, mut out, mut upto, mut taken) = (TAG.len(), Vec::new(), from.max(TAG.len() as u64), 0u64);
    while at + 4 <= bytes.len() {
        let len = u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
        let end = at + 4 + len;
        if end > bytes.len() {
            break;
        }
        if at as u64 >= from && taken + (end - at) as u64 <= most {
            out.push((at, end));
            taken += (end - at) as u64;
            upto = end as u64;
        }
        at = end;
    }
    (at as u64, out, upto)
}

fn mark(base: &Path) -> Option<u64> {
    fs::read_to_string(base.join(STATE)).ok()?.trim().parse().ok()
}

fn set_mark(base: &Path, at: u64) {
    let _ = fs::write(base.join(STATE), at.to_string());
}

/// After a preparation: the list is taken as sent up to its end.
pub(crate) fn mark_prepared(base: &Path, list: &Path) {
    if let Ok(bytes) = fs::read(list) {
        set_mark(base, records(&bytes, u64::MAX, 0).0);
    }
}

/// After a game: what it added to the list at `list` since the mark, `None` with nothing new (or
/// no mark yet, which is set then).
pub(crate) fn delta(base: &Path, list: &Path) -> Option<Delta> {
    let bytes = fs::read(list).ok()?;
    let whole = records(&bytes, u64::MAX, 0).0;
    let Some(from) = mark(base).filter(|&m| m <= whole) else {
        set_mark(base, whole);
        return None;
    };
    let (_, found, upto) = records(&bytes, from, MOST);
    if found.is_empty() {
        return None;
    }
    let mut out = TAG.to_vec();
    for (start, end) in &found {
        out.extend_from_slice(&bytes[*start..*end]);
    }
    Some(Delta { bytes: out, records: found.len(), upto })
}

/// The records of a [`Delta`] went with a log.
pub(crate) fn sent(base: &Path, upto: u64) {
    set_mark(base, upto);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(bodies: &[&[u8]]) -> Vec<u8> {
        let mut out = TAG.to_vec();
        for body in bodies {
            out.extend_from_slice(&(body.len() as u32).to_le_bytes());
            out.extend_from_slice(body);
        }
        out
    }

    #[test]
    fn only_what_a_game_added_since_the_mark_goes_and_a_preparation_sends_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let (base, path) = (dir.path(), dir.path().join("created-pipelines.bin"));
        fs::write(&path, list(&[b"aa", b"bbb"])).unwrap();
        assert!(delta(base, &path).is_none(), "no mark yet: none sent, the mark set");
        fs::write(&path, list(&[b"aa", b"bbb", b"seed"])).unwrap();
        mark_prepared(base, &path);
        assert!(delta(base, &path).is_none(), "what a preparation added is not sent");
        let mut grown = list(&[b"aa", b"bbb", b"seed", b"game1", b"game2"]);
        grown.extend_from_slice(&[9, 0, 0, 0, 1]); // a torn tail
        fs::write(&path, &grown).unwrap();
        let d = delta(base, &path).unwrap();
        assert_eq!(d.records, 2);
        assert_eq!(d.bytes, list(&[b"game1", b"game2"]));
        sent(base, d.upto);
        assert!(delta(base, &path).is_none(), "sent once");
        fs::write(&path, list(&[b"x"])).unwrap();
        assert!(delta(base, &path).is_none(), "a cleaned list starts a new mark");
    }

    #[test]
    fn one_send_takes_at_most_its_share_and_the_rest_goes_next() {
        let bytes = list(&[b"0123456789", b"0123456789", b"0123456789"]);
        let (_, first, upto) = records(&bytes, 8, 30);
        assert_eq!(first.len(), 2);
        let (_, rest, _) = records(&bytes, upto, 30);
        assert_eq!(rest.len(), 1);
    }
}
