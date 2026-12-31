use super::{ResolveError, Resolver};
use crate::inputs::Inputs;
use crate::styles::tests::Dir;
use std::path::PathBuf;

fn conditions() -> Vec<String> {
    ["development", "browser", "import", "proscenium"]
        .map(String::from)
        .into()
}

fn resolve(dir: &Dir, base: &str, request: &str, css: bool) -> Result<PathBuf, ResolveError> {
    let inputs = Inputs::default();
    Resolver::new().resolve(
        &dir.0.join(base),
        request,
        &conditions(),
        css.then_some(&inputs),
    )
}

fn assert_found(dir: &Dir, css: bool, cases: &[(&str, &str, &str)]) {
    for (base, request, expected) in cases {
        let found = resolve(dir, base, request, css)
            .unwrap_or_else(|error| panic!("{request} from {base:?}: {error}"));
        assert_eq!(found, dir.0.join(expected), "{request} from {base:?}");
    }
}

fn assert_fails(dir: &Dir, cases: &[(&str, bool, &str)]) {
    for (request, missing, message) in cases {
        let error = resolve(dir, "", request, false).expect_err(request);
        assert_eq!(error.is_missing(), *missing, "{request}: {error}");
        assert!(error.to_string().contains(message), "{request}: {error}");
    }
}

#[test]
fn scripts_try_the_exact_file_then_extensions_then_the_directory() {
    let dir = Dir::new(
        "resolve-files",
        &[
            ("a.js", ""),
            ("a.jsx", ""),
            ("a/index.js", ""),
            ("b.jsx", ""),
            ("b.mjs", ""),
            ("c.css", ""),
            ("c.json", "{}"),
            ("d.json", "{}"),
            ("data/index.json", "{}"),
            ("icon.svg", ""),
            ("dir/index.mjs", ""),
            ("dir/inner/x.js", ""),
            ("index.js", ""),
        ],
    );
    assert_found(
        &dir,
        false,
        &[
            ("", "./a", "a.js"),
            ("", "./a/", "a/index.js"),
            ("", "./a.jsx", "a.jsx"),
            ("", "./b", "b.jsx"),
            ("", "./c", "c.css"),
            ("", "./d.json", "d.json"),
            ("", "./d", "d.json"),
            ("", "./data", "data/index.json"),
            ("", "./icon.svg", "icon.svg"),
            ("", "./dir", "dir/index.mjs"),
            ("", ".", "index.js"),
            ("", "./", "index.js"),
            ("dir/inner", "..", "dir/index.mjs"),
            ("dir/inner", "../../a.js", "a.js"),
        ],
    );
    assert_fails(
        &dir,
        &[
            ("./icon", true, "./icon"),
            ("./dir/inner", true, "./dir/inner"),
        ],
    );
}

#[test]
fn requests_that_name_no_file_are_invalid_rather_than_missing() {
    let dir = Dir::new(
        "resolve-invalid",
        &[
            ("a.js", ""),
            ("secret.js", ""),
            ("node_modules/pkg/index.js", ""),
            ("node_modules/other/index.js", ""),
        ],
    );
    let absolute = dir.0.join("a.js").to_str().unwrap().to_owned();
    assert_fails(
        &dir,
        &[
            ("./a.js?raw", false, "unsupported asset query"),
            ("./a.js#part", false, "unsupported asset query"),
            ("pkg?raw", false, "unsupported asset query"),
            ("", false, "invalid"),
            ("#", false, "invalid"),
            (absolute.as_str(), false, "invalid"),
            ("@scope", false, "invalid"),
            ("@scope/", false, "invalid"),
            ("@scope/../pkg", false, "invalid"),
            (".hidden/a", false, "invalid"),
            ("pkg/../other", false, "invalid"),
            ("pkg/../../secret.js", false, "invalid"),
            ("absent", true, "absent"),
            ("pkg/absent", true, "pkg/absent"),
            ("#absent", true, "#absent"),
        ],
    );
}

