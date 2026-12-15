//! The offline batch: every shader found goes through the translator, and
//! what it cannot handle yet is tallied (decision 0003).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use anyhow::Result;
use larp_shader::emit::host::{self, Host};
use larp_shader::emit::{self, validator::Validator};
use larp_shader::structure::{self, Atom, LaneExit};
use larp_shader::{
    Container, FourCC, HwStage, NativeProgram, RootType, ShaderError, ir, native_programs,
};
use larp_shader::{io, resource};

use crate::shader::{MAX_FILE, Source, sources};
use larp_hle::modules::d3d12x::shader_replace;

#[derive(Default)]
struct Tally {
    containers: usize,
    duplicates: usize,
    programs: usize,
    translated: usize,
    instructions: usize,
    structured: usize,
    vector: usize,
    guarded: usize,
    /// Guards that read a mask the pass cannot see into.
    opaque: usize,
    lane_branches: usize,
    uniform_branches: usize,
    tracked: usize,
    loaded: usize,
    built: usize,
    constant: usize,
    /// Descriptors and scalar accesses with a computed address term.
    dynamic: usize,
    scalar: usize,
    used: usize,
    /// Used-resource entries whose root parameter no descriptor traces
    /// to, by resource and root type.
    untraced_used: BTreeMap<String, usize>,
    /// Root parameters descriptors trace to that no used entry names.
    unlisted: usize,
    /// Vertex and pixel programs, and those whose I/O was raised.
    io_programs: usize,
    io_raised: usize,
    interpolated: usize,
    vertex_values: usize,
    /// Exports by target kind.
    exports: BTreeMap<&'static str, usize>,
    /// Exports still packed as f16 pairs after the export patch.
    compressed: usize,
    /// Vertex and pixel programs every earlier stage handled, and how far
    /// emission got with them.
    emit_programs: usize,
    emitted: usize,
    validated: usize,
    pipelines: usize,
    /// The same for compute programs.
    cs_programs: usize,
    cs_emitted: usize,
    cs_validated: usize,
    cs_pipelines: usize,
    /// The same for mesh programs.
    ms_programs: usize,
    ms_emitted: usize,
    ms_validated: usize,
    ms_pipelines: usize,
    /// Programs whose code was replaced by our own (`shader_replace`).
    replaced: usize,
    /// Pixel programs emitted whose killed lanes go on with their quad, their kills (a quad
    /// without a live lane leaves there; every lane goes on), and those translated with
    /// killed lanes leaving at the kill, as before (`structure::without_live_quads`).
    live_quads: usize,
    live_quad_kills: [usize; 2],
    live_quads_before: usize,
    /// Compute programs emitted as console waves in two host waves that meet around their LDS
    /// accesses (`emit::HostShader::lds_meetings`), and their meetings made and left out.
    lds_split: usize,
    lds_meetings: [usize; 2],
    /// Reason → programs stopped by it, and the first one.
    failed: BTreeMap<String, (usize, String)>,
    /// With `--list`: one line per program and outcome.
    list: bool,
    lines: Vec<String>,
}

impl Tally {
    fn fail(&mut self, reason: String, example: impl FnOnce() -> String) {
        if self.list {
            let e = example();
            self.lines.push(format!("{e}  {reason}"));
            self.failed.entry(reason).or_insert((0, e)).0 += 1;
            return;
        }
        self.failed
            .entry(reason)
            .or_insert_with(|| (0, example()))
            .0 += 1;
    }

    fn merge(&mut self, other: Tally) {
        self.containers += other.containers;
        self.duplicates += other.duplicates;
        self.programs += other.programs;
        self.translated += other.translated;
        self.instructions += other.instructions;
        self.structured += other.structured;
        self.vector += other.vector;
        self.guarded += other.guarded;
        self.opaque += other.opaque;
        self.lane_branches += other.lane_branches;
        self.uniform_branches += other.uniform_branches;
        self.tracked += other.tracked;
        self.loaded += other.loaded;
        self.built += other.built;
        self.constant += other.constant;
        self.dynamic += other.dynamic;
        self.scalar += other.scalar;
        self.used += other.used;
        for (k, n) in other.untraced_used {
            *self.untraced_used.entry(k).or_default() += n;
        }
        self.unlisted += other.unlisted;
        self.io_programs += other.io_programs;
        self.io_raised += other.io_raised;
        self.interpolated += other.interpolated;
        self.vertex_values += other.vertex_values;
        self.compressed += other.compressed;
        self.emit_programs += other.emit_programs;
        self.emitted += other.emitted;
        self.validated += other.validated;
        self.pipelines += other.pipelines;
        self.cs_programs += other.cs_programs;
        self.cs_emitted += other.cs_emitted;
        self.cs_validated += other.cs_validated;
        self.cs_pipelines += other.cs_pipelines;
        self.ms_programs += other.ms_programs;
        self.ms_emitted += other.ms_emitted;
        self.ms_validated += other.ms_validated;
        self.ms_pipelines += other.ms_pipelines;
        self.replaced += other.replaced;
        self.live_quads += other.live_quads;
        self.live_quad_kills[0] += other.live_quad_kills[0];
        self.live_quad_kills[1] += other.live_quad_kills[1];
        self.live_quads_before += other.live_quads_before;
        self.lds_split += other.lds_split;
        self.lds_meetings[0] += other.lds_meetings[0];
        self.lds_meetings[1] += other.lds_meetings[1];
        for (k, n) in other.exports {
            *self.exports.entry(k).or_default() += n;
        }
        self.lines.extend(other.lines);
        for (reason, (n, example)) in other.failed {
            self.failed.entry(reason).or_insert((0, example)).0 += n;
        }
    }
}

/// The optional checks after emission, one set per thread: a validator of
/// its own, and the one host device the threads share ([`open_host`]).
struct Checks<'a> {
    validator: Option<Validator>,
    host: Option<&'a (Host, emit::HostShader)>,
}

