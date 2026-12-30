// The Rails feature exports the native compiler. The comparison feature adds Oxc to the CLI.
// Compile out the clock and every counter in the ordinary benchmark binary.
macro_rules! phase {
    ($clock:ident) => {
        #[cfg(feature = "profile")]
        let mut $clock = crate::profile::Clock::new();
    };
    ($clock:ident, $counter:ident) => {
        #[cfg(feature = "profile")]
        $clock.record(&crate::profile::$counter);
    };
}

#[cfg(feature = "rails")]
mod contexts;
mod emit;
mod flyrail;
#[cfg(feature = "rails")]
mod inputs;
#[cfg(feature = "rails")]
mod json;
mod lexer;
mod linker;
#[cfg(feature = "rails")]
mod locales;
#[cfg(feature = "rails")]
mod native;
#[cfg(feature = "comparison")]
mod oxc;
#[cfg(feature = "comparison")]
mod oxc_emit;
#[cfg(feature = "profile")]
mod profile;
#[cfg(feature = "rails")]
mod resolver;
mod sourcemap;
#[cfg(feature = "rails")]
mod styles;
#[cfg(feature = "css-bench")]
pub use styles::trial as css_trial;
#[cfg(feature = "rails")]
mod svg;

use rayon::{ThreadPool, ThreadPoolBuilder, prelude::*};
use serde::{Deserialize, Serialize};
use std::{borrow::Cow, env, hint::black_box, io, time::Instant};

#[derive(Deserialize)]
struct Input {
    path: String,
    source: String,
}

#[derive(Serialize)]
struct Edge<'a> {
    kind: &'static str,
    path: Cow<'a, str>,
}

// The reference engine, with one arena reused for every file.
#[cfg(feature = "comparison")]
struct Oxc(oxc_allocator::Allocator);

#[cfg(feature = "comparison")]
impl Oxc {
    fn new() -> Result<Self, &'static str> {
        Ok(Self(Default::default()))
    }

    fn parse<'a>(&'a mut self, source: &'a str, jsx: bool) -> Result<Vec<Edge<'a>>, String> {
        self.0.reset();
        oxc::parse(&self.0, source, jsx)
    }

    fn transform(&mut self, source: &str, path: &str, compact: bool) -> Result<String, String> {
        self.0.reset();
        oxc_emit::transform(&self.0, source, path, compact)
    }
}

// Has no values, so nothing past `new` can run in a build without Oxc.
#[cfg(not(feature = "comparison"))]
enum Oxc {}

#[cfg(not(feature = "comparison"))]
impl Oxc {
    fn new() -> Result<Self, &'static str> {
        Err("this build has no oxc engine, rebuild with --features comparison")
    }

    fn parse<'a>(&'a mut self, _source: &'a str, _jsx: bool) -> Result<Vec<Edge<'a>>, String> {
        match *self {}
    }

    fn transform(&mut self, _source: &str, _path: &str, _compact: bool) -> Result<String, String> {
        match *self {}
    }
}

fn read<'a>(input: &'a Input, oxc: Option<&'a mut Oxc>) -> Result<Vec<Edge<'a>>, String> {
    let jsx = input.path.ends_with(".jsx");
    if let Some(oxc) = oxc {
        oxc.parse(&input.source, jsx)
    } else {
        flyrail::parse(&input.source, jsx)
    }
}

#[derive(Default)]
struct Pass {
    count: usize,
    outputs: Vec<serde_json::Value>,
}

