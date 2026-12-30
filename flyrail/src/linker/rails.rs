//! Opt-in file trial. Resolve each edge once, before the ordinary static linker sees it.
mod jsx;
pub(crate) mod split;
use super::{Input, Unit, assemble_ordered, flyrail};
use crate::{contexts::Contexts, emit::Environment, inputs::Inputs, styles};
use oxc_resolver::{
    Resolution, ResolveContext, ResolveError, ResolveOptions, Resolver, Restriction,
};
use rayon::prelude::*;
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::{error::Error, fs};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    root: PathBuf,
    #[serde(default)]
    signing_key: Option<String>,
    #[serde(default)]
    relative_modules: bool,
    #[serde(default)]
    source_maps: bool,
    #[serde(default = "development")]
    environment: String,
    #[serde(default)]
    env_vars: BTreeMap<String, String>,
    #[serde(default)]
    precompiled: bool,
    #[serde(default)]
    jsx_dev: bool,
    #[serde(default)]
    project_root: PathBuf,
    #[serde(default)]
    external: Vec<String>,
    #[serde(default)]
    aliases: BTreeMap<String, String>,
    #[serde(default)]
    gems: BTreeMap<String, PathBuf>,
    #[serde(default)]
    conditions: Vec<String>,
    #[serde(default)]
    contexts: BTreeMap<String, PathBuf>,
}

impl Config {
    fn environment(&self) -> Environment<'_> {
        Environment {
            name: &self.environment,
            vars: &self.env_vars,
            precompiled: self.precompiled,
        }
    }
}

fn development() -> String {
    "development".into()
}

pub(crate) struct Snapshot {
    cache: std::sync::Mutex<split::group::Cache>,
    sheets: split::sheets::Cache,
    config: Config,
    contexts: Contexts,
}

struct Project<'a> {
    config: &'a Config,
    contexts: &'a Contexts,
    resolver: Resolver,
    import_sources: jsx::ImportSources,
}

struct Asset {
    input: Input,
    unit: Unit,
    deps: Vec<split::Source>,
    css: Option<String>,
}

impl Snapshot {
    pub(crate) fn load(file: &Path) -> Result<Self, Box<dyn Error>> {
        Self::from_json(&fs::read(file)?, file.parent().unwrap())
    }

    pub(crate) fn from_json(json: &[u8], base: &Path) -> Result<Self, Box<dyn Error>> {
        let mut config: Config = serde_json::from_slice(json)?;
        config.root = base.join(&config.root).canonicalize()?;
        config.project_root = config.root.join(&config.project_root).canonicalize()?;
        for root in config.gems.values_mut() {
            *root = config.root.join(&*root).canonicalize()?;
        }
        let contexts = Contexts::load(
            &config.root,
            &config.project_root,
            &config.gems,
            config.contexts.clone(),
        )?;
        config
            .conditions
            .extend(["browser", "import", "proscenium"].map(String::from));
        Ok(Self {
            config,
            contexts,
            cache: Default::default(),
            sheets: Default::default(),
        })
    }

    pub(crate) fn resolve(&self, request: &str) -> Result<String, Box<dyn Error>> {
        let project = self.project()?;
        let file = project.locate(&self.config.root.join("index.js"), request)?;
        let (_, logical) = project.identity(&file)?;
        Ok(serde_json::to_string(&(logical, file))?)
    }

    // The config belongs to the app. The resolver caches files and missing lookups, so it
    // belongs to a single request. Clearing a shared resolver races other requests.
    fn project(&self) -> Result<Project<'_>, String> {
        self.contexts.check_install()?;
        let resolver = Resolver::new(ResolveOptions {
            condition_names: self.config.conditions.clone(),
            main_fields: ["module", "browser", "main"].map(String::from).into(),
            alias_fields: vec![vec!["browser".into()]],
            extensions: [".js", ".jsx", ".mjs", ".css"].map(String::from).into(),
            node_path: false,
            ..Default::default()
        });
        Ok(Project {
            config: &self.config,
            contexts: &self.contexts,
            resolver,
            import_sources: Default::default(),
        })
    }
}

