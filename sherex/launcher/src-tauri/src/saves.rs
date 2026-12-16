//! Sherex AMD: the Save tab. Finds the game's saves anywhere on the PC (the
//! ports of every version kept them beside their own exe, under
//! `data\7952987A\saves`), keeps copies in one local library and puts any of
//! them in place of the current save, the current one going to the library
//! first.
//!
//! A save is written back in the exact layout the port reads
//! (`saves\<user>\<configuration>\<name>~<hash>\v1\{0,1,…,manifest}`), not
//! copied as found: a container whose folder name does not match its
//! manifest, one under another user or configuration folder, or one in the
//! old one-file-per-blob layout is invisible to the port, which is why saves
//! from older versions sometimes did not load.

use std::{
    fs,
    path::{Path, PathBuf},
    time::SystemTime,
};

use anyhow::{Context, Result, bail};
use serde::Serialize;

pub const TITLE: &str = "7952987A";
/// The only user (`xuser::XUID`) and the title's service configuration.
const USER: &str = "0009000000000001";
const SCID: &str = "00000000-0000-0000-0000-00007952987a";
const MANIFEST: &str = "manifest";
/// The library, in the launcher's folder.
pub const LIBRARY: &str = "saves-biblioteca";
/// Folders looked at in one scan of the PC, at most.
const BUDGET: usize = 300_000;
/// Folders never worth a look.
const SKIP: &[&str] = &[
    "windows",
    "program files",
    "program files (x86)",
    "programdata",
    "system volume information",
    "appdata",
    "node_modules",
    ".git",
    "target",
    "shader-replace",
    "webview",
    "winsxs",
    "recovery",
];

// The port's names (larp-hle `xgamesave`), kept identical.

fn file_name(name: &str) -> String {
    name.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

fn decode(file: &str) -> Option<String> {
    if file.contains('.') {
        return None;
    }
    let mut out = Vec::new();
    let mut bytes = file.bytes();
    while let Some(b) = bytes.next() {
        if b == b'%' {
            let hex = [bytes.next()?, bytes.next()?];
            out.push(u8::from_str_radix(std::str::from_utf8(&hex).ok()?, 16).ok()?);
        } else {
            out.push(b);
        }
    }
    String::from_utf8(out).ok()
}

fn fnv(bytes: impl IntoIterator<Item = u8>, start: u64) -> u64 {
    bytes.into_iter().fold(start, |h, b| (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3))
}

const FNV_START: u64 = 0xcbf2_9ce4_8422_2325;

fn container_folder(name: &str) -> String {
    let mut readable = file_name(name);
    readable.truncate(100);
    format!("{readable}~{:016x}", fnv(name.bytes(), FNV_START))
}

fn manifest(name: &str, display: &str, blobs: &[String]) -> Vec<u8> {
    let mut out = Vec::new();
    for s in [name, display].into_iter().chain(blobs.iter().map(String::as_str)) {
        out.extend_from_slice(&(s.len() as u32).to_le_bytes());
        out.extend_from_slice(s.as_bytes());
    }
    out
}

fn parse_manifest(bytes: &[u8]) -> Option<Vec<String>> {
    let mut out = Vec::new();
    let mut rest = bytes;
    while !rest.is_empty() {
        let (len, tail) = rest.split_first_chunk::<4>()?;
        let len = u32::from_le_bytes(*len) as usize;
        out.push(String::from_utf8(tail.get(..len)?.to_vec()).ok()?);
        rest = &tail[len..];
    }
    (out.len() >= 2).then_some(out)
}

fn version_number(name: &str) -> Option<u64> {
    let digits = name.strip_prefix('v')?;
    if digits.is_empty() || digits.starts_with('0') || !digits.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

/// One save container as found: its exact name and its blobs' files.
struct Container {
    name: String,
    display: String,
    blobs: Vec<(String, PathBuf)>,
    modified: u64,
}

fn modified(path: &Path) -> u64 {
    fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs())
}

/// The newest complete committed version in a container folder, whatever
/// the folder is called.
fn versioned(dir: &Path) -> Option<Container> {
    let mut numbers: Vec<u64> = fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| version_number(&e.file_name().to_string_lossy()))
        .collect();
    numbers.sort_unstable_by(|a, b| b.cmp(a));
    for number in numbers {
        let version = dir.join(format!("v{number}"));
        let Ok(bytes) = fs::read(version.join(MANIFEST)) else { continue };
        let Some(mut names) = parse_manifest(&bytes) else { continue };
        let blobs = names.split_off(2);
        let blobs: Vec<(String, PathBuf)> =
            blobs.into_iter().enumerate().map(|(i, b)| (b, version.join(i.to_string()))).collect();
        if !blobs.iter().all(|(_, path)| path.is_file()) {
            continue;
        }
        let newest = blobs.iter().map(|(_, p)| modified(p)).max().unwrap_or(0).max(modified(&version.join(MANIFEST)));
        let display = names.pop().unwrap_or_default();
        let name = names.pop().unwrap_or_default();
        if name.is_empty() {
            continue;
        }
        return Some(Container { name, display, blobs, modified: newest });
    }
    None
}

