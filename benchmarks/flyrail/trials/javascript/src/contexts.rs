//! Ruby owns adoption, overrides and stale detection. The loader only chooses
//! the base directory for a package and enforces the selected installation.
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

pub(crate) struct Contexts {
    root: PathBuf,
    gems: HashMap<PathBuf, Gem>,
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
        gems: &BTreeMap<String, PathBuf>,
        mapped: BTreeMap<String, PathBuf>,
    ) -> Result<Self, String> {
        if root.join(".proscenium/installing").exists() {
            return Err("dependency installation in progress".into());
        }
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
            let dir = root
                .join(context)
                .canonicalize()
                .map_err(|e| format!("context for {name}: {e}"))?;
            if !dir.starts_with(root) || !dir.join("package.json").is_file() {
                return Err(format!("invalid context for {name}"));
            }
            owners.get_mut(gem).unwrap().context = Some(dir);
        }
        Ok(Self {
            root: root.to_owned(),
            gems: owners,
        })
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

    pub(crate) fn package_base<'a>(
        &'a self,
        importer: &'a Path,
        request: &str,
    ) -> Result<(&'a Path, Option<PathBuf>), String> {
        let dir = importer.parent().ok_or("missing importer directory")?;
        if dir
            .strip_prefix(&self.root)
            .is_ok_and(|p| p.iter().any(|s| s == "node_modules"))
        {
            return Ok((dir, None));
        }
        let Some((root, gem)) = dir
            .ancestors()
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
        let installed = |p: &Path| p.join("node_modules").join(package);
        if let Some(context) = &gem.context {
            // Hoisted installs are valid. Do not retry a missing subpath against
            // another copy higher up when this context has its own package.
            let package_root = context
                .ancestors()
                .take_while(|p| p.starts_with(&self.root))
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
        if peers.contains(package) && installed(&self.root).is_dir() {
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