#[test]
fn packages_are_found_in_the_nearest_directory_that_has_them() {
    let dir = Dir::new(
        "resolve-packages",
        &[
            (
                "node_modules/fields/package.json",
                r#"{"main":"main.js","browser":"browser.js","module":"module"}"#,
            ),
            ("node_modules/fields/module.js", ""),
            ("node_modules/fields/browser.js", ""),
            ("node_modules/fields/main.js", ""),
            (
                "node_modules/stale/package.json",
                r#"{"module":"gone.js","main":"lib"}"#,
            ),
            ("node_modules/stale/lib/index.js", ""),
            // A directory below a package can have its own entry fields.
            (
                "node_modules/stale/sub/package.json",
                r#"{"main":"../lib/sub"}"#,
            ),
            ("node_modules/stale/lib/sub.js", ""),
            ("node_modules/@s/p/index.js", ""),
            ("node_modules/@s/p/x/y.js", ""),
            ("node_modules/hoisted/index.js", ""),
            ("node_modules/single.js", ""),
            ("node_modules/near/index.js", ""),
            ("lib/node_modules/near/index.js", ""),
            ("lib/node_modules/near/node_modules/deep/index.js", ""),
        ],
    );
    assert_found(
        &dir,
        false,
        &[
            ("", "fields", "node_modules/fields/module.js"),
            ("", "fields/main", "node_modules/fields/main.js"),
            ("", "stale", "node_modules/stale/lib/index.js"),
            ("", "stale/", "node_modules/stale/lib/index.js"),
            ("", "stale/sub", "node_modules/stale/lib/sub.js"),
            ("", "@s/p", "node_modules/@s/p/index.js"),
            ("", "@s/p/x/y", "node_modules/@s/p/x/y.js"),
            ("", "single", "node_modules/single.js"),
            ("", "near", "node_modules/near/index.js"),
            ("lib", "near", "lib/node_modules/near/index.js"),
            (
                "lib/node_modules/near",
                "deep",
                "lib/node_modules/near/node_modules/deep/index.js",
            ),
            (
                "lib/node_modules/near",
                "hoisted",
                "node_modules/hoisted/index.js",
            ),
        ],
    );
}

#[test]
fn exports_take_the_first_matching_condition_in_file_order() {
    let dir = Dir::new(
        "resolve-conditions",
        &[
            (
                "node_modules/p/package.json",
                r#"{"main":"./main.js","exports":{
                    ".":{"node":"./main.js","import":"./a.js","browser":"./b.js"},
                    "./swapped":{"browser":"./b.js","import":"./a.js"},
                    "./early":{"default":"./main.js","import":"./a.js"},
                    "./nested":{"browser":{"require":"./main.js"},"default":"./a.js"},
                    "./null":{"browser":null,"default":"./a.js"},
                    "./list":["other",null,{"require":"./main.js"},"./b.js","./a.js"],
                    "./none":{"require":"./main.js"},
                    "./empty":[]
                }}"#,
            ),
            ("node_modules/p/main.js", ""),
            ("node_modules/p/a.js", ""),
            ("node_modules/p/b.js", ""),
            ("node_modules/text/package.json", r#"{"exports":"./x.js"}"#),
            ("node_modules/text/x.js", ""),
        ],
    );
    assert_found(
        &dir,
        false,
        &[
            ("", "p", "node_modules/p/a.js"),
            ("", "p/swapped", "node_modules/p/b.js"),
            ("", "p/early", "node_modules/p/main.js"),
            ("", "p/nested", "node_modules/p/a.js"),
            ("", "p/list", "node_modules/p/b.js"),
            ("", "text", "node_modules/text/x.js"),
        ],
    );
    assert_fails(
        &dir,
        &[
            ("p/null", true, "'./null' is not exported"),
            ("p/none", true, "'./none' is not exported"),
            ("p/empty", true, "'./empty' is not exported"),
            ("p/main.js", true, "'./main.js' is not exported"),
            ("p/", true, "'./' is not exported"),
            ("text/x.js", true, "'./x.js' is not exported"),
        ],
    );
}

