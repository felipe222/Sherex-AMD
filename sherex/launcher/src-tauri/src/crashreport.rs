//! Sherex AMD: a crash report for each session that ends on an error, in the console and on disk.
//!
//! When Play or a shader preparation stops on an error, the launcher writes
//! `logs/crashes/<session>-crash.txt`, named after the session's own log (`logshare`): what
//! happened and what it most likely means, what to try, the PC, how the game ran (card, settings,
//! ray tracing, memory, the last frame rate), each error the session printed once with how many
//! times it came, the end of the game's own `crashes.log`, and the session's last lines. Beside
//! it, `<session>-crash.zip` holds the report and the whole session log, to send to the Sherex
//! developer. The console shows the report's top and where both files are, and a launcher opened
//! after a session that crashed shows it again (`last`). The Windows user and computer names are
//! taken out of both files; the latest `KEEP` reports stay.

use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

use serde::Serialize;

use crate::logshare;

const DIR: &str = "crashes";
const KEEP: usize = 20;
/// The session's last lines in the report.
const LAST_LINES: usize = 200;
/// Distinct errors and warnings the report lists.
const MAX_ERRORS: usize = 40;
const MAX_WARNINGS: usize = 20;
/// The report's top, which the console shows, starts and ends with these.
const BEGIN: &str = "══════════════ RELATÓRIO DE CRASH ══════════════";
const END: &str = "════════════════════════════════════════════════";

/// Lines that tell how the game ran: the first of each goes in the report.
const SETUP: &[&str] = &[
    "vodka build build=",
    "host GPU: ",
    "[stdout] console ",
    "[stdout] settings ",
    "first settings apply",
    "[stdout] resolution ",
    "display mode: ",
    "swap chain: ",
    "card memory: ",
    "host ray tracing: on",
    "host ray tracing: LARP_RT",
    "overlap limit",
    "FSR frame generation: on",
    "frame generation by FSR at the start",
    "are held back",
];

/// A session that ended on an error, as the launcher saw it end.
pub struct Crash<'a> {
    /// What ran, as the PC summary names it (`Kind::label`).
    pub what: &'a str,
    /// Whether it was the game (else a shader preparation).
    pub game: bool,
    /// The launcher's diagnosis, as the console and the banner show it.
    pub message: &'a str,
    /// vodka.exe's exit code, when it ended with one.
    pub code: Option<i32>,
    /// How long it ran.
    pub ran: Duration,
    /// The end of the game's own `crashes.log` when it was written during the session, else empty.
    pub crash_tail: &'a str,
}

/// The latest report, for the console of a launcher just opened.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Last {
    /// When its session started (`11/12/2026 12:43:54`).
    pub when: String,
    /// Whether that session was the last one (nothing ran after it).
    pub fresh: bool,
    /// The lines the console showed at its end.
    pub lines: Vec<String>,
}

/// Where the reports are.
pub fn folder(base: &Path) -> PathBuf {
    base.join("logs").join(DIR)
}

/// Writes the report of `crash`, and its zip with the session's log at `session`: the lines the
/// console shows for it, or `None` when the report could not be written.
pub fn write(base: &Path, session: Option<&Path>, crash: &Crash) -> Option<Vec<String>> {
    let dir = folder(base);
    fs::create_dir_all(&dir).ok()?;
    prune(&dir);
    let stem = session
        .and_then(Path::file_stem)
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_else(|| format!("{}-sessao", logshare::local_stamp()));
    let log = session
        .and_then(|path| fs::read(path).ok())
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .unwrap_or_default();
    let findings = Findings::read(&log);
    let summary = summary(crash, &findings);
    let pc = logshare::summary(base, &logshare::Ended { what: crash.what, outcome: crash.message, failed: true });
    let text = logshare::anonymize(&report(crash, &findings, &summary, &pc, &stem, &log));
    let text_path = dir.join(format!("{stem}-crash.txt"));
    fs::write(&text_path, &text).ok()?;
    let zip_path = dir.join(format!("{stem}-crash.zip"));
    let zipped = !log.is_empty()
        && logshare::package(&logshare::anonymize(&log), "relatorio-crash.txt", &text)
            .is_ok_and(|bytes| fs::write(&zip_path, bytes).is_ok());
    Some(console(&summary, &text_path, zipped.then_some(zip_path.as_path())))
}

