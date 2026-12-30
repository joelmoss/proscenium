use super::{Sheet, Style, Trace, compile};
use serde_json::Value;
use std::fs;
use std::path::PathBuf;

/// A directory of files that is removed at the end of the test. `name` must be unique.
pub(crate) struct Dir(pub(crate) PathBuf);

impl Dir {
    pub(crate) fn new(name: &str, files: &[(&str, &str)]) -> Self {
        let path = std::env::temp_dir().join(format!("flyrail-{name}-{}", std::process::id()));
        fs::create_dir_all(&path).unwrap();
        let dir = Self(path.canonicalize().unwrap());
        for (file, text) in files {
            dir.write(file, text);
        }
        dir
    }

    pub(crate) fn write(&self, file: &str, text: &str) {
        fs::write(self.0.join(file), text).unwrap();
    }

    fn compile(&self, file: &str, trace: Trace) -> Style {
        let path = self.0.join(file);
        let source = fs::read_to_string(&path).unwrap();
        let logical = format!("/{file}");
        let inputs = Default::default();
        compile(&path, &logical, &source, &self.0, &self.0, &inputs, trace)
            .unwrap()
            .1
    }

    fn sheet(&self, file: &str) -> Sheet {
        Sheet::new(&[&self.compile(file, Trace::Origins)], true, true)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn numbers(segment: &str) -> Vec<i64> {
    const DIGITS: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let (mut numbers, mut value, mut shift) = (Vec::new(), 0, 0);
    for char in segment.chars() {
        let digit = DIGITS.find(char).unwrap() as i64;
        value |= (digit & 31) << shift;
        shift += 5;
        if digit < 32 {
            numbers.push(if value & 1 == 1 {
                -(value >> 1)
            } else {
                value >> 1
            });
            (value, shift) = (0, 0);
        }
    }
    numbers
}

/// The text from a source map position to the end of its line.
fn text_at(text: &str, line: i64, column: i64) -> String {
    let line = text.split('\n').nth(line as usize).unwrap();
    let units: Vec<_> = line.encode_utf16().skip(column as usize).collect();
    String::from_utf16(&units).unwrap()
}

/// Checks every mapping: how the CSS there starts, the source, and how the source there starts.
#[track_caller]
pub(crate) fn assert_rules(sheet: &Sheet, expected: &[(&str, &str, &str)]) {
    let map: Value = serde_json::from_str(sheet.map.as_ref().unwrap()).unwrap();
    let mut found = Vec::new();
    let mut at = [0; 4];
    for (line, row) in map["mappings"].as_str().unwrap().split(';').enumerate() {
        at[0] = 0;
        for segment in row.split(',').filter(|segment| !segment.is_empty()) {
            for (sum, delta) in at.iter_mut().zip(numbers(segment)) {
                *sum += delta;
            }
            let source = at[1] as usize;
            let original = map["sourcesContent"][source].as_str().unwrap();
            found.push((
                text_at(&sheet.code, line as i64, at[0]),
                map["sources"][source].as_str().unwrap().to_owned(),
                text_at(original, at[2], at[3]),
            ));
        }
    }
    let matches = found.len() == expected.len()
        && found.iter().zip(expected).all(|(found, expected)| {
            found.0.starts_with(expected.0)
                && found.1 == expected.1
                && found.2.starts_with(expected.2)
        });
    assert!(matches, "expected {expected:#?}\nfound {found:#?}");
}

#[test]
fn follows_imports_and_counts_utf16_columns() {
    let dir = Dir::new(
        "imports",
        &[
            ("a.css", "@import \"./b.css\";\r\n/* é */ .a{color:red}\r\n"),
            ("b.css", "/* 😀 */ .b{content:\"😀é\"} .c{color:red}"),
        ],
    );
    assert_rules(
        &dir.sheet("a.css"),
        &[
            (".b{", "/b.css", ".b{"),
            ("content:", "/b.css", "content:"),
            (".c{", "/b.css", ".c{"),
            ("color:", "/b.css", "color:"),
            (".a{", "/a.css", ".a{"),
            ("color:", "/a.css", "color:"),
        ],
    );
}

#[test]
fn undoes_scoping_globals_and_urls() {
    let dir = Dir::new(
        "scoped",
        &[
            (
                "m.module.css",
                "@import \"./plain.css\";\n:global .g .h{color:red}\n\
                 .sm\\:x{background:url(img.png)} .y{color:red}\n",
            ),
            ("plain.css", ".p\\:q{color:red}.r{color:red}"),
        ],
    );
    let sheet = dir.sheet("m.module.css");
    assert!(sheet.code.contains("\"/img.png\""), "{}", sheet.code);
    assert_rules(
        &sheet,
        &[
            (".p\\:q{", "/plain.css", ".p\\:q{"),
            ("color:", "/plain.css", "color:"),
            (".r{", "/plain.css", ".r{"),
            ("color:", "/plain.css", "color:"),
            (".g .h{", "/m.module.css", ":global .g .h{"),
            ("color:", "/m.module.css", "color:"),
            (".sm\\:x_", "/m.module.css", ".sm\\:x{"),
            ("background:", "/m.module.css", "background:"),
            (".y_", "/m.module.css", ".y{"),
            ("color:", "/m.module.css", "color:"),
        ],
    );
}

#[test]
fn finds_declarations_beside_nested_rules() {
    let css = ".a{color:red;\n  .b{color:red}\n  @media print{\n    /* c */ margin:0;\n  }\n  \
               padding/* : */ :0\n}";
    let dir = Dir::new("nested", &[("a.css", css)]);
    assert_rules(
        &dir.sheet("a.css"),
        &[
            (".a{color", "/a.css", ".a{"),
            ("color:", "/a.css", "color:"),
            (".b{", "/a.css", ".b{"),
            ("color:", "/a.css", "color:"),
            ("@media print{", "/a.css", "@media print{"),
            ("margin:", "/a.css", "margin:0"),
            ("padding", "/a.css", "padding"),
        ],
    );
}

#[test]
fn maps_import_conditions_and_ignores_embedded_maps() {
    let dir = Dir::new(
        "conditions",
        &[
            ("a.css", "@import \"./b.css\" print;\n"),
            (
                "b.css",
                "/*! one\ntwo */\n.b{color:red}\n\
                 /*# sourceMappingURL=data:application/json;base64,e30= */",
            ),
        ],
    );
    let sheet = dir.sheet("a.css");
    assert!(sheet.code.starts_with("/*! one\ntwo */\n@media"));
    assert_rules(
        &sheet,
        &[
            ("@media print{", "/a.css", "@import"),
            (".b{", "/b.css", ".b{"),
            ("color:", "/b.css", "color:"),
        ],
    );
}

#[test]
fn revision_covers_imported_source_with_or_without_a_map() {
    let dir = Dir::new(
        "revision",
        &[
            ("a.module.css", "@import \"./b.module.css\";.a{color:red}"),
            ("b.module.css", ":global .b{color:red}"),
        ],
    );
    let plain = |dir: &Dir| {
        let style = dir.compile("a.module.css", Trace::Revision);
        Sheet::new(&[&style], true, false)
    };
    let before = plain(&dir);
    assert_eq!(before.revision.len(), 64);
    assert!(before.map.is_none());
    assert_eq!(before.revision, dir.sheet("a.module.css").revision);

    // The CSS stays the same, but the positions in the map do not.
    dir.write("b.module.css", "\n:global .b{color:red}");
    let after = plain(&dir);
    assert_eq!(before.code, after.code);
    assert_ne!(before.revision, after.revision);
}

#[test]
fn expanded_declarations_lead_to_their_own_files() {
    let dir = Dir::new(
        "mixins",
        &[
            (
                "button.module.css",
                ".button { @mixin ring from url('./ring.css'); color: red }",
            ),
            (
                "ring.css",
                "@define-mixin ring { outline: 1px solid; @mixin offset; }\n@define-mixin offset { outline-offset: 2px }",
            ),
        ],
    );
    let sheet = dir.sheet("button.module.css");
    assert_rules(
        &sheet,
        &[
            (".button_", "/button.module.css", ".button"),
            ("outline:", "/ring.css", "outline:"),
            ("outline-offset:", "/ring.css", "outline-offset:"),
            ("color:", "/button.module.css", "color:"),
        ],
    );
}

#[test]
fn css_without_rules_has_no_revision_or_map() {
    let dir = Dir::new("no-rules", &[("a.css", "/*! license */ /* note */")]);
    let sheet = dir.sheet("a.css");
    assert_eq!(sheet.revision, "");
    assert!(sheet.map.is_none());
}
