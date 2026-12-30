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
fn a_module_without_styles_has_an_empty_revision() {
    let dir = Dir::new("no-styles", &[("index.js", "export default 1;")]);
    let sheet = mapped(&snapshot(&dir, false), "/index.js", true);
    assert_eq!(sheet.code, "");
    assert_eq!(sheet.revision, "");
    assert!(sheet.map.is_none());
}
