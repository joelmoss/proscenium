//! A hoisted function already has the right observable name if we can keep its spelling.
//! Decide before wiring imports so aliases, namespace getters and cycles see the same choice.
use super::{Module, Reachable, Scope, Target};
use crate::lexer::cook;
use std::borrow::Cow;
use std::collections::HashSet;

pub(super) fn preserve(
    graph: &[Module<'_>],
    reachable: &[Reachable],
    scopes: &mut [Scope],
    rename: &str,
) -> Result<bool, String> {
    let mut restore = graph.iter().zip(reachable).any(|(module, uses)| {
        module.unit.records.anonymous_function && uses.live[module.unit.sites.names["*default*"]]
    });
    if graph.iter().all(|m| m.unit.records.functions.is_empty()) {
        return Ok(restore);
    }

    // A free read could acquire a binding; a nested declaration could shadow an import.
    // Include the globals used in the generated prelude and the locals of isolated modules.
    let mut blocked = HashSet::from([Cow::Borrowed("Object"), Cow::Borrowed("Symbol")]);
    let mut counts: Vec<_> = scopes.iter().map(|s| vec![0usize; s.slots.len()]).collect();
    for (id, module) in graph.iter().enumerate() {
        let unit = &module.unit;
        for &(at, len) in &unit.sites.reserved {
            blocked.insert(cook(&unit.body[at..at + len])?);
        }
        if unit.records.isolated {
            for name in unit.sites.names.keys() {
                blocked.insert(cook(name)?);
            }
        }
        for &(_, slot) in &unit.sites.patches {
            counts[id][slot] += 1;
        }
    }
    // Imports already point at the defining slot, even through chains of reexports.
    for (id, uses) in reachable.iter().enumerate() {
        for &(slot, target) in &uses.imports {
            if let Target::Slot(owner, binding) = target {
                let reads = counts[id][slot] + usize::from(graph[id].unit.records.isolated);
                counts[owner][binding] += reads;
            }
        }
        for (_, target) in uses.exports.iter().flatten() {
            if let Target::Slot(owner, binding) = *target {
                counts[owner][binding] += 1;
            }
        }
    }

    // Repeating a name often compresses better than restoring it at runtime. Keep the
    // whole group when the saved restoration calls cover the extra uncompressed bytes.
    // Otherwise keep only the individually profitable names. No gzip runs in the linker.
    let mut candidates = Vec::new();
    let mut total = 0i64;
    for (id, module) in graph.iter().enumerate() {
        let unit = &module.unit;
        if unit.records.isolated {
            continue;
        }
        for name in &unit.records.functions {
            let slot = unit.sites.names[name];
            if !reachable[id].live[slot] {
                continue;
            }
            // Local minification can introduce any single ASCII letter. Generated module
            // names start with more dollars than any spelling in the original graph.
            if name.len() == 1
                || name.contains('\\')
                || !blocked.insert(Cow::Borrowed(name.as_str()))
            {
                restore = true;
                continue;
            }
            let short = scopes[id].slots[slot].len();
            let call = rename.len() + short + name.len() + 6;
            let saving = call as i64 - (name.len() as i64 - short as i64) * counts[id][slot] as i64;
            total += saving;
            candidates.push((id, slot, name, saving));
        }
    }
    for (id, slot, name, saving) in candidates {
        if total >= 0 || saving >= 0 {
            scopes[id].slots[slot].clone_from(name);
        } else {
            restore = true;
        }
    }
    Ok(restore)
}
