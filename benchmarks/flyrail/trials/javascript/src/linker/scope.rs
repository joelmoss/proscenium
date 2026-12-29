mod names;
mod shake;
use super::{Binding, Bundle, Module, Resolution, SourceMap, lookup, quote};
use shake::{Reachable, Target};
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
    fn new(module: &Module<'_>, reachable: &Reachable, names: &mut Names) -> Self {
        let unit = &module.unit;
        let mut slots = vec![String::new(); unit.sites.names.len()];
        for (name, &slot) in &unit.sites.names {
            if !reachable.live[slot] || unit.records.imports.contains_key(name) {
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
            namespace: reachable.exports.as_ref().map(|_| names.fresh()),
        }
    }

    fn expression(scopes: &[Scope], target: Target) -> String {
        match target {
            Target::Slot(id, slot) => match &scopes[id].generator {
                Some(g) => format!("({g}.v[{slot}]())"),
                None => scopes[id].slots[slot].clone(),
            },
            Target::Namespace(id) => scopes[id].namespace.clone().unwrap(),
        }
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
    let mut reachable = shake::trace(&graph, &order)?;
    let mut removed = 0;
    let mut trimmed = 0;
    let mut scopes = Vec::with_capacity(graph.len());
    for (module, uses) in graph.iter_mut().zip(&mut reachable) {
        let (whole, bodies) = shake::prune(&mut module.unit, uses);
        removed += whole;
        trimmed += bodies;
        scopes.push(Scope::new(module, uses, &mut names));
    }
    let namespace = names.fresh();
    let rename = names.fresh();
    let restore = names::preserve(&graph, &reachable, &mut scopes, &rename)?;
    for (id, uses) in reachable.iter().enumerate() {
        for &(slot, target) in &uses.imports {
            if uses.live[slot] {
                scopes[id].slots[slot] = Scope::expression(&scopes, target);
            }
        }
    }
    let entry = scopes[0].namespace.as_ref().unwrap();
    let mut code = String::with_capacity(graph.iter().map(|m| m.unit.body.len()).sum());
    code.push_str("var FlyrailBundle=(function(){\"use strict\";");
    write!(code,"const {namespace}=e=>{{const n=Object.create(null);for(const k of Object.keys(e).sort())Object.defineProperty(n,k,{{get:e[k],enumerable:true}});Object.defineProperty(n,Symbol.toStringTag,{{value:'Module'}});return Object.preventExtensions(n)}};").unwrap();
    // Namespace objects are observable only at the entry and at actual namespace
    // reads. Install getters before evaluation, including across star cycles.
    let mut namespaces = 0;
    for (id, uses) in reachable.iter().enumerate() {
        let Some(exports) = &uses.exports else {
            continue;
        };
        namespaces += 1;
        write!(
            code,
            "const {}={namespace}({{",
            scopes[id].namespace.as_ref().unwrap()
        )
        .unwrap();
        for (key, target) in exports {
            let expression = Scope::expression(&scopes, *target);
            write!(code, "[{}]:()=>{expression},", quote(key)).unwrap();
        }
        code.push_str("});");
    }
    let mut map = SourceMap::default();
    let mut wrappers = 0;
    if restore {
        write!(
            code,
            "const {rename}=(f,n)=>Object.defineProperty(f,'name',{{value:n}});"
        )
        .unwrap();
    }
    for (id, (scope, module)) in scopes.iter().zip(&mut graph).enumerate() {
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
                let slot = module.unit.sites.names[name];
                if !reachable[id].live[slot] {
                    continue;
                }
                let local = &scope.slots[slot];
                if local == name {
                    continue;
                }
                write!(
                    code,
                    "{rename}({local},{});",
                    quote(&crate::lexer::cook(name)?)
                )
                .unwrap();
            }
        }
        if module.unit.records.anonymous_function {
            let slot = module.unit.sites.names["*default*"];
            if reachable[id].live[slot] {
                let function = Scope::expression(&scopes, Target::Slot(id, slot));
                write!(code, "{rename}({function},'default');").unwrap();
            }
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
        removed,
        trimmed,
    })
}