/// A container in the old layout: blob files named by encoded name and a
/// `.display` file, in a folder named by the encoded container name.
fn flat(dir: &Path) -> Option<Container> {
    let name = decode(dir.file_name()?.to_str()?)?;
    let mut blobs: Vec<(String, PathBuf)> = fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter(|e| e.path().is_file())
        .filter_map(|e| Some((decode(e.file_name().to_str()?)?, e.path())))
        .collect();
    if blobs.is_empty() {
        return None;
    }
    blobs.sort();
    let display = fs::read_to_string(dir.join(".display")).unwrap_or_default();
    let newest = blobs.iter().map(|(_, p)| modified(p)).max().unwrap_or(0);
    Some(Container { name, display, blobs, modified: newest })
}

/// Every container under a `saves` folder, under any user or configuration
/// folder; the newest one of each name.
fn containers(saves: &Path) -> Vec<Container> {
    fn visit(dir: &Path, depth: usize, out: &mut Vec<Container>) {
        for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if !path.is_dir() || name.ends_with(".gone") || name.ends_with(".new") || name.starts_with('.') {
                continue;
            }
            if let Some(c) = versioned(&path) {
                out.push(c);
            } else if let Some(c) = (depth >= 3 && !name.contains('~')).then(|| flat(&path)).flatten() {
                out.push(c);
            } else if depth < 4 {
                visit(&path, depth + 1, out);
            }
        }
    }
    let mut found = Vec::new();
    visit(saves, 1, &mut found);
    found.sort_by(|a, b| a.name.cmp(&b.name).then(b.modified.cmp(&a.modified)));
    found.dedup_by(|later, first| later.name == first.name);
    found
}

/// Writes `containers` under `saves` in the port's layout, as version 1.
fn write(containers: &[Container], saves: &Path) -> Result<()> {
    let root = saves.join(USER).join(SCID);
    for c in containers {
        let version = root.join(container_folder(&c.name)).join("v1");
        fs::create_dir_all(&version).with_context(|| format!("Creating {}", version.display()))?;
        for (i, (_, from)) in c.blobs.iter().enumerate() {
            fs::copy(from, version.join(i.to_string())).with_context(|| format!("Copying {}", from.display()))?;
        }
        let names: Vec<String> = c.blobs.iter().map(|(n, _)| n.clone()).collect();
        fs::write(version.join(MANIFEST), manifest(&c.name, &c.display, &names))?;
    }
    Ok(())
}