pub fn run(
    paths: Vec<PathBuf>,
    validate: bool,
    pipelines: bool,
    list: bool,
    jobs: Option<usize>,
) -> Result<()> {
    let paths = crate::default_paths(paths)?;
    // Sherex AMD: no title in this process: the compile caps count the memory it would hold.
    larp_gpu::pipeline::preparing();
    // As the layer does, with our replacements (`shader_replace`).
    shader_replace::open().map_err(anyhow::Error::msg)?;
    // `LARP_HOST_MAX_WAVE=32`: translate as for a host whose waves have
    // at most 32 lanes (as the runtime does on such a card).
    if let Some(n) = std::env::var("LARP_HOST_MAX_WAVE").ok().and_then(|v| v.parse().ok()) {
        larp_shader::emit::set_host_max_wave(n);
    }
    let nvidia = std::env::var("LARP_HOST_NVIDIA").ok().is_some_and(|v| {
        let s = v.trim();
        s == "1" || s.eq_ignore_ascii_case("on") || s.eq_ignore_ascii_case("true")
    });
    larp_shader::emit::set_host_nvidia(nvidia);
    let dll = validate.then(Validator::default_path).flatten();
    if validate {
        Validator::load(dll.as_deref()).map_err(anyhow::Error::msg)?;
        println!(
            "validator    {}",
            dll.as_ref()
                .map_or("dxil.dll".into(), |p| p.display().to_string())
        );
    }
    let device = open_host(pipelines, Host::new)?.map(|h| (h, host::stub_ps()));
    let logical = std::thread::available_parallelism().map_or(4, |n| n.get());
    let threads = worker_threads(jobs, logical, pipelines, larp_gpu::pipeline::compile_slots);
    let seen = Mutex::new(HashSet::new());
    let total = Mutex::new(Tally::default());
    for root in &paths {
        for entry in walkdir::WalkDir::new(root)
            .into_iter()
            .filter_map(Result::ok)
        {
            if !entry.file_type().is_file() || entry.metadata().map_or(0, |m| m.len()) > MAX_FILE {
                continue;
            }
            let Ok(data) = std::fs::read(entry.path()) else {
                continue;
            };
            let jobs = sources(&data);
            let next = AtomicUsize::new(0);
            let named = AtomicUsize::new(0);
            pool(threads.min(jobs.len()), device.as_ref(), |device| {
                if larp_tracy::ON {
                    let n = named.fetch_add(1, Ordering::Relaxed);
                    larp_tracy::thread_name(&format!("larp-translate-{n}"));
                }
                let mut t = Tally {
                    list,
                    ..Tally::default()
                };
                let mut checks = Checks {
                    validator: validate
                        .then(|| Validator::load(dll.as_deref()).ok())
                        .flatten(),
                    host: device,
                };
                while let Some(job) = jobs.get(next.fetch_add(1, Ordering::Relaxed)) {
                    translate(job, entry.path(), &seen, &mut t, &mut checks);
                }
                lock(&total).merge(t);
            });
        }
    }
    let t = total.into_inner().unwrap_or_else(|e| e.into_inner());
    println!(
        "containers   {} ({} duplicates skipped)",
        t.containers, t.duplicates
    );
    println!(
        "programs     {} translated of {} ({} IR instructions)",
        t.translated, t.programs, t.instructions
    );
    println!(
        "structured   {} of {} ({} vector instructions, {} guarded, {} on opaque masks; \
         branches {} per lane, {} uniform)",
        t.structured,
        t.translated,
        t.vector,
        t.guarded,
        t.opaque,
        t.lane_branches,
        t.uniform_branches
    );
    println!(
        "resources    {} of {} tracked (descriptors {} loaded, {} built, {} constant; \
         {} scalar accesses; {} with a computed term)",
        t.tracked, t.translated, t.loaded, t.built, t.constant, t.scalar, t.dynamic
    );
    println!(
        "  used-resource entries {}: {} not traced {:?}; {} traced parameters not listed",
        t.used,
        t.untraced_used.values().sum::<usize>(),
        t.untraced_used,
        t.unlisted
    );
    println!(
        "I/O          {} of {} vertex and pixel programs raised ({} interpolations, \
         {} vertex values; exports {:?}, {} still f16 pairs)",
        t.io_raised, t.io_programs, t.interpolated, t.vertex_values, t.exports, t.compressed
    );
    println!(
        "DXIL         {} emitted of {} vertex and pixel programs; {} validated, {} pipelines",
        t.emitted, t.emit_programs, t.validated, t.pipelines
    );
    println!(
        "             {} emitted of {} compute programs; {} validated, {} pipelines",
        t.cs_emitted, t.cs_programs, t.cs_validated, t.cs_pipelines
    );
    println!(
        "             {} emitted of {} mesh programs; {} validated, {} pipelines",
        t.ms_emitted, t.ms_programs, t.ms_validated, t.ms_pipelines
    );
    println!(
        "live quads   {} pixel programs whose killed lanes go on with their quad ({} kills a quad \
         without a live lane leaves at, {} every lane goes on past; listed with --list); {} \
         translated with them leaving at the kill, as before",
        t.live_quads, t.live_quad_kills[0], t.live_quad_kills[1], t.live_quads_before
    );
    println!(
        "LDS meetings {} compute programs whose console waves are two host waves meeting around their \
         LDS accesses: {} meetings made, {} left out where no LDS write lies since they met (listed with --list)",
        t.lds_split, t.lds_meetings[0], t.lds_meetings[1]
    );
    let [_, refused, untranslated] = shader_replace::counts();
    println!(
        "replaced     {} programs by our own code; {refused} replacements refused, {untranslated} for programs that do not translate",
        t.replaced
    );
    let mut lines = t.lines;
    lines.sort();
    for l in lines {
        println!("{l}");
    }
    let mut failed: Vec<_> = t.failed.into_iter().collect();
    failed.sort_by_key(|(_, (n, _))| std::cmp::Reverse(*n));
    for (reason, (n, example)) in failed {
        println!("  {n:>7}  {reason}  (e.g. {example})");
    }
    Ok(())
}

fn translate(
    source: &Source,
    path: &Path,
    seen: &Mutex<HashSet<blake3::Hash>>,
    t: &mut Tally,
    checks: &mut Checks,
) {
    let example = || format!("{}{}", path.display(), source.label());
    let Some(bytes) = source.bytes() else {
        return t.fail("corrupt record".into(), example);
    };
    // The hash a run's log names the shader by (`hash=` in "first bind",
    // "shader does not translate", "host pipeline refused").
    let hash = blake3::hash(&bytes).to_hex()[..16].to_owned();
    let _zone = larp_tracy::zone!("translate (offline)", "{hash}");
    let example = || format!("{}{} #{hash}", path.display(), source.label());
    t.containers += 1;
    let Ok(container) = Container::parse(&bytes) else {
        return t.fail("no DXIL part (SM5 or older)".into(), example);
    };
    let Some(dxil) = container.part(FourCC::DXIL).map(|p| p.data) else {
        return t.fail("no DXIL part (SM5 or older)".into(), example);
    };
    // `~`: the hash of the code alone; containers that differ only around
    // it are translated once, the others listed as duplicates of it.
    let code = blake3::hash(dxil);
    let code8 = code.to_hex()[..8].to_owned();
    let example = || format!("{} ~{code8}", example());
    if !lock(seen).insert(code) {
        t.duplicates += 1;
        if t.list {
            t.lines.push(format!("{}  duplicate", example()));
        }
        return;
    }
    let programs = match native_programs(dxil) {
        Ok(p) => p,
        Err(e) => return t.fail(e.to_string(), example),
    };
    translate_programs(&container, &hash, programs, &example, t, checks);
}

