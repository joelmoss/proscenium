//! Trial only: link a closed, synchronous ES module graph into one strict IIFE.
//! Each generator instantiates its lexical environment and yields the export getters
//! before any module body runs. Resuming in dependency order preserves both hoisted
//! function declarations and the temporal dead zone in cycles.
use crate::{Input, flyrail, sourcemap::SourceMap};
use rayon::{ThreadPool, prelude::*};
use serde::Serialize;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write;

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
    pub imports: HashMap<String, Binding>,
    pub exports: BTreeMap<String, Binding>,
    pub stars: Vec<usize>,
    pub prefix: String,
    pub anonymous_function: bool,
    pub runtime: Option<usize>,
}

impl Records {
    pub fn new(source: &str) -> Self {
        let mut prefix = String::from("$$");
        while source.contains(&prefix) {
            prefix.push('$');
        }
        Self {
            prefix,
            ..Self::default()
        }
    }

    pub fn expression(&self, binding: &Binding) -> String {
        match binding {
            Binding::Local(name) => match self.imports.get(name) {
                Some(import) => self.expression(import),
                None => name.clone(),
            },
            Binding::Default => format!("{}d", self.prefix),
            Binding::Namespace(dep) => format!("{}[{dep}]", self.prefix),
            Binding::Named(dep, key) => {
                let mut bytes = key.bytes();
                let start = |b: u8| b.is_ascii_alphabetic() || matches!(b, b'_' | b'$');
                if bytes.next().is_some_and(start) && bytes.all(|b| start(b) || b.is_ascii_digit())
                {
                    format!("{}[{dep}].{key}", self.prefix)
                } else {
                    format!("{}[{dep}][{}]", self.prefix, quote(key))
                }
            }
        }
    }
}

pub struct Unit {
    pub records: Records,
    pub body: String,
    pub locations: Vec<[usize; 2]>,
}

#[derive(Serialize)]
pub struct Bundle<'a> {
    pub code: String,
    pub map: SourceMap<'a>,
    pub modules: usize,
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

fn exports(graph: &[Module<'_>], id: usize) -> Result<BTreeMap<String, String>, String> {
    let module = &graph[id];
    let record = &module.unit.records;
    let mut names = BTreeMap::new();
    let mut seen = HashSet::new();
    for binding in record.imports.values().chain(record.exports.values()) {
        if let Binding::Named(dep, key) = binding {
            seen.clear();
            let issue = match lookup(graph, module.deps[*dep], key, &mut seen) {
                Resolution::Found(..) => continue,
                Resolution::Missing => "missing",
                Resolution::Ambiguous => "ambiguous",
            };
            return Err(format!(
                "{}: {issue} export {key} from {}",
                module.input.path, record.requests[*dep]
            ));
        }
    }
    for (key, binding) in &record.exports {
        names.insert(key.clone(), record.expression(binding));
    }
    if !record.stars.is_empty() {
        let mut visited = HashSet::from([id]);
        let mut pending = vec![id];
        while let Some(other) = pending.pop() {
            let target = &graph[other];
            for &star in &target.unit.records.stars {
                let dep = target.deps[star];
                if !visited.insert(dep) {
                    continue;
                }
                pending.push(dep);
                for key in graph[dep].unit.records.exports.keys() {
                    if key == "default" || names.contains_key(key) {
                        continue;
                    }
                    seen.clear();
                    if let Resolution::Found(owner, local) = lookup(graph, id, key, &mut seen) {
                        // Go straight to the defining module, avoiding a cycle of forwarding getters.
                        let expression = match local {
                            None => format!("{}n[{owner}]", record.prefix),
                            Some(name) => {
                                let origin = &graph[owner].unit.records;
                                let external = origin
                                    .exports
                                    .iter()
                                    .find(|(_, b)| match b {
                                        Binding::Local(s) => s == name,
                                        Binding::Default => name == "*default*",
                                        _ => false,
                                    })
                                    .unwrap()
                                    .0;
                                format!("{}n[{owner}][{}]", record.prefix, quote(external))
                            }
                        };
                        names.insert(key.clone(), expression);
                    }
                }
            }
        }
    }
    Ok(names)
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
    assemble(inputs, units)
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
        let loaded: Vec<Result<_, String>> = std::mem::take(&mut pending)
            .into_par_iter()
            .map(|path| {
                let file = root
                    .join(&path)
                    .canonicalize()
                    .map_err(|e| format!("{path}: {e}"))?;
                if !file.starts_with(&root) {
                    return Err(format!("outside entry directory: {path}"));
                }
                let source = std::fs::read_to_string(file).map_err(|e| format!("{path}: {e}"))?;
                let unit = flyrail::link(&source, path.ends_with(".jsx"))
                    .map_err(|e| format!("{path}: {e}"))?;
                Ok((Input { path, source }, unit))
            })
            .collect();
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
    }
    let bundle = assemble(&inputs, units)?;
    std::fs::write(format!("{output}.map"), serde_json::to_vec(&bundle.map)?)?;
    std::fs::write(output, bundle.code)?;
    Ok(())
}

fn assemble(inputs: &[Input], units: Vec<Result<Unit, String>>) -> Result<Bundle<'_>, String> {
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
            stack.push((module.deps[runtime], false));
        }
    }
    // Pass factories into the runtime, not the reverse. Its locals must never
    // capture a module's free variables, including the short names N and I.
    let mut code = String::from(
        "var FlyrailBundle=(G=>{\"use strict\";const N=G.map(()=>Object.create(null)),I=G.map(([f,d])=>f(Object.freeze(d.map(i=>N[i])),N));",
    );
    code.push_str("for(let i=0;i<I.length;i++){const e=I[i].next().value,n=N[i];");
    code.push_str("for(const k of Object.keys(e).sort())Object.defineProperty(n,k,{get:e[k],enumerable:true});Object.defineProperty(n,Symbol.toStringTag,{value:'Module'});Object.preventExtensions(n)}");
    for (id, m) in graph.iter().enumerate() {
        if m.unit.records.anonymous_function {
            write!(
                code,
                "Object.defineProperty(N[{id}].default,'name',{{value:'default'}});"
            )
            .unwrap();
        }
    }
    for id in order {
        write!(code, "I[{id}].next();").unwrap();
    }
    code.push_str("return N[0]})([");
    let mut map = SourceMap::default();
    for (id, module) in graph.iter().enumerate() {
        let record = &module.unit.records;
        let p = &record.prefix;
        write!(code, "[function*({p},{p}n){{\"use strict\";yield {{").unwrap();
        for (name, expression) in exports(&graph, id)? {
            write!(code, "[{}]:()=>{expression},", quote(&name)).unwrap();
        }
        code.push_str("};\n");
        let start = code.len();
        code.push_str(&module.unit.body);
        map.add(
            &module.input.path,
            &module.input.source,
            &module.unit.locations,
            &code,
            start,
        );
        code.push_str("\n},[");
        for dep in &module.deps {
            write!(code, "{dep},").unwrap();
        }
        code.push_str("]],");
    }
    code.push_str("]);");
    Ok(Bundle {
        code,
        map,
        modules: graph.len(),
    })
}
