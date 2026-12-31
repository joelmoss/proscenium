mod names;
mod shake;
use super::{Binding, Bundle, Module, Resolution, SourceMap, lookup, quote};
use shake::{Reachable, Target};
use std::collections::{BTreeSet, HashSet};
use std::fmt::Write;

struct Scope {
    slots: Vec<String>,
    generator: Option<String>,
    namespace: Option<String>,
}

// Export names and property keys accept IdentifierName, including keywords. Quoted
// exports can also contain spaces, punctuation or even the empty string.
fn export_name(code: &mut String, name: &str) {
    if !name.is_empty() && crate::lexer::identifier_len(name, false) == name.len() {
        code.push_str(name);
    } else {
        code.push_str(&quote(name));
    }
}

impl Scope {
    fn new(module: &Module<'_>, reachable: &Reachable) -> Self {
        Self {
            slots: vec![String::new(); module.unit.sites.names.len()],
            generator: module.unit.records.isolated.then(String::new),
            namespace: reachable.exports.as_ref().map(|_| String::new()),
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
        let unit = &mut module.unit;
        if unit.body.is_empty() {
            return;
        }
        let start = code.len();
        let mut cursor = 0;
        let mut locations = unit.locations.iter_mut().peekable();
        for patch in &unit.sites.patches {
            let offset = patch.offset;
            let shift = code.len() - start - cursor;
            while locations.peek().is_some_and(|point| point[0] <= offset) {
                locations.next().unwrap()[0] += shift;
            }
            code.push_str(&unit.body[cursor..offset]);
            code.push_str(&self.slots[patch.slot]);
            cursor = offset + 1;
        }
        let shift = code.len() - start - cursor;
        for point in locations {
            point[0] += shift;
        }
        code.push_str(&unit.body[cursor..]);
        map.queue(
            &module.input.path,
            &module.input.source,
            std::mem::take(&mut unit.locations),
            start,
        );
        if !code.ends_with(';') {
            code.push(';');
        }
        code.push('\n');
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
    esm: bool,
) -> Result<Bundle<'a>, String> {
    phase!(link);
    let mut reachable = shake::trace(&graph, &order)?;
    phase!(link, TRACE);
    let mut removed = 0;
    let mut trimmed = 0;
    let mut scopes = Vec::with_capacity(graph.len());
    for (module, uses) in graph.iter_mut().zip(&mut reachable) {
        let (whole, bodies) = shake::prune(&mut module.unit, uses);
        removed += whole;
        trimmed += bodies;
        scopes.push(Scope::new(module, uses));
    }
    phase!(link, PRUNE);
    let (namespace, rename) = names::allocate(&graph, &reachable, &mut scopes)?;
    for (id, uses) in reachable.iter().enumerate() {
        for &(slot, target) in &uses.imports {
            if uses.live[slot] {
                scopes[id].slots[slot] = Scope::expression(&scopes, target);
            }
        }
    }
    phase!(link, MODULE_NAMES);
    let entry = scopes[0].namespace.as_ref().unwrap();
    let mut code = String::with_capacity(graph.iter().map(|m| m.unit.body.len()).sum());
    if !esm {
        code.push_str("var FlyrailBundle=(function(){\"use strict\";");
    }
    // An ESM entry exports bindings directly. Only a live namespace edge back to
    // the entry needs an object inside the bundle.
    let entry_object = !esm
        || reachable.iter().any(|usage| {
            usage
                .imports
                .iter()
                .any(|&(slot, target)| usage.live[slot] && matches!(target, Target::Namespace(0)))
                || usage
                    .exports
                    .iter()
                    .flatten()
                    .any(|(_, target)| matches!(target, Target::Namespace(0)))
        });
    // Namespace objects are observable only at the entry and at actual namespace
    // reads. Install getters before evaluation, including across star cycles.
    let mut namespaces = 0;
    for (id, uses) in reachable.iter().enumerate() {
        let Some(exports) = &uses.exports else {
            continue;
        };
        if id == 0 && !entry_object {
            continue;
        }
        if namespaces == 0 {
            write!(code,"const {namespace}=e=>{{const n=Object.create(null);for(const k of Object.keys(e).sort())Object.defineProperty(n,k,{{get:e[k],enumerable:true}});Object.defineProperty(n,Symbol.toStringTag,{{value:'Module'}});return Object.preventExtensions(n)}};").unwrap();
        }
        namespaces += 1;
        write!(
            code,
            "const {}={namespace}({{",
            scopes[id].namespace.as_ref().unwrap()
        )
        .unwrap();
        for (index, (key, target)) in exports.iter().enumerate() {
            if index > 0 {
                code.push(',');
            }
            // The uncomputed spelling would set the prototype instead of defining a getter.
            if key == "__proto__" {
                code.push_str("[\"__proto__\"]");
            } else {
                export_name(&mut code, key);
            }
            let expression = Scope::expression(&scopes, *target);
            write!(code, ":()=>{expression}").unwrap();
        }
        code.push_str("});");
    }
    let mut map = SourceMap::default();
    let mut wrappers = 0;
    if !rename.is_empty() {
        write!(code, "const {rename}{};", names::RENAME).unwrap();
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
    if esm {
        code.push_str("export{");
        for (index, (key, target)) in reachable[0].exports.as_ref().unwrap().iter().enumerate() {
            let local = Scope::expression(&scopes, *target);
            if local.starts_with('(') {
                return Err("isolated live export needs a module boundary".into());
            }
            if index > 0 {
                code.push(',');
            }
            code.push_str(&local);
            if &local != key {
                code.push_str(" as ");
                export_name(&mut code, key);
            }
        }
        code.push_str("};");
    } else {
        write!(code, "return {entry}}})();").unwrap();
    }
    phase!(link, EMIT);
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
