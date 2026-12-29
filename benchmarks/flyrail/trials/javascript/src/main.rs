// Throwaway native timing harness. Neither parser is loaded by the Rails engine.
mod emit;
mod flyrail;
mod lexer;
mod oxc;
mod oxc_emit;

use oxc_allocator::Allocator;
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

fn read<'a>(
    input: &'a Input,
    arena: &'a mut Allocator,
    use_oxc: bool,
) -> Result<Vec<Edge<'a>>, String> {
    let jsx = input.path.ends_with(".jsx");
    if use_oxc {
        arena.reset();
        oxc::parse(arena, &input.source, jsx)
    } else {
        flyrail::parse(&input.source, jsx)
    }
}

fn emit(
    inputs: &[Input],
    arena: &mut Allocator,
    oxc: bool,
    mode: &str,
    iterations: usize,
) -> Result<(), String> {
    if !matches!(mode, "readable" | "compact" | "both" | "plan")
        || (oxc && matches!(mode, "both" | "plan"))
    {
        return Err(format!("unsupported output mode {mode}"));
    }
    let mut pass = |inspect: bool| -> Result<usize, String> {
        let mut count = 0;
        let mut outputs = Vec::new();
        let mut batch = flyrail::Batch::default();
        for input in inputs {
            let compact = mode == "compact";
            if oxc {
                arena.reset();
                let code = oxc_emit::transform(arena, &input.source, &input.path, compact)?;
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
        if inspect {
            serde_json::to_writer(io::stdout().lock(), &outputs).map_err(|e| e.to_string())?;
        }
        Ok(count)
    };
    if iterations == 0 {
        return pass(true).map(|_| ());
    }
    for _ in 0..3 {
        pass(false)?;
    }
    let start = Instant::now();
    let mut count = 0;
    for _ in 0..iterations {
        count += pass(false)?;
    }
    let ns = start.elapsed().as_nanos();
    println!("{{\"ns\":{ns},\"count\":{count}}}");
    Ok(())
}

// Malformed input is part of the corpus. Keep one result per module, including rejections.
fn differential<'a>(
    input: &'a Input,
    arena: &mut Allocator,
    oxc: bool,
    batch: &mut flyrail::Batch<'a>,
) -> serde_json::Value {
    let pair = if oxc {
        arena.reset();
        oxc_emit::transform(arena, &input.source, &input.path, false).map(|code| (code, None))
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

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = env::args().skip(1);
    let use_oxc = match args.next().as_deref() {
        Some("oxc") => true,
        Some("flyrail") => false,
        _ => return Err("expected oxc or flyrail".into()),
    };
    let iterations: usize = args.next().ok_or("expected iterations")?.parse()?;
    let inputs: Vec<Input> = serde_json::from_reader(io::stdin().lock())?;
    let mut arena = Allocator::default();
    if let Some(mode) = args.next() {
        if mode == "differential" && iterations == 0 {
            let mut batch = flyrail::Batch::default();
            let results: Vec<_> = inputs
                .iter()
                .map(|input| differential(input, &mut arena, use_oxc, &mut batch))
                .collect();
            serde_json::to_writer(io::stdout().lock(), &results)?;
            return Ok(());
        }
        return emit(&inputs, &mut arena, use_oxc, &mode, iterations).map_err(Into::into);
    }
    if iterations == 0 {
        let results: Vec<_> = inputs
            .iter()
            .map(|input| match read(input, &mut arena, use_oxc) {
                Ok(edges) => serde_json::json!({"ok": true, "edges": edges}),
                Err(error) => serde_json::json!({"ok": false, "edges": [], "error": error}),
            })
            .collect();
        serde_json::to_writer(io::stdout().lock(), &results)?;
        return Ok(());
    }

    let mut pass = || -> Result<usize, String> {
        let mut count = 0;
        for input in &inputs {
            let edges =
                read(input, &mut arena, use_oxc).map_err(|e| format!("{}: {e}", input.path))?;
            count += black_box(&edges).len();
        }
        Ok(count)
    };
    for _ in 0..3 {
        pass()?;
    }
    let mut count = 0;
    let start = Instant::now();
    for _ in 0..iterations {
        count += pass()?;
    }
    let ns = start.elapsed().as_nanos();
    println!("{{\"ns\":{ns},\"count\":{count}}}");
    Ok(())
}
