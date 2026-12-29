use super::{Binding, Bundle, Module, Resolution, SourceMap, lookup, quote};
use std::collections::{BTreeSet, HashSet};
use std::fmt::Write;

// Every generated binding starts with more dollars than any identifier in the
// graph, including free reads, escaped names and nested parameters. The local
// minifier generates single letters, so it cannot capture a linked import.
struct Names {
    prefix: String,
    next: usize,
}

impl Names {
    fn fresh(&mut self) -> String {
        const DIGITS: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_$";
        let mut n = self.next;
        self.next += 1;
        let mut name = self.prefix.clone();
        loop {
            name.push(char::from(DIGITS[n % DIGITS.len()]));
            n /= DIGITS.len();
            if n == 0 {
                return name;
            }
            n -= 1;
        }
    }
}

struct Scope {
    slots: Vec<String>,
    generator: Option<String>,
    namespace: Option<String>,
}

impl Scope {
    fn new(module: &Module<'_>, names: &mut Names) -> Self {
        let unit = &module.unit;
        let mut slots = vec![String::new(); unit.sites.names.len()];
        for (name, &slot) in &unit.sites.names {
            if unit.records.imports.contains_key(name) {
                continue;
            }
            slots[slot] = if unit.records.isolated && name != "*default*" {
                name.clone()
            } else {
                names.fresh()
            };
        }
        Self {
            slots,
            generator: unit.records.isolated.then(|| names.fresh()),
            namespace: None,
        }
    }

    fn local(&self, module: &Module<'_>, name: &str) -> String {
        let slot = module.unit.sites.names[name];
        match &self.generator {
            Some(g) => format!("({g}.v[{slot}]())"),
            None => self.slots[slot].clone(),
        }
    }

    fn namespace(&mut self, names: &mut Names, pending: &mut Vec<usize>, id: usize) -> String {
        self.namespace
            .get_or_insert_with(|| {
                pending.push(id);
                names.fresh()
            })
            .clone()
    }

    // Patch the compact text once. Move mapping columns by the exact number of
    // bytes introduced by preceding substitutions, never by a textual search.
    fn body<'a>(&self, module: &mut Module<'a>, code: &mut String, map: &mut SourceMap<'a>) {
        let start = code.len();
        let unit = &mut module.unit;
        let mut cursor = 0;
        let mut locations = unit.locations.iter_mut().peekable();
        for &(offset, slot) in &unit.sites.patches {
            let shift = code.len() - start - cursor;
            while locations.peek().is_some_and(|point| point[0] <= offset) {
                locations.next().unwrap()[0] += shift;
            }
            code.push_str(&unit.body[cursor..offset]);
            code.push_str(&self.slots[slot]);
            cursor = offset + 1;
        }
        let shift = code.len() - start - cursor;
        for point in locations {
            point[0] += shift;
        }
        code.push_str(&unit.body[cursor..]);
        map.add(
            &module.input.path,
            &module.input.source,
            &unit.locations,
            code,
            start,
        );
        code.push_str(";\n");
    }
}

// Validate even unused imports and explicit re-exports. A star conflict, on
// the other hand, only fails if somebody explicitly asks for that name.
fn resolve<'a>(
    graph: &'a [Module<'_>],
    id: usize,
    b: &'a Binding,
    seen: &mut HashSet<(usize, &'a str)>,
) -> Result<(usize, Option<&'a str>), String> {
    let module = &graph[id];
    let (dep, key) = match b {
        Binding::Named(dep, key) => (*dep, key),
        Binding::Namespace(dep) => return Ok((module.deps[*dep], None)),
        _ => unreachable!("expected an import"),
    };
    seen.clear();
    let issue = match lookup(graph, module.deps[dep], key, seen) {
        Resolution::Found(owner, local) => return Ok((owner, local)),
        Resolution::Missing => "missing",
        Resolution::Ambiguous => "ambiguous",
    };
    Err(format!(
        "{}: {issue} export {key} from {}",
        module.input.path, module.unit.records.requests[dep]
    ))
}

