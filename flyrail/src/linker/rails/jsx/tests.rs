use super::super::{Snapshot, split};
use super::pragma;
use crate::styles::tests::Dir;

const RUNTIME: &str = "export const jsx=1,jsxs=2,Fragment=3,jsxDEV=4;";

fn snapshot(dir: &Dir, config: &str) -> Snapshot {
    Snapshot::from_json(config.as_bytes(), &dir.0).unwrap()
}

fn module(snapshot: &Snapshot, entry: &str) -> String {
    split::module(snapshot, entry).unwrap()
}

fn group(snapshot: &Snapshot, entry: &str) -> String {
    let files = split::group::compile(snapshot, vec![entry.into()]).unwrap();
    files.into_values().collect()
}

fn assert_contains(code: &str, expected: &str) {
    assert!(code.contains(expected), "expected {expected} in {code}");
}

#[test]
fn reads_the_import_source_from_leading_comments() {
    for (source, expected) in [
        ("/** @jsxImportSource preact */ x", Some("preact")),
        ("/* @jsxImportSource preact*/ x", Some("preact")),
        (
            "// @jsxImportSource @emotion/react\r\nx",
            Some("@emotion/react"),
        ),
        (
            "/**\n * @jsxImportSource a\n */\n// @jsxImportSource b\nx",
            Some("b"),
        ),
        ("#!/usr/bin/env node\n/* @jsxImportSource a */", Some("a")),
        ("x /* @jsxImportSource preact */", None),
        ("'@jsxImportSource preact'", None),
        ("/* @jsxImportSource */ x", None),
        ("/* @jsxImportSource\n preact */ x", None),
        ("/* @jsxImportSources preact */ x", None),
        ("/* me@jsxImportSource preact */ x", None),
    ] {
        assert_eq!(pragma(source), expected, "{source}");
    }
}

#[test]
fn finds_the_nearest_config_file() {
    let configured = |source: &str| {
        format!("{{ // comment\n \"compilerOptions\": {{\"jsxImportSource\": \"{source}\",}},\n}}")
    };
    let dir = Dir::new(
        "jsx-config",
        &[
            ("tsconfig.json", &configured("project")),
            ("app/a.jsx", "export default <a/>"),
            (
                "app/named.jsx",
                "/** @jsxImportSource named */ export default <a/>",
            ),
            ("app/js/jsconfig.json", &configured("js")),
            ("app/js/deep/a.jsx", "export default <a/>"),
            ("app/both/jsconfig.json", &configured("js")),
            (
                "app/both/tsconfig.json",
                "{\"extends\": \"../../base.json\"}",
            ),
            ("app/both/a.jsx", "export default <a/>"),
            ("base.json", &configured("base")),
            // The nearest file applies even if it does not name a source.
            ("app/plain/tsconfig.json", "{}"),
            ("app/plain/a.jsx", "export default <a/>"),
            ("app/node_modules/pkg/tsconfig.json", &configured("pkg")),
            ("app/node_modules/pkg/a.jsx", "export default <a/>"),
            ("ui/a.jsx", "export default <a/>"),
        ],
    );
    let snap = snapshot(
        &dir,
        r#"{"root":"app","project_root":"..","gems":{"ui":"../ui"},
            "external":["project","named","js","base","react","pkg"]}"#,
    );
    for (entry, source) in [
        ("/a.jsx", "project"),
        ("/named.jsx", "named"),
        ("/js/deep/a.jsx", "js"),
        ("/both/a.jsx", "base"),
        ("/plain/a.jsx", "react"),
        ("/node_modules/pkg/a.jsx", "react"),
        ("/node_modules/@rubygems/ui/a.jsx", "react"),
    ] {
        let expected = format!("from\"{source}/jsx-runtime\"");
        assert_contains(&module(&snap, entry), &expected);
        assert_contains(&group(&snap, entry), &expected);
    }
}