#[test]
fn exports_patterns_prefer_the_most_specific_key() {
    let dir = Dir::new(
        "resolve-patterns",
        &[
            (
                "node_modules/p/package.json",
                r#"{"exports":{
                    "./*":"./all/*.js",
                    "./f/*":"./f/*.js",
                    "./f/*.css":"./css/*.css",
                    "./f/exact":"./exact.js",
                    "./f/private/*":null,
                    "./twice/*":"./twice/*/*.js",
                    "./old/":"./f/"
                }}"#,
            ),
            ("node_modules/p/all/a.js", ""),
            ("node_modules/p/f/a.js", ""),
            ("node_modules/p/f/b/c.js", ""),
            ("node_modules/p/f/private/x.js", ""),
            ("node_modules/p/css/a.css", ""),
            ("node_modules/p/exact.js", ""),
            ("node_modules/p/twice/t/t.js", ""),
        ],
    );
    assert_found(
        &dir,
        false,
        &[
            ("", "p/a", "node_modules/p/all/a.js"),
            ("", "p/f/a", "node_modules/p/f/a.js"),
            ("", "p/f/b/c", "node_modules/p/f/b/c.js"),
            ("", "p/f/a.css", "node_modules/p/css/a.css"),
            ("", "p/f/exact", "node_modules/p/exact.js"),
            ("", "p/twice/t", "node_modules/p/twice/t/t.js"),
            ("", "p/old/a.js", "node_modules/p/f/a.js"),
        ],
    );
    assert_fails(
        &dir,
        &[
            ("p/f/private/x", true, "is not exported"),
            ("p/f/absent", true, "Cannot find module"),
            ("p/f/../exact", false, "invalid"),
            ("p/f/b/../../../secret", false, "invalid"),
            ("p/f/node_modules/x", false, "invalid"),
        ],
    );
}

#[test]
fn package_targets_cannot_leave_the_package() {
    let dir = Dir::new(
        "resolve-targets",
        &[
            ("secret.js", ""),
            (
                "node_modules/p/package.json",
                r#"{"exports":{
                    "./up":"../../secret.js",
                    "./inside":"./a/../../../secret.js",
                    "./modules":"./node_modules/q/index.js",
                    "./bare":"q",
                    "./number":1,
                    "./query":"./a.js?raw"
                }}"#,
            ),
            ("node_modules/p/a.js", ""),
            ("node_modules/p/node_modules/q/index.js", ""),
            (
                "node_modules/mixed/package.json",
                r#"{"exports":{".":"./a.js","import":"./a.js"}}"#,
            ),
            ("node_modules/broken/package.json", "{"),
            ("node_modules/broken/index.js", ""),
        ],
    );
    assert_fails(
        &dir,
        &[
            ("p/up", false, "invalid target ../../secret.js"),
            ("p/inside", false, "invalid target"),
            ("p/modules", false, "invalid target"),
            ("p/bare", false, "invalid target q"),
            ("p/number", false, "invalid target 1"),
            ("p/query", false, "unsupported asset query"),
            ("mixed", false, "mixes subpaths and conditions"),
            ("broken", false, "package.json"),
        ],
    );
}

