//! Trial only: link a closed, synchronous ES module graph into one strict IIFE.
//! Shared declarations give cycles native function hoisting and lexical TDZ checks.
//! Only modules that need their own lexical environment use a suspended generator.
#[cfg(feature = "rails")]
pub(super) mod rails;
mod scope;
use crate::{Input, flyrail, sourcemap::SourceMap};
use rayon::{ThreadPool, prelude::*};
use serde::Serialize;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;

pub(super) const COMMONJS: &str =
    "FLYRAIL001: CommonJS is unsupported. Choose an ESM dependency or configure an explicit alias";

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Binding {
    Local(String),
    Named(usize, String),
    Namespace(usize),
    Default,
}

#[derive(Default)]
pub struct Records {
    pub requests: Vec<String>,
    pub imports: BTreeMap<String, Binding>,
    pub exports: BTreeMap<String, Binding>,
    pub stars: Vec<usize>,
    pub isolated: bool,
    pub functions: Vec<String>,
    pub anonymous_function: bool,
    // The first request that JSX adds. No written request follows it.
    pub runtime: Option<usize>,
    pub removable: Vec<Range<usize>>,
    pub classes: Vec<Class>,
}

pub struct Class {
    pub name: String,
    pub base: Option<String>,
    pub written: bool,
    pub part: usize,
    // Interior of the braces, converted from token positions to compact bytes by the printer.
    pub body: Range<usize>,
}

// Each module can be parsed, compacted and released before its dependencies
// are known. Only references that cross the module scope need a link step.
#[derive(Default)]
pub struct Sites {
    names: BTreeMap<String, usize>,
    patches: Vec<Patch>,
    // Byte offset and width of an unrenamed binding or free name in the compact body.
    pub reserved: Vec<(usize, usize)>,
    // Module declaration keyword offset, width and adjacency to a like declaration.
    pub declarations: Vec<(usize, usize, bool)>,
    parts: Vec<Part>,
}

struct Patch {
    offset: usize,
    slot: usize,
    // Single-character bindings visible at this use, including enclosing closures.
    shadow: u64,
}

const DIGITS: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ$_0123456789";
const FIRST: usize = DIGITS.len() - 10;

pub fn letter(byte: u8) -> u64 {
    const MASKS: [u64; 256] = {
        let mut masks = [0; 256];
        let mut i = 0;
        while i < FIRST {
            masks[DIGITS[i] as usize] = 1 << i;
            i += 1;
        }
        masks
    };
    MASKS[byte as usize]
}

struct Part {
    bytes: Range<usize>,
    patches: Range<usize>,
}

impl Sites {
    // Convert the parser's token ranges into compact byte and binding ranges.
    pub fn boundary(&mut self, offset: usize, start: bool) {
        let patch = self.patches.len();
        if start {
            self.parts.push(Part {
                bytes: offset..offset,
                patches: patch..patch,
            });
        } else {
            let part = self.parts.last_mut().unwrap();
            part.bytes.end = offset;
            part.patches.end = patch;
        }
    }

    pub fn put(&mut self, out: &mut String, name: &str, shadow: u64) {
        let slot = match self.names.get(name) {
            Some(slot) => *slot,
            None => {
                let slot = self.names.len();
                self.names.insert(name.to_owned(), slot);
                slot
            }
        };
        self.patches.push(Patch {
            offset: out.len(),
            slot,
            shadow,
        });
        // Keep token separation correct until the final spelling is known.
        out.push('$');
    }
}

pub struct Unit {
    pub records: Records,
    pub sites: Sites,
    pub body: String,
    // Generated and original byte offsets, the latter flagged with sourcemap::RENAMED. Empty
    // when maps are off.
    pub locations: Vec<[usize; 2]>,
}

#[derive(Serialize)]
pub struct Bundle<'a> {
    pub code: String,
    pub map: SourceMap<'a>,
    pub modules: usize,
    pub wrappers: usize,
    pub namespaces: usize,
    pub removed: usize,
    pub trimmed: usize,
}

fn quote(s: &str) -> String {
    serde_json::to_string(s).unwrap()
}

fn resolve(importer: &str, request: &str) -> Result<String, String> {
    if !request.starts_with("./") && !request.starts_with("../") {
        return Ok(request.to_owned());
    }
    let mut path = importer.split('/').collect::<Vec<_>>();
    path.pop();
    for part in request.split('/') {
        match part {
            "." | "" => {}
            ".." => {
                path.pop()
                    .ok_or_else(|| format!("{importer}: outside graph: {request}"))?;
            }
            name => path.push(name),
        }
    }
    Ok(path.join("/"))
}