#[test]
fn a_config_change_recompiles_unmodified_modules() {
    let dir = Dir::new(
        "jsx-cache",
        &[
            ("app/a.jsx", "export default <a/>"),
            ("one/jsx-runtime.js", RUNTIME),
            ("two/jsx-runtime.js", "export const jsx=9;"),
        ],
    );
    let config = r#"{"root":".","aliases":{
        "react/jsx-runtime":"/one/jsx-runtime.js","two/jsx-runtime":"/two/jsx-runtime.js"}}"#;
    let snap = snapshot(&dir, config);
    let files = |snap: &Snapshot| {
        let files = split::group::compile(snap, vec!["/app/a.jsx".into()]).unwrap();
        serde_json::to_string(&files).unwrap()
    };
    let _ = std::fs::remove_file(dir.0.join("app/tsconfig.json"));
    let react = files(&snap);
    assert_eq!(files(&snap), react);
    dir.write(
        "app/tsconfig.json",
        r#"{"compilerOptions":{"jsxImportSource":"two"}}"#,
    );
    let two = files(&snap);
    assert_ne!(two, react);
    assert_eq!(two, files(&snapshot(&dir, config)));
    std::fs::remove_file(dir.0.join("app/tsconfig.json")).unwrap();
    assert_eq!(files(&snap), react);
}

#[test]
fn development_reports_where_each_element_is_written() {
    let dir = Dir::new(
        "jsx-dev",
        &[(
            "a.jsx",
            "const s = '\u{1f600}', x = <A key=\"k\" b/>\r\n  export default <>{x}<i/></>",
        )],
    );
    let external = r#""root":".","external":["react"]"#;
    let dev = snapshot(&dir, &format!(r#"{{{external},"jsx_dev":true}}"#));
    for code in [module(&dev, "/a.jsx"), group(&dev, "/a.jsx")] {
        assert_contains(&code, "from\"react/jsx-dev-runtime\"");
        for expected in [
            "{b:!0},\"k\",!1,{fileName:\"/a.jsx\",lineNumber:1,columnNumber:21})",
            ",{},void 0,!1,{fileName:\"/a.jsx\",lineNumber:2,columnNumber:23})",
            "]},void 0,!0,{fileName:\"/a.jsx\",lineNumber:2,columnNumber:18})",
        ] {
            assert_contains(&code, expected);
        }
    }
    // Without the setting, the environment alone does not choose the development runtime.
    let plain = snapshot(&dir, &format!("{{{external}}}"));
    let code = module(&plain, "/a.jsx");
    assert_contains(&code, "from\"react/jsx-runtime\"");
    assert!(!code.contains("lineNumber"), "{code}");
}

#[test]
fn development_passes_a_key_after_a_spread_to_create_element() {
    let dir = Dir::new(
        "jsx-key",
        &[
            (
                "last.jsx",
                "export default p => <A {...p} key=\"k\">x{p.y}</A>",
            ),
            (
                "both.jsx",
                "export default p => <A key=\"a\" {...p} key=\"b\"/>",
            ),
            (
                "mixed.jsx",
                "export default p => <i><A {...p} key=\"k\"/></i>",
            ),
            ("runtime.js", RUNTIME),
            ("react.js", "export const createElement=5;"),
        ],
    );
    let external = snapshot(&dir, r#"{"root":".","jsx_dev":true,"external":["react"]}"#);
    let code = module(&external, "/last.jsx");
    assert_contains(&code, "import {createElement as ");
    assert_contains(&code, "from\"react\";");
    assert_contains(&code, "key:\"k\"},\"x\",p.y)");
    assert!(!code.contains("jsx-dev-runtime"), "{code}");
    // The third argument of createElement is a child, so it cannot take the separate key.
    let code = module(&external, "/both.jsx");
    assert_contains(&code, "key:\"b\"},\"a\",!1,");
    assert!(!code.contains("createElement"), "{code}");

    // Each import comes from its own module, also when they are linked into one file.
    let linked = snapshot(
        &dir,
        r#"{"root":".","jsx_dev":true,"aliases":{
            "react":"/react.js","react/jsx-dev-runtime":"/runtime.js"}}"#,
    );
    let code = group(&linked, "/mixed.jsx");
    assert!(!code.contains("import"), "{code}");
    let (runtime, react) = (code.find("=4").unwrap(), code.find("=5").unwrap());
    assert!(runtime < react, "{code}");
}