fn translate_programs(
    container: &Container,
    hash: &str,
    programs: Vec<NativeProgram>,
    example: &dyn Fn() -> String,
    t: &mut Tally,
    checks: &mut Checks,
) {
    for p in programs {
        // A pixel program whose killed lanes go on with their quad and does not translate so:
        // once more with them leaving at the kill, as `emit::translate` does
        // (`structure::without_live_quads`).
        let mut first = Tally { list: t.list, ..Tally::default() };
        let emitted = translate_program(container, hash, &p, example, &mut first, checks);
        let quads = || {
            larp_shader::spill::build(&p).is_ok_and(|q| !structure::live_quad_sources(&q).is_empty())
        };
        if emitted || !quads() {
            t.merge(first);
            continue;
        }
        let mut again = Tally { list: t.list, ..Tally::default() };
        if structure::without_live_quads(|| translate_program(container, hash, &p, example, &mut again, checks)) {
            again.live_quads_before += 1;
            if again.list {
                // (the reason, and where: the example's offset)
                let why = first.failed.iter().next().map_or(String::new(), |(why, (_, e))| {
                    format!("{why}{}", e.rfind(" at 0x").map_or("", |at| &e[at..]))
                });
                again.lines.push(format!(
                    "{} {:?}  killed lanes leave at the kill, as before (going on with their quad: {why})",
                    example(),
                    p.stage
                ));
            }
        }
        t.merge(again);
    }
}

/// [`translate_programs`] of one program: whether it was emitted.
fn translate_program(
    container: &Container,
    hash: &str,
    p: &NativeProgram,
    example: &dyn Fn() -> String,
    t: &mut Tally,
    checks: &mut Checks,
) -> bool {
    let _zone = larp_tracy::zone!("translate program", "{:?}", p.stage);
    t.programs += 1;
    let mut emitted = false;
    match larp_shader::spill::build(p) {
        Ok(program) => {
            // Listed structure walks as host ray queries, as the layer translates them.
            let program = emit::sites::substituted(container, p, &program).unwrap_or(program);
            t.translated += 1;
            t.instructions += program.blocks.iter().map(|b| b.insts.len()).sum::<usize>();
            // Per-lane descriptors are traced on the per-lane form; its
            // failure is listed after the resources' and I/O's.
            let structured = structure::structure(&program);
            let lanes = structured.as_ref().ok();
            let res = match resource::track(&program, &p.layout, p.stage, lanes) {
                Ok(r) => {
                    tally_resources(p, &r, t);
                    Some(r)
                }
                Err(ShaderError::Unsupported { offset, what }) => {
                    t.fail(format!("resources: {what}"), || {
                        format!("{} {:?} at {offset:#x}", example(), p.stage)
                    });
                    None
                }
                Err(e) => {
                    t.fail(e.to_string(), || format!("{} {:?}", example(), p.stage));
                    None
                }
            };
            let graphics = matches!(p.stage, HwStage::Vs | HwStage::Ps);
            let compute = p.stage == HwStage::Cs;
            let mut raised = None;
            if graphics || compute || p.stage == HwStage::Ms {
                t.io_programs += usize::from(graphics);
                match io::raise(&program, p) {
                    Ok(r) => {
                        if graphics {
                            tally_io(&r, t);
                        }
                        raised = Some(r);
                    }
                    Err(ShaderError::Unsupported { offset, what }) => t
                        .fail(format!("I/O: {what}"), || {
                            format!("{} {:?} at {offset:#x}", example(), p.stage)
                        }),
                    Err(e) => t.fail(e.to_string(), || format!("{} {:?}", example(), p.stage)),
                }
            }
            let structured = match structured {
                Ok(s) => {
                    tally_structured(&program, &s, t);
                    Some(s)
                }
                Err(e) => {
                    let reason = match e {
                        ShaderError::Unsupported { what, .. } => format!("structure: {what}"),
                        ShaderError::Isa { reason, .. } => format!("structure: {reason}"),
                        e => e.to_string(),
                    };
                    t.fail(reason, || format!("{} {:?}", example(), p.stage));
                    None
                }
            };
            if let (Some(r), Some(i), Some(s)) = (res, raised, structured) {
                let label = || format!("{} {:?}", example(), p.stage);
                *counter(t, p.stage, 0) += 1;
                match emit::emit(container, p, &program, &s, &i, &r) {
                    Ok(mut shader) => {
                        *counter(t, p.stage, 1) += 1;
                        emitted = true;
                        // Kills whose killed lanes go on with their quad.
                        let [by_quad, on] = emit::live_quads_lowered();
                        if by_quad + on > 0 {
                            t.live_quads += 1;
                            t.live_quad_kills[0] += by_quad as usize;
                            t.live_quad_kills[1] += on as usize;
                            if t.list {
                                t.lines.push(format!(
                                    "{}  killed lanes go on with their quad: {by_quad} kills a quad without a live lane leaves at, {on} every lane goes on past",
                                    label()
                                ));
                            }
                        }
                        let [made, left] = shader.lds_meetings;
                        if made + left > 0 {
                            t.lds_split += 1;
                            t.lds_meetings[0] += made as usize;
                            t.lds_meetings[1] += left as usize;
                            if t.list {
                                t.lines.push(format!("{}  LDS meetings: {made} made, {left} left out", label()));
                            }
                        }
                        // As the layer does, our own code in place of
                        // the translation's; the checks below are then of it.
                        let replaced = shader_replace::stage_name(shader.stage)
                            .and_then(|stage| shader_replace::apply(hash, stage, &mut shader));
                        if let Some(file) = replaced {
                            t.replaced += 1;
                            if t.list {
                                t.lines.push(format!("{}  replaced by {}", label(), file.display()));
                            }
                        }
                        check(shader, t, checks, label);
                    }
                    Err(ShaderError::Unsupported { offset, what }) => t
                        .fail(format!("emit: {what}"), || {
                            format!("{} at {offset:#x}", label())
                        }),
                    Err(e) => t.fail(format!("emit: {e}"), label),
                }
            }
        }
        Err(e) => {
            let reason = match e {
                ShaderError::Unsupported { what, .. } => format!("unsupported: {what}"),
                e => e.to_string(),
            };
            t.fail(reason, || format!("{} {:?}", example(), p.stage));
        }
    }
    if !emitted && let Some(stage) = shader_replace::stage_name(p.stage) {
        // As the layer does: a replacement with an interface of its own made from the layout.
        let replaced = shader_replace::without_translation(hash, stage, p).and_then(|mut shader| {
            shader_replace::apply(hash, stage, &mut shader).map(|file| (shader, file))
        });
        match replaced {
            Some((shader, file)) => {
                t.replaced += 1;
                let label = || format!("{} {:?}", example(), p.stage);
                if t.list {
                    t.lines.push(format!("{}  replaced without a translation by {}", label(), file.display()));
                }
                check(shader, t, checks, label);
            }
            None => shader_replace::untranslated(hash, stage),
        }
    }
    emitted
}