#[test]
fn imports_and_self_references_belong_to_the_nearest_package() {
    let dir = Dir::new(
        "resolve-scope",
        &[
            (
                "package.json",
                r##"{"name":"app","exports":{"./x":"./src/x.js"},"imports":{
                    "#x":{"browser":"./src/x.js"},
                    "#lib/*":"./src/*.js",
                    "#dep":"dep",
                    "#dep/*":"dep/*",
                    "#self":"app/x",
                    "#fallback":["absent","./src/x.js"],
                    "#a?b":"./src/x.js",
                    "#up":"../x.js",
                    "#chain":"#x"
                }}"##,
            ),
            ("src/x.js", ""),
            ("node_modules/dep/index.js", ""),
            ("node_modules/dep/sub.js", ""),
            ("nested/package.json", r#"{"name":"nested"}"#),
            ("nested/index.js", ""),
            ("node_modules/bare/index.js", ""),
        ],
    );
    assert_found(
        &dir,
        false,
        &[
            ("src", "#x", "src/x.js"),
            ("src", "#lib/x", "src/x.js"),
            ("src", "#dep", "node_modules/dep/index.js"),
            ("src", "#dep/sub", "node_modules/dep/sub.js"),
            ("src", "#self", "src/x.js"),
            ("src", "#fallback", "src/x.js"),
            ("src", "#a?b", "src/x.js"),
            ("src", "app/x", "src/x.js"),
        ],
    );
    assert_fails(
        &dir,
        &[
            ("#y", false, "'#y' is not defined"),
            ("#lib/x?raw", false, "unsupported asset query"),
            ("#lib/../x", false, "invalid"),
            ("#up", false, "invalid target ../x.js"),
            ("#chain", false, "invalid target #x"),
            ("app/y", true, "'./y' is not exported"),
        ],
    );
    // The app's package.json does not apply in a nested package, or in an installed one.
    assert!(resolve(&dir, "nested", "#x", false).is_err());
    assert!(resolve(&dir, "nested", "app/x", false).is_err());
    assert!(resolve(&dir, "node_modules/bare", "#x", false).is_err());
}

#[test]
fn the_browser_field_replaces_files_and_packages() {
    let dir = Dir::new(
        "resolve-browser",
        &[
            (
                "node_modules/p/package.json",
                r#"{"main":"./node.js","browser":{
                    "./node.js":"./step.js",
                    "./step.js":"./web.js",
                    "./same.js":"./same.js",
                    "util":"./util.js",
                    "same":"same",
                    "q":"r/sub",
                    "fs":false,
                    "./off.js":false,
                    "./off.css":false,
                    "chain":"fs",
                    "./one.js":"./two.js",
                    "./two.js":"./one.js",
                    "ping":"pong",
                    "pong":"ping"
                }}"#,
            ),
            ("node_modules/p/node.js", ""),
            ("node_modules/p/step.js", ""),
            ("node_modules/p/web.js", ""),
            ("node_modules/p/same.js", ""),
            ("node_modules/p/util.js", ""),
            ("node_modules/p/off.js", ""),
            ("node_modules/p/one.js", ""),
            ("node_modules/p/two.js", ""),
            ("node_modules/same/index.js", ""),
            ("node_modules/util/index.js", ""),
            ("node_modules/r/sub.js", ""),
        ],
    );
    let inside = "node_modules/p";
    assert_found(
        &dir,
        false,
        &[
            ("", "p", "node_modules/p/web.js"),
            ("", "p/node", "node_modules/p/web.js"),
            (inside, "./node", "node_modules/p/web.js"),
            (inside, "./same.js", "node_modules/p/same.js"),
            (inside, "util", "node_modules/p/util.js"),
            (inside, "same", "node_modules/same/index.js"),
            (inside, "q", "node_modules/r/sub.js"),
            ("", "util", "node_modules/util/index.js"),
        ],
    );
    for (request, css) in [
        ("fs", false),
        ("chain", false),
        ("./off", false),
        ("./off.css", true),
    ] {
        let error = resolve(&dir, inside, request, css).unwrap_err();
        assert!(
            matches!(error, ResolveError::Disabled { .. }),
            "{request}: {error}"
        );
        assert!(!error.is_missing(), "{request}");
        assert!(error.to_string().contains("is disabled"), "{error}");
    }
    for (request, message) in [
        ("./one.js", "leads back to itself"),
        ("ping", "leads back to itself"),
    ] {
        let error = resolve(&dir, inside, request, false).unwrap_err();
        assert!(!error.is_missing(), "{request}");
        assert!(error.to_string().contains(message), "{request}: {error}");
    }
}

