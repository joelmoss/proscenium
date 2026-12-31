use super::{EMPTY, Snapshot, asset, bun, check, group, module};
use crate::styles::tests::Dir;
use serde_json::{Value, json};

const ENTRY: &str = "/node_modules/p/index.js";
const PACKAGE: &str = "app/node_modules/p/package.json";
const DISABLED: &str = r#"{"browser":{"fs":false,"./off.js":false}}"#;

fn package(name: &str, source: &str) -> Dir {
    Dir::new(
        name,
        &[
            (PACKAGE, DISABLED),
            ("app/node_modules/p/index.js", source),
            ("app/node_modules/p/off.js", "off()"),
            ("app/node_modules/p/real.js", "real()"),
        ],
    )
}

fn load(dir: &Dir, extra: &str) -> Snapshot {
    let config = format!(r#"{{"root":"app"{extra}}}"#);
    Snapshot::from_json(config.as_bytes(), &dir.0).unwrap()
}

fn grouped(snapshot: &Snapshot) -> String {
    let files = group::compile(snapshot, vec![ENTRY.into()]).unwrap();
    files.into_values().collect::<Vec<_>>().join("\n")
}

#[test]
fn disabled_modules_are_empty_in_every_build() {
    let dir = package(
        "disabled-builds",
        "import fs from 'fs';import * as off from './off';x(fs,off,()=>import('fs'))",
    );
    for extra in [
        "",
        r#","signing_key":"k""#,
        r#","relative_modules":true"#,
        r#","source_maps":true"#,
    ] {
        let snapshot = load(&dir, extra);
        let project = snapshot.project().unwrap();
        let url = project.module_url(EMPTY).unwrap();
        let code = module(&snapshot, ENTRY).unwrap();
        assert!(code.contains(&url) && !code.contains("\"fs\""), "{code}");

        // A worker that has only the URL must build the same module.
        let (code, _, map) = asset(&snapshot, EMPTY, false, true).unwrap();
        assert_eq!((code.as_str(), map), ("export default {}", None));
        assert_eq!(asset(&snapshot, EMPTY, true, false).unwrap().0, "");

        // The second build reuses the cached modules.
        for _ in 0..2 {
            let code = grouped(&snapshot);
            assert!(!code.contains("off()"), "{code}");
            assert!(!code.contains("\"fs\""), "{code}");
        }
        let entry = [ENTRY.to_owned()].into_iter();
        assert!(check::scan(&snapshot, entry).unwrap().failures.is_empty());
        let root = project.entry(ENTRY).unwrap();
        assert_eq!(project.sheet(root, &snapshot.sheets).unwrap(), "");

        let built = bun::module(&snapshot, ENTRY, false).unwrap();
        let built: Value = serde_json::from_str(&built).unwrap();
        assert_eq!(built["imports"], json!({url: null}));
        let built = bun::module(&snapshot, EMPTY, true).unwrap();
        let built: Value = serde_json::from_str(&built).unwrap();
        assert_eq!(built, json!({"code": "export default {}", "imports": {}}));
    }
}

#[test]
fn a_changed_mapping_replaces_the_cached_empty_module() {
    let dir = package("disabled-cache", "import 'fs';x(1)");
    let snapshot = load(&dir, "");
    assert!(!grouped(&snapshot).contains("real()"));
    dir.write(PACKAGE, r#"{"browser":{"fs":"./real.js"}}"#);
    assert!(grouped(&snapshot).contains("real()"));
    dir.write(PACKAGE, DISABLED);
    assert!(!grouped(&snapshot).contains("real()"));
    // Without a mapping, the package is missing again.
    dir.write(PACKAGE, "{}");
    let error = group::compile(&snapshot, vec![ENTRY.into()]).unwrap_err();
    assert!(error.to_string().contains("Cannot find module 'fs'"));
}

#[test]
fn importing_a_name_from_an_empty_module_is_an_error() {
    let dir = package("disabled-names", "import {readFile} from 'fs';x(readFile)");
    assert!(group::compile(&load(&dir, ""), vec![ENTRY.into()]).is_err());
}

#[test]
fn a_gem_can_disable_a_package() {
    let dir = Dir::new(
        "disabled-gem",
        &[
            ("app/a.js", ""),
            ("ui/package.json", r#"{"browser":{"fs":false}}"#),
            ("ui/a.js", "import 'fs';x(1)"),
            ("ui/b.js", "import 'path';x(1)"),
        ],
    );
    let snapshot = load(&dir, r#","gems":{"ui":"../ui"}"#);
    let code = module(&snapshot, "/node_modules/@rubygems/ui/a.js").unwrap();
    assert!(code.contains(EMPTY), "{code}");
    let error = module(&snapshot, "/node_modules/@rubygems/ui/b.js").unwrap_err();
    assert!(error.to_string().contains("'path'"), "{error}");
}