/// The latest report: what its session's console showed, and whether nothing ran after it.
pub fn last(base: &Path) -> Option<Last> {
    let text_path = newest(&folder(base), "-crash.txt")?;
    let stem = text_path.file_name()?.to_str()?.strip_suffix("-crash.txt")?.to_owned();
    let fresh = newest(&base.join("logs").join("sessoes"), ".log")
        .is_some_and(|session| session.file_stem().is_some_and(|name| name.to_string_lossy() == stem));
    let text = fs::read_to_string(&text_path).ok()?;
    let summary: Vec<String> =
        text.lines().skip_while(|line| *line != BEGIN).skip(1).take_while(|line| *line != END).map(str::to_owned).collect();
    if summary.is_empty() {
        return None;
    }
    let zip = text_path.with_file_name(format!("{stem}-crash.zip"));
    Some(Last {
        when: when(&stem).unwrap_or_default(),
        fresh,
        lines: console(&summary, &text_path, zip.is_file().then_some(zip.as_path())),
    })
}

/// The latest report's zip (its text when it has none), to pick out in Explorer.
pub fn latest_file(base: &Path) -> Option<PathBuf> {
    let text = newest(&folder(base), "-crash.txt")?;
    let zip = text.with_file_name(text.file_name()?.to_str()?.replace("-crash.txt", "-crash.zip"));
    Some(if zip.is_file() { zip } else { text })
}

/// The file in `dir` with the greatest name ending in `suffix` (names start with their date).
fn newest(dir: &Path, suffix: &str) -> Option<PathBuf> {
    fs::read_dir(dir)
        .ok()?
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| path.file_name().and_then(|name| name.to_str()).is_some_and(|name| name.ends_with(suffix)))
        .max()
}

/// Keeps the latest `KEEP - 1` reports, room for the one being written.
fn prune(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    let mut stems: Vec<String> = entries
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .filter_map(|name| name.strip_suffix("-crash.txt").map(str::to_owned))
        .collect();
    stems.sort();
    let extra = stems.len().saturating_sub(KEEP - 1);
    for stem in &stems[..extra] {
        for end in ["-crash.txt", "-crash.zip"] {
            let _ = fs::remove_file(dir.join(format!("{stem}{end}")));
        }
    }
}

/// The console's lines for a report: its top, and where its files are.
fn console(summary: &[String], text: &Path, zip: Option<&Path>) -> Vec<String> {
    let mut lines = Vec::with_capacity(summary.len() + 4);
    lines.push(BEGIN.to_owned());
    lines.extend_from_slice(summary);
    lines.push(format!("Relatório completo: {}", text.display()));
    if let Some(zip) = zip {
        lines.push(format!("Para enviar ao desenvolvedor (com o log inteiro): {}", zip.display()));
    }
    lines.push(END.to_owned());
    lines
}

/// A session log line: tracing's time of day (UTC), when it has one, and the rest.
struct Line<'a> {
    time: Option<&'a str>,
    body: &'a str,
}

#[derive(PartialEq)]
enum Level {
    Error,
    Warn,
    Other,
}

