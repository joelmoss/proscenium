use super::{Script, Snapshot, Source, asset, check, group, module};
use crate::styles::tests::Dir;
use std::path::Path;

#[test]
fn wide_graph_keeps_import_order_and_the_first_diagnostic_across_workers() {
    let dir = Dir::new("wide-graph", &[("shared.js", "globalThis.shared++")]);
    let mut entry = String::new();
    for i in (0..16).rev() {
        entry.push_str(&format!("import './row{i}.js';"));
        dir.write(
            &format!("row{i}.js"),
            &format!("import './shared.js';import './row{i}.css';show({i})"),
        );
        dir.write(&format!("row{i}.css"), &format!(".row{{--n:{i}}}"));
    }
    dir.write("main.js", &entry);
    let snapshot = |workers| {
        let snapshot = load(&dir, r#","relative_modules":true,"source_maps":true"#);
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(workers)
            .build()
            .unwrap();
        snapshot.cache.lock().unwrap().pool = Some(pool);
        snapshot
    };
    let compile = |snapshot: &Snapshot| {
        group::compile(snapshot, vec!["/main.js".into()]).map_err(|e| e.to_string())
    };
    let warm = snapshot(4);
    let first = compile(&warm).unwrap();
    assert_eq!(first, compile(&snapshot(1)).unwrap());
    let css = first
        .iter()
        .find(|(name, _)| name.ends_with(".css"))
        .unwrap()
        .1;
    assert!(css.find("--n:15").unwrap() < css.find("--n:0").unwrap());
    dir.write("row7.js", "import './shared.js';show('changed')");
    let edited = compile(&warm).unwrap();
    assert_ne!(edited, first);
    assert_eq!(edited, compile(&snapshot(1)).unwrap());

    dir.write("row15.js", "import './missing-first.js'");
    dir.write("row0.js", "import './missing-last.js'");
    let error = compile(&warm).unwrap_err();
    assert!(error.contains("missing-first"), "{error}");
    assert_eq!(error, compile(&snapshot(1)).unwrap_err());
}

#[test]
fn signed_assets_recheck_the_file_and_import_resolution() {
    let dir = Dir::new(
        "warm-script",
        &[("a.js", "import './b'"), ("b.jsx", "export {}")],
    );
    let snapshot = load(&dir, r#","signing_key":"k""#);
    let read = || asset(&snapshot, "/a.js", false, false).unwrap();
    let tag = || super::cached_tag(&snapshot, "/a.js", false);
    assert!(tag().is_none());
    let first = read();
    assert!(first.0.contains("b.jsx.mjs"));
    assert_eq!(first, read());
    assert_eq!(tag(), Some((first.1.clone(), true)));
    dir.write("b.js", "export {}");
    assert!(tag().is_none());
    let second = read();
    assert!(second.0.contains("b.js.mjs"));
    assert_ne!(second.1, first.1);
    dir.write("a.js", "export const changed = 1");
    assert!(tag().is_none());
    assert!(read().0.contains("changed"));
}

#[test]
fn import_maps_are_page_local_and_optional_on_each_worker() {
    let dir = Dir::new(
        "pages",
        &[
            ("a.js", "import './shared.js';import './private.js'"),
            ("b.js", "import './shared.js'"),
            ("shared.js", "export const n=1"),
            ("private.js", "export {}"),
        ],
    );
    let worker = || load(&dir, r#","signing_key":"k""#);
    let warm = worker();
    let page = |root: &str| super::import_map(&warm, vec![root.to_owned()]).unwrap();
    for path in ["/a.js", "/b.js", "/shared.js", "/private.js"] {
        asset(&warm, path, false, false).unwrap();
    }
    assert!(page("/a.js").contains("private.js"));
    let b = page("/b.js");
    assert!(!b.contains("private.js"));
    let cold = worker();
    assert!(
        super::import_map(&cold, vec!["/b.js".into()])
            .unwrap()
            .is_empty()
    );
    let tag = asset(&cold, "/shared.js", false, false).unwrap().1;
    assert!(b.contains(&format!("shared.js.mjs?v={}", &tag[..32])));
    dir.write("shared.js", "export const n=2");
    assert!(page("/b.js").is_empty());
}

#[test]
fn companion_validator_tracks_order_and_nested_imports() {
    let dir = Dir::new(
        "warm-companion",
        &[
            ("a.js", "import './one.css';import './two.css'"),
            ("one.css", "@import './nested.css';"),
            ("nested.css", ".item{color:red}"),
            ("two.css", ".item{color:blue}"),
        ],
    );
    let snapshot = load(&dir, r#","signing_key":"k""#);
    for root in ["/a.js", "group:/a.js"] {
        let read = || asset(&snapshot, root, true, false).unwrap();
        let tag = || super::cached_tag(&snapshot, root, true);
        let first = read();
        assert_eq!(tag(), Some((first.1.clone(), true)));
        dir.write("a.js", "import './two.css';import './one.css'");
        assert!(tag().is_none());
        let second = read();
        assert_ne!(first.1, second.1);
        assert_eq!(tag(), Some((second.1.clone(), true)));
        dir.write("nested.css", ".item{color:green}");
        assert!(tag().is_none());
        assert!(read().0.contains("green"));
        dir.write("a.js", "import './one.css';import './two.css'");
        dir.write("nested.css", ".item{color:red}");
    }
}

#[test]
fn development_group_tracks_edits_and_serves_a_separate_map() {
    let dir = Dir::new(
        "dev-link",
        &[("main.js", "import './leaf.js'"), ("leaf.js", "show(42)")],
    );
    let snapshot = load(&dir, r#","signing_key":"k","source_maps":true"#);
    let read = |maps| asset(&snapshot, "group:/main.js", false, maps).unwrap();
    let first = read(false);
    assert!(first.0.contains("42") && first.2.is_none());
    let traced = read(true);
    assert_eq!(first.1, traced.1);
    assert!(traced.2.unwrap().contains("/leaf.js"));
    dir.write("leaf.js", "show(43)");
    assert!(read(false).0.contains("43"));
    dir.write("leaf.js", "import './main.js'");
    assert!(read(false).0.contains("/main.js.mjs"));
}

#[test]
fn development_companion_uses_static_order_and_tracks_css_edits() {
    let dir = Dir::new(
        "dev-companion",
        &[
            (
                "main.js",
                "import './child.js';import './last.css';x(()=>import('./lazy.js'))",
            ),
            ("child.js", "import './first.css'"),
            ("lazy.js", "import './lazy.css'"),
            ("first.css", ".first{color:red}"),
            ("last.css", ".last{color:blue}"),
            ("lazy.css", ".lazy{color:green}"),
        ],
    );
    let snapshot = load(&dir, r#","signing_key":"k","source_maps":true"#);
    let read = |css| asset(&snapshot, "group:/main.js", css, true).unwrap();
    let first = read(true);
    assert_eq!(
        first.0,
        asset(&snapshot, "/main.js", true, false).unwrap().0
    );
    assert!(first.2.unwrap().contains("/first.css"));
    assert!(!first.0.contains(".lazy"));
    let script = read(false);
    assert!(script.0.contains("lazy.js.mjs"));
    dir.write("first.css", ".changed{color:green}");
    let edited = read(true);
    assert!(edited.0.contains(".changed"));
    assert_ne!(first.1, edited.1);
    assert_eq!(script.0, read(false).0);
}

const ICON: &str = r#"<svg class="mark"><path d="M0"/></svg>"#;
const TEXT: &str = r#"export default "<svg class=\"mark\"><path d=\"M0\"/></svg>";"#;

fn icons(name: &str) -> Dir {
    Dir::new(
        name,
        &[
            (
                "both.js",
                "import markup from './icon.svg';import Icon from './view.jsx';x(markup,Icon)",
            ),
            (
                "view.jsx",
                "import Icon from './icon.svg';export default Icon",
            ),
            ("lazy.js", "x(()=>import('./icon.svg'))"),
            ("icon.svg", ICON),
            ("runtime.js", "export const jsx=(...a)=>a,jsxs=jsx"),
        ],
    )
}

fn load(dir: &Dir, extra: &str) -> Snapshot {
    let config =
        format!(r#"{{"root":".","aliases":{{"react/jsx-runtime":"/runtime.js"}}{extra}}}"#);
    Snapshot::from_json(config.as_bytes(), &dir.0).unwrap()
}

#[cfg(unix)]
#[test]
fn linked_packages_require_a_matching_installation() {
    use std::os::unix::fs::symlink;
    let dir = Dir::new(
        "linked-package",
        &[
            (
                "app/package.json",
                r#"{"dependencies":{"lib":"link:../lib"}}"#,
            ),
            ("app/node_modules/other.js", ""),
            ("lib/package.json", "{}"),
            ("lib/index.js", "export default 1"),
            ("other/index.js", "export default 2"),
        ],
    );
    let snapshot = Snapshot::from_json(br#"{"root":"app"}"#, &dir.0).unwrap();
    let project = snapshot.project().unwrap();
    let file = dir.0.join("lib/index.js").canonicalize().unwrap();
    let link = dir.0.join("app/node_modules/lib");
    assert!(project.identity(&file).is_err());
    symlink("../../lib", &link).unwrap();
    assert_eq!(
        project.identity(&file).unwrap().1,
        "/node_modules/lib/index.js"
    );
    std::fs::remove_file(&link).unwrap();
    symlink("../../other", link).unwrap();
    assert!(project.identity(&file).is_err());
    assert!(
        project
            .identity(&dir.0.join("other/index.js").canonicalize().unwrap())
            .is_err()
    );
}

#[test]
fn unsupported_source_names_the_file_and_supported_alternative() {
    let dir = Dir::new(
        "unsupported-source",
        &[("x.ts", ""), ("x.tsx", ""), ("x.cjs", "")],
    );
    let snapshot = load(&dir, "");
    for (path, hint) in [("/x.ts", ".js"), ("/x.tsx", ".jsx"), ("/x.cjs", "ESM")] {
        let error = module(&snapshot, path).unwrap_err().to_string();
        assert!(error.contains(path) && error.contains(hint), "{error}");
    }
}

fn emitted(snapshot: &Snapshot, file: &str) -> (String, Vec<Source>) {
    let project = snapshot.project().unwrap();
    let mut deps = Vec::new();
    let source = project.entry(file).unwrap();
    let script: Script = project
        .module(&source, |dep| deps.push(dep), false, None)
        .unwrap();
    (script.code, deps)
}

#[test]
fn one_svg_is_markup_for_js_and_a_component_for_jsx() {
    let dir = icons("svg-native");
    let snapshot = load(&dir, r#","signing_key":"k""#);
    let project = snapshot.project().unwrap();
    let logical = |file: &str| {
        let (code, deps) = emitted(&snapshot, file);
        let name = project.logical(&deps[0]).unwrap();
        assert!(code.contains(&project.module_url(&name).unwrap()), "{code}");
        name
    };
    let markup = logical("/both.js");
    let component = logical("/view.jsx");
    assert_eq!(component, "/icon.svg");
    assert_ne!(markup, component);
    assert_eq!(logical("/lazy.js"), markup);

    // A worker that has only the signed path must build the same module.
    let (text, _, _) = asset(&snapshot, &markup, false, true).unwrap();
    assert_eq!(text, TEXT);
    assert_eq!(asset(&snapshot, &markup, true, false).unwrap().0, "");
    let (code, _, _) = asset(&snapshot, &component, false, false).unwrap();
    assert!(code.contains(r#""className""#), "{code}");
    assert!(asset(&snapshot, "/@proscenium/svg-text/view.jsx", false, false).is_err());
}

#[test]
fn grouped_and_bundled_builds_keep_both_svg_modules() {
    let dir = icons("svg-group");
    for extra in ["", r#","relative_modules":true"#] {
        let snapshot = load(&dir, extra);
        let entries = || vec!["/both.js".into(), "/lazy.js".into()];
        let build = || {
            let files = group::compile(&snapshot, entries()).unwrap();
            files.into_values().collect::<Vec<_>>().join("\n")
        };
        let cold = build();
        assert!(cold.contains(r#"<svg class=\"mark\">"#), "{cold}");
        assert!(cold.contains(r#""className""#), "{cold}");
        assert_eq!(build(), cold);
        dir.write("icon.svg", &ICON.replace("mark", "changed"));
        let changed = build();
        assert!(changed.contains(r#"<svg class=\"changed\">"#), "{changed}");
        assert!(!changed.contains("mark\\\"") && !changed.contains("\"mark\""));
        dir.write("icon.svg", ICON);
    }
    dir.write(
        "config.json",
        r#"{"root":".","aliases":{"react/jsx-runtime":"/runtime.js"}}"#,
    );
    let output = dir.0.join("out.js");
    crate::linker::rails::build(&dir.0.join("config.json"), "both.js", &output).unwrap();
    let code = std::fs::read_to_string(output).unwrap();
    assert!(code.contains(r#"<svg class=\"mark\">"#), "{code}");
    assert!(code.contains(r#""className""#), "{code}");
}

#[test]
fn markup_does_not_have_to_be_a_valid_component() {
    let dir = Dir::new(
        "svg-invalid",
        &[
            ("text.js", "import a from './bad.svg';x(a)"),
            ("view.jsx", "import A from './bad.svg';x(A)"),
            ("bad.svg", "\u{feff}<svg><g></svg>"),
        ],
    );
    let snapshot = load(&dir, "");
    let scan = |entry: &str| check::scan(&snapshot, [entry.to_owned()].into_iter()).unwrap();
    assert!(scan("/text.js").failures.is_empty());
    assert_eq!(scan("/view.jsx").failures.len(), 1);
    let project = snapshot.project().unwrap();
    let root = project.entry("/text.js").unwrap();
    assert_eq!(project.sheet(root, &snapshot.sheets).unwrap(), "");
    let (code, _, _) = asset(&snapshot, "/@proscenium/svg-text/bad.svg", false, false).unwrap();
    assert_eq!(code, r#"export default "<svg><g></svg>";"#);
}

#[test]
fn remote_svgs_are_rejected_only_in_jsx() {
    let dir = Dir::new(
        "svg-remote",
        &[
            (
                "a.jsx",
                "import A from 'https://x.test/i/at.svg?v=1#a';x(A)",
            ),
            ("b.jsx", "import A from 'brand';x(A)"),
            ("c.jsx", "x(()=>import('//x.test/a%20b.svg'))"),
            (
                "ok.jsx",
                "import a from 'https://x.test/a.js?i=a.svg';import b from '//x.test/b.js';x(a,b)",
            ),
            ("ok.js", "import a from 'https://x.test/at.svg';x(a)"),
        ],
    );
    let config =
        r#"{"root":".","external":["*.svg"],"aliases":{"brand":"https://x.test/brand.svg"}}"#;
    let snapshot = Snapshot::from_json(config.as_bytes(), &dir.0).unwrap();
    for (file, name) in [
        ("/a.jsx", "at.svg"),
        ("/b.jsx", "brand.svg"),
        ("/c.jsx", "icon.svg"),
    ] {
        let expected = format!("import Icon from '/app/icons/{name}'");
        let report = check::scan(&snapshot, [file.to_owned()].into_iter()).unwrap();
        let report = serde_json::to_string(&report).unwrap();
        for error in [
            module(&snapshot, file).unwrap_err().to_string(),
            group::compile(&snapshot, vec![file.into()])
                .unwrap_err()
                .to_string(),
            report,
        ] {
            assert!(error.contains(&expected), "{error}");
        }
    }
    for (file, url) in [
        ("/ok.jsx", "https://x.test/a.js?i=a.svg"),
        ("/ok.jsx", "//x.test/b.js"),
        ("/ok.js", "https://x.test/at.svg"),
    ] {
        let (code, deps) = emitted(&snapshot, file);
        assert!(code.contains(&format!("\"{url}\"")), "{code}");
        assert!(deps.is_empty());
    }
}

#[test]
fn remote_aliases_are_browser_imports_in_both_modes() {
    let dir = Dir::new(
        "remote-aliases",
        &[
            ("main.js", "import 'vendor';import './local';"),
            ("local.js", "throw Error('must not bundle')"),
        ],
    );
    let config = r#"{"root":".","aliases":{
        "vendor":"https://cdn.test/package.js?v=1",
        "/local.js":"unbundle://cdn.test/local.js"
    }}"#;
    let snapshot = Snapshot::from_json(config.as_bytes(), &dir.0).unwrap();
    let (code, deps) = emitted(&snapshot, "/main.js");
    assert!(deps.is_empty());
    let files = group::compile(&snapshot, vec!["/main.js".into()]).unwrap();
    for output in [code, files.into_values().collect()] {
        assert!(output.contains("https://cdn.test/package.js?v=1"));
        assert!(output.contains("//cdn.test/local.js"));
        assert!(!output.contains("must not bundle"));
    }
}

#[test]
fn routes_resolve_against_the_logical_importer() {
    let dir = Dir::new("rjs", &[("app/pages/odd#1%/a.js", ""), ("ui/lib/a.js", "")]);
    let config = r#"{
        "root": "app",
        "gems": {"ui": "../ui"},
        "external": ["*.rjs"],
        "aliases": {
            "settings": "unbundle:/data/settings.rjs?locale=en#x",
            "nearby": "./near.rjs",
            "/pages/old.rjs": "/data/new.rjs",
            "/pages/remote.rjs": "https://x.test/a.rjs",
            "remote": "https://x.test/a.rjs"
        }
    }"#;
    let snapshot = Snapshot::from_json(config.as_bytes(), &dir.0).unwrap();
    let project = snapshot.project().unwrap();
    let app = dir.0.join("app/pages/odd#1%/a.js");
    let gem = dir.0.join("ui/lib/a.js");
    let cases: &[(&Path, &str, &str)] = &[
        (
            app.as_path(),
            "/data/a.rjs?b=/../c#d",
            "/data/a.rjs?b=/../c#d",
        ),
        (
            app.as_path(),
            "./a.rjs?b=../c#d/e",
            "/pages/odd%231%25/a.rjs?b=../c#d/e",
        ),
        (app.as_path(), "../x/./a%20b.rjs", "/pages/x/a%20b.rjs"),
        (app.as_path(), "../../../../a.rjs", "/a.rjs"),
        (app.as_path(), "settings", "/data/settings.rjs?locale=en#x"),
        (app.as_path(), "nearby", "/pages/odd%231%25/near.rjs"),
        (app.as_path(), "../old.rjs", "/data/new.rjs"),
        (app.as_path(), "../remote.rjs", "https://x.test/a.rjs"),
        (app.as_path(), "remote", "https://x.test/a.rjs"),
        (
            gem.as_path(),
            "./a.rjs",
            "/node_modules/@rubygems/ui/lib/a.rjs",
        ),
    ];
    for (importer, request, expected) in cases {
        let url = project.browser_url(importer, request);
        assert_eq!(url, Ok(Some((*expected).to_owned())), "{request}");
    }
    // Joined to a root importer, these would name another host.
    let root = dir.0.join("app/a.js");
    for request in [".//x.test/a.rjs", "./\\x.test/a.rjs", "./\t/x.test/a.rjs"] {
        assert!(project.browser_url(&root, request).is_err(), "{request}");
    }
    // The extension belongs to the path, not to the query.
    assert_eq!(
        project.browser_url(app.as_path(), "./a.js?b=.rjs#c"),
        Ok(None)
    );
}

#[test]
fn routes_stay_out_of_every_build() {
    let dir = Dir::new(
        "rjs-builds",
        &[
            (
                "pages/a.js",
                "import './b.js';import a from './a.rjs?x=1#y';x(a,()=>import('data'))",
            ),
            ("pages/b.js", "import './c.js';x(1)"),
            ("pages/c.js", "import './c.css';x(2)"),
            ("pages/c.css", ".c{color:red}"),
        ],
    );
    for relative in [false, true] {
        let config = format!(
            r#"{{"root":".","relative_modules":{relative},"aliases":{{"data":"/data/b.rjs"}}}}"#
        );
        let snapshot = Snapshot::from_json(config.as_bytes(), &dir.0).unwrap();
        // The second build reuses the cached modules.
        for _ in 0..2 {
            let files = group::compile(&snapshot, vec!["/pages/a.js".into()]).unwrap();
            assert!(files.keys().all(|name| !name.contains("rjs")));
            let code: String = files.into_values().collect();
            assert!(code.contains(r#""/pages/a.rjs?x=1#y""#), "{code}");
            assert!(code.contains(r#"import("/data/b.rjs")"#), "{code}");
        }
        let entry = ["/pages/a.js".to_owned()].into_iter();
        assert!(check::scan(&snapshot, entry).unwrap().failures.is_empty());
        let project = snapshot.project().unwrap();
        let root = project.entry("/pages/a.js").unwrap();
        let css = project.sheet(root, &snapshot.sheets).unwrap();
        assert!(css.contains(".c{color:red}"), "{css}");
    }
}