/// Validates an emitted shader if asked to.
fn check(
    mut shader: emit::HostShader,
    t: &mut Tally,
    checks: &mut Checks,
    label: impl Fn() -> String,
) {
    if t.list && !shader.half_views.is_empty() {
        t.lines.push(format!(
            "{}  moves halves as unsigned integers through table places {:?} ({} accesses)",
            label(),
            shader.half_views,
            shader.half_accesses
        ));
    }
    if t.list && !shader.slot_views.is_empty() {
        t.lines.push(format!(
            "{}  takes as a view's slot alone the table entries (table, entry) {:?}",
            label(),
            shader.slot_views
        ));
    }
    if t.list && shader.root_srvs.contains(&emit::SLOT_SHIFTS) {
        t.lines.push(format!("{}  adds raw view shifts (t253)", label()));
    }
    // `LARP_EMIT_DUMP` with `--list`: every emitted shader as a file.
    if t.list
        && let Ok(dir) = std::env::var("LARP_EMIT_DUMP")
    {
        let name: String = label()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect();
        let _ = std::fs::write(
            format!("{dir}/{}.dxil", &name[name.len().saturating_sub(100)..]),
            &shader.dxil,
        );
    }
    if let Some((h, stub_ps)) = checks.host {
        let made = match shader.stage {
            HwStage::Vs => h.pipeline(&shader, stub_ps).map(drop),
            HwStage::Cs => h.compute_pipeline(&shader).map(drop),
            HwStage::Ms => h.mesh_pipeline(&shader, stub_ps).map(drop),
            _ => host::stub_vs(&shader).and_then(|vs| h.pipeline(&vs, &shader).map(drop)),
        };
        match made {
            Ok(()) => {
                *counter(t, shader.stage, 3) += 1;
                if t.list {
                    t.lines.push(format!("{}  pipeline created", label()));
                }
            }
            Err(e) => t.fail(format!("pipeline: {e}"), &label),
        }
    }
    let Some(v) = checks.validator.as_mut() else {
        return;
    };
    match v.validate(&mut shader.dxil) {
        Ok(()) => {
            *counter(t, shader.stage, 2) += 1;
            if t.list {
                t.lines.push(format!("{}  validated", label()));
            }
        }
        Err(text) => {
            let first = text
                .lines()
                .find(|l| l.contains("error"))
                .unwrap_or(text.lines().next().unwrap_or(""))
                .to_owned();
            if let Ok(dir) = std::env::var("LARP_EMIT_DUMP") {
                let n = t
                    .failed
                    .get(&format!("validator: {first}"))
                    .map_or(0, |f| f.0);
                if n < 3 {
                    let name = format!(
                        "{dir}/{}_{n}",
                        first
                            .chars()
                            .filter(char::is_ascii_alphanumeric)
                            .take(40)
                            .collect::<String>()
                    );
                    let _ = std::fs::write(format!("{name}.dxil"), &shader.dxil);
                    let _ = std::fs::write(format!("{name}.txt"), format!("{}\n{text}", label()));
                }
            }
            t.fail(format!("validator: {first}"), label);
        }
    }
}

/// Emission counts of `stage`'s kind: 0 programs, 1 emitted, 2 validated,
/// 3 pipelines.
fn counter(t: &mut Tally, stage: HwStage, k: usize) -> &mut usize {
    let [a, b, c, d] = match stage {
        HwStage::Cs => [
            &mut t.cs_programs,
            &mut t.cs_emitted,
            &mut t.cs_validated,
            &mut t.cs_pipelines,
        ],
        HwStage::Ms => [
            &mut t.ms_programs,
            &mut t.ms_emitted,
            &mut t.ms_validated,
            &mut t.ms_pipelines,
        ],
        _ => [
            &mut t.emit_programs,
            &mut t.emitted,
            &mut t.validated,
            &mut t.pipelines,
        ],
    };
    [a, b, c, d].into_iter().nth(k).expect("0 to 3")
}

fn tally_io(r: &io::Io, t: &mut Tally) {
    t.io_raised += 1;
    for (_, i) in &r.interps {
        match i {
            io::Interp::Interpolated { .. } => t.interpolated += 1,
            io::Interp::Vertex { .. } => t.vertex_values += 1,
            io::Interp::Weighted { .. } => t.interpolated += 1,
        }
    }
    for e in &r.exports {
        let kind = match e.target {
            io::Target::Color(_) => "color",
            io::Target::Depth => "depth",
            io::Target::Null => "null",
            io::Target::Position(_) => "position",
            io::Target::Param { .. } => "param",
            io::Target::Unread => "unread param",
            io::Target::Primitive => "primitive",
            io::Target::PrimitiveParam { .. } => "primitive param",
        };
        *t.exports.entry(kind).or_default() += 1;
        t.compressed += usize::from(e.compressed);
    }
}

fn tally_resources(p: &NativeProgram, r: &resource::Resources, t: &mut Tally) {
    t.tracked += 1;
    t.scalar += r.scalar.len();
    t.dynamic += r.scalar.iter().filter(|s| s.1.dynamic.is_some()).count();
    let address = |load| r.scalar.iter().find(|s| s.0 == load).map(|s| s.1);
    let mut traced = HashSet::new();
    for leaf in r.descriptors.iter().flat_map(|d| d.source.leaves()) {
        let a = match *leaf {
            resource::Source::Loaded { load, .. } | resource::Source::Fetched { load, .. } => {
                t.loaded += 1;
                address(load)
            }
            resource::Source::Built { address, .. } => {
                t.built += 1;
                t.dynamic += usize::from(address.dynamic.is_some());
                Some(address)
            }
            resource::Source::Constant(_) => {
                t.constant += 1;
                None
            }
            resource::Source::Phi { .. }
            | resource::Source::Select { .. }
            | resource::Source::Lanes { .. }
            | resource::Source::LanePhi { .. } => {
                unreachable!("leaves are no phis, selects or per-lane choices")
            }
        };
        // Heaps hold dynamic resources, which no used entry lists; code
        // tables are no root parameter.
        if let Some(a) = a
            && a.param != resource::CODE
            && !matches!(
                p.layout[a.param].root,
                RootType::ResourceHeap | RootType::SamplerHeap
            )
        {
            traced.insert(p.layout[a.param].user_data);
        }
    }
    // Root constants are listed as a CBV, read straight from the SGPRs.
    traced.extend(
        r.params
            .iter()
            .map(|&(_, param, _)| &p.layout[param])
            .filter(|l| l.root == RootType::Constants)
            .map(|l| l.user_data),
    );
    let listed: HashSet<u8> = p.used.iter().map(|u| u.user_data).collect();
    t.used += p.used.len();
    // Immediate samplers are literals in the code: the distinct sampler
    // values (decoded) are matched against the listed entries, which do not
    // say which value is whose.
    let mut values: Vec<emit::StaticSampler> = Vec::new();
    for d in r
        .descriptors
        .iter()
        .filter(|d| d.role == resource::Role::Sampler)
    {
        for leaf in d.source.leaves() {
            if let resource::Source::Constant(words) = leaf
                && let Ok(w) = <[u32; 4]>::try_from(&words[..words.len().min(4)])
            {
                let s = emit::StaticSampler::from_words(w);
                if !values.contains(&s) {
                    values.push(s);
                }
            }
        }
    }
    // Engines often declare equal samplers at several registers, so equal
    // values may stand for several entries, but never more values than
    // entries.
    let immediate = p
        .used
        .iter()
        .filter(|u| u.root == RootType::ImmediateSampler)
        .count();
    let samplers_match = !values.is_empty() && values.len() <= immediate;
    let matched = |u: &&larp_shader::UsedResource| {
        if u.root == RootType::ImmediateSampler {
            samplers_match
        } else {
            traced.contains(&u.user_data)
        }
    };
    for u in p.used.iter().filter(|u| !matched(u)) {
        *t.untraced_used
            .entry(format!("{:?} via {:?}", u.kind, u.root))
            .or_default() += 1;
    }
    t.unlisted += traced.difference(&listed).count();
}