impl<'a> Line<'a> {
    /// `[stderr] 2026-12-11T15:45:17.720948Z ERROR …` as `15:45:17` and `ERROR …`.
    fn parse(raw: &'a str) -> Line<'a> {
        let text = raw.strip_prefix("[stderr] ").or_else(|| raw.strip_prefix("[stdout] ")).unwrap_or(raw);
        let b = text.as_bytes();
        if b.len() > 20
            && b[..19].is_ascii()
            && b[4] == b'-'
            && b[7] == b'-'
            && b[10] == b'T'
            && b[13] == b':'
            && b[16] == b':'
            && let Some(end) = text.find("Z ").filter(|&end| end < 40)
        {
            return Line { time: Some(&text[11..19]), body: text[end + 2..].trim_start() };
        }
        Line { time: None, body: text }
    }

    fn show(&self) -> String {
        match self.time {
            Some(time) => format!("{time} {}", self.body),
            None => self.body.to_owned(),
        }
    }

    fn level(&self) -> Level {
        if self.time.is_none() {
            Level::Other
        } else if self.body.starts_with("ERROR ") {
            Level::Error
        } else if self.body.starts_with("WARN ") {
            Level::Warn
        } else {
            Level::Other
        }
    }
}

/// What a session's log says about how the game ran and how it ended.
#[derive(Default)]
struct Findings {
    /// Lines that tell how the game ran (`SETUP`), each once.
    setup: Vec<String>,
    /// The card, as the game said it (`AMD Radeon RX 6600 vendor=… vram_mb=8146`).
    card: Option<String>,
    /// How the game traced rays (`on, …` or `LARP_RT=…`).
    ray_tracing: Option<String>,
    /// The last frame rate line and the last memory line.
    last_fps: Option<String>,
    last_memory: Option<String>,
    /// The game's own fatal line: a host GPU failure, an unhandled exception, a panic.
    fatal: Option<String>,
    /// Why Windows took the card from the game (`device removed: … (0x887A0006)`).
    removal: Option<u32>,
    /// Errors and warnings, each once with how many times it came, as they first came.
    errors: Vec<(String, usize)>,
    warnings: Vec<(String, usize)>,
    /// Every error line.
    error_lines: usize,
}

impl Findings {
    fn read(log: &str) -> Findings {
        let mut found = Findings::default();
        let mut setup_seen = [false; SETUP.len()];
        let mut error_at = HashMap::new();
        let mut warning_at = HashMap::new();
        for raw in log.lines() {
            let line = Line::parse(raw);
            for (seen, marker) in setup_seen.iter_mut().zip(SETUP) {
                if !*seen && raw.contains(marker) {
                    *seen = true;
                    found.setup.push(cut(&line.show(), 600));
                }
            }
            if found.card.is_none()
                && let Some(at) = line.body.find("host GPU: ")
            {
                found.card = Some(line.body[at + 10..].trim().to_owned());
            }
            if found.ray_tracing.is_none()
                && let Some(at) = line.body.find("host ray tracing: ")
                && ["on", "LARP_RT"].iter().any(|mode| line.body[at + 18..].starts_with(mode))
            {
                found.ray_tracing = Some(line.body[at + 18..].trim().to_owned());
            }
            if raw.contains(" fps, ") && raw.contains(" ms/frame") {
                found.last_fps = Some(line.show());
            }
            if raw.contains("the layer's memory on the host device") {
                found.last_memory = Some(line.show());
            }
            if found.removal.is_none() {
                found.removal = removal_reason(raw);
            }
            if found.fatal.is_none() && fatal(line.body) {
                found.fatal = Some(line.body.trim_start_matches("larp: ").to_owned());
            }
            match line.level() {
                Level::Error => {
                    found.error_lines += 1;
                    tally(&mut found.errors, &mut error_at, &line, MAX_ERRORS);
                }
                Level::Warn => tally(&mut found.warnings, &mut warning_at, &line, MAX_WARNINGS),
                Level::Other => {}
            }
        }
        found
    }
}

/// The game's own fatal lines (`larp_loader::log_crash`, its exception handler, a Rust panic).
fn fatal(body: &str) -> bool {
    ["larp: host GPU failure", "larp: unhandled exception", "larp: panic"].iter().any(|start| body.starts_with(start))
        || body.contains(" panicked at ")
}

/// The HRESULT in `… device removed: <Windows' words> (0x887A0006) …`.
fn removal_reason(line: &str) -> Option<u32> {
    let after = &line[line.find("device removed: ")? + 16..];
    let at = after.find("(0x")? + 3;
    let hex: String = after[at..].chars().take_while(char::is_ascii_hexdigit).collect();
    u32::from_str_radix(&hex, 16).ok().filter(|&code| code != 0)
}

/// Counts `line` under the error it is (`error_key`), listing it when it is new and `max` allows.
fn tally(list: &mut Vec<(String, usize)>, at: &mut HashMap<String, usize>, line: &Line, max: usize) {
    let key = error_key(line.body);
    if let Some(&index) = at.get(&key) {
        list[index].1 += 1;
    } else if list.len() < max {
        at.insert(key, list.len());
        list.push((cut(&line.show(), 600), 1));
    }
}

/// What tells one error from another: its start, numbers taken out (the lines one failure prints
/// differ in their numbers and in the lists at their ends).
fn error_key(body: &str) -> String {
    let mut key = String::with_capacity(100);
    let mut digits = false;
    for c in body.chars().take(96) {
        if c.is_ascii_digit() {
            if !digits {
                key.push('#');
            }
            digits = true;
        } else {
            key.push(c);
            digits = false;
        }
    }
    key
}

/// `text`, cut to `chars` characters.
fn cut(text: &str, chars: usize) -> String {
    match text.char_indices().nth(chars) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text.to_owned(),
    }
}

