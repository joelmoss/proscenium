//! Ruby owns adoption, overrides and stale detection. The loader only chooses
//! the base directory for a package and enforces the selected installation.
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

pub(crate) struct Contexts {
    root: PathBuf,
    // The Gemfile's directory, which holds the contexts and the install. The
    // Rails root may be below it.
    project: PathBuf,
    gems: HashMap<PathBuf, Gem>,
    links: OnceLock<HashMap<PathBuf, String>>,
}

#[derive(Default)]
struct Gem {
    name: String,
    context: Option<PathBuf>,
    peers: OnceLock<HashSet<String>>,
}

#[derive(Deserialize)]
struct Manifest {
    #[serde(rename = "peerDependencies", default)]
    peers: HashMap<String, serde::de::IgnoredAny>,
}

impl Contexts {
    pub(crate) fn load(
        root: &Path,
        project_root: &Path,
        gems: &BTreeMap<String, PathBuf>,
        mapped: BTreeMap<String, PathBuf>,
    ) -> Result<Self, String> {
        let mut owners = HashMap::<PathBuf, Gem>::new();
        for (name, path) in gems {
            owners.entry(path.clone()).or_insert_with(|| Gem {
                name: name.clone(),
                ..Default::default()
            });
        }
        for (name, context) in mapped {
            let gem = gems
                .get(&name)
                .ok_or_else(|| format!("unknown mapped gem {name}"))?;
            let dir = project_root
                .join(context)
                .canonicalize()
                .map_err(|e| format!("context for {name}: {e}"))?;
            if !dir.starts_with(project_root) || !dir.join("package.json").is_file() {
                return Err(format!("invalid context for {name}"));
            }
            owners.get_mut(gem).unwrap().context = Some(dir);
        }
        Ok(Self {
            root: root.to_owned(),
            project: project_root.to_owned(),
            gems: owners,
            links: OnceLock::new(),
        })
    }

    pub(crate) fn check_install(&self) -> Result<(), String> {
        if self
            .project
            .join(".proscenium/installing")
            .try_exists()
            .map_err(|e| e.to_string())?
        {
            return Err("dependency installation in progress".into());
        }
        Ok(())
    }

    // Walking parents finds the most specific owner without scanning the
    // whole Ruby bundle for every edge. An app can itself be a bundled gem.
    pub(crate) fn owner(&self, file: &Path) -> Option<(&Path, &str)> {
        file.ancestors()
            .take_while(|p| *p != self.root)
            .find_map(|dir| {
                self.gems
                    .get_key_value(dir)
                    .map(|(root, gem)| (root.as_path(), gem.name.as_str()))
            })
    }

    /// The project root, for a file of a package installed there or in one of
    /// its contexts but outside the Rails root. Check this before `owner`: the
    /// project can itself be a bundled gem, which does not own these packages.
    pub(crate) fn project_modules(&self, file: &Path) -> Option<&Path> {
        if file.starts_with(&self.root) {
            return None;
        }
        let path = file.strip_prefix(&self.project).ok()?;
        let packages = match path.strip_prefix(".proscenium/packages") {
            Ok(path) => {
                let mut parts = path.components();
                parts.next()?;
                parts.as_path()
            }
            Err(_) => path,
        };
        let inside = packages.strip_prefix("node_modules").ok()?;
        (!inside.as_os_str().is_empty()).then_some(self.project.as_path())
    }

    // A pnpm link: dependency may live outside every Rails root. Authorize only the directory
    // explicitly declared by the app, and only while the installed link points to that directory.
    pub(crate) fn linked_package(&self, file: &Path) -> Option<(&Path, &str)> {
        let links = self.links.get_or_init(|| {
            let mut links = HashMap::new();
            let Ok(data) = std::fs::read(self.root.join("package.json")) else {
                return links;
            };
            let Ok(manifest) = serde_json::from_slice::<serde_json::Value>(&data) else {
                return links;
            };
            for section in ["dependencies", "devDependencies", "optionalDependencies"] {
                let Some(packages) = manifest[section].as_object() else {
                    continue;
                };
                for (name, spec) in packages {
                    let Some(path) = spec.as_str().and_then(|s| s.strip_prefix("link:")) else {
                        continue;
                    };
                    let parts = name.split('/');
                    if name.contains(['\\', ':'])
                        || parts.clone().any(|s| matches!(s, "" | "." | ".."))
                        || parts.count() != if name.starts_with('@') { 2 } else { 1 }
                    {
                        continue;
                    }
                    if let Ok(root) = self.root.join(path).canonicalize()
                        && !self.root.starts_with(&root)
                        && root.join("package.json").is_file()
                    {
                        links.entry(root).or_insert_with(|| name.clone());
                    }
                }
            }
            links
        });
        let (root, name) = file.ancestors().find_map(|p| links.get_key_value(p))?;
        let installed = self.root.join("node_modules").join(name);
        (installed.canonicalize().ok()? == *root).then_some((root, name))
    }

    pub(crate) fn package_base<'a>(
        &'a self,
        importer: &'a Path,
        request: &str,
        inputs: Option<&crate::inputs::Inputs>,
    ) -> Result<(&'a Path, Option<PathBuf>), String> {
        let dir = importer.parent().ok_or("missing importer directory")?;
        if dir
            .strip_prefix(&self.root)
            .is_ok_and(|p| p.iter().any(|s| s == "node_modules"))
            || self.project_modules(importer).is_some()
        {
            return Ok((dir, None));
        }
        // A gem above the Rails root does not own the app's files.
        let in_app = dir.starts_with(&self.root);
        let Some((root, gem)) = dir
            .ancestors()
            .take_while(|p| !in_app || p.starts_with(&self.root))
            .find_map(|p| self.gems.get(p).map(|g| (p, g)))
        else {
            return Ok((dir, None));
        };
        let mut parts = request.split('/');
        let first = parts.next().unwrap();
        let package = if first.starts_with('@') {
            let name = parts.next().ok_or("missing scoped package name")?;
            &request[..first.len() + 1 + name.len()]
        } else {
            first
        };
        if request.split(['/', '\\']).any(|p| p == ".." || p == ".") || package.is_empty() {
            return Err("invalid package request".into());
        }
        let installed = |p: &Path| {
            let candidate = p.join("node_modules").join(package);
            if let Some(inputs) = inputs {
                inputs.track(&candidate);
            }
            candidate
        };
        if let Some(context) = &gem.context {
            // Hoisted installs are valid. Do not retry a missing subpath against
            // another copy higher up when this context has its own package.
            let package_root = context
                .ancestors()
                .take_while(|p| p.starts_with(&self.project))
                .map(installed)
                .find(|p| p.is_dir())
                .ok_or("package missing from dependency context")?;
            return Ok((
                context,
                Some(package_root.canonicalize().map_err(|e| e.to_string())?),
            ));
        }
        let peers = gem.peers.get_or_init(|| {
            std::fs::read(root.join("package.json"))
                .ok()
                .and_then(|data| serde_json::from_slice::<Manifest>(&data).ok())
                .map(|m| m.peers.into_keys().collect())
                .unwrap_or_default()
        });
        // The app's packages may be hoisted to the project root.
        let mut app_dirs = self
            .root
            .ancestors()
            .take_while(|p| *p == self.root || p.starts_with(&self.project));
        if peers.contains(package) && app_dirs.any(|p| installed(p).is_dir()) {
            return Ok((&self.root, None));
        }
        for base in dir.ancestors().take_while(|p| p.starts_with(root)) {
            if installed(base).is_dir() {
                return Ok((base, None));
            }
        }
        Ok((&self.root, None))
    }
}