/// The same saves give the same number.
fn fingerprint(containers: &[Container]) -> String {
    let mut h = FNV_START;
    for c in containers {
        h = fnv(c.name.bytes().chain([0]), h);
        for (name, path) in &c.blobs {
            h = fnv(name.bytes().chain([0]), h);
            h = fnv(fs::read(path).unwrap_or_default(), h);
        }
    }
    format!("{h:016x}")
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Source {
    /// The `saves` folder.
    pub saves: PathBuf,
    pub label: String,
    /// `current`, `library`, `backup` or `pc`.
    pub kind: &'static str,
    /// Story saves (`SARC*`).
    pub slots: usize,
    pub containers: usize,
    /// Newest save, seconds since 1970.
    pub newest: u64,
    pub bytes: u64,
}

fn summary(saves: &Path, label: String, kind: &'static str) -> Option<Source> {
    let found = containers(saves);
    if found.is_empty() {
        return None;
    }
    Some(Source {
        saves: saves.to_owned(),
        label,
        kind,
        slots: found.iter().filter(|c| c.name.starts_with("SARC")).count(),
        containers: found.len(),
        newest: found.iter().map(|c| c.modified).max().unwrap_or(0),
        bytes: found
            .iter()
            .flat_map(|c| c.blobs.iter())
            .map(|(_, p)| fs::metadata(p).map_or(0, |m| m.len()))
            .sum(),
    })
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Overview {
    pub current: Option<Source>,
    /// Where the current save lives (maybe not made yet).
    pub current_dir: PathBuf,
    pub library: PathBuf,
    /// The folder of the newest save found elsewhere on the PC.
    pub last_found: Option<PathBuf>,
    /// Everything else: the PC's, the library's and old backups, newest first.
    pub sources: Vec<Source>,
}

fn current_saves(data_dir: &Path) -> PathBuf {
    data_dir.join(TITLE).join("saves")
}

/// The install a `...\data\7952987A\saves` folder belongs to, as a name.
fn label_of(saves: &Path) -> String {
    let parts: Vec<String> = saves
        .ancestors()
        .skip(1)
        .filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        .filter(|n| !n.eq_ignore_ascii_case(TITLE) && !n.eq_ignore_ascii_case("data"))
        .take(2)
        .collect();
    match parts.as_slice() {
        [] => saves.display().to_string(),
        [one] => one.clone(),
        [inner, outer] => format!("{outer} \\ {inner}"),
        _ => unreachable!(),
    }
}

/// `saves` folders of the game under `root`, `depth` levels down at most, each given to
/// `out` as found.
fn walk(root: &Path, depth: usize, budget: &mut usize, skip: &[PathBuf], out: &mut dyn FnMut(PathBuf)) {
    let Ok(entries) = fs::read_dir(root) else { return };
    for entry in entries.flatten() {
        if *budget == 0 {
            return;
        }
        let Ok(kind) = entry.file_type() else { continue };
        if !kind.is_dir() || kind.is_symlink() {
            continue;
        }
        *budget -= 1;
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        if name.eq_ignore_ascii_case(TITLE) {
            let saves = path.join("saves");
            if saves.is_dir() {
                out(saves);
            }
            continue;
        }
        if depth <= 1 || SKIP.contains(&name.as_str()) || name.starts_with('$') || skip.contains(&path) {
            continue;
        }
        walk(&path, depth - 1, budget, skip, out);
    }
}

/// The PC's fixed drives.
#[cfg(windows)]
fn drives() -> Vec<PathBuf> {
    use windows::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};
    use windows::core::PCWSTR;
    // SAFETY: no arguments.
    let mask = unsafe { GetLogicalDrives() };
    (0..26u8)
        .filter(|i| mask & (1 << i) != 0)
        .map(|i| format!("{}:\\", (b'A' + i) as char))
        .filter(|root| {
            let wide: Vec<u16> = root.encode_utf16().chain([0]).collect();
            // SAFETY: a NUL-terminated root path. 3 is DRIVE_FIXED.
            unsafe { GetDriveTypeW(PCWSTR(wide.as_ptr())) == 3 }
        })
        .map(PathBuf::from)
        .collect()
}

#[cfg(not(windows))]
fn drives() -> Vec<PathBuf> {
    vec![PathBuf::from("/")]
}

fn same(a: &Path, b: &Path) -> bool {
    let canon = |p: &Path| fs::canonicalize(p).unwrap_or_else(|_| p.to_owned());
    canon(a) == canon(b)
}

/// The current save, the library and every save found on the PC (`extra`:
/// a folder the user picked, looked at first and deeper).
pub fn scan(data_dir: &Path, base: &Path, extra: Option<&Path>, whole_pc: bool) -> Overview {
    scan_with(data_dir, base, extra, whole_pc, &mut |_| {})
}

/// [`scan`], each save given to `found` as soon as it is found (the library and the old
/// backups first, then the picked folder, then the PC), so the launcher lists them while
/// the drives are still being looked through.
pub fn scan_with(
    data_dir: &Path,
    base: &Path,
    extra: Option<&Path>,
    whole_pc: bool,
    found: &mut dyn FnMut(&Source),
) -> Overview {
    let current_dir = current_saves(data_dir);
    let library = base.join(LIBRARY);
    let mut sources: Vec<Source> = Vec::new();
    let mut seen: Vec<PathBuf> = vec![current_dir.clone()];
    let mut add = |saves: PathBuf, label: String, kind: &'static str, sources: &mut Vec<Source>| {
        if seen.iter().any(|s| same(s, &saves)) {
            return;
        }
        seen.push(saves.clone());
        if let Some(source) = summary(&saves, label, kind) {
            found(&source);
            sources.push(source);
        }
    };

    for entry in fs::read_dir(&library).into_iter().flatten().flatten() {
        let saves = entry.path().join(TITLE).join("saves");
        add(saves, entry.file_name().to_string_lossy().into_owned(), "library", &mut sources);
    }
    for entry in fs::read_dir(data_dir.join(TITLE)).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with("saves-backup-") {
            add(entry.path(), name, "backup", &mut sources);
        }
    }

    let skip = [library.clone(), data_dir.to_owned()];
    let mut on_pc = |saves: PathBuf| {
        let label = label_of(&saves);
        add(saves, label, "pc", &mut sources);
    };
    if let Some(extra) = extra {
        let mut budget = BUDGET;
        if extra.file_name().is_some_and(|n| n.eq_ignore_ascii_case("saves")) || extra.join(USER).is_dir() {
            on_pc(extra.to_owned());
        }
        walk(extra, 8, &mut budget, &skip, &mut on_pc);
    }
    if whole_pc {
        let mut budget = BUDGET;
        for (root, depth) in [("LOCALAPPDATA", 5), ("APPDATA", 4)] {
            if let Some(dir) = std::env::var_os(root) {
                walk(Path::new(&dir), depth, &mut budget, &skip, &mut on_pc);
            }
        }
        for drive in drives() {
            walk(&drive, 7, &mut budget, &skip, &mut on_pc);
        }
    }

    sources.sort_by(|a, b| b.newest.cmp(&a.newest));
    // The newest with story saves, else the newest at all.
    let elsewhere = || sources.iter().filter(|s| s.kind == "pc");
    let last_found = elsewhere().find(|s| s.slots > 0).or_else(|| elsewhere().next()).map(|s| s.saves.clone());
    Overview {
        current: summary(&current_dir, "Sherex".into(), "current"),
        current_dir,
        library,
        last_found,
        sources,
    }
}