/// `20261211-124354…` (a session's name) as `11/12/2026 12:43:54`.
fn when(stem: &str) -> Option<String> {
    let b = stem.as_bytes();
    if b.len() < 15 || b[8] != b'-' || !b[..8].iter().chain(&b[9..15]).all(u8::is_ascii_digit) {
        return None;
    }
    Some(format!(
        "{}/{}/{} {}:{}:{}",
        &stem[6..8],
        &stem[4..6],
        &stem[..4],
        &stem[9..11],
        &stem[11..13],
        &stem[13..15]
    ))
}

fn duration(ran: Duration) -> String {
    let s = ran.as_secs();
    if s < 60 {
        format!("{s} s")
    } else if s < 3600 {
        format!("{} min {:02} s", s / 60, s % 60)
    } else {
        format!("{} h {:02} min", s / 3600, s % 3600 / 60)
    }
}

/// An exit code or a removal reason: its name and what it means.
fn meaning(code: u32) -> Option<(&'static str, &'static str)> {
    Some(match code {
        0x887A_0005 => ("DXGI_ERROR_DEVICE_REMOVED", "o Windows tirou a placa de vídeo do jogo e reiniciou o driver"),
        0x887A_0006 => (
            "DXGI_ERROR_DEVICE_HUNG",
            "a GPU travou: um trabalho dela passou do tempo que o Windows espera (TDR) e o driver foi reiniciado",
        ),
        0x887A_0007 => ("DXGI_ERROR_DEVICE_RESET", "a placa de vídeo foi reiniciada"),
        0x887A_0020 => ("DXGI_ERROR_DRIVER_INTERNAL_ERROR", "erro interno do driver de vídeo"),
        0x8007_000E => ("E_OUTOFMEMORY", "faltou memória"),
        0xC000_0005 => ("EXCEPTION_ACCESS_VIOLATION", "acesso inválido à memória"),
        0xC000_0409 => ("STATUS_STACK_BUFFER_OVERRUN", "parada forçada (falta de VRAM ou de memória virtual, ou erro interno)"),
        0xC000_00FD => ("STATUS_STACK_OVERFLOW", "estouro de pilha"),
        0xC000_0374 => ("STATUS_HEAP_CORRUPTION", "memória corrompida"),
        0x8000_0003 => ("STATUS_BREAKPOINT", "o jogo parou numa verificação interna"),
        0xE06D_7363 => ("exceção C++", "um erro do jogo ou de um componente gráfico que ninguém tratou"),
        0xC000_013A => ("STATUS_CONTROL_C_EXIT", "fechado pelo Windows"),
        101 => ("panic", "erro interno do Sherex"),
        _ => return None,
    })
}

fn describe(code: u32) -> String {
    let hex = if code < 0x1_0000 { code.to_string() } else { format!("0x{code:08X}") };
    match meaning(code) {
        Some((name, means)) => format!("{means} ({name}, {hex})"),
        None => hex,
    }
}

/// `AMD Radeon RX 6600 (8146 MB)` from what the game said of its card.
fn card_label(card: &str) -> String {
    let name = card.split(" vendor=").next().unwrap_or(card).trim();
    match vram_mb(card) {
        Some(mb) => format!("{name} ({mb} MB)"),
        None => name.to_owned(),
    }
}

fn number_after(text: &str, marker: &str) -> Option<u64> {
    let at = text.find(marker)? + marker.len();
    text[at..].split(|c: char| !c.is_ascii_digit()).next()?.parse().ok()
}

fn vram_mb(card: &str) -> Option<u64> {
    number_after(card, "vram_mb=")
}

/// `19.9 fps, 50.3 ms/frame` from a frame rate line of the layer's.
fn fps(line: &str) -> Option<String> {
    let end = line.find(" ms/frame")? + 9;
    let start = line[..end].rfind(": ")? + 2;
    Some(line[start..end].to_owned())
}

/// The card's memory in use and Windows' budget for it, from a memory line of the layer's.
fn vram(line: &str) -> Option<String> {
    let layer = number_after(line, "on the card ");
    let used = number_after(line, "memory in use ");
    let budget = number_after(line, " of a budget of ");
    match (used, budget, layer) {
        (Some(used), Some(budget), Some(layer)) => {
            Some(format!("{used} MB em uso, de {budget} MB que o Windows dá ao jogo (o Sherex: {layer} MB)"))
        }
        (Some(used), Some(budget), None) => Some(format!("{used} MB em uso, de {budget} MB que o Windows dá ao jogo")),
        (_, _, Some(layer)) => Some(format!("o Sherex: {layer} MB")),
        _ => None,
    }
}

