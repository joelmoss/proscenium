//! Standalone transform, without file discovery, Rails, JS linking or publication.
use super::{Files, Trace, compiler, origins, syntax};
use std::path::Path;

#[cfg(feature = "profile")]
pub static PARSED_BYTES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

pub fn transform(path: &str, text: &str, maps: bool) -> impl Fn() -> (String, String, String) {
    let root = Path::new("/app");
    let inputs = super::Inputs::default();
    let real_root = root.to_owned();
    let trace = if maps { Trace::Origins } else { Trace::Skip };
    move || {
        let files = Files {
            app: root,
            root,
            real_root: real_root.clone(),
            prefix: "",
            inputs: &inputs,
        };
        let (js, style) = compiler::compile(&files, path, text, trace).unwrap();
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