impl Project<'_> {
    // Canonical paths deduplicate pnpm symlinks. Only logical names reach the map.
    fn identity<'a>(&'a self, file: &Path) -> Result<(&'a Path, String), String> {
        let (root, prefix) = if let Some(root) = self.contexts.project_modules(file) {
            (root, "/@project".to_string())
        } else if let Some((root, name)) = self.contexts.owner(file) {
            (root, format!("/node_modules/@rubygems/{name}"))
        } else if !file.starts_with(&self.config.root)
            && let Some((root, name)) = self.contexts.linked_package(file)
        {
            (root, format!("/node_modules/{name}"))
        } else {
            (self.config.root.as_path(), String::new())
        };
        let suffix = file
            .strip_prefix(root)
            .map_err(|_| "outside application and gem roots")?;
        let suffix = suffix
            .to_str()
            .ok_or("non-UTF8 asset path")?
            .replace(std::path::MAIN_SEPARATOR, "/");
        Ok((root, format!("{prefix}/{suffix}")))
    }

    fn locate(&self, importer: &Path, request: &str) -> Result<PathBuf, String> {
        self.find(importer, request, None)
    }

    // `css` holds the inputs of the stylesheet that makes the request, and selects the CSS rules.
    fn find(
        &self,
        importer: &Path,
        request: &str,
        css: Option<&Inputs>,
    ) -> Result<PathBuf, String> {
        let config = &self.config;
        let resolve = |base: &Path, request: &str| match css {
            Some(inputs) => self.resolve_css(base, request, inputs),
            None => self.resolver.resolve(base, request),
        };
        // This trial measures the entire graph in one output. `unbundle:` is
        // a delivery instruction, not part of a package or filesystem name.
        let request = request.strip_prefix("unbundle:").unwrap_or(request);
        let relative = request.starts_with("./") || request.starts_with("../");
        let alias = (!relative).then(|| config.aliases.get(request)).flatten();
        let target = alias.map_or(request, String::as_str);
        let target = target.strip_prefix("unbundle:").unwrap_or(target);
        let stripped = target.trim_start_matches('/');
        let gem = stripped
            .strip_prefix("node_modules/")
            .unwrap_or(stripped)
            .strip_prefix("@rubygems/");
        let result = if let Some(spec) = gem {
            let (name, rest) = spec.split_once('/').unwrap_or((spec, ""));
            let root = config
                .gems
                .get(name)
                .ok_or_else(|| format!("unknown gem {name}"))?;
            let found = resolve(root, &format!("./{rest}")).map_err(|e| e.to_string())?;
            if !found.path().starts_with(root) {
                return Err(format!("outside gem {name}"));
            }
            found
        } else if let Some(path) = target.strip_prefix("/@project/") {
            let found =
                resolve(&config.project_root, &format!("./{path}")).map_err(|e| e.to_string())?;
            self.contexts
                .project_modules(found.path())
                .ok_or("outside project packages")?;
            found
        } else if target.starts_with('/') {
            resolve(&config.root, &format!("./{stripped}")).map_err(|e| e.to_string())?
        } else {
            let dir = importer.parent().ok_or("missing importer directory")?;
            let relative = target.starts_with("./") || target.starts_with("../");
            // In CSS, `a.css` is the file beside the importer, or else a package.
            let beside = if css.is_none() || target.starts_with('#') {
                None
            } else if relative {
                Some(resolve(dir, target).map_err(|e| e.to_string())?)
            } else if alias.is_none() {
                match resolve(dir, &format!("./{target}")) {
                    Ok(found) => Some(found),
                    Err(
                        ResolveError::NotFound(_) | ResolveError::PackagePathNotExported { .. },
                    ) => None,
                    Err(error) => return Err(error.to_string()),
                }
            } else {
                None
            };
            if let Some(found) = beside {
                if !found.path().starts_with(self.identity(importer)?.0) {
                    return Err("outside the containing app or gem".into());
                }
                found
            } else {
                let (base, installed) = if relative || target.starts_with('#') {
                    (dir, None)
                } else {
                    self.contexts.package_base(importer, target, css)?
                };
                let found = resolve(base, target).map_err(|e| e.to_string())?;
                if installed.is_some_and(|dir| !found.path().starts_with(dir)) {
                    return Err("resolved outside context package".into());
                }
                found
            }
        };
        if result.query().is_some() || result.fragment().is_some() {
            return Err(format!("unsupported asset query: {request}"));
        }
        let path = result.path();
        let (_, logical) = self.identity(path)?;
        if let Some(alias) = config.aliases.get(&logical) {
            let alias = alias.strip_prefix("unbundle:").unwrap_or(alias);
            let replaced = resolve(
                &config.root,
                &format!("./{}", alias.trim_start_matches('/')),
            )
            .map_err(|e| e.to_string())?;
            self.identity(replaced.path())?;
            return Ok(replaced.path().to_owned());
        }
        Ok(path.to_owned())
    }

    // Resolves a path or package to a stylesheet, and tracks each path that decides the result.
    fn resolve_css(
        &self,
        base: &Path,
        request: &str,
        inputs: &Inputs,
    ) -> Result<Resolution, ResolveError> {
        let is_css = |path: &Path| path.extension().is_some_and(|ext| ext == "css");
        let conditions = self.config.conditions.iter();
        let options = ResolveOptions {
            condition_names: conditions
                .filter(|name| *name != "import")
                .cloned()
                .chain(["style".into()])
                .collect(),
            main_fields: ["style", "main"].map(String::from).into(),
            alias_fields: vec![vec!["browser".into()]],
            extensions: vec![".css".into()],
            // Skips a `main` that is a script, so that `index.css` is still found.
            restrictions: vec![Restriction::Fn(Arc::new(is_css))],
            node_path: false,
            ..Default::default()
        };
        if !inputs.is_recording() {
            return Resolver::new(options).resolve(base, request);
        }
        // A resolver reports a path only when it first reads it, so each attempt needs a new one.
        // Paths are known only after they are read. Resolve again until all of them were tracked
        // beforehand, or a write in between would go unnoticed.
        let mut tracked = HashSet::new();
        loop {
            let mut context = ResolveContext::default();
            let result = Resolver::new(options.clone()).resolve_with_context(
                base,
                request,
                None,
                &mut context,
            );
            let known = tracked.len();
            for path in context
                .file_dependencies
                .into_iter()
                .chain(context.missing_dependencies)
            {
                if !tracked.contains(&path) {
                    inputs.track(&path);
                    tracked.insert(path);
                }
            }
            if tracked.len() == known {
                return result;
            }
        }
    }

    fn read(&self, file: &Path, inputs: &Inputs) -> Result<(Input, Option<String>), String> {
        if file.extension().is_some_and(|ext| ext == "css") {
            let (path, source, style) = self.style(file, inputs, styles::Trace::Skip)?;
            return Ok((Input { path, source }, Some(style.css)));
        }
        let (_, path) = self.identity(&file)?;
        if file.extension().is_some_and(|ext| ext == "cjs") {
            return Err(format!("{path}: {}", super::COMMONJS));
        }
        if matches!(
            file.extension().and_then(|ext| ext.to_str()),
            Some("ts" | "tsx")
        ) {
            return Err(format!(
                "{path}: TypeScript is unsupported. Supply JavaScript (.js) or JSX (.jsx) instead"
            ));
        }
        inputs.resolved(file);
        let source = fs::read_to_string(&file).map_err(|e| format!("{path}: {e}"))?;
        let source = match file.extension().and_then(|ext| ext.to_str()) {
            Some("svg") => crate::svg::component(&source).map_err(|e| format!("{path}: {e}"))?,
            Some("json") => crate::json::compile(&source).map_err(|e| format!("{path}: {e}"))?,
            Some("js" | "jsx" | "mjs") => source,
            _ => return Err(format!("unsupported asset: {path}")),
        };
        Ok((Input { path, source }, None))
    }

    // The logical path, the JS facade and the CSS of a stylesheet.
    fn style(
        &self,
        file: &Path,
        inputs: &Inputs,
        trace: styles::Trace,
    ) -> Result<(String, String, styles::Style), String> {
        let (_, path) = self.identity(file)?;
        inputs.resolved(file);
        let source = fs::read_to_string(file).map_err(|e| format!("{path}: {e}"))?;
        let app = &self.config.root;
        let (js, style) = styles::compile_resolved(self, &path, &source, app, inputs, trace)?;
        Ok((path, js, style))
    }

    fn load_asset(&self, asset: split::Source) -> Result<Asset, String> {
        let (input, css) = self.input(&asset, &Default::default())?;
        let jsx = self.jsx(&asset, &input)?;
        let Input { path, source } = input;
        let mut unit = flyrail::link_group(
            &source,
            jsx.as_ref(),
            Some(self.config.environment()),
            path.ends_with(".js") || path.ends_with(".mjs") || path.ends_with(".jsx"),
            |_| Err("only static ES module dependencies can be bundled".into()),
        )
        .map_err(|e| format!("{path}: {e}"))?;
        let mut deps = Vec::with_capacity(unit.records.requests.len());
        for request in &mut unit.records.requests {
            let split::Source::File(file) = &asset else {
                unreachable!("generated modules have no imports")
            };
            let resolved = self
                .reject_remote_svg(file, request)
                .and_then(|()| self.target(file, request))
                .map_err(|e| format!("{path}: {request}: {e}"))?;
            *request = self.logical(&resolved)?;
            deps.push(resolved);
        }
        Ok(Asset {
            input: Input { path, source },
            unit,
            deps,
            css,
        })
    }
}