/// The first line of the last entry in the end of `crashes.log`.
fn crash_entry(tail: &str) -> Option<&str> {
    let lines: Vec<&str> = tail.lines().collect();
    let at = lines.iter().rposition(|line| line.starts_with("unix time "))?;
    lines[at + 1..].iter().copied().find(|line| !line.trim().is_empty())
}

/// What to try, for what ended the session (Sherex AMD: AMD cards first).
fn advice(crash: &Crash, found: &Findings) -> Vec<&'static str> {
    let mut tips = Vec::new();
    if found.card.as_deref().and_then(vram_mb).is_some_and(|mb| mb < 2048) {
        tips.push(
            "O jogo rodou numa placa com pouca memória própria (o vídeo integrado?): em Configurações > Sistema > Tela > \
             Elementos gráficos, ponha o vodka.exe em \"Alto desempenho\".",
        );
    }
    let code = crash.code.map(|code| code as u32);
    let said = format!("{}\n{}", crash.message, crash.crash_tail).to_ascii_lowercase();
    if said.contains("os error 1455") || said.contains("paging file is too small") {
        tips.extend([
            "Deixe o arquivo de paginação do Windows \"Gerenciado pelo sistema\" (PC Setup), com 20 GB ou mais livres no \
             disco do Windows, e reinicie o PC.",
            "Feche navegadores e programas pesados antes de jogar.",
        ]);
    } else if found.removal.is_some() || matches!(code, Some(0x887A_0005..=0x887A_0007 | 0x887A_0020)) {
        tips.extend([
            "Volte o ajuste do AMD Adrenalin (undervolt, overclock, limite de energia) para o padrão: no limite, a placa \
             trava primeiro neste jogo.",
            "Atualize o driver AMD Adrenalin e reinicie o PC.",
            "Desligue a gravação do Adrenalin (Instant Replay) e os overlays (Discord, Steam, RivaTuner).",
            "Em placas de 8 GB: perfil Series S, texturas um nível abaixo e o navegador fechado.",
            "Se acontecer sempre no mesmo ponto, envie o .zip deste relatório ao desenvolvedor.",
        ]);
    } else if code == Some(101) || found.fatal.as_deref().is_some_and(|fatal| fatal.contains("panic")) {
        tips.push("Foi um erro interno do Sherex: envie o .zip deste relatório ao desenvolvedor.");
    } else {
        match code {
            Some(0xC000_0409) => tips.extend([
                "Confira se o vodka.exe usa a placa AMD (Elementos gráficos do Windows > \"Alto desempenho\"), não o vídeo \
                 integrado.",
                "Deixe o arquivo de paginação \"Gerenciado pelo sistema\"; em placas de 8 GB, use o perfil Series S.",
            ]),
            Some(0xC000_0005) => tips.extend([
                "Atualize o driver AMD Adrenalin e deixe o arquivo de paginação \"Gerenciado pelo sistema\".",
                "Se acontecer sempre no mesmo ponto, confira os arquivos do jogo e envie o .zip deste relatório.",
            ]),
            _ => tips.push("Envie o .zip deste relatório ao desenvolvedor."),
        }
    }
    tips
}

/// The report's top, which the console shows: what ended, why, how the game ran, what to try.
fn summary(crash: &Crash, found: &Findings) -> Vec<String> {
    let mut lines = vec![format!(
        "{} parou com erro depois de {}.",
        if crash.game { "O jogo" } else { "A preparação dos shaders" },
        duration(crash.ran)
    )];
    if let Some(reason) = found.removal {
        lines.push(format!("Causa: {}", describe(reason)));
    }
    match crash.code.map(|code| code as u32) {
        // A host GPU failure always ends the game with DEVICE_REMOVED: the cause above says more.
        Some(0x887A_0005) if found.removal.is_some() => {}
        Some(code) => lines.push(format!("Saída do vodka.exe: {}", describe(code))),
        None => {}
    }
    if let Some(card) = &found.card {
        lines.push(format!("Placa usada pelo jogo: {}", card_label(card)));
    }
    if let Some(mode) = &found.ray_tracing {
        lines.push(format!("Ray tracing: {}", cut(mode, 120)));
    }
    if let Some(rate) = found.last_fps.as_deref().and_then(fps) {
        lines.push(format!("Último FPS: {rate}"));
    }
    if let Some(memory) = found.last_memory.as_deref().and_then(vram) {
        lines.push(format!("VRAM: {memory}"));
    }
    if let Some(fatal) = &found.fatal {
        lines.push(format!("Erro do jogo: {}", cut(fatal, 320)));
    }
    if let Some((first, _)) = found.errors.first() {
        lines.push(format!(
            "Erros no log: {} linha(s), {} diferente(s). O primeiro: {}",
            found.error_lines,
            found.errors.len(),
            cut(first, 240)
        ));
    }
    if let Some(entry) = crash_entry(crash.crash_tail) {
        let entry = entry.trim_start_matches("larp: ");
        let same = found.fatal.as_deref().is_some_and(|fatal| cut(fatal, 60) == cut(entry, 60));
        if !same {
            lines.push(format!("crashes.log: {}", cut(entry, 240)));
        }
    }
    lines.push("O que tentar:".to_owned());
    lines.extend(advice(crash, found).into_iter().map(|tip| format!("  • {tip}")));
    lines
}

