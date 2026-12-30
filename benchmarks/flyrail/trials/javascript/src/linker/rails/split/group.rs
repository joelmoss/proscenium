//! A closed static region can use the scope linker. Everything outside it keeps its native URL.
use super::{Snapshot, Source, url};
use crate::{Input, flyrail, linker::assemble_ordered};
use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    error::Error,
};

#[derive(Default)]
pub(crate) struct Cache {
    modules: HashMap<Source, Cached>,
    groups: HashMap<String, (Vec<String>, String)>,
}

struct Cached {
    unit: Option<crate::linker::Unit>,
    native: Option<String>,
    inputs: crate::inputs::Inputs,
    locations: Vec<[usize; 2]>,
    raw: String,
    requests: Vec<String>,
    deps: Vec<Source>,
    code: String,
    css: Option<String>,
    eligible: bool,
    runtime: Option<usize>,
    unchanged: bool,
}

impl Cache {
    pub(super) fn reuse(
        &mut self,
        project: &super::Project<'_>,
        source: &Source,
        mut enqueue: impl FnMut(Source),
    ) -> Option<String> {
        if let Some(old) = self.modules.get_mut(source)
            && old.inputs.fresh()
            && old.requests.len() == old.deps.len()
            && old
                .requests
                .iter()
                .zip(&old.deps)
                .all(|(request, dep)| match (source, dep) {
                    (_, Source::Locales) => request == "proscenium/i18n",
                    (Source::File(file), Source::File(path)) => {
                        !request.is_empty() && project.locate(file, request).as_ref() == Ok(path)
                    }
                    _ => false,
                })
        {
            old.unchanged = true;
            for dep in &old.deps {
                enqueue(dep.clone());
            }
            return Some(old.code.clone());
        }
        None
    }

    pub(super) fn emit(
        &mut self,
        project: &super::Project<'_>,
        source: &Source,
        input: Input,
        css: Option<String>,
        inputs: crate::inputs::Inputs,
        mut enqueue: impl FnMut(Source),
    ) -> Result<String, String> {
        let mut locations = Vec::new();
        let mut requests = Vec::new();
        let mut deps = Vec::new();
        // Link authored JS directly. Only native boundaries need the browser printer.
        let mut unit = flyrail::link_with_env(
            &input.source,
            input.path.ends_with(".jsx"),
            Some(&project.config.environment),
        )
        .ok()
        .filter(|unit| {
            !unit.records.isolated
                && unit
                    .records
                    .requests
                    .iter()
                    .all(|s| s != "proscenium/i18n" && !project.external(s))
        });
        let eligible = unit.is_some();
        let code = if let Some(unit) = &mut unit {
            if let Source::File(file) = source {
                for request in &mut unit.records.requests {
                    let path = project
                        .locate(file, request)
                        .map_err(|e| format!("{}: {request}: {e}", input.path))?;
                    requests.push(std::mem::replace(
                        request,
                        url(&project.identity(&path)?.1)?,
                    ));
                    let dep = Source::File(path);
                    deps.push(dep.clone());
                    enqueue(dep);
                }
            }
            input.source.clone()
        } else if css.is_some() {
            input.source.clone()
        } else {
            project.emit(
                source,
                &input,
                |dep| {
                    deps.push(dep.clone());
                    enqueue(dep);
                },
                Some(&mut requests),
                project.config.source_maps.then_some(&mut locations),
            )?
        };
        self.modules.insert(
            source.clone(),
            Cached {
                runtime: unit.as_ref().and_then(|u| u.records.runtime),
                unit,
                native: None,
                inputs,
                raw: if locations.is_empty() {
                    String::new()
                } else {
                    input.source
                },
                locations,
                requests,
                deps,
                code: code.clone(),
                css,
                eligible,
                unchanged: false,
            },
        );
        Ok(code)
    }
}