fn tally_structured(program: &ir::Program, s: &structure::Structured, t: &mut Tally) {
    t.structured += 1;
    for (block, guards) in program.blocks.iter().zip(&s.guards) {
        t.vector += block
            .insts
            .iter()
            .filter(|i| i.read(ir::Reg::S(ir::EXEC)).is_some())
            .count();
        for &g in guards.iter().flatten() {
            t.guarded += 1;
            let support = s.bools.support(g);
            t.opaque += usize::from(support.iter().any(|a| matches!(a, Atom::Opaque(..))));
        }
    }
    for exit in &s.exits {
        if let LaneExit::Branch { when, .. } = *exit {
            if s.bools
                .support(when)
                .iter()
                .all(|a| matches!(a, Atom::Uniform(_)))
            {
                t.uniform_branches += 1;
            } else {
                t.lane_branches += 1;
            }
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The host device pipelines are made on, with `--pipelines`: one for the
/// whole batch, made by `make` (`Host::new`), whose error ends the batch.
///
/// Each worker made a device of its own before, up to one per logical
/// processor at once (issue #129). One is enough: `Host` holds only an
/// `ID3D12Device`, which the `windows` crate declares `Send` and `Sync`,
/// and D3D12 devices are free-threaded, pipeline creation included.
fn open_host<H>(pipelines: bool, make: impl FnOnce() -> Result<H, String>) -> Result<Option<H>> {
    pipelines.then(make).transpose().map_err(anyhow::Error::msg)
}

/// Runs `work` on `threads` threads at once, each given the one `host`.
fn pool<H: Sync>(threads: usize, host: Option<&H>, work: impl Fn(Option<&H>) + Sync) {
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| work(host));
        }
    });
}

/// How many threads translate (`jobs`, else every one of `logical`
/// processors but one: Sherex AMD runs the preparation at normal priority,
/// and the one left is the room to use the PC meanwhile). With `pipelines`
/// each also has the host driver compile, which commits memory of its own:
/// at most 24 (an explicit `jobs` 1 to 24, as `LARP_PIPELINE_WORKERS`
/// is), and of those what the host and the commit headroom allow (`slots`,
/// `larp_gpu::pipeline::compile_slots`: 8 on an AMD host). At least one.
fn worker_threads(
    jobs: Option<usize>,
    logical: usize,
    pipelines: bool,
    slots: impl Fn(usize) -> usize,
) -> usize {
    if !pipelines {
        return jobs.unwrap_or(logical.saturating_sub(1)).max(1);
    }
    let wanted = jobs.map_or_else(|| logical.saturating_sub(1).clamp(1, 24), |j| j.clamp(1, 24));
    slots(wanted).clamp(1, wanted)
}

/// The containers [`prepare_shaders`] has workers take, held a batch at a
/// time: one is handed on once it holds `max_bytes` or more. All of them
/// were held at once before, read before the first was translated.
struct Batcher {
    max_bytes: usize,
    bytes: usize,
    items: Vec<Vec<u8>>,
}

impl Batcher {
    fn new(max_bytes: usize) -> Batcher {
        Batcher { max_bytes, bytes: 0, items: Vec::new() }
    }

    /// Adds `item`: the batch, if it is full now.
    fn push(&mut self, item: Vec<u8>) -> Option<Vec<Vec<u8>>> {
        self.bytes += item.len();
        self.items.push(item);
        (self.bytes >= self.max_bytes).then(|| self.rest())
    }

    /// What is held, however much.
    fn rest(&mut self) -> Vec<Vec<u8>> {
        self.bytes = 0;
        std::mem::take(&mut self.items)
    }
}

/// The bytes of shader containers [`prepare_shaders`] holds at once, about.
const PREPARE_BATCH: usize = 256 << 20;

/// Sherex AMD: `SCAN <done>/<total>` lines, the bytes of game files read
/// while the shaders are being looked for, at most one in each 1/500 of
/// `total`, so the launcher's bar moves before the count is known.
struct ScanReport {
    total: u64,
    done: u64,
    said: u64,
}

impl ScanReport {
    fn new(total: u64) -> ScanReport {
        let report = ScanReport { total, done: 0, said: 0 };
        report.say();
        report
    }

    fn file(&mut self, len: u64) {
        self.done = (self.done + len).min(self.total);
        if self.done - self.said >= (self.total / 500).max(1) || self.done == self.total {
            self.said = self.done;
            self.say();
        }
    }

    fn say(&self) {
        use std::io::Write as _;
        if self.total > 0 {
            println!("SCAN {}/{}", self.done, self.total);
            let _ = std::io::stdout().flush();
        }
    }
}

/// Sherex AMD: what the last preparation learned of each game file, in
/// `prepare-index.tsv` beside the shader cache: its size, its time and how
/// many shader containers it held. A file unchanged since that held none is
/// not read again (most of the game's 48 GB are textures and sound).
type FileIndex = HashMap<PathBuf, (u64, u64, usize)>;

fn load_index(path: &Path) -> FileIndex {
    let Ok(text) = std::fs::read_to_string(path) else { return FileIndex::new() };
    text.lines()
        .filter_map(|line| {
            let mut parts = line.splitn(4, '\t');
            let len = parts.next()?.parse().ok()?;
            let time = parts.next()?.parse().ok()?;
            let count = parts.next()?.parse().ok()?;
            Some((PathBuf::from(parts.next()?), (len, time, count)))
        })
        .collect()
}

fn save_index(path: &Path, index: &FileIndex) -> std::io::Result<()> {
    use std::fmt::Write as _;
    let mut text = String::new();
    for (file, (len, time, count)) in index {
        let _ = writeln!(text, "{len}\t{time}\t{count}\t{}", file.display());
    }
    let staged = path.with_extension("tsv.new");
    std::fs::write(&staged, text)?;
    std::fs::rename(staged, path)
}

fn modified_secs(meta: &std::fs::Metadata) -> u64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs())
}

/// Sherex AMD: folders under the game's that are not the game's: caches and logs, and a port
/// installed inside it (with its own `data\\7952987A`). One such port's cache held 19,000
/// shader containers of its own, translated for nothing.
fn foreign_dir(entry: &walkdir::DirEntry) -> bool {
    const NAMES: &[&str] = &["cache", "shader-replace", "logs", "webview", "saves-biblioteca", "saves-json", "nvidia"];
    entry.file_type().is_dir()
        && (NAMES.iter().any(|n| entry.file_name().eq_ignore_ascii_case(n))
            || entry.path().join("data").join("7952987A").is_dir()
            || entry.path().join("7952987A").is_dir())
}

