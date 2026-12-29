//! Assign names after pruning and before wiring imports. Count the spelling at every site
//! that will print it, even when the source used a different name through a reexport.
use super::{Module, Reachable, Scope, Target};
use crate::lexer::{cook, reserved};
use crate::linker::{DIGITS, FIRST, letter};
use std::borrow::Cow;
use std::cmp::Reverse;
use std::collections::HashSet;

pub(super) const RENAME: &str = "=(f,n)=>Object.defineProperty(f,'name',{value:n})";

#[derive(Clone, Copy, Default)]
struct Usage {
    count: usize,
    shadow: u64,
}

impl Usage {
    fn add(&mut self, other: Self) {
        self.count += other.count;
        self.shadow |= other.shadow;
    }
}

struct Weights {
    slots: Vec<Usage>,
    namespace: Usage,
    generator: Usage,
}

// An isolated module exposes getters on its generator. Its callers print the generator
// identifier, not the spelling of the binding inside it.
fn usage(weights: &mut [Weights], target: Target) -> &mut Usage {
    match target {
        Target::Namespace(id) => &mut weights[id].namespace,
        Target::Slot(id, _) if weights[id].generator.count > 0 => &mut weights[id].generator,
        Target::Slot(id, slot) => &mut weights[id].slots[slot],
    }
}

fn frequencies(graph: &[Module<'_>], reachable: &[Reachable]) -> Vec<Weights> {
    let mut weights: Vec<_> = graph
        .iter()
        .enumerate()
        .map(|(id, module)| {
            let unit = &module.unit;
            let mut slots = vec![Usage::default(); unit.sites.names.len()];
            for patch in &unit.sites.patches {
                let weight = &mut slots[patch.slot];
                weight.count += 1;
                weight.shadow |= patch.shadow;
            }
            if unit.records.isolated {
                for weight in &mut slots {
                    weight.count += 1;
                } // getter in the yield list
            }
            Weights {
                slots,
                namespace: Usage {
                    count: 1 + usize::from(id == 0),
                    shadow: 0,
                },
                generator: Usage {
                    count: if unit.records.isolated { 4 } else { 0 },
                    shadow: 0,
                },
            }
        })
        .collect();
    for (id, uses) in reachable.iter().enumerate() {
        for &(slot, target) in &uses.imports {
            let reads = std::mem::take(&mut weights[id].slots[slot]);
            usage(&mut weights, target).add(reads);
        }
        for (_, target) in uses.exports.iter().flatten() {
            usage(&mut weights, *target).count += 1;
        }
    }
    weights
}

fn single(name: &str) -> u64 {
    if name.len() == 1 {
        letter(name.as_bytes()[0])
    } else {
        0
    }
}

// Keep the original function spellings if they fit within the cost of the restoration
// calls and helper. Otherwise keep only the individually profitable ones.
fn preserve<'a>(
    graph: &'a [Module<'_>],
    reachable: &[Reachable],
    scopes: &mut [Scope],
    weights: &mut [Weights],
    blocked: &mut HashSet<Cow<'a, str>>,
) -> usize {
    let mut calls = 0;
    let mut candidates = Vec::new();
    let mut total = 0i64;
    for (id, module) in graph.iter().enumerate() {
        let unit = &module.unit;
        if unit.records.anonymous_function {
            let slot = unit.sites.names["*default*"];
            if reachable[id].live[slot] {
                calls += 1;
                usage(weights, Target::Slot(id, slot)).count += 1;
            }
        }
        if unit.records.isolated {
            continue;
        }
        for name in &unit.records.functions {
            let slot = unit.sites.names[name];
            if !reachable[id].live[slot] {
                continue;
            }
            let weight = &mut weights[id].slots[slot];
            if name.contains('\\')
                || weight.shadow & single(name) != 0
                || !blocked.insert(Cow::Borrowed(name.as_str()))
            {
                calls += 1;
                weight.count += 1;
                continue;
            }
            // Estimate the alternative with one-letter names for both helper and function.
            let saving = (name.len() + 8) as i64 - (name.len() as i64 - 1) * weight.count as i64;
            total += saving;
            candidates.push((id, slot, name, saving));
        }
    }
    if calls == 0 {
        total += ("const x;".len() + RENAME.len()) as i64;
    }
    for (id, slot, name, saving) in candidates {
        if total >= 0 || saving >= 0 {
            scopes[id].slots[slot].clone_from(name);
        } else {
            calls += 1;
            weights[id].slots[slot].count += 1;
        }
    }
    calls
}

// Enumerate longer identifiers by width. Unlike the first digit, later digits can be numeric.
fn longer(out: &mut String, next: &mut usize, blocked: &HashSet<Cow<'_, str>>) {
    loop {
        let mut n = *next;
        *next += 1;
        out.push(char::from(DIGITS[n % FIRST]));
        n /= FIRST;
        while n > 0 {
            n -= 1;
            out.push(char::from(DIGITS[n % DIGITS.len()]));
            n /= DIGITS.len();
        }
        if !reserved(out)
            && !matches!(out.as_str(), "async" | "using")
            && !blocked.contains(out.as_str())
        {
            return;
        }
        out.clear();
    }
}

pub(super) fn allocate(
    graph: &[Module<'_>],
    reachable: &[Reachable],
    scopes: &mut [Scope],
) -> Result<(String, String), String> {
    let mut blocked = HashSet::from([Cow::Borrowed("Object"), Cow::Borrowed("Symbol")]);
    for (module, scope) in graph.iter().zip(&mut *scopes) {
        let unit = &module.unit;
        for &(at, len) in &unit.sites.reserved {
            blocked.insert(cook(&unit.body[at..at + len])?);
        }
        if unit.records.isolated {
            for (name, &slot) in &unit.sites.names {
                if name != "*default*" && !unit.records.imports.contains_key(name) {
                    blocked.insert(cook(name)?);
                    scope.slots[slot].clone_from(name);
                }
            }
        }
    }
    let mut weights = frequencies(graph, reachable);
    let calls = preserve(graph, reachable, scopes, &mut weights, &mut blocked);
    let (mut namespace, mut rename) = (String::new(), String::new());
    let mut jobs = Vec::new();
    let mut namespaces = 0;
    for (scope, weights) in scopes.iter_mut().zip(weights) {
        for (name, weight) in scope.slots.iter_mut().zip(weights.slots) {
            if weight.count > 0 && name.is_empty() {
                jobs.push((name, weight));
            }
        }
        if let Some(name) = &mut scope.generator {
            jobs.push((name, weights.generator));
        }
        if let Some(name) = &mut scope.namespace {
            namespaces += 1;
            jobs.push((name, weights.namespace));
        }
    }
    jobs.push((
        &mut namespace,
        Usage {
            count: namespaces + 1,
            shadow: 0,
        },
    ));
    if calls > 0 {
        jobs.push((
            &mut rename,
            Usage {
                count: calls + 1,
                shadow: 0,
            },
        ));
    }

    // Equal counts retain graph and source order. A spelling blocked in one closure remains
    // available for a different binding whose reads cannot see that closure's locals.
    jobs.sort_by_key(|(_, weight)| Reverse(weight.count));
    let mut available = (1u64 << FIRST) - 1;
    for name in &blocked {
        available &= !single(name);
    }
    let mut next = FIRST;
    for (name, weight) in jobs {
        let choices = available & !weight.shadow;
        if choices == 0 {
            longer(name, &mut next, &blocked);
        } else {
            let bit = choices.trailing_zeros() as usize;
            name.push(char::from(DIGITS[bit]));
            available &= !(1 << bit);
        }
    }
    Ok((namespace, rename))
}
