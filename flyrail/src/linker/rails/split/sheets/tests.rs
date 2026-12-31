use super::super::Snapshot;
use crate::styles::Sheet;
use crate::styles::tests::{Dir, assert_rules};

fn snapshot(dir: &Dir, production: bool) -> Snapshot {
    let config = format!(r#"{{"root":".","relative_modules":{production}}}"#);
    Snapshot::from_json(config.as_bytes(), &dir.0).unwrap()
}

fn mapped(snapshot: &Snapshot, entry: &str, maps: bool) -> Sheet {
    let project = snapshot.project().unwrap();
    let root = project.entry(entry).unwrap();
    project.mapped_sheet(root, &snapshot.sheets, maps).unwrap()
}

fn plain(snapshot: &Snapshot, entry: &str) -> String {
    let project = snapshot.project().unwrap();
    let root = project.entry(entry).unwrap();
    project.sheet(root, &snapshot.sheets).unwrap()
}

#[test]
fn joins_stylesheets_the_same_way_cold_and_warm() {
    let dir = Dir::new(
        "sheets",
        &[
            ("index.js", "import './a.css'; import './b.css';"),
            ("a.css", "@import './c.css'; .a{color:red}"),
            ("b.css", "@import './c.css'; .b{color:red}"),
            ("c.css", ".c{color:red}"),
        ],
    );
    let warm = snapshot(&dir, false);
    let code = plain(&warm, "/index.js");
    let without = mapped(&warm, "/index.js", false);
    assert!(without.map.is_none());

    // The first request caches no origins, so this one has to add them.
    let with = mapped(&warm, "/index.js", true);
    let cold = mapped(&snapshot(&dir, false), "/index.js", true);
    for sheet in [&without, &with, &cold] {
        assert_eq!(sheet.code, code);
        assert_eq!(sheet.revision, without.revision);
    }
    assert_eq!(with.map, cold.map);
    assert_rules(
        &with,
        &[
            (".c{", "/c.css", ".c{"),
            ("color:", "/c.css", "color:"),
            (".a{", "/a.css", ".a{"),
            ("color:", "/a.css", "color:"),
            (".c{", "/c.css", ".c{"),
            ("color:", "/c.css", "color:"),
            (".b{", "/b.css", ".b{"),
            ("color:", "/b.css", "color:"),
        ],
    );
    let map: serde_json::Value = serde_json::from_str(with.map.as_ref().unwrap()).unwrap();
    assert_eq!(map["sources"].as_array().unwrap().len(), 3);

    dir.write("c.css", "/* moved */ .c{color:red}");
    let changed = mapped(&warm, "/index.js", true);
    assert_eq!(changed.code, code);
    assert_ne!(changed.revision, with.revision);
    assert_ne!(changed.map, with.map);
}

#[test]
fn css_imports_use_the_importers_package_context_and_logical_path() {
    let dir = Dir::new(
        "css-context",
        &[
            ("app/index.js", "import 'theme'"),
            (
                "app/main.css",
                "@import 'palette'; @import 'kit'; .card{@mixin ring from url('@rubygems/ui/ring')}",
            ),
            ("app/node_modules/palette/index.css", ".app{color:blue}"),
            ("app/.proscenium/packages/ui/package.json", "{}"),
            (
                "app/.proscenium/packages/ui/node_modules/palette/package.json",
                r#"{"exports":{"style":"./tokens.css","default":"./script.js"}}"#,
            ),
            (
                "app/.proscenium/packages/ui/node_modules/palette/tokens.css",
                ".gem{color:red}",
            ),
            (
                "ui/theme/index.css",
                "@import 'palette'; .icon{background:url(./icon.svg)}",
            ),
            ("ui/ring.css", "@define-mixin ring {outline:solid}"),
        ],
    );
    for published in [false, true] {
        let config = serde_json::json!({
            "root": "app",
            "relative_modules": published,
            "gems": {"ui": "../ui"},
            "contexts": {"ui": ".proscenium/packages/ui"},
            "aliases": {"theme": "/main.css", "kit": "@rubygems/ui/theme"}
        });
        let snap = Snapshot::from_json(config.to_string().as_bytes(), &dir.0).unwrap();
        let sheet = mapped(&snap, "/index.js", true);
        assert!(
            sheet.code.starts_with(".app{color:blue}.gem{color:red}"),
            "{}",
            sheet.code
        );
        assert!(
            sheet
                .code
                .contains("/node_modules/@rubygems/ui/theme/icon.svg")
        );
        assert!(sheet.code.contains(".card{outline:solid}"));
        let map: serde_json::Value = serde_json::from_str(sheet.map.as_ref().unwrap()).unwrap();
        let sources = map["sources"].as_array().unwrap();
        for logical in [
            "/node_modules/palette/index.css",
            "/node_modules/@rubygems/ui/theme/index.css",
            "/.proscenium/packages/ui/node_modules/palette/tokens.css",
            "/node_modules/@rubygems/ui/ring.css",
        ] {
            assert!(sources.iter().any(|s| s == logical), "{sources:?}");
        }
        assert_eq!(sheet.code.trim(), plain(&snap, "/main.css").trim());
    }
}

#[test]
fn explicit_gem_imports_do_not_allow_relative_traversal() {
    let dir = Dir::new(
        "css-containment",
        &[
            ("app/main.css", "@import '@rubygems/ui/base';"),
            ("ui/base.css", "@import '../private.css';"),
            ("private.css", ".private{display:block}"),
        ],
    );
    let snap = Snapshot::from_json(br#"{"root":"app","gems":{"ui":"../ui"}}"#, &dir.0).unwrap();
    let project = snap.project().unwrap();
    let root = project.entry("/main.css").unwrap();
    let error = project.sheet(root, &snap.sheets).unwrap_err();
    assert!(
        error.contains("private.css") || error.contains("outside"),
        "{error}"
    );
}

#[test]
fn configured_css_externals_stay_in_the_browser() {
    let dir = Dir::new(
        "css-external",
        &[("main.css", "@import '/vendor/brand.css' print;")],
    );
    let snap = Snapshot::from_json(br#"{"root":".","external":["/vendor/*"]}"#, &dir.0).unwrap();
    let css = plain(&snap, "/main.css");
    assert!(css.contains("@import") && css.contains("/vendor/brand.css") && css.contains("print"));
}

#[test]
fn warm_css_resolution_tracks_higher_priority_files_and_package_metadata() {
    let dir = Dir::new(
        "css-precedence",
        &[
            ("main.css", "@import './theme'; @import 'palette';"),
            ("theme/index.css", ".index{color:red}"),
            (
                "node_modules/palette/package.json",
                r#"{"style":"./a.css"}"#,
            ),
            ("node_modules/palette/a.css", ".a{color:red}"),
            ("node_modules/palette/b.css", ".b{color:green}"),
        ],
    );
    let snap = snapshot(&dir, false);
    let before = plain(&snap, "/main.css");
    assert!(
        before.contains(".index{") && before.contains(".a{"),
        "{before}"
    );
    dir.write("theme.css", ".file{color:blue}");
    dir.write(
        "node_modules/palette/package.json",
        r#"{"style":"./b.css"}"#,
    );
    let after = plain(&snap, "/main.css");
    assert!(after.contains(".file{") && after.contains(".b{"), "{after}");
    assert_eq!(after, plain(&snapshot(&dir, false), "/main.css"));
}

#[test]
fn scripts_and_styles_select_distinct_exports_even_on_a_warm_graph() {
    let dir = Dir::new(
        "dual-package",
        &[
            ("main.js", "import 'kit';import './main.css'"),
            ("main.css", "@import 'kit';"),
            (
                "node_modules/kit/package.json",
                r#"{"exports":{"import":"./a.js","style":"./b.css"}}"#,
            ),
            ("node_modules/kit/a.js", "import './a.css'"),
            ("node_modules/kit/a.css", ".a{color:red}"),
            ("node_modules/kit/b.css", ".b{color:blue}"),
            ("node_modules/kit/c.css", ".c{color:black}"),
        ],
    );
    let snap = snapshot(&dir, false);
    let before = plain(&snap, "/main.js");
    assert!(before.contains(".a{") && before.contains(".b{"), "{before}");
    dir.write(
        "node_modules/kit/package.json",
        r#"{"exports":{"import":"./a.js","style":"./c.css"}}"#,
    );
    let after = plain(&snap, "/main.js");
    assert!(after.contains(".c{") && !after.contains(".b{"), "{after}");
    assert_eq!(after, plain(&snapshot(&dir, false), "/main.js"));
}

#[test]
fn only_a_standalone_production_stylesheet_omits_the_last_newline() {
    let dir = Dir::new(
        "newline",
        &[
            ("index.js", "import './a.css';"),
            ("a.css", ".a{color:red}"),
        ],
    );
    let development = snapshot(&dir, false);
    let production = snapshot(&dir, true);
    assert_eq!(mapped(&development, "/a.css", true).code, ".a{color:red}\n");
    assert_eq!(
        mapped(&production, "/index.js", true).code,
        ".a{color:red}\n"
    );
    let standalone = mapped(&production, "/a.css", true);
    assert_eq!(standalone.code, ".a{color:red}");
    assert_rules(
        &standalone,
        &[(".a{", "/a.css", ".a{"), ("color:", "/a.css", "color:")],
    );
}

#[test]
fn joins_external_imports_only_while_they_lead() {
    let dir = Dir::new(
        "joined-imports",
        &[
            (
                "good.js",
                "import './layers.css'; import './a.css'; import './b.css';",
            ),
            ("bad.js", "import './b.css'; import './a.css';"),
            ("layers.css", "@layer x;"),
            ("a.css", "/*! license */ @import 'https://x.test/a.css';"),
            (
                "b.css",
                "@import 'https://x.test/b.css'; .b{content:'@import'}",
            ),
        ],
    );
    let production = snapshot(&dir, true);
    let good = mapped(&production, "/good.js", true);
    assert_eq!(good.code, plain(&production, "/good.js"));
    let a = good.code.find("@import 'https://x.test/a.css'").unwrap();
    let b = good.code.find("@import 'https://x.test/b.css'").unwrap();
    assert!(a < b, "{}", good.code);

    let project = production.project().unwrap();
    let root = || project.entry("/bad.js").unwrap();
    let errors = [
        project.sheet(root(), &production.sheets).err(),
        project.mapped_sheet(root(), &production.sheets, true).err(),
    ];
    for error in errors {
        let error = error.expect("the import comes after a rule");
        assert!(
            error.contains("`@import 'https://x.test/a.css'`"),
            "{error}"
        );
    }
}

#[test]
fn grouped_modules_start_a_new_style_element_for_an_external_import() {
    let dir = Dir::new(
        "grouped-imports",
        &[
            (
                "index.js",
                "import './b.css'; import './a.css'; import './c.css';",
            ),
            ("a.css", "@import 'https://x.test/a.css';"),
            ("b.css", ".b{color:red}"),
            ("c.css", ".c{color:red}"),
        ],
    );
    let entries = vec!["/index.js".into()];
    let files = super::super::group::compile(&snapshot(&dir, false), entries).unwrap();
    let code: String = files.into_values().collect();
    assert!(
        code.contains(r#"s.textContent="@import 'https://x.test/a.css'"#),
        "{code}"
    );
}

#[test]
fn runtime_styles_precede_explicit_imports_and_follow_config_edits() {
    let dir = Dir::new(
        "runtime-css",
        &[
            ("view.jsx", "import './view.css'; export default <p/>"),
            ("view.css", ".view{color:red}"),
            ("node_modules/react/jsx-runtime.js", "import './first.css'"),
            ("node_modules/react/first.css", ".first{color:blue}"),
            ("node_modules/other/jsx-runtime.js", "import './other.css'"),
            ("node_modules/other/other.css", ".other{color:green}"),
        ],
    );
    let snap = snapshot(&dir, false);
    assert_eq!(
        plain(&snap, "/view.jsx"),
        ".first{color:blue}\n.view{color:red}\n"
    );
    dir.write(
        "jsconfig.json",
        r#"{"compilerOptions":{"jsxImportSource":"other"}}"#,
    );
    assert_eq!(
        plain(&snap, "/view.jsx"),
        ".other{color:green}\n.view{color:red}\n"
    );
}

#[test]
fn a_module_without_styles_has_an_empty_revision() {
    let dir = Dir::new("no-styles", &[("index.js", "export default 1;")]);
    let sheet = mapped(&snapshot(&dir, false), "/index.js", true);
    assert_eq!(sheet.code, "");
    assert_eq!(sheet.revision, "");
    assert!(sheet.map.is_none());
}