struct Module<'a> {
    input: &'a Input,
    unit: Unit,
    deps: Vec<usize>,
}

// ResolveExport returns the defining binding, not its spelling at a relay. A
// diamond that forwards the same binding twice is not an ambiguous star export.
#[derive(PartialEq, Eq)]
enum Resolution<'a> {
    Found(usize, Option<&'a str>),
    Missing,
    Ambiguous,
}

fn lookup<'a>(
    graph: &'a [Module<'_>],
    id: usize,
    key: &'a str,
    seen: &mut HashSet<(usize, &'a str)>,
) -> Resolution<'a> {
    use Resolution::*;
    if !seen.insert((id, key)) {
        return Missing;
    }
    let module = &graph[id];
    let record = &module.unit.records;
    if let Some(binding) = record.exports.get(key) {
        let binding = match binding {
            Binding::Local(name) => record.imports.get(name).unwrap_or(binding),
            _ => binding,
        };
        return match binding {
            Binding::Local(name) => Found(id, Some(name)),
            Binding::Default => Found(id, Some("*default*")),
            Binding::Namespace(dep) => Found(module.deps[*dep], None),
            Binding::Named(dep, name) => lookup(graph, module.deps[*dep], name, seen),
        };
    }
    let mut answer = Missing;
    if key != "default" {
        for &star in &record.stars {
            let found = lookup(graph, module.deps[star], key, seen);
            if found == Missing {
                continue;
            }
            if answer != Missing && answer != found {
                return Ambiguous;
            }
            answer = found;
        }
    }
    answer
}

pub fn build<'a>(inputs: &'a [Input], pool: Option<&ThreadPool>) -> Result<Bundle<'a>, String> {
    if inputs.is_empty() {
        return Err("missing entry module".into());
    }
    let transform = |input: &Input| flyrail::link(&input.source, input.path.ends_with(".jsx"));
    let units: Vec<_> = match pool {
        Some(pool) => pool.install(|| inputs.par_iter().map(transform).collect()),
        None => inputs.iter().map(transform).collect(),
    };
    let mut bundle = assemble(inputs, units)?;
    match pool {
        Some(pool) => pool.install(|| bundle.map.finish(&bundle.code, true)),
        None => bundle.map.finish(&bundle.code, false),
    }
    Ok(bundle)
}

#[cfg(target_os = "linux")]
fn open_without_links(path: &std::path::Path) -> std::io::Result<std::fs::File> {
    use rustix::fs::{CWD, Mode, OFlags, ResolveFlags, openat2};
    let fd = openat2(
        CWD,
        path,
        OFlags::RDONLY | OFlags::CLOEXEC,
        Mode::empty(),
        ResolveFlags::NO_SYMLINKS,
    )?;
    Ok(fd.into())
}

#[cfg(target_os = "macos")]
fn open_without_links(path: &std::path::Path) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    // Darwin sys/fcntl.h. O_NOFOLLOW alone checks just the last component.
    const O_NOFOLLOW_ANY: i32 = 0x20000000;
    std::fs::File::options()
        .read(true)
        .custom_flags(O_NOFOLLOW_ANY)
        .open(path)
}

// Bare requests can be absolute or contain "..". Only ordinary relative paths can
// skip canonicalization, and only if the kernel checks every component for links.
fn open_source(root: &std::path::Path, path: &str) -> Result<std::fs::File, String> {
    phase!(lookup);
    let file = root.join(path);
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        use std::path::Component;
        if std::path::Path::new(path)
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
        {
            phase!(lookup, CANONICALIZE);
            let result = open_without_links(&file);
            phase!(lookup, OPEN);
            // Resolve links and report ordinary failures through the same path as other hosts.
            if let Ok(file) = result {
                return Ok(file);
            }
        }
    }
    let file = file.canonicalize().map_err(|e| format!("{path}: {e}"))?;
    if !file.starts_with(root) {
        return Err(format!("outside entry directory: {path}"));
    }
    phase!(lookup, CANONICALIZE);
    let file = std::fs::File::open(file).map_err(|e| format!("{path}: {e}"))?;
    phase!(lookup, OPEN);
    Ok(file)
}

