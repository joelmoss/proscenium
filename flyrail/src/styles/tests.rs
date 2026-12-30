use super::{Resolver, Sheet, Style, Trace, compile_resolved, join, parent, rebase};
use crate::inputs::Inputs;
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
        let path = self.0.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn compile(&self, file: &str, trace: Trace) -> Style {
        self.try_compile(file, trace).unwrap()
    }

    fn try_compile(&self, file: &str, trace: Trace) -> Result<Style, String> {
        let source = fs::read_to_string(self.0.join(file)).unwrap();
        let logical = format!("/{file}");
        let inputs = Default::default();
        compile_resolved(self, &logical, &source, &inputs, trace).map(|(_, style)| style)
    }

    fn sheet(&self, file: &str) -> Sheet {
        Sheet::new(&[&self.compile(file, Trace::Origins)], true, true).unwrap()
    }
}

/// Finds relative files only. Rails resolution has its own tests.
impl Resolver for Dir {
    fn resolve(&self, importer: &str, request: &str, _: &Inputs) -> Result<String, String> {
        let file = join(parent(importer), request).ok_or("outside the directory")?;
        Ok(format!("/{file}"))
    }

    fn path(&self, logical: &str) -> Result<PathBuf, String> {
        Ok(self.0.join(&logical[1..]))
    }

