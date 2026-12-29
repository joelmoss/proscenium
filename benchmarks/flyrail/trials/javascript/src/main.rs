// Throwaway native timing harness. Neither parser is loaded by the Rails engine.
mod flyrail;
mod lexer;
mod oxc;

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