struct Node {
    file: Source,
    input: Input,
    eligible: bool,
    runtime: Option<usize>,
    unchanged: bool,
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
        // A synthetic namespace must never stand in for the native entry namespace.
        if !nodes[id].eligible || nodes[id].deps.contains(&root) {
            return None;
        }
        stack.push((id, true));
        stack.extend(nodes[id].deps.iter().rev().map(|&dep| (dep, false)));
        // The implicit JSX import evaluates first even though it occupies the last request slot.
        if let Some(runtime) = nodes[id].runtime {
            stack.push((nodes[id].deps[runtime], false));
        }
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

fn link(
    nodes: &mut [Node],
    order: &[usize],
    cache: &mut Cache,
    config: &crate::linker::rails::Config,
) -> Result<String, String> {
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
        let original = cache.modules.get_mut(&node.file).unwrap();
        let unit = if let Some(css) = sheets.remove(&id) {
            input.source.insert_str(0, &style(&css));
            flyrail::link(&input.source, false)?
        } else if let Some(unit) = original.unit.take() {
            unit
        } else {
            // A sibling changed after the previous link consumed this unit.
            let mut unit = flyrail::link_with_env(
                &input.source,
                input.path.ends_with(".jsx.mjs"),
                Some(&config.environment),
            )?;
            for (request, &dep) in unit.records.requests.iter_mut().zip(&nodes[id].deps) {
                request.clone_from(&nodes[dep].input.path);
            }
            unit
        };
        inputs.push(input);
        units.push(Ok(unit));
    }
    let mut bundle = assemble_ordered(&inputs, units, true, |_| {})?;
    if config.source_maps {
        bundle.map.finish(&bundle.code, false);
        crate::sourcemap::inline(&mut bundle.code, &bundle.map)?;
    }
    Ok(bundle.code)
}

pub(crate) fn compile(
    snapshot: &Snapshot,
    entries: Vec<String>,
) -> Result<BTreeMap<String, String>, Box<dyn Error>> {
    if entries.is_empty() {
        return Err("missing entry".into());
    }
    let project = snapshot.project()?;
    // Move the last generation out briefly. Concurrent builds may start cold, never wait on I/O
    // under the mutex, and only publish complete generations.
    let mut cache = std::mem::take(&mut *snapshot.cache.lock().unwrap());
    let mut previous = std::mem::take(&mut cache.groups);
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
                Some(&mut cache),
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
        let cached = &cache.modules[&file];
        nodes.push(Node {
            input: Input { path, source },
            file,
            eligible: cached.eligible,
            runtime: cached.runtime,
            unchanged: cached.unchanged,
            css: cached.css.clone(),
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
            let members: Vec<_> = order.iter().map(|&i| nodes[i].input.path.clone()).collect();
            let path = nodes[id].input.path.clone();
            let code = if let Some((old, code)) = previous.remove(&path)
                && old == members
                && order.iter().all(|&i| nodes[i].unchanged)
            {
                code
            } else {
                link(&mut nodes, &order, &mut cache, project.config)?
            };
            cache.groups.insert(path, (members, code.clone()));
            code
        } else {
            let node = &mut nodes[id];
            queue.extend(&node.deps);
            if let Some(css) = &node.css {
                node.input.source.insert_str(0, &style(css));
            }
            let original = cache.modules.get_mut(&node.file).unwrap();
            if node.eligible && node.css.is_none() {
                if original.native.is_none() {
                    let input = Input {
                        path: project.logical(&node.file)?,
                        source: std::mem::take(&mut node.input.source),
                    };
                    original.native = Some(
                        project.emit(
                            &node.file,
                            &input,
                            |_| {},
                            None,
                            project
                                .config
                                .source_maps
                                .then_some(&mut original.locations),
                        )?,
                    );
                    if project.config.source_maps {
                        original.raw = input.source;
                    }
                }
                node.input
                    .source
                    .clone_from(original.native.as_ref().unwrap());
            }
            if !original.locations.is_empty() {
                let mut map = crate::sourcemap::SourceMap::default();
                map.queue(
                    &node.input.path,
                    &original.raw,
                    original.locations.clone(),
                    0,
                );
                map.finish(&node.input.source, false);
                crate::sourcemap::inline(&mut node.input.source, &map)?;
            }
            std::mem::take(&mut node.input.source)
        };
        files.insert(nodes[id].input.path.clone(), code);
    }
    cache.modules.retain(|key, _| ids.contains_key(key));
    *snapshot.cache.lock().unwrap() = cache;
    Ok(files)
}