fn keys<'a>(graph: &'a [Module<'_>], id: usize) -> BTreeSet<&'a str> {
    let mut result = BTreeSet::new();
    let mut pending = vec![id];
    let mut visited = HashSet::from([id]);
    while let Some(i) = pending.pop() {
        let module = &graph[i];
        let record = &module.unit.records;
        for key in record.exports.keys() {
            if i == id || key != "default" {
                result.insert(key.as_str());
            }
        }
        for &dep in &record.stars {
            let other = module.deps[dep];
            if visited.insert(other) {
                pending.push(other);
            }
        }
    }
    result
}

pub(super) fn emit<'a>(
    mut graph: Vec<Module<'a>>,
    order: Vec<usize>,
) -> Result<Bundle<'a>, String> {
    let dollars = graph.iter().map(|m| m.unit.records.dollars).max().unwrap();
    let mut names = Names {
        prefix: "$".repeat(dollars + 1),
        next: 0,
    };
    let mut scopes: Vec<_> = graph.iter().map(|m| Scope::new(m, &mut names)).collect();
    let mut pending = Vec::new();
    let entry = scopes[0].namespace(&mut names, &mut pending, 0);
    let mut seen = HashSet::new();
    for (id, module) in graph.iter().enumerate() {
        let unit = &module.unit;
        for (name, binding) in &unit.records.imports {
            let (owner, local) = resolve(&graph, id, binding, &mut seen)?;
            if let Some(&slot) = unit.sites.names.get(name) {
                scopes[id].slots[slot] = match local {
                    Some(name) => scopes[owner].local(&graph[owner], name),
                    None => scopes[owner].namespace(&mut names, &mut pending, owner),
                };
            }
        }
        for b in unit.records.exports.values() {
            if matches!(b, Binding::Named(..)) {
                resolve(&graph, id, b, &mut seen)?;
            }
        }
    }

    let mut code = String::with_capacity(graph.iter().map(|m| m.unit.body.len()).sum());
    code.push_str("var FlyrailBundle=(function(){\"use strict\";");
    let namespace = names.fresh();
    write!(code,"const {namespace}=e=>{{const n=Object.create(null);for(const k of Object.keys(e).sort())Object.defineProperty(n,k,{{get:e[k],enumerable:true}});Object.defineProperty(n,Symbol.toStringTag,{{value:'Module'}});return Object.preventExtensions(n)}};").unwrap();
    // Namespace objects are observable only at the entry and at actual namespace
    // reads. Install getters before evaluation, including across star cycles.
    let mut namespaces = 0;
    while let Some(id) = pending.pop() {
        namespaces += 1;
        write!(
            code,
            "const {}={namespace}({{",
            scopes[id].namespace.as_ref().unwrap()
        )
        .unwrap();
        for key in keys(&graph, id) {
            seen.clear();
            if let Resolution::Found(owner, local) = lookup(&graph, id, key, &mut seen) {
                let expression = match local {
                    Some(name) => scopes[owner].local(&graph[owner], name),
                    None => scopes[owner].namespace(&mut names, &mut pending, owner),
                };
                write!(code, "[{}]:()=>{expression},", quote(key)).unwrap();
            }
        }
        code.push_str("});");
    }
    drop(seen);
    let mut map = SourceMap::default();
    let mut wrappers = 0;
    let rename = names.fresh();
    write!(
        code,
        "const {rename}=(f,n)=>Object.defineProperty(f,'name',{{value:n}});"
    )
    .unwrap();
    for (scope, module) in scopes.iter().zip(&mut graph) {
        if let Some(g) = &scope.generator {
            wrappers += 1;
            write!(code, "const {g}=(function*(){{yield [").unwrap();
            for (slot, value) in scope.slots.iter().enumerate() {
                if slot > 0 {
                    code.push(',');
                }
                write!(code, "()=>{value}").unwrap();
            }
            code.push_str("];\n");
            scope.body(module, &mut code, &mut map);
            write!(code, "}})();{g}.v={g}.next().value;").unwrap();
        } else {
            // Hoisted declarations are already callable, even from a cycle. Restore
            // their observable names before the first module can call one.
            for name in &module.unit.records.functions {
                let local = &scope.slots[module.unit.sites.names[name]];
                write!(
                    code,
                    "{rename}({local},{});",
                    quote(&crate::lexer::cook(name)?)
                )
                .unwrap();
            }
        }
        if module.unit.records.anonymous_function {
            write!(
                code,
                "{rename}({},'default');",
                scope.local(module, "*default*")
            )
            .unwrap();
        }
    }
    code.push('\n');
    for id in order {
        if let Some(g) = &scopes[id].generator {
            writeln!(code, "{g}.next();").unwrap();
        } else {
            scopes[id].body(&mut graph[id], &mut code, &mut map);
        }
    }
    write!(code, "return {entry}}})();").unwrap();
    Ok(Bundle {
        code,
        map,
        modules: graph.len(),
        wrappers,
        namespaces,
    })
}