#[test]
fn stylesheets_find_only_css_and_use_the_style_condition() {
    let dir = Dir::new(
        "resolve-css",
        &[
            ("a.js", ""),
            ("a.css", ""),
            ("b.js", ""),
            ("data.json", "{}"),
            ("theme/index.css", ""),
            (
                "node_modules/both/package.json",
                r#"{"exports":{"import":"./x.js","style":"./x.css"}}"#,
            ),
            ("node_modules/both/x.js", ""),
            ("node_modules/both/x.css", ""),
            (
                "node_modules/style/package.json",
                r#"{"main":"m.css","style":"s.css"}"#,
            ),
            ("node_modules/style/m.css", ""),
            ("node_modules/style/s.css", ""),
            ("node_modules/script/package.json", r#"{"main":"m.js"}"#),
            ("node_modules/script/m.js", ""),
            ("node_modules/script/index.css", ""),
            (
                "node_modules/js/package.json",
                r#"{"exports":{"import":"./x.js"}}"#,
            ),
            ("node_modules/js/x.js", ""),
        ],
    );
    assert_found(
        &dir,
        true,
        &[
            ("", "./a", "a.css"),
            ("", "./theme", "theme/index.css"),
            ("", "both", "node_modules/both/x.css"),
            ("", "style", "node_modules/style/s.css"),
            ("", "script", "node_modules/script/index.css"),
        ],
    );
    assert_found(&dir, false, &[("", "both", "node_modules/both/x.js")]);
    for request in ["./b", "./b.js", "./data", "js", "both/x.css"] {
        let error = resolve(&dir, "", request, true).unwrap_err();
        assert!(error.is_missing(), "{request}: {error}");
    }
}

#[test]
fn each_stylesheet_tracks_what_decides_its_result() {
    let dir = Dir::new(
        "resolve-tracking",
        &[
            ("src/theme/index.css", ""),
            ("node_modules/p/package.json", r#"{"style":"./a.css"}"#),
            ("node_modules/p/a.css", ""),
            ("node_modules/p/b.css", ""),
        ],
    );
    let resolver = Resolver::new();
    let base = dir.0.join("src");
    let find = |request: &str| {
        let inputs = Inputs::recording();
        let found = resolver.resolve(&base, request, &conditions(), Some(&inputs));
        assert!(inputs.fresh(), "{request}");
        (found.ok(), inputs)
    };
    let path = |file: &str| Some(dir.0.join(file));

    // The second result must record the same files, though the resolver has seen them already.
    let first = find("./theme");
    let second = find("./theme");
    let package = find("p");
    let absent = find("later");
    assert_eq!(first.0, path("src/theme/index.css"));
    assert_eq!(package.0, path("node_modules/p/a.css"));
    assert_eq!(absent.0, None);

    dir.write("src/theme.css", "");
    assert!(!first.1.fresh() && !second.1.fresh());
    assert_eq!(find("./theme").0, path("src/theme.css"));

    dir.write("node_modules/p/package.json", r#"{"style": "./b.css"}"#);
    assert!(!package.1.fresh());
    assert_eq!(find("p").0, path("node_modules/p/b.css"));

    dir.write("src/node_modules/later/index.css", "");
    assert!(!absent.1.fresh());
    assert_eq!(find("later").0, path("src/node_modules/later/index.css"));
}

#[cfg(unix)]
#[test]
fn linked_packages_resolve_to_their_real_path() {
    let dir = Dir::new(
        "resolve-links",
        &[
            ("store/p/index.js", ""),
            ("store/p/index.css", ""),
            ("app/node_modules/other/index.js", ""),
        ],
    );
    std::os::unix::fs::symlink("../../store/p", dir.0.join("app/node_modules/p")).unwrap();
    assert_found(&dir, false, &[("app", "p", "store/p/index.js")]);
    assert_found(&dir, true, &[("app", "p", "store/p/index.css")]);
}
