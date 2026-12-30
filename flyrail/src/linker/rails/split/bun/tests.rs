use super::{Snapshot, module};
use crate::styles::tests::Dir;
use serde_json::{Value, json};

fn load(dir: &Dir, extra: &str) -> Snapshot {
    let config = format!(
        r#"{{"root":".","signing_key":"k","external":["bun:*","node:*"],
            "aliases":{{"react/jsx-runtime":"/runtime.js"}}{extra}}}"#
    );
    Snapshot::from_json(config.as_bytes(), &dir.0).unwrap()
}

fn emit(snapshot: &Snapshot, entry: &str, maps: bool) -> (String, Value) {
    let mut result: Value = serde_json::from_str(&module(snapshot, entry, maps).unwrap()).unwrap();
    let Value::String(code) = result["code"].take() else {
        panic!("expected code");
    };
    (code, result["imports"].take())
}

fn signed(snapshot: &Snapshot, logical: &str) -> String {
    snapshot.project().unwrap().module_url(logical).unwrap()
}

#[test]
fn every_import_leads_to_a_file_or_to_the_server() {
    let dir = Dir::new(
        "bun-imports",
        &[
            (
                "test/a.test.jsx",
                "import {test} from 'bun:test';import fs from 'node:fs';
                 import far from 'https://x.test/a.js';import near from '//x.test/b.js';
                 import b from '../lib/b.js';import s from '../lib/s.module.css';
                 import data from '../lib/data.json';import Icon from '../lib/icon.svg';
                 import t from 'proscenium/i18n';import r from './r.rjs?x=1#y';
                 const lazy=()=>import('../lib/lazy.mjs');
                 const any=name=>import(`../pages/${name}.js`);
                 test(<Icon/>,fs,far,near,b,s,data,t,r,lazy,any)",
            ),
            ("lib/b.js", "export {default} from './icon.svg'"),
            ("lib/lazy.mjs", "export default 1"),
            ("lib/s.module.css", ".s{color:red}"),
            ("lib/data.json", "{}"),
            ("lib/icon.svg", "<svg><g/></svg>"),
            ("pages/one.js", "export default 1"),
            ("pages/deep/two.js", "export default 2"),
            ("runtime.js", "export const jsx=1,jsxs=2"),
        ],
    );
    let snapshot = load(&dir, "");
    let (code, imports) = emit(&snapshot, "/test/a.test.jsx", false);
    let mut expected = json!({"/test/r.rjs?x=1#y": null});
    for file in [
        "lib/b.js",
        "lib/lazy.mjs",
        "pages/one.js",
        "pages/deep/two.js",
        "runtime.js",
    ] {
        expected[signed(&snapshot, &format!("/{file}"))] = json!(dir.0.join(file));
    }
    for logical in [
        "/lib/s.module.css",
        "/lib/data.json",
        "/lib/icon.svg",
        "/@proscenium/i18n",
    ] {
        expected[signed(&snapshot, logical)] = Value::Null;
    }
    assert_eq!(imports, expected);
    for specifier in imports.as_object().unwrap().keys() {
        assert!(code.contains(&format!("\"{specifier}\"")), "{code}");
    }

    // A generated module can have imports, and each one can be requested by its own name.
    let (_, imports) = emit(&snapshot, "/lib/icon.svg", true);
    assert_eq!(
        imports,
        json!({signed(&snapshot, "/runtime.js"): dir.0.join("runtime.js")})
    );
    let text = "/@proscenium/svg-text/lib/icon.svg";
    let (_, imports) = emit(&snapshot, "/lib/b.js", false);
    assert_eq!(imports, json!({signed(&snapshot, text): null}));
    let (code, imports) = emit(&snapshot, text, true);
    assert_eq!(code, r#"export default "<svg><g/></svg>";"#);
    assert_eq!(imports, json!({}));
}

#[test]
fn stylesheets_need_no_document() {
    let dir = Dir::new(
        "bun-css",
        &[
            ("a.js", "export default ()=>import('./b.js')"),
            ("b.js", "import './s.module.css'"),
            ("s.module.css", ".s{color:red}"),
        ],
    );
    // Without a signing key, the browser's module adds its own style element.
    let unsigned = Snapshot::from_json(br#"{"root":"."}"#, &dir.0).unwrap();
    for snapshot in [load(&dir, ""), unsigned] {
        for entry in ["/a.js", "/s.module.css"] {
            let (code, _) = emit(&snapshot, entry, true);
            assert!(!code.contains("document"), "{code}");
        }
        let (code, imports) = emit(&snapshot, "/s.module.css", false);
        assert!(code.contains("new Proxy("), "{code}");
        assert_eq!(imports, json!({}));
    }
}

#[test]
fn maps_are_inline_and_name_the_authored_source() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let source = "// one\nexport const long = () => import('./b.js')\n";
    let dir = Dir::new("bun-maps", &[("a.js", source), ("b.js", "x(1)")]);
    // The request decides, not the config.
    let snapshot = load(&dir, r#","source_maps":true"#);
    let (plain, _) = emit(&snapshot, "/a.js", false);
    assert!(!plain.contains("sourceMappingURL"), "{plain}");
    let (code, _) = emit(&snapshot, "/a.js", true);
    let (body, map) = code
        .split_once("\n//# sourceMappingURL=data:application/json;charset=utf-8;base64,")
        .unwrap();
    assert_eq!(body, plain);
    let map: Value = serde_json::from_slice(&STANDARD.decode(map.trim_end()).unwrap()).unwrap();
    assert_eq!(map["sources"], json!(["/a.js"]));
    assert_eq!(map["sourcesContent"], json!([source]));
    // The first token is at line 1, column 0 of the source.
    assert!(map["mappings"].as_str().unwrap().starts_with("AACA"));
}

#[test]
fn failures_name_the_module_and_the_request() {
    let dir = Dir::new(
        "bun-errors",
        &[("a.js", "import './missing.js'"), ("b.js", "x(1)")],
    );
    let snapshot = load(&dir, "");
    let error = module(&snapshot, "/a.js", true).unwrap_err().to_string();
    assert!(error.contains("/a.js: ./missing.js"), "{error}");
    // Another spelling of a path would be a second instance of the same module.
    for entry in ["b.js", "/b", "/./b.js", "/lib/../b.js"] {
        assert!(module(&snapshot, entry, true).is_err(), "{entry}");
    }
}
