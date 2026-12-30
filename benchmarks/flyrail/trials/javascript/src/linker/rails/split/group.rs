//! A closed static region can use the scope linker. Everything outside it keeps its native URL.
use super::{Snapshot, Source, url};
use crate::{
    Input, flyrail,
    linker::{Unit, assemble_ordered},
};
use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    error::Error,
};

struct Node {
    input: Input,
    unit: Option<Unit>,
    css: Option<String>,
    deps: Vec<usize>,
    parents: Vec<usize>,
    parent: Option<usize>,
}

fn style(css: &str) -> String {
    format!(
        "{{const s=document.createElement('style');s.textContent={};document.head.append(s)}}\n",
        serde_json::to_string(css).unwrap()
    )
}

// Compute the region in evaluation order. Any edge entering below the root would make a
// second copy observable. Keep the parent native in that case and try its children instead.
fn region(nodes: &[Node], root: usize, entries: &HashSet<usize>) -> Option<Vec<usize>> {
    let mut seen = HashSet::new();
    let mut order = Vec::new();
    let mut stack = vec![(root, false)];
    while let Some((id, done)) = stack.pop() {
        if done {
            order.push(id);
            continue;
        }
        if !seen.insert(id) {
            continue;
        }
        if id != root && entries.contains(&id) {
            return None;
        }
        nodes[id].unit.as_ref()?;
        stack.push((id, true));
        stack.extend(nodes[id].deps.iter().rev().map(|&dep| (dep, false)));
    }
    if order.len() == 1
        || order
            .iter()
            .any(|&id| id != root && nodes[id].parents.iter().any(|p| !seen.contains(p)))
    {
        return None;
    }
    Some(order)
}

fn link(nodes: &mut [Node], order: &[usize]) -> Result<String, String> {
    // Combine only consecutive sheets. An intervening module may read computed styles.
    let mut sheets = HashMap::new();
    let mut first = None;
    for &id in order {
        if let Some(css) = &nodes[id].css {
            let sheet = sheets
                .entry(*first.get_or_insert(id))
                .or_insert_with(String::new);
            sheet.push_str(css);
            sheet.push('\n');
        } else {
            first = None;
        }
    }
    let mut inputs = Vec::new();
    let mut units = Vec::new();
    for &id in order.iter().rev() {
        let node = &mut nodes[id];
        let mut input = Input {
            path: node.input.path.clone(),
            source: std::mem::take(&mut node.input.source),
        };
        let unit = if let Some(css) = sheets.remove(&id) {
            input.source.insert_str(0, &style(&css));
            flyrail::link(&input.source, false)?
        } else {
            node.unit.take().unwrap()
        };
        inputs.push(input);
        units.push(Ok(unit));
    }
    Ok(assemble_ordered(&inputs, units, true, |_| {})?.code)
}

pub(crate) fn compile(
    snapshot: &Snapshot,
    entries: Vec<String>,
) -> Result<BTreeMap<String, String>, Box<dyn Error>> {
    if entries.is_empty() {
        return Err("missing entry".into());
    }
    let project = snapshot.project()?;
    let mut ids = HashMap::new();
    let mut pending = VecDeque::new();
    for name in entries {
        let source = project.entry(&name)?;
        if !ids.contains_key(&source) {
            ids.insert(source.clone(), ids.len());
            pending.push_back((source, None::<usize>));
        }
    }
    let roots: HashSet<_> = (0..ids.len()).collect();
    let mut nodes: Vec<Node> = Vec::new();
    while let Some((file, parent)) = pending.pop_front() {
        let path = url(&project.logical(&file)?)?;
        let id = nodes.len();
        let mut deps = Vec::new();
        let mut css = None;
        let source = project
            .module(
                &file,
                |dep: Source| {
                    let next = ids.len();
                    let dep = *ids.entry(dep).or_insert_with_key(|key| {
                        pending.push_back((key.clone(), Some(id)));
                        next
                    });
                    deps.push(dep);
                },
                Some(&mut css),
            )
            .map_err(|error| {
                let mut chain = vec![error];
                let mut current = parent;
                while let Some(p) = current {
                    chain.push(nodes[p].input.path.clone());
                    current = nodes[p].parent;
                }
                chain.reverse();
                chain.join(" -> ")
            })?;
        // Native emission has already validated and resolved this module. The static linker
        // declines asynchronous, module-local and external constructs; retain native ESM there.
        let unit = flyrail::link(&source, false)
            .ok()
            .filter(|u| !u.records.isolated && u.records.requests.len() == deps.len());
        nodes.push(Node {
            input: Input { path, source },
            unit,
            css,
            deps,
            parents: Vec::new(),
            parent,
        });
    }
    for id in 0..nodes.len() {
        for index in 0..nodes[id].deps.len() {
            let dep = nodes[id].deps[index];
            nodes[dep].parents.push(id);
        }
    }
    let mut files = BTreeMap::new();
    let mut visited = HashSet::new();
    let mut queue: VecDeque<_> = (0..roots.len()).collect();
    while let Some(id) = queue.pop_front() {
        if !visited.insert(id) {
            continue;
        }
        let code = if let Some(order) = region(&nodes, id, &roots) {
            link(&mut nodes, &order)?
        } else {
            let node = &mut nodes[id];
            queue.extend(&node.deps);
            if let Some(css) = &node.css {
                node.input.source.insert_str(0, &style(css));
            }
            std::mem::take(&mut node.input.source)
        };
        files.insert(nodes[id].input.path.clone(), code);
    }
    Ok(files)
}
