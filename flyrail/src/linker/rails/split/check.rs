//! Check the native graph without writing assets or running application code.
use super::{Project, Request, Snapshot, Source, flyrail};
use serde::Serialize;
use std::collections::{HashMap, VecDeque};
use std::path::Path;

#[derive(Serialize)]
pub(crate) struct Report {
    modules: usize,
    pub(crate) failures: Vec<Failure>,
}

#[derive(Serialize)]
pub(crate) struct Failure {
    chain: Vec<String>,
    package: Option<String>,
    message: String,
}

// The nearest package.json can just be a nested module-type declaration.
fn package(file: &Path) -> Option<String> {
    for dir in file
        .ancestors()
        .skip(1)
        .take_while(|dir| !dir.ends_with("node_modules"))
    {
        let Ok(data) = std::fs::read(dir.join("package.json")) else {
            continue;
        };
        let Ok(json) = serde_json::from_slice::<serde_json::Value>(&data) else {
            continue;
        };
        if let (Some(name), Some(version)) = (json["name"].as_str(), json["version"].as_str()) {
            return Some(format!("{name}@{version}"));
        }
    }
    None
}

impl Project<'_> {
    fn inspect_module(
        &self,
        source: &Source,
        mut enqueue: impl FnMut(Source),
        problems: &mut Vec<String>,
    ) -> Result<(), String> {
        let Source::File(file) = source else {
            return crate::locales::compile(&self.config.root, &Default::default()).map(|_| ());
        };
        let (input, css) = self.read(file, &Default::default())?;
        if css.is_some() {
            return Ok(());
        }
        let jsx = input.path.ends_with(".jsx");
        let result = flyrail::native(
            &input.source,
            jsx,
            self.config.environment(),
            |request| {
                self.resolve_request(file, request, &mut enqueue, &mut None)
                    .or_else(|error| {
                        // The emitted text is discarded. Keep walking later requests in this file.
                        problems.push(error);
                        Ok(String::new())
                    })
            },
            None,
        );
        if let Err(error) = result {
            // A binding error (e.g. free require) can stop native emission before it visits
            // any dependencies. Recover independently parseable literal ESM edges only.
            if let Ok(edges) = flyrail::parse(&input.source, jsx) {
                for edge in edges {
                    if matches!(edge.kind, "static" | "dynamic")
                        && let Err(issue) = self.resolve_request(
                            file,
                            Request::Literal(&edge.path),
                            &mut enqueue,
                            &mut None,
                        )
                        && !problems.contains(&issue)
                    {
                        problems.push(issue);
                    }
                }
            }
            return Err(error);
        }
        Ok(())
    }
}

pub(crate) fn scan(
    snapshot: &Snapshot,
    entries: impl Iterator<Item = String>,
) -> Result<Report, String> {
    let project = snapshot.project()?;
    let mut parents = HashMap::new();
    let mut queue = VecDeque::new();
    let mut failures = Vec::new();
    for entry in entries {
        match project.entry(&entry) {
            Ok(source) => {
                if !parents.contains_key(&source) {
                    parents.insert(source.clone(), None);
                    queue.push_back(source);
                }
            }
            Err(message) => failures.push(Failure {
                chain: vec![entry],
                package: None,
                message,
            }),
        }
    }
    if queue.is_empty() && failures.is_empty() {
        return Err("expected check CONFIG ENTRY...".into());
    }
    while let Some(source) = queue.pop_front() {
        let mut problems = Vec::new();
        if let Err(message) = project.inspect_module(
            &source,
            |dep| {
                if !parents.contains_key(&dep) {
                    parents.insert(dep.clone(), Some(source.clone()));
                    queue.push_back(dep);
                }
            },
            &mut problems,
        ) {
            problems.push(message);
        }
        if problems.is_empty() {
            continue;
        }
        let mut chain = vec![project.logical(&source)?];
        let mut current = &source;
        while let Some(parent) = &parents[current] {
            chain.push(project.logical(parent)?);
            current = parent;
        }
        chain.reverse();
        let owner = match &source {
            Source::File(path) if path.iter().any(|part| part == "node_modules") => package(path),
            _ => None,
        };
        for message in problems {
            failures.push(Failure {
                chain: chain.clone(),
                package: owner.clone(),
                message,
            });
        }
    }
    Ok(Report {
        modules: parents.len(),
        failures,
    })
}