impl styles::Resolver for Project<'_> {
    fn resolve(&self, importer: &str, request: &str, inputs: &Inputs) -> Result<String, String> {
        let file = styles::Resolver::path(self, importer)?;
        let found = self.find(&file, request, Some(inputs))?;
        Ok(self.identity(&found)?.1)
    }

    // The inverse of `identity`.
    fn path(&self, logical: &str) -> Result<PathBuf, String> {
        let config = self.config;
        let gem = logical
            .strip_prefix("/node_modules/@rubygems/")
            .and_then(|spec| spec.split_once('/'))
            .and_then(|(name, rest)| Some((config.gems.get(name)?, rest)));
        let (root, rest) = if let Some(gem) = gem {
            gem
        } else if let Some(rest) = logical.strip_prefix("/@project/") {
            (&config.project_root, rest)
        } else {
            (&config.root, logical.trim_start_matches('/'))
        };
        let file = root
            .join(rest)
            .canonicalize()
            .map_err(|e| format!("{logical}: {e}"))?;
        if self.identity(&file)?.1 != logical {
            return Err(format!("{logical}: is not a canonical asset path"));
        }
        Ok(file)
    }

    fn external(&self, request: &str) -> bool {
        Project::external(self, request)
    }
}

pub(crate) fn build(config: &Path, entry: &str, output: &Path) -> Result<(), Box<dyn Error>> {
    if output.extension().is_none_or(|ext| ext != "js") {
        return Err("expected a .js output path".into());
    }
    let snapshot = Snapshot::load(config)?;
    let project = snapshot.project()?;
    let entry = project.entry(entry)?;
    let mut seen = HashSet::from([entry.clone()]);
    // Breadth-first discovery gives a shortest importer chain even through cycles.
    let mut pending = vec![(entry, None::<usize>)];
    let mut inputs: Vec<Input> = Vec::new();
    let mut parents: Vec<Option<usize>> = Vec::new();
    let mut units = Vec::new();
    let mut sheets = HashMap::new();
    while !pending.is_empty() {
        let batch: Vec<_> = std::mem::take(&mut pending)
            .into_par_iter()
            .map(|(file, parent)| (project.load_asset(file), parent))
            .collect();
        for (asset, parent) in batch {
            let Asset {
                input,
                unit,
                deps,
                css,
            } = asset.map_err(|error| {
                let mut chain = Vec::new();
                let mut next = parent;
                while let Some(id) = next {
                    chain.push(inputs[id].path.as_str());
                    next = parents[id];
                }
                chain.reverse();
                chain.push(&error);
                chain.join(" -> ")
            })?;
            parents.push(parent);
            for dep in deps {
                if seen.insert(dep.clone()) {
                    pending.push((dep, Some(inputs.len())));
                }
            }
            if let Some(css) = css {
                sheets.insert(input.path.clone(), css);
            }
            inputs.push(input);
            units.push(Ok(unit));
        }
    }
    let mut css = String::new();
    let mut bundle = assemble_ordered(&inputs, units, false, |path| {
        if let Some(sheet) = sheets.remove(path) {
            css.push_str(&sheet);
            css.push('\n');
        }
    })?;
    styles::check_imports(&css)?;
    bundle.map.finish(&bundle.code, true);
    let map = bundle.map.json(true)?;
    fs::write(output.with_added_extension("map"), map)?;
    fs::write(output.with_extension("css"), css)?;
    fs::write(output, bundle.code)?;
    println!("{}", bundle.modules);
    Ok(())
}