/// Sherex AMD: the texture and map packs (`.ttpf`, 37 of the game's 46 GB read), which hold no
/// shader: on an RX 6600 PC a read of every file found the 25,985 containers in `shaders.rpf`,
/// the executable and two DLLs, none in a pack. `LARP_PREPARE_ALL=1` reads them anyway.
fn texture_pack(path: &Path) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case("ttpf"))
}

/// The game files read whole at once, at most, in bytes: a few readers keep
/// the disk busy without holding many 2 GB files in memory.
const READ_BUDGET: u64 = 3 << 30;
/// Files read side by side, at most.
const READERS: usize = 4;

/// Sherex AMD: every shader container under `paths`, each once, written to
/// `spool` as found (`u32` LE length, then the bytes), so the game files are
/// read once (they were read twice: once to count, once to translate). The
/// files are read by a few threads at once and `index` (see [`FileIndex`])
/// spares those known to hold none. The number of containers spooled.
fn spool_containers(paths: &[PathBuf], index_path: &Path, spool: &Path) -> Result<usize> {
    use std::io::Write as _;
    let known = load_index(index_path);
    let every = std::env::var_os("LARP_PREPARE_ALL").is_some_and(|v| v == "1");
    let mut files: Vec<(PathBuf, u64, u64)> = Vec::new();
    for root in paths {
        let walk = walkdir::WalkDir::new(root).into_iter().filter_entry(|e| e.depth() == 0 || !foreign_dir(e));
        for entry in walk.filter_map(Result::ok) {
            let Ok(meta) = entry.metadata() else { continue };
            if entry.file_type().is_file() && meta.len() <= MAX_FILE && (every || !texture_pack(entry.path())) {
                files.push((entry.into_path(), meta.len(), modified_secs(&meta)));
            }
        }
    }
    let report = Mutex::new(ScanReport::new(files.iter().map(|f| f.1).sum()));
    let mut learned = FileIndex::new();
    let (spared, todo): (Vec<_>, Vec<_>) =
        files.into_iter().partition(|(path, len, time)| known.get(path) == Some(&(*len, *time, 0)));
    for (path, len, time) in spared {
        lock(&report).file(len);
        learned.insert(path, (len, time, 0));
    }
    // Largest first, so the last files read are small ones and no reader waits alone.
    let mut todo = todo;
    todo.sort_by(|a, b| b.1.cmp(&a.1));

    let out = Mutex::new(std::io::BufWriter::with_capacity(8 << 20, std::fs::File::create(spool)?));
    let seen: Mutex<HashSet<blake3::Hash>> = Mutex::new(HashSet::new());
    let learned = Mutex::new(learned);
    let failed: Mutex<Option<std::io::Error>> = Mutex::new(None);
    let budget = (Mutex::new(0u64), std::sync::Condvar::new());
    let next = AtomicUsize::new(0);
    let readers = std::thread::available_parallelism().map_or(2, |n| n.get()).clamp(1, READERS);
    std::thread::scope(|s| {
        for _ in 0..readers {
            s.spawn(|| {
                while let Some((path, len, time)) = todo.get(next.fetch_add(1, Ordering::Relaxed)) {
                    if lock(&failed).is_some() {
                        return;
                    }
                    {
                        let (held, freed) = &budget;
                        let mut held = lock(held);
                        while *held > 0 && *held + len > READ_BUDGET {
                            held = freed.wait(held).unwrap_or_else(|e| e.into_inner());
                        }
                        *held += len;
                    }
                    let data = std::fs::read(path);
                    if let Ok(data) = &data {
                        let mut count = 0;
                        for src in sources(data) {
                            let Some(bytes) = src.bytes() else { continue };
                            count += 1;
                            if lock(&seen).insert(blake3::hash(&bytes)) {
                                let mut out = lock(&out);
                                let written = out
                                    .write_all(&(bytes.len() as u32).to_le_bytes())
                                    .and_then(|()| out.write_all(&bytes));
                                if let Err(e) = written {
                                    lock(&failed).get_or_insert(e);
                                }
                            }
                        }
                        lock(&learned).insert(path.clone(), (*len, *time, count));
                    }
                    drop(data);
                    {
                        let (held, freed) = &budget;
                        *lock(held) -= len;
                        freed.notify_all();
                    }
                    lock(&report).file(*len);
                }
            });
        }
    });
    if let Some(e) = failed.into_inner().unwrap_or_else(|e| e.into_inner()) {
        return Err(anyhow::Error::new(e).context("writing the shader spool"));
    }
    out.into_inner().unwrap_or_else(|e| e.into_inner()).flush()?;
    let learned = learned.into_inner().unwrap_or_else(|e| e.into_inner());
    if let Err(e) = save_index(index_path, &learned) {
        tracing::warn!(error = %e, "prepare: the file index was not saved");
    }
    Ok(seen.into_inner().unwrap_or_else(|e| e.into_inner()).len())
}

/// The containers [`spool_containers`] wrote, in order.
fn spooled(spool: &Path, mut f: impl FnMut(Vec<u8>)) -> Result<()> {
    use std::io::Read as _;
    let mut input = std::io::BufReader::with_capacity(8 << 20, std::fs::File::open(spool)?);
    let mut len = [0u8; 4];
    loop {
        match input.read_exact(&mut len) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(()),
            Err(e) => return Err(e.into()),
        }
        let mut bytes = vec![0; u32::from_le_bytes(len) as usize];
        input.read_exact(&mut bytes)?;
        f(bytes);
    }
}

