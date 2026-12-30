//! A closed static region can use the scope linker. Everything outside it keeps its native URL.
use super::{Script, Snapshot, Source};
use crate::{
    Input,
    emit::Jsx,
    flyrail,
    linker::{Binding, Records, Sites, Unit, assemble_ordered},
};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque},
    error::Error,
};

#[derive(Default)]
pub(crate) struct Cache {
    modules: HashMap<Source, Cached>,
    groups: HashMap<String, (Vec<String>, Option<BTreeSet<String>>, Script)>,
}

struct Cached {
    unit: Option<crate::linker::Unit>,
    jsx: Option<Jsx>,
    native: Option<String>,
    inputs: crate::inputs::Inputs,
    locations: Vec<[usize; 2]>,
    raw: String,
    requests: Vec<String>,
    deps: Vec<Source>,
    lazy_urls: Vec<String>,
    code: String,
    css: Option<String>,
    eligible: bool,
    runtime: Option<usize>,
    opaque: bool,
    // A link consumes the Unit. Keep the names for warm builds whose other consumers changed.
    named: Vec<(usize, String)>,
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
            && old
                .jsx
                .as_ref()
                .is_none_or(|jsx| project.jsx_unchanged(source, jsx))
            && old.requests.len() == old.deps.len()
            && old
                .requests
                .iter()
                .zip(&old.deps)
                .all(|(request, dep)| match (source, dep) {
                    (_, Source::Locales) => request == "proscenium/i18n",
                    (Source::File(file), dep) => {
                        !request.is_empty() && project.target(file, request).as_ref() == Ok(dep)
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

    fn module(
        &mut self,
        project: &super::Project<'_>,
        source: &Source,
        mut enqueue: impl FnMut(Source),
    ) -> Result<String, String> {
        if let Some(code) = self.reuse(project, source, &mut enqueue) {
            return Ok(code);
        }
        let inputs = crate::inputs::Inputs::recording();
        let (input, css) = project.input(source, &inputs)?;
        let jsx = project.jsx(source, &input)?;
        let maps = project.config.source_maps && source.authored();
        let mut locations = Vec::new();
        let mut requests = Vec::new();
        let mut deps = Vec::new();
        // Link authored JS directly. Only native boundaries need the browser printer.
        let mut lazy_urls = Vec::new();
        let mut unit = flyrail::link_group(
            &input.source,
            jsx.as_ref(),
            Some(project.config.environment()),
            maps,
            |request| {
                let Source::File(file) = source else {
                    return Err("expected a file for a dynamic import".into());
                };
                if request == "proscenium/i18n" || project.browser_url(file, request)?.is_some() {
                    return Err("use the native resolver".into());
                }
                let dep = project.target(file, request)?;
                let url = project.module_url(&project.logical(&dep)?)?;
                requests.push(request.to_owned());
                deps.push(dep);
                lazy_urls.push(url.clone());
                Ok(url)
            },
        )
        .ok()
        .filter(|unit| {
            !unit.records.isolated
                && unit.records.requests.iter().all(|request| {
                    request != "proscenium/i18n"
                        && matches!(source, Source::File(file)
                            if matches!(project.browser_url(file, request), Ok(None)))
                })
        });
        let eligible = unit.is_some();
        // Only commit speculative edges if the whole module can be linked. A native fallback
        // discovers its own dependencies, possibly including computed imports.
        if eligible {
            for dep in &deps {
                enqueue(dep.clone());
            }
        } else {
            requests.clear();
            deps.clear();
            lazy_urls.clear();
        }
        let code = if let Some(unit) = &mut unit {
            if let Source::File(file) = source {
                for request in &mut unit.records.requests {
                    let dep = project
                        .target(file, request)
                        .map_err(|e| format!("{}: {request}: {e}", input.path))?;
                    let url = project.module_url(&project.logical(&dep)?)?;
                    requests.push(std::mem::replace(request, url));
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
                maps.then_some(&mut locations),
            )?
        };
        self.modules.insert(
            source.clone(),
            Cached {
                opaque: unit.as_ref().is_some_and(|u| {
                    !u.records.stars.is_empty()
                        || u.records
                            .imports
                            .values()
                            .chain(u.records.exports.values())
                            .any(|binding| matches!(binding, Binding::Namespace(_)))
                }),
                runtime: unit.as_ref().and_then(|u| u.records.runtime),
                named: unit
                    .iter()
                    .flat_map(|u| u.records.imports.values().chain(u.records.exports.values()))
                    .filter_map(|binding| match binding {
                        Binding::Named(index, name) => Some((*index, name.clone())),
                        _ => None,
                    })
                    .collect(),
                unit,
                jsx,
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
                lazy_urls,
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
    opaque: bool,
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

struct Region {
    order: Vec<usize>,
    imports: Vec<usize>,
}

// A shared dependency can stay native when it evaluates before all group bodies.
// Never lift it across effects, including CSS, or synthesize a namespace for it.
fn region(nodes: &[Node], root: usize, entries: &HashSet<usize>) -> Option<Region> {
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
        // A synthetic namespace must never stand in for the native entry namespace.
        if !nodes[id].eligible || nodes[id].deps.contains(&root) {
            return None;
        }
        stack.push((id, true));
        stack.extend(nodes[id].deps.iter().rev().map(|&dep| (dep, false)));
        // The implicit JSX imports evaluate first even though they occupy the last request slots.
        if let Some(runtime) = nodes[id].runtime {
            stack.extend(nodes[id].deps[runtime..].iter().rev().map(|&d| (d, false)));
        }
    }
    if order.len() == 1 {
        return None;
    }
    let mut outside = HashSet::new();
    for &id in order.iter().rev() {
        if id != root
            && (entries.contains(&id)
                || nodes[id]
                    .parents
                    .iter()
                    .any(|p| !seen.contains(p) || outside.contains(p)))
        {
            outside.insert(id);
        }
    }
    if outside.is_empty() {
        return Some(Region {
            order,
            imports: Vec::new(),
        });
    }
    let split = outside.len();
    if order.len() - split < 2 || !order[..split].iter().all(|id| outside.contains(id)) {
        return None;
    }
    // Back edges can cross the proposed cut even when postorder looks safe.
    if order[..split]
        .iter()
        .any(|&id| nodes[id].deps.iter().any(|d| !outside.contains(d)))
    {
        return None;
    }
    let mut imports = Vec::new();
    for &id in &order[split..] {
        for &dep in &nodes[id].deps {
            if outside.contains(&dep) {
                if nodes[id].opaque {
                    return None;
                }
                if !imports.contains(&dep) {
                    imports.push(dep);
                }
            }
        }
    }
    order.drain(..split);
    Some(Region { order, imports })
}

// Feed imported bindings through the normal slot allocator. The browser owns the
// live binding, including subsequent mutations and initialization checks.
fn boundary(path: &str, units: &[Result<Unit, String>]) -> Unit {
    let mut records = Records::default();
    let mut sites = Sites::default();
    let mut body = String::from("import{");
    for unit in units.iter().flatten() {
        let source = &unit.records;
        for binding in source.imports.values().chain(source.exports.values()) {
            if let Binding::Named(index, key) = binding
                && source.requests[*index] == path
                && !records.exports.contains_key(key)
            {
                let local = format!("*import{}*", records.exports.len());
                body.push_str(&serde_json::to_string(key).unwrap());
                body.push_str(" as ");
                sites.put(&mut body, &local, 0);
                body.push(',');
                records.exports.insert(key.clone(), Binding::Local(local));
            }
        }
    }
    body.push_str("}from");
    body.push_str(&serde_json::to_string(path).unwrap());
    Unit {
        records,
        sites,
        body,
        locations: Vec::new(),
    }
}

fn link(
    nodes: &mut [Node],
    order: &[usize],
    imports: &[usize],
    demand: Option<&BTreeSet<String>>,
    cache: &mut Cache,
    config: &crate::linker::rails::Config,
) -> Result<Script, String> {
    // Combine only consecutive sheets. An intervening module may read computed styles.
    let mut sheets = HashMap::new();
    let mut first = None;
    for &id in order {
        if let Some(css) = &nodes[id].css {
            // Browsers ignore an external import that follows the rules of another sheet.
            if css.contains("@import") {
                first = None;
            }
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
        let mut unit = if let Some(css) = sheets.remove(&id) {
            input.source.insert_str(0, &style(&css));
            flyrail::link_group(&input.source, None, None, false, |_| {
                Err("unexpected dynamic import in stylesheet facade".into())
            })?
        } else if let Some(unit) = original.unit.take() {
            unit
        } else {
            // A sibling changed after the previous link consumed this unit.
            let mut urls = original.lazy_urls.iter();
            let mut unit = flyrail::link_group(
                &input.source,
                original.jsx.as_ref(),
                Some(config.environment()),
                config.source_maps && node.file.authored(),
                |_| Ok(urls.next().unwrap().clone()),
            )?;
            for (request, &dep) in unit.records.requests.iter_mut().zip(&nodes[id].deps) {
                request.clone_from(&nodes[dep].input.path);
            }
            unit
        };
        if units.is_empty()
            && unit.records.stars.is_empty()
            && let Some(names) = demand
        {
            // Keep indirect exports for link-time validation, including missing exports.
            // Pruning local exports only changes the roots of the ordinary effect-aware trace.
            unit.records.exports.retain(|key, binding| {
                names.contains(key) || !matches!(binding, Binding::Local(_) | Binding::Default)
            });
        }
        inputs.push(input);
        units.push(Ok(unit));
    }
    for &id in imports {
        let path = nodes[id].input.path.clone();
        units.push(Ok(boundary(&path, &units)));
        inputs.push(Input {
            path,
            source: String::new(),
        });
    }
    let mut bundle = assemble_ordered(&inputs, units, true, |_| {})?;
    let map = if config.source_maps {
        bundle.map.finish(&bundle.code, true);
        let map = bundle.map.into_owned();
        (!map.mappings.is_empty()).then_some(map)
    } else {
        None
    };
    Ok(Script {
        code: bundle.code,
        map,
    })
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
    let entry_count = ids.len();
    let mut roots: HashSet<_> = (0..ids.len()).collect();
    let mut queue: VecDeque<_> = (0..ids.len()).collect();
    let mut nodes: Vec<Node> = Vec::new();
    while let Some((file, parent)) = pending.pop_front() {
        let path = project.module_url(&project.logical(&file)?)?;
        let id = nodes.len();
        let mut deps = Vec::new();
        let source = cache
            .module(&project, &file, |dep: Source| {
                let next = ids.len();
                let dep = *ids.entry(dep).or_insert_with_key(|key| {
                    pending.push_back((key.clone(), Some(id)));
                    next
                });
                deps.push(dep);
            })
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
        // Each lazy target needs its own native namespace, even if also imported eagerly.
        // Keep these edges out of static postorder, including for a warm cache hit.
        for target in deps.drain(..cached.lazy_urls.len()) {
            if roots.insert(target) {
                queue.push_back(target);
            }
        }
        nodes.push(Node {
            input: Input { path, source },
            file,
            eligible: cached.eligible,
            runtime: cached.runtime,
            opaque: cached.opaque,
            unchanged: cached.unchanged,
            css: if project.config.relative_modules {
                None
            } else {
                cached.css.clone()
            },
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
    let mut maps = HashMap::new();
    let mut visited = HashSet::new();
    while let Some(id) = queue.pop_front() {
        if !visited.insert(id) {
            continue;
        }
        // Entries and lazy targets expose their whole namespace. An opaque or native consumer
        // may also observe any export. Otherwise take the union across *all* importing groups.
        let node = &nodes[id];
        let demand = (!roots.contains(&id)
            && node.eligible
            && node.file.authored()
            && node
                .parents
                .iter()
                .all(|&p| nodes[p].eligible && !nodes[p].opaque))
        .then(|| {
            let mut names = BTreeSet::new();
            for &p in &node.parents {
                let parent = &nodes[p];
                for (index, name) in &cache.modules[&parent.file].named {
                    if parent.deps[*index] == id {
                        names.insert(name.clone());
                    }
                }
            }
            names
        });
        let plan = if demand.is_some() && node.deps.is_empty() {
            Some(Region {
                order: vec![id],
                imports: Vec::new(),
            })
        } else {
            region(&nodes, id, &roots)
        };
        let script = if let Some(Region { order, imports }) = plan {
            queue.extend(&imports);
            let members: Vec<_> = order.iter().map(|&i| nodes[i].input.path.clone()).collect();
            let path = nodes[id].input.path.clone();
            let code = if let Some((old, prior_demand, code)) = previous.remove(&path)
                && old == members
                && prior_demand == demand
                && order.iter().all(|&i| nodes[i].unchanged)
            {
                code
            } else {
                link(
                    &mut nodes,
                    &order,
                    &imports,
                    demand.as_ref(),
                    &mut cache,
                    project.config,
                )?
            };
            cache.groups.insert(path, (members, demand, code.clone()));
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
                            (project.config.source_maps && node.file.authored())
                                .then_some(&mut original.locations),
                        )?,
                    );
                    if !original.locations.is_empty() {
                        original.raw = input.source;
                    }
                }
                node.input
                    .source
                    .clone_from(original.native.as_ref().unwrap());
            }
            let map = if original.locations.is_empty() {
                None
            } else {
                let mut map = crate::sourcemap::SourceMap::default();
                map.queue(
                    &node.input.path,
                    &original.raw,
                    original.locations.clone(),
                    0,
                );
                map.finish(&node.input.source, false);
                Some(map.into_owned())
            };
            Script {
                code: std::mem::take(&mut node.input.source),
                map,
            }
        };
        let path = &nodes[id].input.path;
        if let Some(map) = script.map {
            maps.insert(path.clone(), map);
        }
        files.insert(path.clone(), script.code);
    }
    cache.modules.retain(|key, _| ids.contains_key(key));
    *snapshot.cache.lock().unwrap() = cache;
    let mut lookup = HashMap::new();
    if project.config.relative_modules || !maps.is_empty() {
        lookup.extend(
            nodes
                .iter()
                .map(|node| (node.input.path.as_str(), &node.file)),
        );
        for map in maps.values_mut() {
            for source in &mut map.sources {
                if let Some(file) = lookup.get(source.as_str()) {
                    *source = project.logical(file)?;
                }
            }
        }
    }
    if project.config.relative_modules {
        use sha2::{Digest, Sha256};
        let mut sheets = BTreeMap::new();
        let mut urls = HashMap::new();
        let mut extract = |path: &str| -> Result<Option<String>, String> {
            let Some(source) = lookup.get(path) else {
                return Ok(None);
            };
            if let Some(url) = urls.get(path) {
                return Ok(Clone::clone(url));
            }
            let (css, map) = if project.config.source_maps {
                let mut sheet = project.mapped_sheet((*source).clone(), &snapshot.sheets, true)?;
                // Direct CSS roots have no join separator. A lazy import still uses the
                // companion format, just like the ordinary sheet walk with maps disabled.
                if matches!(source, Source::File(file) if file.extension().is_some_and(|ext| ext == "css"))
                {
                    sheet.code.push('\n');
                }
                (sheet.code, sheet.map)
            } else {
                (project.sheet((*source).clone(), &snapshot.sheets)?, None)
            };
            let url = (!css.is_empty()).then(|| {
                // Identical CSS can have different origins. Keep companion identities stable
                // across map settings without sharing a map between unrelated roots.
                let digest = Sha256::new()
                    .chain_update(path)
                    .chain_update([0])
                    .chain_update(css.as_bytes())
                    .finalize();
                if let Some(map) = map {
                    sheets.insert(format!("/styles/{digest:x}.css.map"), map);
                }
                sheets.insert(format!("/styles/{digest:x}.css"), css);
                format!("../styles/{digest:x}.css")
            });
            urls.insert(path.to_owned(), url.clone());
            Ok(url)
        };
        let mut companions = Vec::new();
        for node in &nodes[..entry_count] {
            if let Some(url) = extract(&node.input.path)? {
                companions.push((node.input.path.clone(), url));
            }
        }
        for (name, code) in &mut files {
            super::sheets::gate(code, maps.get_mut(name), &mut extract)?;
        }
        files = super::versions::publish(files, maps)?;
        files.extend(sheets);
        if !companions.is_empty() {
            files.insert(
                "/companions.json".into(),
                serde_json::to_string(&companions)?,
            );
        }
    } else {
        for (name, map) in maps {
            let code = files.get_mut(&name).unwrap();
            *code = Script {
                code: std::mem::take(code),
                map: Some(map),
            }
            .inline()?;
        }
    }
    Ok(files)
}
