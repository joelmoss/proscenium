//! Publish relative imports without tying unrelated pages to the same release.
use crate::flyrail;
use sha2::{Digest, Sha256};
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};

// Iterative Kosaraju, dependencies first. Cycles must agree on a version before any
// member's imports are written. Walking the reverse graph first gives that order.
fn components(edges: &[Vec<(usize, usize)>]) -> Vec<Vec<usize>> {
    let mut reverse = vec![Vec::new(); edges.len()];
    for (id, imports) in edges.iter().enumerate() {
        for &(_, target) in imports {
            reverse[target].push(id);
        }
    }
    let mut seen = vec![false; edges.len()];
    let mut finish = Vec::with_capacity(edges.len());
    let mut stack = Vec::new();
    for root in 0..edges.len() {
        stack.push((root, false));
        while let Some((id, done)) = stack.pop() {
            if done {
                finish.push(id);
            } else if !std::mem::replace(&mut seen[id], true) {
                stack.push((id, true));
                stack.extend(reverse[id].iter().map(|&parent| (parent, false)));
            }
        }
    }
    let mut groups = Vec::new();
    let mut pending = Vec::new();
    for root in finish.into_iter().rev() {
        if !seen[root] {
            continue;
        }
        let mut members = Vec::new();
        pending.push(root);
        while let Some(id) = pending.pop() {
            if std::mem::replace(&mut seen[id], false) {
                members.push(id);
                pending.extend(edges[id].iter().map(|&(_, target)| target));
            }
        }
        members.sort_unstable();
        groups.push(members);
    }
    groups
}

pub(super) fn publish(
    files: BTreeMap<String, String>,
    mut maps: HashMap<String, crate::sourcemap::OwnedMap>,
) -> Result<BTreeMap<String, String>, String> {
    let (names, bodies): (Vec<_>, Vec<_>) = files.into_iter().unzip();
    let ids: HashMap<_, _> = names
        .iter()
        .enumerate()
        .map(|(i, s)| (s.as_str(), i))
        .collect();
    // Read final static and dynamic operands, not the input graph: grouping, shaking and
    // template dispatch all change the edges. A matching string in application data is inert.
    let mut edges = vec![Vec::new(); names.len()];
    let mut eager = vec![Vec::new(); names.len()];
    for (id, body) in bodies.iter().enumerate() {
        if !body.contains(".mjs") {
            continue;
        }
        for edge in flyrail::parse(body, false)? {
            if edge.kind == "require" || !edge.path.starts_with("./") {
                continue;
            }
            let Cow::Borrowed(path) = edge.path else {
                return Err("escaped internal module URL".into());
            };
            let target = *ids
                .get(path)
                .ok_or_else(|| format!("missing published module: {path}"))?;
            let offset = path.as_ptr() as usize - body.as_ptr() as usize;
            edges[id].push((offset, target));
            if edge.kind == "static" {
                eager[id].push(target);
            }
        }
        edges[id].sort_unstable();
    }
    let mut versions = vec![String::new(); names.len()];
    for members in components(&edges) {
        let mut hash = Sha256::new();
        hash.update(b"flyrail/relative/v1");
        for &id in &members {
            hash.update(names[id].as_bytes());
            hash.update((bodies[id].len() as u64).to_le_bytes());
            hash.update(bodies[id].as_bytes());
            for &(_, target) in &edges[id] {
                // Internal edges are already represented by the logical URLs in the body.
                hash.update(versions[target].as_bytes());
            }
        }
        let version = format!("{:x}", hash.finalize());
        for id in members {
            versions[id].clone_from(&version);
        }
    }
    let mut output = BTreeMap::new();
    for (id, body) in bodies.into_iter().enumerate() {
        let mut rewritten = String::new();
        let mut cursor = 0;
        for &(offset, target) in &edges[id] {
            if versions[id] != versions[target] {
                rewritten.push_str(&body[cursor..offset]);
                rewritten.push_str("../");
                rewritten.push_str(&versions[target]);
                cursor = offset + 1;
            }
        }
        if let Some(mut map) = maps.remove(&names[id]) {
            crate::sourcemap::relocate::shift(
                &mut map,
                &body,
                edges[id]
                    .iter()
                    .filter(|&&(_, target)| versions[id] != versions[target])
                    .map(|&(offset, _)| (offset + 1, 66)),
            );
            output.insert(
                format!("/{}/{}.map", versions[id], &names[id][2..]),
                String::from_utf8(map.json(true).map_err(|e| e.to_string())?).unwrap(),
            );
        }
        let code = if cursor == 0 {
            body
        } else {
            rewritten.push_str(&body[cursor..]);
            rewritten
        };
        output.insert(format!("/{}/{}", versions[id], &names[id][2..]), code);
    }
    let mut imports = BTreeMap::new();
    for (id, targets) in eager.iter().enumerate() {
        if !targets.is_empty() {
            imports.insert(
                &names[id],
                targets.iter().map(|&t| &names[t]).collect::<Vec<_>>(),
            );
        }
    }
    if !imports.is_empty() {
        output.insert(
            "/imports.json".into(),
            serde_json::to_string(&imports).map_err(|e| e.to_string())?,
        );
    }
    Ok(output)
}