/// Pre-warms the gameplay disk shader cache (`LARP_CACHE_DIR/shaders`) using
/// the exact same host device limits, wave width, and BLAKE3 cache key as
/// `larp run`, emitting `PROGRESS <done>/<total>` lines for the launcher.
pub fn prepare_shaders(
    paths: Vec<PathBuf>,
    pipelines: bool,
    jobs: Option<usize>,
) -> Result<()> {
    use std::io::Write as _;

    let paths = crate::default_paths(paths)?;
    // Sherex AMD: no title in this process: the compile caps count the memory it would hold.
    larp_gpu::pipeline::preparing();
    let cfg = larp_core::Config::load()?;
    let cache_dir = cfg.cache_subdir("shaders")?;
    larp_hle::modules::d3d12x::use_shader_cache(cache_dir.clone());
    shader_replace::open().map_err(anyhow::Error::msg)?;
    larp_hle::modules::d3d12x::prepare_host_for_cache();
    // Sherex AMD 2.0.29: a fault of the driver's compiler on one program refuses it, not the whole run.
    larp_gpu::pipeline::guard_prepared_pipelines();
    let device = open_host(pipelines, Host::new)?.map(|h| (h, host::stub_ps()));

    println!("cache_dir    {}", cache_dir.display());
    println!(
        "host         wave32={} view_heap_limit={} view_title_limit={}",
        larp_shader::emit::host_uses_wave32(),
        larp_shader::emit::view_heap_limit(),
        larp_shader::emit::view_title_limit()
    );
    let _ = std::io::stdout().flush();

    // Sherex AMD: one read of the game files: the unique shader containers go to a
    // spool beside the cache, counted for accurate PROGRESS done/total lines, and are
    // translated from there.
    let spool = cache_dir.with_file_name("prepare-spool.bin");
    let started = std::time::Instant::now();
    let total = spool_containers(&paths, &cache_dir.with_file_name("prepare-index.tsv"), &spool)?;
    println!("scanned      {total} shader containers in {:.0?}", started.elapsed());
    println!("PROGRESS 0/{total}");
    let _ = std::io::stdout().flush();
    if total == 0 {
        let _ = std::fs::remove_file(&spool);
        println!("prepared     0/0 shaders (no shader containers found)");
        return Ok(());
    }

    // Sherex AMD 1.17: the package's list of pipelines (`LARP_PIPELINE_SEED`), merged into the
    // cache's before anything reads it; the shaders it names come from the game files below.
    if pipelines && let Some(seed) = std::env::var_os("LARP_PIPELINE_SEED").map(PathBuf::from).filter(|p| p.is_file()) {
        match larp_gpu::pipeline::seed_pipeline_list(&seed) {
            Ok((added, of)) => println!("pipelines    {added} of the {of} in the package's list added to this PC's ({})", seed.display()),
            Err(e) => println!("pipelines    the package's list was not read ({}): {e}", seed.display()),
        }
        let _ = std::io::stdout().flush();
    }

    let logical = std::thread::available_parallelism().map_or(4, |n| n.get());
    let threads = worker_threads(jobs, logical, pipelines, larp_gpu::pipeline::compile_slots);
    let done = AtomicUsize::new(0);
    let ok_count = AtomicUsize::new(0);
    let pipe_count = AtomicUsize::new(0);
    let skip_count = AtomicUsize::new(0);
    let progress_lock = Mutex::new(());

    let prepare = |batch: &[Vec<u8>]| {
        let next = AtomicUsize::new(0);
        pool(threads.min(batch.len()), device.as_ref(), |device| {
            while let Some(bytes) = batch.get(next.fetch_add(1, Ordering::Relaxed)) {
                // VIctory 8 GB (diagnostics): `LARP_PREPARE_ONLY=<hash>,...` takes those
                // programs alone (the rest are counted done untouched); with
                // `LARP_PREPARE_DUMP=<folder>` each one taken is written there as
                // `<hash>.dxbc`, so a later run reads only them (that folder as the path).
                let tag = blake3::hash(bytes).to_hex()[..16].to_owned();
                if pipelines {
                    larp_gpu::pipeline::offer_listed_shader(&tag, bytes);
                }
                if let Ok(only) = std::env::var("LARP_PREPARE_ONLY")
                    && !only.split(',').any(|h| h.trim().eq_ignore_ascii_case(&tag))
                {
                    done.fetch_add(1, Ordering::Relaxed);
                    continue;
                }
                if let Some(dir) = std::env::var_os("LARP_PREPARE_DUMP") {
                    let _ = std::fs::write(Path::new(&dir).join(format!("{tag}.dxbc")), bytes);
                }
                match larp_hle::modules::d3d12x::warm_container(bytes) {
                    Ok(shader) => {
                        ok_count.fetch_add(1, Ordering::Relaxed);
                        // VIctory 8 GB (diagnostics, to find the program AMD's compiler
                        // crashes on): `LARP_PREPARE_CS_ONLY=1` makes compute pipelines
                        // alone; `LARP_PREPARE_TRACE=1` prints each program's hash (the
                        // first 8 bytes of its BLAKE3, as the layer logs it) to stderr
                        // before and after its pipeline, so a crash leaves its hash last.
                        let cs_only = std::env::var_os("LARP_PREPARE_CS_ONLY").is_some();
                        let trace = std::env::var_os("LARP_PREPARE_TRACE").is_some();
                        // `LARP_PREPARE_SKIP=<file>`: no pipeline for the hashes listed there
                        // (one a line), the programs already known to crash the compiler.
                        static SKIP: std::sync::OnceLock<HashSet<String>> = std::sync::OnceLock::new();
                        let skip = SKIP.get_or_init(|| {
                            std::env::var_os("LARP_PREPARE_SKIP")
                                .and_then(|f| std::fs::read_to_string(f).ok())
                                .map(|t| t.lines().map(|l| l.trim().to_ascii_lowercase()).filter(|l| !l.is_empty()).collect())
                                .unwrap_or_default()
                        });
                        let device = device
                            .filter(|_| !cs_only || shader.stage == HwStage::Cs)
                            .filter(|_| !skip.contains(&tag));
                        if trace && device.is_some() {
                            eprintln!("PIPE-BEGIN {tag} {:?}", shader.stage);
                        }
                        if let Some((h, stub_ps)) = device {
                            let made = match shader.stage {
                                HwStage::Vs => h.pipeline(&shader, stub_ps).map(drop),
                                HwStage::Cs => h.compute_pipeline(&shader).map(drop),
                                HwStage::Ms => h.mesh_pipeline(&shader, stub_ps).map(drop),
                                _ => host::stub_vs(&shader)
                                    .and_then(|vs| h.pipeline(&vs, &shader).map(drop)),
                            };
                            if trace {
                                eprintln!("PIPE-END {tag} {}", if made.is_ok() { "made" } else { "refused" });
                            }
                            if made.is_ok() {
                                pipe_count.fetch_add(1, Ordering::Relaxed);
                            }
                        }
                    }
                    Err(_) => {
                        skip_count.fetch_add(1, Ordering::Relaxed);
                    }
                }
                let d = done.fetch_add(1, Ordering::Relaxed) + 1;
                if d.is_multiple_of(64) || d == total {
                    let _g = lock(&progress_lock);
                    println!("PROGRESS {d}/{total}");
                    let _ = std::io::stdout().flush();
                }
            }
        });
    };

    // The containers counted, each once, a batch at a time.
    let mut batcher = Batcher::new(PREPARE_BATCH);
    let read = spooled(&spool, |bytes| {
        if let Some(batch) = batcher.push(bytes) {
            prepare(&batch);
        }
    });
    prepare(&batcher.rest());
    let _ = std::fs::remove_file(&spool);
    read?;
    let d = done.load(Ordering::Relaxed);
    if d != total && !d.is_multiple_of(64) {
        println!("PROGRESS {d}/{total}");
        let _ = std::io::stdout().flush();
    }

    if pipelines {
        match larp_gpu::pipeline::save_offered_shaders() {
            Ok(0) => {}
            Ok(n) => println!("pipelines    {n} shaders the list names kept from the game files"),
            Err(e) => println!("pipelines    the shaders the list names were not kept: {e}"),
        }
    }
    let (hits, misses) = larp_hle::modules::d3d12x::shader_cache_stats();
    println!(
        "prepared     {}/{total} shaders ({hits} cached, {misses} newly translated, {} pipelines, {} skipped)",
        ok_count.load(Ordering::Relaxed),
        pipe_count.load(Ordering::Relaxed),
        skip_count.load(Ordering::Relaxed),
    );
    let _ = std::io::stdout().flush();

    // Sherex AMD: then the game's own pipelines (a shader with its draw state: some 96,000 of
    // them from the ~26,000 shaders), the ones earlier runs listed, made with their blobs written,
    // so the game's menu does not compile them all again ("Compiling pipelines ... / 96230").
    if pipelines {
        let began = std::time::Instant::now();
        let mut shown = u64::MAX;
        let (made, of) = larp_hle::modules::d3d12x::prepare_listed(&mut |made, of| {
            if made != shown {
                shown = made;
                println!("PIPELINES {made}/{of}");
                let _ = std::io::stdout().flush();
            }
        });
        if of == 0 {
            println!("pipelines    none listed yet: the game lists its pipelines as it runs, the next preparation makes them");
        } else {
            println!("pipelines    {made}/{of} of the game's pipelines made in {:.0?}", began.elapsed());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Stands in for the host device: counts how many are made.
    struct Device(u32);

    #[test]
    fn one_host_is_made_and_every_worker_shares_it() {
        let made = AtomicUsize::new(0);
        let host = open_host(true, || {
            made.fetch_add(1, Ordering::Relaxed);
            Ok(Device(7))
        })
        .unwrap();
        let seen = Mutex::new(Vec::new());
        // Two batches of eight workers, as two files or batches are.
        for _ in 0..2 {
            pool(8, host.as_ref(), |h| {
                lock(&seen).push(h.map(|d| (std::ptr::from_ref(d) as usize, d.0)));
            });
        }
        assert_eq!(made.load(Ordering::Relaxed), 1, "one device for the whole run");
        let seen = seen.into_inner().unwrap();
        assert_eq!(seen.len(), 16);
        let first = seen[0].expect("workers are given the host");
        assert!(seen.iter().all(|s| *s == Some(first)), "every worker shares the one host");

        let none = open_host(false, || -> Result<Device, String> { panic!("no device without --pipelines") });
        assert!(none.unwrap().is_none());
        assert!(open_host(true, || -> Result<Device, String> { Err("no device".into()) }).is_err());
    }

    #[test]
    fn the_host_device_and_its_stub_are_shared_across_threads() {
        fn shared<T: Send + Sync>() {}
        shared::<Host>();
        shared::<emit::HostShader>();
    }

    #[test]
    fn workers_making_pipelines_are_bounded_by_commit_headroom() {
        // Translation alone: every logical processor but one, or as asked.
        assert_eq!(worker_threads(None, 32, false, |_| 1), 31);
        assert_eq!(worker_threads(None, 12, false, |_| 1), 11);
        assert_eq!(worker_threads(Some(5), 32, false, |_| 1), 5);
        // With pipelines: all but one, 24 at most, then the host's and the
        // commit headroom's slots (an AMD host's 8).
        assert_eq!(worker_threads(None, 32, true, |n| n), 24);
        assert_eq!(worker_threads(None, 8, true, |n| n), 7);
        assert_eq!(worker_threads(None, 12, true, |n| n.min(8)), 8);
        assert_eq!(worker_threads(None, 32, true, |n| n.min(3)), 3);
        assert_eq!(worker_threads(Some(64), 32, true, |n| n.min(4)), 4);
        // An explicit --jobs is held to the runtime's 24 workers at most too.
        assert_eq!(worker_threads(Some(64), 32, true, |n| n), 24);
        assert_eq!(worker_threads(Some(3), 32, true, |n| n), 3);
        assert_eq!(worker_threads(Some(0), 32, true, |_| 0), 1);
        assert_eq!(worker_threads(None, 1, false, |n| n), 1);
    }

    #[test]
    fn files_without_shaders_are_read_once_and_then_spared() {
        let dir = std::env::temp_dir().join(format!("larp-spool-test-{}", std::process::id()));
        let game = dir.join("game");
        std::fs::create_dir_all(game.join("sub")).unwrap();
        std::fs::write(game.join("a.bin"), b"no shaders here").unwrap();
        std::fs::write(game.join("sub").join("b.ttpf"), vec![7u8; 4096]).unwrap();
        // Another port inside the game's folder, and a cache: never read.
        std::fs::create_dir_all(game.join("Leila").join("data").join("7952987A")).unwrap();
        std::fs::write(game.join("Leila").join("known-shaders.bin"), b"DXBC").unwrap();
        std::fs::create_dir_all(game.join("cache")).unwrap();
        std::fs::write(game.join("cache").join("x"), b"DXBC").unwrap();
        let index = dir.join("prepare-index.tsv");
        let spool = dir.join("prepare-spool.bin");

        assert_eq!(spool_containers(&[game.clone()], &index, &spool).unwrap(), 0);
        let learned = load_index(&index);
        assert_eq!(learned.len(), 1, "the texture pack is not read");
        assert!(learned.values().all(|&(_, _, count)| count == 0));
        let mut read = 0;
        spooled(&spool, |_| read += 1).unwrap();
        assert_eq!(read, 0);

        // A file that changed is read again; the index keeps every file.
        std::fs::write(game.join("a.bin"), b"no shaders here either").unwrap();
        assert_eq!(spool_containers(&[game.clone()], &index, &spool).unwrap(), 0);
        let again = load_index(&index);
        assert_eq!(again.len(), 1);
        assert_eq!(again[&game.join("a.bin")].0, 22);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_spool_gives_back_what_was_written() {
        let path = std::env::temp_dir().join(format!("larp-spool-read-{}.bin", std::process::id()));
        let mut bytes = Vec::new();
        for item in [&b"DXBC-one"[..], b"", b"two"] {
            bytes.extend_from_slice(&(item.len() as u32).to_le_bytes());
            bytes.extend_from_slice(item);
        }
        std::fs::write(&path, bytes).unwrap();
        let mut got = Vec::new();
        spooled(&path, |b| got.push(b)).unwrap();
        assert_eq!(got, [b"DXBC-one".to_vec(), Vec::new(), b"two".to_vec()]);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn containers_are_handed_on_in_batches_of_bounded_bytes() {
        let mut batcher = Batcher::new(100);
        let mut batches = Vec::new();
        for len in [40, 40, 40, 10, 200, 5] {
            if let Some(batch) = batcher.push(vec![0u8; len]) {
                batches.push(batch.iter().map(Vec::len).collect::<Vec<_>>());
            }
        }
        batches.push(batcher.rest().iter().map(Vec::len).collect());
        // Handed on once it holds 100 bytes or more; the rest at the end.
        assert_eq!(batches, [vec![40, 40, 40], vec![10, 200], vec![5]]);
        assert!(batcher.rest().is_empty());
    }
}