fn safe_name(label: &str) -> String {
    let mut out: String = label
        .chars()
        .map(|c| if c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | ' ') { c } else { '_' })
        .collect();
    out = out.trim().trim_end_matches('.').to_owned();
    out.truncate(60);
    if out.is_empty() { "save".into() } else { out }
}

/// Copies the saves in `saves` into the library, unless the very same saves
/// are already there. The new entry's folder, if one was made.
fn store(base: &Path, saves: &Path, label: &str) -> Result<Option<PathBuf>> {
    let found = containers(saves);
    if found.is_empty() {
        return Ok(None);
    }
    let print = fingerprint(&found);
    let library = base.join(LIBRARY);
    for entry in fs::read_dir(&library).into_iter().flatten().flatten() {
        if fs::read_to_string(entry.path().join("fingerprint.txt")).is_ok_and(|f| f.trim() == print) {
            return Ok(None);
        }
    }
    let stamp = crate::logshare::local_stamp();
    let mut entry = library.join(format!("{stamp} {}", safe_name(label)));
    for n in 2.. {
        if !entry.exists() {
            break;
        }
        entry = library.join(format!("{stamp} {} ({n})", safe_name(label)));
    }
    write(&found, &entry.join(TITLE).join("saves"))?;
    fs::write(entry.join("fingerprint.txt"), &print)?;
    fs::write(entry.join("origem.txt"), format!("{}\r\n", saves.display()))?;
    Ok(Some(entry))
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Collected {
    pub added: usize,
    pub known: usize,
}

/// Every save found on the PC (and the old backups) into the library.
pub fn collect(data_dir: &Path, base: &Path, extra: Option<&Path>, whole_pc: bool) -> Result<Collected> {
    let overview = scan(data_dir, base, extra, whole_pc);
    let mut collected = Collected { added: 0, known: 0 };
    for source in overview.sources.iter().filter(|s| s.kind != "library") {
        match store(base, &source.saves, &source.label)? {
            Some(_) => collected.added += 1,
            None => collected.known += 1,
        }
    }
    if let Some(current) = &overview.current {
        store(base, &current.saves, "Sherex (atual)")?;
    }
    Ok(collected)
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Used {
    pub containers: usize,
    pub slots: usize,
    /// Where the save it replaced was kept, when it was not there already.
    pub backup: Option<PathBuf>,
}

/// Puts the saves in `source` (a `saves` folder) in place of the current
/// ones, which go to the library first.
pub fn use_save(source: &Path, data_dir: &Path, base: &Path) -> Result<Used> {
    let current = current_saves(data_dir);
    if same(source, &current) {
        bail!("This is already the save in use.");
    }
    let found = containers(source);
    if found.is_empty() {
        bail!("No game saves in {}", source.display());
    }
    let backup = store(base, &current, "antes da troca").context("Keeping the current save in the library")?;

    let title = data_dir.join(TITLE);
    let staged = title.join("saves.new");
    let old = title.join("saves.old");
    for leftover in [&staged, &old] {
        if leftover.exists() {
            fs::remove_dir_all(leftover).with_context(|| format!("Removing {}", leftover.display()))?;
        }
    }
    if let Err(error) = write(&found, &staged) {
        let _ = fs::remove_dir_all(&staged);
        return Err(error);
    }
    if current.exists() {
        fs::rename(&current, &old).context("The current save is in use; close the game and try again")?;
    }
    if let Err(error) = fs::rename(&staged, &current) {
        let _ = fs::rename(&old, &current);
        return Err(error).context("Putting the save in place");
    }
    let _ = fs::remove_dir_all(&old);
    Ok(Used {
        containers: found.len(),
        slots: found.iter().filter(|c| c.name.starts_with("SARC")).count(),
        backup,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn version(dir: &Path, n: u64, name: &str, blobs: &[(&str, &[u8])]) {
        let v = dir.join(format!("v{n}"));
        fs::create_dir_all(&v).unwrap();
        for (i, (_, data)) in blobs.iter().enumerate() {
            fs::write(v.join(i.to_string()), data).unwrap();
        }
        let names: Vec<String> = blobs.iter().map(|(n, _)| (*n).to_owned()).collect();
        fs::write(v.join(MANIFEST), manifest(name, "", &names)).unwrap();
    }

    /// `cargo test --release scan_this_pc -- --ignored --nocapture`
    #[test]
    #[ignore = "reads the whole PC"]
    fn scan_this_pc() {
        let local = PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap());
        let started = std::time::Instant::now();
        let overview = scan(&local.join("sherex-amd").join("data"), &std::env::temp_dir().join("sherex-scan"), None, true);
        println!("{:?}", started.elapsed());
        println!("{overview:#?}");
    }

    #[test]
    fn folder_names_match_the_ports() {
        assert_eq!(container_folder("Player"), "Player~333dc56ddffd8ea0");
        assert_eq!(container_folder("SARC0015"), "SARC0015~f3ad35e1a05a7da0");
        assert_eq!(container_folder("SettingsProfileSettings"), "SettingsProfileSettings~0b4e25fca06268d0");
    }

    #[test]
    fn odd_layouts_are_written_back_as_the_port_reads_them() {
        let temp = tempfile::tempdir().unwrap();
        let old = temp.path().join("old").join("data").join(TITLE).join("saves");
        // A wrongly named folder under another configuration, with a newer broken version.
        let odd = old.join(USER).join("default").join("SARC0001");
        version(&odd, 3, "SARC0001", &[("data", b"story"), ("meta", b"m")]);
        fs::create_dir_all(odd.join("v4")).unwrap();
        // The old one-file-per-blob layout.
        let flat = old.join(USER).join(SCID).join("Player");
        fs::create_dir_all(&flat).unwrap();
        fs::write(flat.join("profile"), b"p").unwrap();
        fs::write(flat.join(".display"), b"Player").unwrap();

        let data = temp.path().join("sherex");
        let base = temp.path().join("launcher");
        let overview = scan(&data, &base, Some(&temp.path().join("old")), false);
        assert_eq!(overview.sources.len(), 1);
        assert_eq!(overview.sources[0].slots, 1);
        assert_eq!(overview.sources[0].containers, 2);
        assert_eq!(overview.last_found.as_deref(), Some(old.as_path()));

        let used = use_save(&old, &data, &base).unwrap();
        assert_eq!((used.containers, used.slots), (2, 1));
        let root = current_saves(&data).join(USER).join(SCID);
        let story = root.join(container_folder("SARC0001")).join("v1");
        assert_eq!(fs::read(story.join("0")).unwrap(), b"story");
        assert_eq!(parse_manifest(&fs::read(story.join(MANIFEST)).unwrap()).unwrap(), ["SARC0001", "", "data", "meta"]);
        assert!(root.join(container_folder("Player")).join("v1").join("0").is_file());
    }

    #[test]
    fn replacing_keeps_the_current_save_in_the_library_once() {
        let temp = tempfile::tempdir().unwrap();
        let data = temp.path().join("sherex");
        let base = temp.path().join("launcher");
        let mine = current_saves(&data).join(USER).join(SCID).join(container_folder("SARC0015"));
        version(&mine, 7, "SARC0015", &[("data", b"mine")]);
        let other = temp.path().join("other").join(TITLE).join("saves");
        version(&other.join(USER).join(SCID).join(container_folder("SARC0000")), 1, "SARC0000", &[("data", b"theirs")]);

        let used = use_save(&other, &data, &base).unwrap();
        let backup = used.backup.expect("the current save was kept");
        assert!(backup.join("fingerprint.txt").is_file());
        assert_eq!(containers(&backup.join(TITLE).join("saves"))[0].name, "SARC0015");
        assert_eq!(containers(&current_saves(&data))[0].name, "SARC0000");

        // Going back and forth stores nothing twice.
        use_save(&backup.join(TITLE).join("saves"), &data, &base).unwrap();
        let again = use_save(&other, &data, &base).unwrap();
        assert!(again.backup.is_none());
        let collected = collect(&data, &base, Some(&temp.path().join("other")), false).unwrap();
        assert_eq!(collected.added, 0);
    }
}
