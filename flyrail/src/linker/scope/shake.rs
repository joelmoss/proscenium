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
    // Class indices whose heritage must still be evaluated if the class is dead.
    guards: Vec<usize>,
}

// A completed class has a non-writable, non-configurable prototype data property.
// Ordinary functions do not have that guarantee. Visit the actual evaluation order,
// including statement order within a module, so a cycle never proves an early read safe.
fn heritage(
    graph: &[Module<'_>],
    order: &[usize],
    uses: &mut [Reachable],
    pending: &mut Vec<Target>,
) {
    let mut initialized = HashSet::new();
    for &id in order {
        let unit = &graph[id].unit;
        if unit.records.isolated {
            continue;
        }
        let slots = &unit.sites.names;
        for (index, class) in unit.records.classes.iter().enumerate() {
            if let Some(base) = &class.base {
                let slot = slots.get(base).copied();
                let target = slot.map(|slot| {
                    uses[id]
                        .imports
                        .iter()
                        .find(|(local, _)| *local == slot)
                        .map_or(Target::Slot(id, slot), |&(_, target)| target)
                });
                if !matches!(target, Some(Target::Slot(owner, binding)) if initialized.contains(&(owner, binding)))
                {
                    // Keep the original extends expression, not just the read: it can throw
                    // or invoke a proxy's prototype trap. Methods and instance fields need
                    // not keep their own dependencies alive until the class itself is used.
                    if class.body.is_empty() {
                        pending.push(Target::Slot(id, slots[&class.name]));
                    } else {
                        uses[id].guards.push(index);
                        if let Some(slot) = slot {
                            pending.push(Target::Slot(id, slot));
                        }
                    }
                }
            }
            if !class.written {
                initialized.insert((id, slots[&class.name]));
            }
        }
    }
}

pub(super) fn trace(graph: &[Module<'_>], order: &[usize]) -> Result<Vec<Reachable>, String> {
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
                .map(|patch| Target::Slot(id, patch.slot))
        };
        if !unit.records.isolated {
            for part in &sites.parts {
                pending.extend(uses(cursor..part.patches.start));
                let slot = sites.patches[part.patches.start].slot;
                edges[slot].extend(uses(part.patches.start + 1..part.patches.end));
                cursor = part.patches.end;
            }
        }
        pending.extend(uses(cursor..sites.patches.len()));
        dependencies.push(edges);
        result.push(reachable);
    }

    heritage(graph, order, &mut result, &mut pending);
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
pub(super) fn prune(unit: &mut Unit, uses: &mut Reachable) -> (usize, usize) {
    let sites = &mut unit.sites;
    let mut dead = std::mem::take(&mut sites.parts);
    for &index in &uses.guards {
        let class = &unit.records.classes[index];
        dead[class.part].bytes = class.body.clone();
    }
    dead.retain(|part| !uses.live[sites.patches[part.patches.start].slot]);
    let removed = dead.len();
    // Keep each declaration independently removable. Only join neighbours that both
    // survived, then shift source positions and patches in the same pass as pruning.
    let mut next_dead = 0;
    let mut previous_live = false;
    for &(at, width, adjacent) in &sites.declarations {
        while next_dead < removed && dead[next_dead].bytes.end <= at {
            next_dead += 1;
        }
        let live = next_dead == removed || at < dead[next_dead].bytes.start;
        if adjacent && previous_live && live {
            debug_assert_eq!(unit.body.as_bytes()[at - 1], b';');
            unit.body.replace_range(at - 1..at, ",");
            let end = at + width;
            let space = usize::from(unit.body.as_bytes().get(end) == Some(&b' '));
            dead.push(super::super::Part {
                bytes: at..end + space,
                patches: 0..0,
            });
        }
        previous_live = live;
    }
    if removed != 0 && dead.len() > removed {
        dead.sort_unstable_by_key(|part| part.bytes.start);
    }
    if dead.is_empty() {
        return (0, 0);
    }
    // Give a surviving header a slot without tracing the now discarded body.
    let mut trimmed = 0;
    for &index in &uses.guards {
        let class = &unit.records.classes[index];
        let slot = sites.names[&class.name];
        if !uses.live[slot] {
            uses.live[slot] = true;
            trimmed += 1;
        }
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
    sites.patches.retain_mut(|patch| patches(&mut patch.offset));
    let mut reserved = filter();
    sites.reserved.retain_mut(|(at, _)| reserved(at));
    let mut locations = filter();
    unit.locations.retain_mut(|point| locations(&mut point[0]));
    (removed - trimmed, trimmed)
}