    fn external(&self, request: &str) -> bool {
        request.ends_with("external.css")
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// test/css_module/suffix_test.rb checks the same rows against Ruby, which names classes in views.
#[test]
fn class_names_depend_only_on_the_logical_url() {
    let rows: Value = serde_json::from_str(include_str!(
        "../../../test/css_module/flyrail_suffixes.json"
    ))
    .unwrap();
    let dir = Dir::new("class-names", &[]);
    for row in rows.as_array().unwrap() {
        let url = row["url"].as_str().unwrap();
        dir.write(&url[1..], ".title{color:red}");
        let inputs = Default::default();
        let (js, style) =
            compile_resolved(&dir, url, ".title{color:red}", &inputs, Trace::Skip).unwrap();
        let suffix = row["suffix"].as_str().unwrap();
        assert!(
            style.css.contains(&format!(".title_{suffix}{{")),
            "{url}: {}",
            style.css
        );
        assert!(js.contains(&format!("\"title_{suffix}\"")), "{url}: {js}");
        assert!(js.contains(&format!("p+\"_{suffix}\"")), "{url}: {js}");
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
        Sheet::new(&[&style], true, false).unwrap()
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
fn same_line_mixin_jumps_back_and_then_resumes_after_unicode() {
    let dir = Dir::new(
        "same-line",
        &[(
            "a.css",
            "@define-mixin label { content: '😀' } .a { @mixin label; color:red } .b { @mixin label; display:grid }",
        )],
    );
    assert_rules(
        &dir.sheet("a.css"),
        &[
            (".a{", "/a.css", ".a {"),
            ("content:", "/a.css", "content:"),
            ("color:", "/a.css", "color:"),
            (".b{", "/a.css", ".b {"),
            ("content:", "/a.css", "content:"),
            ("display:", "/a.css", "display:"),
        ],
    );
}

#[test]
fn printing_a_token_slice_preserves_escaped_and_custom_property_spaces() {
    let dir = Dir::new(
        "spaces",
        &[(
            "a.css",
            r".a\  { --gap: ; font-family: A\ ; --theme:{a:b;c:d}; color:var(--ink) }",
        )],
    );
    assert_eq!(
        dir.sheet("a.css").code.trim_end(),
        r".a\ {--gap: ;font-family:A\ ;--theme:{a:b;c:d};color:var(--ink)}"
    );
}

#[test]
fn keeps_external_imports_that_lead() {
    let dir = Dir::new(
        "leading-imports",
        &[
            ("fonts.css", "@import url(https://x.test/a;b.css) print;"),
            ("empty.css", "/* nothing */"),
            ("base.css", ".base{color:red}"),
        ],
    );
    for (source, expected) in [
        (
            "/*! @import */ @charset 'utf-8'; @layer a, b; @layer c;\n\
             @IMPORT 'https://x.test/a.css' layer(a); @import '//x.test/b.css'; @layer d; .a{color:red}",
            "/*! @import */\n@layer a,b;@layer c;@import 'https://x.test/a.css' layer(a);\
             @import '//x.test/b.css';@layer d;.a{color:red}",
        ),
        (
            "@import '/external.css' print; .a{color:red}",
            "@import '/external.css' print;.a{color:red}",
        ),
        (
            "@import './empty.css'; @import './fonts.css'; @import 'https://x.test/c.css';\
             @import './base.css';",
            "@import url(https://x.test/a;b.css) print;@import 'https://x.test/c.css';\
             .base{color:red}",
        ),
        (
            "@define-mixin fonts { @import 'https://x.test/a.css'; } @mixin fonts; .a{color:red}",
            "@import 'https://x.test/a.css';.a{color:red}",
        ),
    ] {
        dir.write("a.css", source);
        let style = dir.compile("a.css", Trace::Skip);
        assert_eq!(style.css.trim_end_matches(';'), expected, "{source}");
    }
}

#[test]
fn rejects_external_imports_that_browsers_would_ignore() {
    let dir = Dir::new(
        "late-imports",
        &[
            ("base.css", ".base{color:red}"),
            ("empty.css", ""),
            ("fonts.css", "@import 'https://x.test/a.css';"),
            ("nested.css", "@import './base.css'; @import './fonts.css';"),
        ],
    );
    for source in [
        "@import './base.css'; @import 'https://x.test/a.css';",
        ".a{color:red} @\\69mport 'https://x.test/a.css';",
        "@import './fonts.css' print;",
        "@import './fonts.css' layer(a);",
        "@import './fonts.css' supports(display: grid);",
        "@import './empty.css' layer(a); @import 'https://x.test/a.css';",
        "@import './nested.css';",
        "@layer a{} @import 'https://x.test/a.css';",
        "@namespace url(http://www.w3.org/1999/xhtml); @import 'https://x.test/a.css';",
        "@import 'https://x.test/b.css'; @layer a; @import 'https://x.test/a.css';",
        "@media print{@import 'https://x.test/a.css';}",
    ] {
        dir.write("a.css", source);
        let error = dir.try_compile("a.css", Trace::Skip).err().expect(source);
        assert!(
            error.contains("browsers would ignore `@import 'https://x.test/a.css'`"),
            "{source}: {error}"
        );
    }

    dir.write("a.css", "@media print{@import './base.css';}");
    let error = dir.try_compile("a.css", Trace::Skip).err().unwrap();
    assert!(error.contains("not at the top level"), "{error}");
}

#[test]
fn rejects_a_configured_external_import_that_is_not_a_root_url() {
    let dir = Dir::new("external", &[]);
    for request in ["./external.css", "external.css"] {
        dir.write("a.css", &format!("@import '{request}';"));
        let error = dir.try_compile("a.css", Trace::Skip).err().expect(request);
        assert!(error.contains("must use a root URL"), "{error}");
    }
}

#[test]
fn rebased_urls_stay_inside_the_root_of_their_file() {
    for (file, url, expected) in [
        ("/a/b.css", "../c.png?d#e", Some("/c.png?d#e")),
        ("/a/b.css", "../../c.png", None),
        (
            "/node_modules/@rubygems/gem/a/b.css",
            "../c.png",
            Some("/node_modules/@rubygems/gem/c.png"),
        ),
        (
            "/node_modules/@rubygems/gem/a/b.css",
            "../../other/c.png",
            None,
        ),
        (
            "/node_modules/@rubygems/gem/b.css",
            "%2e%2e/other/c.png",
            None,
        ),
        (
            "/@project/node_modules/p/b.css",
            "../q/c.png",
            Some("/@project/node_modules/q/c.png"),
        ),
        ("/@project/node_modules/p/b.css", "../../../c.png", None),
        ("/a/b.css", "/c.png", Some("/c.png")),
    ] {
        assert_eq!(rebase(file, url).ok().as_deref(), expected, "{file} {url}");
    }
}

#[test]
fn css_without_rules_has_no_revision_or_map() {
    let dir = Dir::new("no-rules", &[("a.css", "/*! license */ /* note */")]);
    let sheet = dir.sheet("a.css");
    assert_eq!(sheet.revision, "");
    assert!(sheet.map.is_none());
}