// File-to-file trial. Read and compile each newly discovered frontier in parallel.
// The directory containing the entry is the logical root, not a package resolver.
pub fn files(entry: &str, output: &str) -> Result<(), Box<dyn std::error::Error>> {
    let entry = std::env::current_dir()?.join(entry);
    let root = entry
        .parent()
        .ok_or("missing entry directory")?
        .canonicalize()?;
    let path = entry
        .file_name()
        .and_then(|p| p.to_str())
        .ok_or("missing entry name")?
        .to_owned();
    let mut seen = HashSet::from([path.clone()]);
    let mut pending = vec![path];
    let mut inputs = Vec::new();
    let mut units = Vec::new();
    while !pending.is_empty() {
        phase!(frontier);
        let loaded: Vec<Result<_, String>> = std::mem::take(&mut pending)
            .into_par_iter()
            .map(|path| {
                let file = open_source(&root, &path)?;
                phase!(read);
                let source = std::io::read_to_string(file).map_err(|e| format!("{path}: {e}"))?;
                phase!(read, READ);
                let unit = flyrail::link(&source, path.ends_with(".jsx"))
                    .map_err(|e| format!("{path}: {e}"))?;
                Ok((Input { path, source }, unit))
            })
            .collect();
        #[cfg(feature = "profile")]
        crate::profile::frontier(&mut frontier, loaded.len());
        for item in loaded {
            let (input, unit) = item?;
            for request in &unit.records.requests {
                let path = resolve(&input.path, request)?;
                if seen.insert(path.clone()) {
                    pending.push(path);
                }
            }
            inputs.push(input);
            units.push(Ok(unit));
        }
        phase!(frontier, DISCOVER);
    }
    let mut bundle = assemble(&inputs, units)?;
    phase!(output_clock);
    bundle.map.finish(&bundle.code, true);
    phase!(output_clock, MAP);
    let map = bundle.map.json(true)?;
    phase!(output_clock, MAP_JSON);
    std::fs::write(format!("{output}.map"), map)?;
    std::fs::write(output, bundle.code)?;
    phase!(output_clock, WRITE);
    Ok(())
}

fn assemble(inputs: &[Input], units: Vec<Result<Unit, String>>) -> Result<Bundle<'_>, String> {
    assemble_ordered(inputs, units, false, |_| {})
}

fn assemble_ordered<'a>(
    inputs: &'a [Input],
    units: Vec<Result<Unit, String>>,
    esm: bool,
    mut visit: impl FnMut(&'a str),
) -> Result<Bundle<'a>, String> {
    phase!(graph_clock);
    let mut paths = HashMap::with_capacity(inputs.len());
    for (id, input) in inputs.iter().enumerate() {
        if paths.insert(input.path.as_str(), id).is_some() {
            return Err(format!("duplicate module {}", input.path));
        }
    }
    let mut units = units.into_iter().map(Some).collect::<Vec<_>>();
    let mut graph = Vec::new();
    let mut ids = vec![usize::MAX; inputs.len()];
    let mut queue = vec![0];
    ids[0] = 0;
    while graph.len() < queue.len() {
        let slot = queue[graph.len()];
        let input = &inputs[slot];
        let unit = units[slot]
            .take()
            .unwrap()
            .map_err(|e| format!("{}: {e}", input.path))?;
        let mut deps = Vec::with_capacity(unit.records.requests.len());
        for request in &unit.records.requests {
            let path = resolve(&input.path, request)?;
            let &dep = paths
                .get(path.as_str())
                .ok_or_else(|| format!("{}: missing module {request}", input.path))?;
            if ids[dep] == usize::MAX {
                ids[dep] = queue.len();
                queue.push(dep);
            }
            deps.push(ids[dep]);
        }
        graph.push(Module { input, unit, deps });
    }
    // Iterative postorder: evaluate shared dependencies once and skip active back edges.
    let mut visited = vec![false; graph.len()];
    let mut stack = vec![(0, false)];
    let mut order = Vec::with_capacity(graph.len());
    while let Some((id, finish)) = stack.pop() {
        if finish {
            visit(&graph[id].input.path);
            order.push(id);
            continue;
        }
        if std::mem::replace(&mut visited[id], true) {
            continue;
        }
        stack.push((id, true));
        let module = &graph[id];
        stack.extend(module.deps.iter().rev().map(|&d| (d, false)));
        if let Some(runtime) = module.unit.records.runtime {
            stack.extend(module.deps[runtime..].iter().rev().map(|&d| (d, false)));
        }
    }
    phase!(graph_clock, GRAPH);
    scope::emit(graph, order, esm)
}
