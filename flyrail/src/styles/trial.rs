//! Standalone transform, without file discovery, Rails, JS linking or publication.
use super::{Resolver, Trace, compile_resolved, origins, syntax};
use std::path::{Path, PathBuf};

const ROOT: &str = "/app";

/// Names one file, and finds no others.
struct Standalone;

impl Resolver for Standalone {
    fn resolve(&self, _: &str, _: &str, _: &super::Inputs) -> Result<String, String> {
        Err("a standalone stylesheet has no other files".into())
    }

    fn path(&self, logical: &str) -> Result<PathBuf, String> {
        Ok(Path::new(ROOT).join(&logical[1..]))
    }

    fn external(&self, _: &str) -> bool {
        false
    }
}

#[cfg(feature = "profile")]
pub static PARSED_BYTES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

pub fn transform(path: &str, text: &str, maps: bool) -> impl Fn() -> (String, String, String) {
    let inputs = super::Inputs::default();
    let logical = format!("/{path}");
    let trace = if maps { Trace::Origins } else { Trace::Skip };
    move || {
        let app = Path::new(ROOT);
        let (js, style) =
            compile_resolved(&Standalone, &logical, text, app, &inputs, trace).unwrap();
        let map = if maps {
            origins::json(&style.css, &[&style])
        } else {
            String::new()
        };
        (style.css, map, js)
    }
}

pub fn tokenize(text: &str) -> usize {
    std::hint::black_box(syntax::parse(text)).len()
}