fn section<I, S>(out: &mut String, title: &str, lines: I)
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    out.push('\n');
    out.push_str(title);
    out.push('\n');
    let mut any = false;
    for line in lines {
        any = true;
        out.push_str("  ");
        out.push_str(line.as_ref());
        out.push('\n');
    }
    if !any {
        out.push_str("  (nada)\n");
    }
}

/// The whole report (before the Windows user's names are taken out).
fn report(crash: &Crash, found: &Findings, summary: &[String], pc: &str, stem: &str, log: &str) -> String {
    let mut out = format!(
        "Sherex AMD — relatório de crash\nSessão: {stem}.log, começou em {}\nDiagnóstico do launcher: {}\n\n{BEGIN}\n",
        when(stem).unwrap_or_else(|| "?".to_owned()),
        crash.message
    );
    for line in summary {
        out.push_str(line);
        out.push('\n');
    }
    out.push_str(END);
    out.push('\n');
    section(&mut out, "PC", pc.lines());
    let mut setup = found.setup.clone();
    if let Some(memory) = &found.last_memory {
        setup.push(format!("última memória: {}", cut(memory, 600)));
    }
    if let Some(rate) = &found.last_fps {
        setup.push(format!("último FPS: {}", cut(rate, 300)));
    }
    section(&mut out, "COMO O JOGO RODAVA (horas em UTC, como no log)", &setup);
    section(&mut out, "ERRO FATAL DO JOGO", found.fatal.iter().map(|fatal| cut(fatal, 4000)));
    section(
        &mut out,
        &format!("ERROS ({} linha(s); cada um uma vez, com quantas vezes veio)", found.error_lines),
        found.errors.iter().map(|(text, times)| format!("[×{times}] {text}")),
    );
    section(
        &mut out,
        "AVISOS (cada um uma vez)",
        found.warnings.iter().map(|(text, times)| format!("[×{times}] {text}")),
    );
    section(&mut out, "CRASHES.LOG DO JOGO (o fim, quando escrito nesta sessão)", crash.crash_tail.lines());
    let last: Vec<&str> = log.lines().rev().take(LAST_LINES).collect();
    section(
        &mut out,
        &format!("ÚLTIMAS {} LINHAS DA SESSÃO", last.len()),
        last.iter().rev().map(|line| cut(line, 4000)),
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A session that hung the card, as the 1.15.28 tests' logs have it.
    const HUNG: &str = "\
[launcher] Play • D:\\Sherex\\vodka.exe
[stderr] 2026-12-11T15:47:46.632197Z  INFO vodka: vodka build build=\"VODKA-BUILD-ID:sherex-amd-0.5.5-0b3d80d;\"
[stdout] console        Xbox Series S
[stderr] 2026-12-11T15:47:48.170056Z  INFO larp_gpu::host: host GPU: AMD Radeon RX 6600 vendor=0x1002 device=0x73ff vram_mb=8146
[stderr] 2026-12-11T15:47:49.147942Z  WARN larp_hle::modules::kernel: host DLL: outside the host policy, refused dll=\"rpcrt4.dll\"
[stderr] 2026-12-11T15:48:01.116173Z  INFO larp_gpu::rt: host ray tracing: the device's ray-tracing tier tier=1.1
[stderr] 2026-12-11T15:48:01.587522Z  INFO larp_gpu::rt: host ray tracing: on, the triangles' positions are copied into a pool mb=512
[stderr] 2026-12-11T15:49:53.725234Z  INFO larp_gpu::rt: host ray tracing: the first frames that trace after a stretch without are held back (LARP_RT_HOLD_FRAMES) frames=300
[stderr] 2026-12-11T15:49:58.614688Z  INFO larp_gpu::host: 4.7 fps, 214.8 ms/frame (3.1 ms preparing), 1435 draws/frame
[stderr] 2026-12-11T15:50:01.213298Z  INFO larp_gpu::hostmem: the layer's memory on the host device, MB: on the card 5544: alias pool, shared 1140; memory in use 6887 of a budget of 6692, the PC's shared with the card in use 1669 of 15562
[stderr] 2026-12-11T15:50:02.844083Z  INFO larp_gpu::host: 19.9 fps, 50.3 ms/frame (9.0 ms preparing), 10540 draws/frame
[stderr] 2026-12-11T15:50:03.720599Z ERROR larp_gpu::host: in the line at the removal, submission 17094 (graphics queue, fence 17628), list 14 (15 of 33 as they run): pipelines []
[stderr] 2026-12-11T15:50:03.720605Z ERROR larp_gpu::host: in the line at the removal, submission 17094 (graphics queue, fence 17628), list 15 (16 of 33 as they run): pipelines [\"[compute 570f1473f4641b30]\"]
[stderr] 2026-12-11T15:50:03.720948Z ERROR larp_gpu::host: host GPU device removed after 1 submissions sent ahead of 33 lists; no breadcrumbs (A interface não tem suporte. (0x887A0004)); device removed: O GPU não responderá a mais comandos. (0x887A0006); no debug layer messages
[stderr] larp: host GPU failure: host GPU device removed after 1 submissions sent ahead of 33 lists; no breadcrumbs (A interface não tem suporte. (0x887A0004)); device removed: O GPU não responderá a mais comandos. (0x887A0006); no debug layer messages
";

    fn hung(tail: &str) -> Crash<'_> {
        Crash {
            what: "Play",
            game: true,
            message: "GPU Driver Reset / Device Removed (0x887A0005): …",
            code: Some(0x887A_0005_u32 as i32),
            ran: Duration::from_secs(137),
            crash_tail: tail,
        }
    }

    #[test]
    fn a_hung_card_is_read_from_the_log() {
        let found = Findings::read(HUNG);
        assert_eq!(found.removal, Some(0x887A_0006));
        assert!(found.fatal.as_deref().is_some_and(|f| f.starts_with("host GPU failure: host GPU device removed")));
        assert_eq!(found.card.as_deref().map(card_label).as_deref(), Some("AMD Radeon RX 6600 (8146 MB)"));
        assert_eq!(found.ray_tracing.as_deref(), Some("on, the triangles' positions are copied into a pool mb=512"));
        assert_eq!(found.last_fps.as_deref().and_then(fps).as_deref(), Some("19.9 fps, 50.3 ms/frame"));
        assert!(found.last_memory.as_deref().and_then(vram).is_some_and(|v| v.starts_with("6887 MB em uso, de 6692 MB")));
        // The lines of one removal, which differ in their numbers, are one error.
        assert_eq!(found.error_lines, 3);
        assert_eq!(found.errors.len(), 2);
        assert_eq!(found.errors[0].1, 2);
        assert!(found.errors[0].0.starts_with("15:50:03 ERROR larp_gpu::host: in the line at the removal"));
        assert_eq!(found.warnings.len(), 1);
        assert!(found.setup.iter().any(|line| line.contains("are held back")));
    }

    #[test]
    fn the_summary_names_the_cause_and_what_to_try() {
        let found = Findings::read(HUNG);
        let lines = summary(&hung(""), &found);
        let text = lines.join("\n");
        assert!(lines[0].starts_with("O jogo parou com erro depois de 2 min 17 s"), "{text}");
        assert!(text.contains("DXGI_ERROR_DEVICE_HUNG, 0x887A0006"), "{text}");
        // vodka.exe's DEVICE_REMOVED says less than the cause.
        assert!(!text.contains("Saída do vodka.exe"), "{text}");
        assert!(text.contains("Adrenalin"), "{text}");
        assert!(!text.contains("vídeo integrado"), "{text}");
    }

    #[test]
    fn a_crash_without_a_removal_shows_its_exit_code() {
        let crash = Crash { code: Some(0xC000_0005_u32 as i32), ..hung("") };
        let text = summary(&crash, &Findings::default()).join("\n");
        assert!(text.contains("Saída do vodka.exe: acesso inválido à memória (EXCEPTION_ACCESS_VIOLATION, 0xC0000005)"), "{text}");
    }

    #[test]
    fn the_integrated_card_is_named() {
        let log = "[stderr] 2026-12-11T15:47:48.170056Z  INFO larp_gpu::host: host GPU: AMD Radeon(TM) Graphics vendor=0x1002 device=0x1638 vram_mb=512\n";
        let text = summary(&hung(""), &Findings::read(log)).join("\n");
        assert!(text.contains("vídeo integrado"), "{text}");
    }

    #[test]
    fn the_crash_log_entry_is_shown_once() {
        let tail = "unix time 1797003917, process 10740\nlarp: host GPU failure: host GPU device removed after 1 submissions sent ahead of 33 lists; no breadcrumbs\n";
        let text = summary(&hung(tail), &Findings::read(HUNG)).join("\n");
        assert!(!text.contains("crashes.log:"), "{text}");
        let other = "unix time 1, process 2\nlarp: unhandled exception 0xc0000005 at title+0x1234\n";
        let text = summary(&hung(other), &Findings::read(HUNG)).join("\n");
        assert!(text.contains("crashes.log: unhandled exception 0xc0000005"), "{text}");
    }

    #[test]
    fn a_report_is_written_and_shown_again() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path();
        let sessions = base.join("logs").join("sessoes");
        fs::create_dir_all(&sessions).unwrap();
        let session = sessions.join("20261211-124354-jogo.log");
        fs::write(&session, HUNG).unwrap();

        let lines = write(base, Some(&session), &hung("")).unwrap();
        assert_eq!(lines.first().map(String::as_str), Some(BEGIN));
        assert_eq!(lines.last().map(String::as_str), Some(END));
        let text_path = folder(base).join("20261211-124354-jogo-crash.txt");
        let zip_path = folder(base).join("20261211-124354-jogo-crash.zip");
        assert!(lines.iter().any(|line| line.ends_with(&text_path.display().to_string())));
        assert!(lines.iter().any(|line| line.ends_with(&zip_path.display().to_string())));
        let text = fs::read_to_string(&text_path).unwrap();
        assert!(text.contains(&format!("ÚLTIMAS {} LINHAS DA SESSÃO", HUNG.lines().count())), "{text}");
        assert!(text.contains("[×2] 15:50:03 ERROR larp_gpu::host: in the line at the removal"), "{text}");
        assert!(fs::metadata(&zip_path).unwrap().len() > 100);
        assert_eq!(latest_file(base), Some(zip_path));

        let last = last(base).unwrap();
        assert!(last.fresh);
        assert_eq!(last.when, "11/12/2026 12:43:54");
        assert_eq!(last.lines, lines);

        // A session after it: the report is no longer the last session's.
        fs::write(sessions.join("20261211-130000-shaders.log"), "").unwrap();
        assert!(!super::last(base).unwrap().fresh);
    }

    #[test]
    fn old_reports_go() {
        let dir = tempfile::tempdir().unwrap();
        for n in 0..25 {
            for end in ["-crash.txt", "-crash.zip"] {
                fs::write(dir.path().join(format!("20261211-1200{n:02}-jogo{end}")), "x").unwrap();
            }
        }
        prune(dir.path());
        let left = fs::read_dir(dir.path()).unwrap().count();
        assert_eq!(left, 2 * (KEEP - 1));
        assert!(!dir.path().join("20261211-120000-jogo-crash.txt").exists());
        assert!(dir.path().join("20261211-120024-jogo-crash.zip").exists());
    }

    #[test]
    fn lines_lose_their_stream_and_date() {
        let line = Line::parse("[stderr] 2026-12-11T15:45:17.720948Z ERROR larp_gpu::host: x");
        assert_eq!(line.show(), "15:45:17 ERROR larp_gpu::host: x");
        assert!(line.level() == Level::Error);
        let line = Line::parse("[stdout] console        Xbox Series S");
        assert_eq!(line.show(), "console        Xbox Series S");
        assert!(line.level() == Level::Other);
        assert_eq!(when("20261211-124354-jogo").as_deref(), Some("11/12/2026 12:43:54"));
        assert_eq!(when("sessao"), None);
        assert_eq!(cut("ação", 2), "aç…");
        assert_eq!(duration(Duration::from_secs(3725)), "1 h 02 min");
    }
}
