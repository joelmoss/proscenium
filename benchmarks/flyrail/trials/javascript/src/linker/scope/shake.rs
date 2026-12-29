//! Follow reads from module evaluation and the public entry namespace. Resolve
//! imports before discarding anything: even a dead import can fail to link.
use super::{Binding, Module, Resolution, keys, lookup, resolve};
use crate::linker::Unit;
use std::collections::HashSet;
use std::ops::Range;

#[derive(Clone, Copy)]
pub(super) enum Target {
    Slot(usize, usize),
    Namespace(usize),
}

fn target(graph: &[Module<'_>], owner: usize, local: Option<&str>) -> Target {
    match local {
        Some(name) => Target::Slot(owner, graph[owner].unit.sites.names[name]),
        None => Target::Namespace(owner),
    }
}

#[derive(Default)]
pub(super) struct Reachable {
    pub live: Vec<bool>,
    pub imports: Vec<(usize, Target)>,
    pub exports: Option<Vec<(String, Target)>>,
}

pub(super) fn trace(graph: &[Module<'_>]) -> Result<Vec<Reachable>, String> {
    let mut result = Vec::with_capacity(graph.len());
    let mut pending = vec![Target::Namespace(0)];
    let mut seen = HashSet::new();
    let mut dependencies = Vec::with_capacity(graph.len());
    for (id, module) in graph.iter().enumerate() {
        let unit = &module.unit;
        let sites = &unit.sites;
        let mut reachable = Reachable {
            live: vec![false; sites.names.len()],
            ..Reachable::default()
        };
        let mut edges = vec![Vec::new(); sites.names.len()];
        for (name, binding) in &unit.records.imports {
            let (owner, local) = resolve(graph, id, binding, &mut seen)?;
            if let Some(&slot) = sites.names.get(name) {
                let to = target(graph, owner, local);
                reachable.imports.push((slot, to));
                edges[slot].push(to);
            }
        }
        for b in unit.records.exports.values() {
            if matches!(b, Binding::Named(..)) {
                resolve(graph, id, b, &mut seen)?;
            }
        }

        // The declaration is always the first patch of a removable part. Reads
        // inside it matter only if its binding survives. Repeated var declarations
        // contribute to the same binding. Isolated generators expose every slot.
        let mut cursor = 0;
        let uses = |range: Range<usize>| {
            sites.patches[range]
                .iter()
                .map(|&(_, slot)| Target::Slot(id, slot))
        };
        if !unit.records.isolated {
            for part in &sites.parts {
                pending.extend(uses(cursor..part.patches.start));
                let slot = sites.patches[part.patches.start].1;
                edges[slot].extend(uses(part.patches.start + 1..part.patches.end));
                cursor = part.patches.end;
            }
        }
        pending.extend(uses(cursor..sites.patches.len()));
        dependencies.push(edges);
        result.push(reachable);
    }

    while let Some(root) = pending.pop() {
        match root {
            Target::Slot(id, slot) => {
                if !std::mem::replace(&mut result[id].live[slot], true) {
                    pending.append(&mut dependencies[id][slot]);
                }
            }
            Target::Namespace(id) if result[id].exports.is_none() => {
                let mut exports = Vec::new();
                for key in keys(graph, id) {
                    seen.clear();
                    if let Resolution::Found(owner, local) = lookup(graph, id, key, &mut seen) {
                        let to = target(graph, owner, local);
                        exports.push((key.to_owned(), to));
                        pending.push(to);
                    }
                }
                result[id].exports = Some(exports);
            }
            Target::Namespace(_) => {}
        }
    }
    Ok(result)
}

// Apply the same sorted deletions to text, patch offsets and source positions.
// Keep the original source and offsets intact for sourcesContent and stacks.
pub(super) fn prune(unit: &mut Unit, live: &[bool]) -> usize {
    let sites = &mut unit.sites;
    let mut dead = std::mem::take(&mut sites.parts);
    dead.retain(|part| !live[sites.patches[part.patches.start].1]);
    if dead.is_empty() {
        return 0;
    }
    let mut text = std::mem::take(&mut unit.body).into_bytes();
    let mut cursor = 0;
    let mut skipped = 0;
    for part in &dead {
        text.copy_within(cursor..part.bytes.start, cursor - skipped);
        skipped += part.bytes.len();
        cursor = part.bytes.end;
    }
    text.copy_within(cursor.., cursor - skipped);
    text.truncate(text.len() - skipped);
    unit.body = String::from_utf8(text).unwrap();

    let filter = || {
        let mut parts = dead.iter().peekable();
        let mut skipped = 0;
        move |offset: &mut usize| {
            while let Some(part) = parts.peek() {
                if *offset < part.bytes.start {
                    break;
                }
                if *offset < part.bytes.end {
                    return false;
                }
                skipped += part.bytes.len();
                parts.next();
            }
            *offset -= skipped;
            true
        }
    };
    let mut patches = filter();
    sites.patches.retain_mut(|(at, _)| patches(at));
    let mut reserved = filter();
    sites.reserved.retain_mut(|(at, _)| reserved(at));
    let mut locations = filter();
    unit.locations.retain_mut(|point| locations(&mut point[0]));
    dead.len()
}