// One parser scratch buffer per job. Only owned output crosses worker boundaries.
fn compile(
    inputs: &[Input],
    mut oxc: Option<&mut Oxc>,
    mode: &str,
    inspect: bool,
) -> Result<Pass, String> {
    let mut count = 0;
    let mut outputs = Vec::new();
    let mut batch = flyrail::Batch::default();
    for input in inputs {
        if mode == "discovery" {
            let result = read(input, oxc.as_deref_mut());
            if inspect {
                outputs.push(match result {
                    Ok(edges) => serde_json::json!({"ok": true, "edges": edges}),
                    Err(error) => serde_json::json!({"ok": false, "edges": [], "error": error}),
                });
            } else {
                let edges = result.map_err(|e| format!("{}: {e}", input.path))?;
                count += black_box(&edges).len();
            }
            continue;
        }
        if mode == "differential" {
            outputs.push(differential(input, oxc.as_deref_mut(), &mut batch));
            continue;
        }
        let compact = mode == "compact";
        if let Some(oxc) = oxc.as_deref_mut() {
            let code = oxc.transform(&input.source, &input.path, compact)?;
            count += black_box(&code).len();
            if inspect {
                outputs.push(serde_json::Value::String(code));
            }
            continue;
        }
        batch
            .transform(&input.source, input.path.ends_with(".jsx"), |plan| {
                if mode == "plan" {
                    count += black_box(plan).bindings + plan.references;
                } else if mode == "both" {
                    let mut readable_map = Vec::new();
                    let mut compact_map = Vec::new();
                    let readable = plan.print(false, inspect.then_some(&mut readable_map));
                    let compact = plan.print(true, inspect.then_some(&mut compact_map));
                    count += black_box(&readable).len() + black_box(&compact).len();
                    if inspect {
                        outputs.push(serde_json::json!({
                            "readable": readable, "compact": compact,
                            "readableMap": readable_map, "compactMap": compact_map,
                            "bindings": plan.bindings, "references": plan.references,
                        }));
                    }
                } else {
                    let code = plan.print(compact, None);
                    count += black_box(&code).len();
                    if inspect {
                        outputs.push(serde_json::Value::String(code));
                    }
                }
            })
            .map_err(|error| format!("{}: {error}", input.path))?;
    }
    Ok(Pass { count, outputs })
}

fn parallel(
    pool: &ThreadPool,
    inputs: &[Input],
    mode: &str,
    inspect: bool,
    results: &mut Vec<Result<Pass, String>>,
) -> Result<Pass, String> {
    // Leave several jobs per worker for stealing when file sizes vary. Indexed
    // collection keeps both output order and the first diagnostic deterministic.
    let chunk = (inputs.len() / (8 * pool.current_num_threads())).max(1);
    pool.install(|| {
        inputs
            .par_chunks(chunk)
            .map(|part| compile(part, None, mode, inspect))
            .collect_into_vec(results);
    });
    let mut pass = Pass::default();
    if inspect && mode != "plan" {
        pass.outputs.reserve(inputs.len());
    }
    for result in results.drain(..) {
        let part = result?;
        pass.count += part.count;
        if inspect {
            pass.outputs.extend(part.outputs);
        }
    }
    Ok(pass)
}

// Malformed input is part of the corpus. Keep one result per module, including rejections.
fn differential<'a>(
    input: &'a Input,
    oxc: Option<&mut Oxc>,
    batch: &mut flyrail::Batch<'a>,
) -> serde_json::Value {
    let pair = if let Some(oxc) = oxc {
        oxc.transform(&input.source, &input.path, false)
            .map(|code| (code, None))
    } else {
        batch.transform(&input.source, input.path.ends_with(".jsx"), |plan| {
            (plan.print(false, None), Some(plan.print(true, None)))
        })
    };
    match pair {
        Ok((readable, compact)) => serde_json::json!({"readable": readable, "compact": compact}),
        Err(error) => serde_json::json!({"error": error}),
    }
}

pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(feature = "rails")]
    if env::args().nth(1).as_deref() == Some("check") {
        let mut args = env::args().skip(2);
        let config = args.next().ok_or("expected check CONFIG ENTRY...")?;
        let snapshot = linker::rails::Snapshot::load(config.as_ref())?;
        let report = linker::rails::split::check::scan(&snapshot, args)?;
        println!("{}", serde_json::to_string(&report)?);
        if !report.failures.is_empty() {
            std::process::exit(1);
        }
        return Ok(());
    }
    #[cfg(feature = "rails")]
    if env::args().nth(1).as_deref() == Some("group") {
        let mut args = env::args().skip(2);
        let config = args.next().ok_or("expected group CONFIG DIR ENTRY...")?;
        let dir = args.next().ok_or("missing output directory")?;
        let snapshot = linker::rails::Snapshot::load(config.as_ref())?;
        let files = linker::rails::split::group::compile(&snapshot, args.collect())?;
        for (url, code) in files {
            let file = std::path::Path::new(&dir).join(&url[1..]);
            std::fs::create_dir_all(file.parent().unwrap())?;
            std::fs::write(file, code)?;
        }
        return Ok(());
    }
    #[cfg(feature = "rails")]
    if let Some(mode @ ("rails" | "split" | "module")) = env::args().nth(1).as_deref() {
        let args = env::args_os().skip(2).collect::<Vec<_>>();
        let [config, entry, output] = args.as_slice() else {
            return Err(format!("expected {mode} CONFIG ENTRY OUTPUT").into());
        };
        let entry = entry.to_str().ok_or("invalid entry")?;
        if mode == "rails" {
            return linker::rails::build(config.as_ref(), entry, output.as_ref());
        }
        return linker::rails::split::build(
            config.as_ref(),
            entry,
            output.as_ref(),
            mode == "split",
        );
    }
    if env::args().nth(1).as_deref() == Some("bundle") {
        let mut paths = env::args().skip(2);
        let entry = paths.next().ok_or("expected entry path")?;
        let output = paths.next().ok_or("expected output path")?;
        if paths.next().is_some() {
            return Err("expected bundle ENTRY OUTPUT".into());
        }
        phase!(build);
        linker::files(&entry, &output)?;
        phase!(build, TOTAL);
        #[cfg(feature = "profile")]
        profile::report();
        return Ok(());
    }
    let mut args = env::args().skip(1);
    let mut oxc = match args.next().as_deref() {
        Some("oxc") => Oxc::new().map(Some)?,
        Some("flyrail") => None,
        _ => return Err("expected oxc or flyrail".into()),
    };
    let iterations: usize = args.next().ok_or("expected iterations")?.parse()?;
    let mode = args.next().unwrap_or_else(|| "discovery".into());
    match mode.as_str() {
        "discovery" | "compact" | "readable" => {}
        "both" | "plan" | "bundle" if oxc.is_none() => {}
        "differential" if iterations == 0 => {}
        _ => return Err(format!("unsupported output mode {mode}").into()),
    }
    let requested = args.next().map(|s| s.parse::<usize>()).transpose()?;
    let workers = requested.unwrap_or(1);
    if workers == 0 || (oxc.is_some() && workers != 1) || args.next().is_some() {
        return Err("expected a positive worker count for Flyrail only".into());
    }
    let inputs: Vec<Input> = serde_json::from_reader(io::stdin().lock())?;
    let cold = Instant::now();
    let workers = if workers > 1 && inputs.len() > 1 {
        workers
            .min(inputs.len())
            .min(std::thread::available_parallelism()?.get())
    } else {
        1
    };
    let pool = if workers > 1 {
        Some(ThreadPoolBuilder::new().num_threads(workers).build()?)
    } else {
        None
    };
    if mode == "bundle" {
        if iterations == 0 {
            let bundle = linker::build(&inputs, pool.as_ref())?;
            serde_json::to_writer(io::stdout().lock(), &bundle)?;
            return Ok(());
        }
        let pass = || -> Result<usize, String> {
            let bundle = linker::build(&inputs, pool.as_ref())?;
            let map = match &pool {
                Some(pool) => pool.install(|| bundle.map.json(true)),
                None => bundle.map.json(false),
            }
            .map_err(|e| e.to_string())?;
            Ok(black_box(bundle.code).len() + black_box(map).len())
        };
        pass()?;
        let first_ns = cold.elapsed().as_nanos();
        for _ in 0..2 {
            pass()?;
        }
        let start = Instant::now();
        let mut count = 0;
        for _ in 0..iterations {
            count += pass()?;
        }
        let ns = start.elapsed().as_nanos();
        println!("{{\"ns\":{ns},\"count\":{count},\"workers\":{workers},\"firstNs\":{first_ns}}}");
        return Ok(());
    }
    let mut results = Vec::new();
    let mut pass = |inspect| match &pool {
        Some(pool) => parallel(pool, &inputs, &mode, inspect, &mut results),
        None => compile(&inputs, oxc.as_mut(), &mode, inspect),
    };
    if iterations == 0 {
        serde_json::to_writer(io::stdout().lock(), &pass(true)?.outputs)?;
        return Ok(());
    }
    pass(false)?;
    let first_ns = cold.elapsed().as_nanos();
    for _ in 0..2 {
        pass(false)?;
    }
    let mut count = 0;
    let start = Instant::now();
    for _ in 0..iterations {
        count += pass(false)?.count;
    }
    let ns = start.elapsed().as_nanos();
    if requested.is_some() {
        println!("{{\"ns\":{ns},\"count\":{count},\"workers\":{workers},\"firstNs\":{first_ns}}}");
    } else {
        println!("{{\"ns\":{ns},\"count\":{count}}}");
    }
    Ok(())
}
