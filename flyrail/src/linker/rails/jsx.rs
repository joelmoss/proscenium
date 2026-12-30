//! Choose the package that provides the JSX runtime of each module: a leading `@jsxImportSource`
//! comment, or else the nearest tsconfig.json or jsconfig.json, or else React.
use super::{Project, split::Source};
use crate::emit::{Jsx, REACT};
use crate::lexer::{LINE_ENDS, Lexer};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// The import source that the config files give each directory. Like the resolver's own cache, it
/// belongs to a single request.
pub(super) type ImportSources = Mutex<HashMap<PathBuf, String>>;

impl Project<'_> {
    pub(super) fn jsx(&self, source: &Source, input: &crate::Input) -> Result<Option<Jsx>, String> {
        let Source::File(file) = source else {
            return Ok(None);
        };
        if !input.path.ends_with(".jsx") {
            return Ok(None);
        }
        let named = pragma(&input.source).map(str::to_owned);
        Ok(Some(Jsx {
            pragma: named.is_some(),
            source: named.map_or_else(|| self.import_source(file), Ok)?.into(),
            dev: self.config.jsx_dev,
            file: input.path.clone(),
        }))
    }

    /// Whether the config files still give an unmodified module the same import source.
    pub(super) fn jsx_unchanged(&self, source: &Source, jsx: &Jsx) -> bool {
        let Source::File(file) = source else {
            return true;
        };
        jsx.pragma || self.import_source(file).is_ok_and(|s| s == jsx.source)
    }

    fn import_source(&self, file: &Path) -> Result<String, String> {
        let mut root = self.identity(file)?.0;
        // A package is published with its author's config file, which is not for its users.
        if file
            .strip_prefix(root)
            .is_ok_and(|path| path.iter().any(|part| part == "node_modules"))
        {
            return Ok(REACT.source.to_string());
        }
        // The app can be in a subdirectory of the project that configures it.
        if root == self.config.root && root.starts_with(&self.config.project_root) {
            root = &self.config.project_root;
        }
        self.directory_source(file.parent().ok_or("missing importer directory")?, root)
    }

    fn directory_source(&self, dir: &Path, root: &Path) -> Result<String, String> {
        if let Some(source) = self.import_sources.lock().unwrap().get(dir) {
            return Ok(source.clone());
        }
        let config = ["tsconfig.json", "jsconfig.json"]
            .into_iter()
            .map(|name| dir.join(name))
            .find(|path| path.is_file());
        let source = if let Some(path) = config {
            // The nearest config file is the only one that applies, except for what it extends.
            let config = self
                .resolver
                .resolve_tsconfig(&path)
                .map_err(|e| format!("{}: {e}", path.display()))?;
            let source = config.compiler_options.jsx_import_source.as_deref();
            source
                .filter(|source| !source.is_empty())
                .unwrap_or(&REACT.source)
                .to_owned()
        } else if dir == root {
            REACT.source.to_string()
        } else {
            self.directory_source(dir.parent().ok_or("missing importer directory")?, root)?
        };
        let mut sources = self.import_sources.lock().unwrap();
        sources.insert(dir.to_owned(), source.clone());
        Ok(source)
    }
}

// The last `@jsxImportSource` in the comments before the first token.
fn pragma(source: &str) -> Option<&str> {
    const NAME: &str = "@jsxImportSource";
    if !source.contains(NAME) {
        return None;
    }
    let comments = &source[..Lexer::new(source).ok()?.offset()];
    comments.rmatch_indices(NAME).find_map(|(at, _)| {
        if !comments[..at].ends_with(|c: char| c.is_whitespace() || matches!(c, '*' | '/')) {
            return None;
        }
        let value = comments[at + NAME.len()..].strip_prefix([' ', '\t'])?;
        let line = value.split(LINE_ENDS).next()?;
        line.split("*/").next()?.split_whitespace().next()
    })
}

#[cfg(test)]
mod tests;
