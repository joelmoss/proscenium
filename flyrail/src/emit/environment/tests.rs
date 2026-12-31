use super::Environment;
use crate::flyrail;
use crate::linker::rails::{Snapshot, split};
use crate::styles::tests::Dir;
use std::collections::BTreeMap;

fn native(source: &str) -> Result<String, String> {
    let vars = BTreeMap::from(
        [
            ("API", "https://x.test"),
            ("ODD", "\"\\\n\u{2028}</script>${x}`"),
            ("RAILS_ENV", "wrong"),
            ("PRECOMPILED", "wrong"),
        ]
        .map(|(key, value)| (key.to_owned(), value.to_owned())),
    );
    let environment = Environment {
        name: "test",
        vars: &vars,
        precompiled: true,
    };
    let jsx = source.contains("/>").then_some(&crate::emit::REACT);
    flyrail::native(source, jsx, environment, |_| Ok("x".into()), None)
}

fn check(cases: &[(&str, &str)]) {
    for (source, expected) in cases {
        assert_eq!(native(source).as_deref(), Ok(*expected), "{source}");
    }
}

#[test]
fn replaces_known_and_unknown_variables() {
    check(&[
        ("x(proscenium.env.RAILS_ENV)", r#"x("test")"#),
        ("x(proscenium.env.NODE_ENV)", r#"x("test")"#),
        ("x(process.env.NODE_ENV)", r#"x("test")"#),
        ("x(proscenium.env.API)", r#"x("https://x.test")"#),
        ("x(!proscenium.env.PRECOMPILED)", "x(!true)"),
        ("x(proscenium.env['PRECOMPILED']in y)", "x(true in y)"),
        ("x(typeof proscenium.env.NOPE)", "x(typeof(void 0))"),
        ("x(proscenium.env.NOPE.y)", "x((void 0).y)"),
        ("x(proscenium.env.toString)", "x((void 0))"),
        ("x(proscenium.env)", "x((void 0))"),
        (
            "x(process.env.API, process.env)",
            "x(process.env.API,process.env)",
        ),
    ]);
}

#[test]
fn reads_every_constant_access() {
    check(&[
        ("x(proscenium?.env?.API)", r#"x("https://x.test")"#),
        ("x(proscenium.env['API'])", r#"x("https://x.test")"#),
        ("x(proscenium.env?.[`API`])", r#"x("https://x.test")"#),
        (r"x(proscenium.env.\u0041PI)", r#"x("https://x.test")"#),
        ("x(((proscenium).env).API)", r#"x("https://x.test")"#),
        ("x((process.env).NODE_ENV)", r#"x("test")"#),
        (
            "x(typeof(proscenium.env).API)",
            r#"x(typeof"https://x.test")"#,
        ),
        ("x(proscenium.env).API", "x((void 0)).API"),
        (
            "x(proscenium /* a */ . // b\n env.API)",
            r#"x("https://x.test")"#,
        ),
        ("a()\nproscenium.env.NOPE\nb()", "a();(void 0);b()"),
    ]);
    let tag = native("x(<proscenium.env.API a={proscenium.env.API}/>)").unwrap();
    assert_eq!(tag.matches("https://x.test").count(), 2, "{tag}");
}

#[test]
fn leaves_local_names_and_other_properties_alone() {
    for source in [
        "import proscenium from 'p';x(proscenium.env.API)",
        "import {process} from 'p';x(process.env.NODE_ENV)",
        "function f(){x(proscenium.env.API);var proscenium}",
        "x(a.proscenium.env.API)",
        "x({proscenium:1},'proscenium.env.API',`proscenium.env.API`)",
        "x(proscenium.other.API)",
    ] {
        let code = native(source).unwrap();
        assert!(
            !code.contains("https:") && !code.contains("test\""),
            "{code}"
        );
        assert!(!code.contains("void 0"), "{code}");
    }
    // The outer read is still global.
    let code = native("{let proscenium=y;x(proscenium.env.API)}x(proscenium.env.API)").unwrap();
    assert_eq!(code.matches("https://x.test").count(), 1, "{code}");
}

#[test]
fn escapes_values() {
    let code = native("x(proscenium.env.ODD);x(proscenium.env.API)").unwrap();
    let value = code
        .strip_prefix("x(")
        .unwrap()
        .split_once(");x(")
        .unwrap()
        .0;
    assert_eq!(
        serde_json::from_str::<String>(value).unwrap(),
        "\"\\\n\u{2028}</script>${x}`"
    );
    // Publishing parses the output again.
    flyrail::parse(&code, false).map(|_| ()).unwrap();
}

#[test]
fn rejects_writes() {
    for root in [
        "process.env.NODE_ENV",
        "proscenium.env.API",
        "proscenium.env.NOPE",
        "proscenium.env.PRECOMPILED",
        "proscenium.env['API']",
        "(proscenium.env).API",
        "proscenium.env[key]",
        "proscenium.env[a[b]]",
        "proscenium.env",
    ] {
        for source in [
            format!("{root} = 1"),
            format!("({root}) = 1"),
            format!("{root} ||= 1"),
            format!("{root}++"),
            format!("--{root}"),
            format!("delete {root}"),
            format!("delete ({root})"),
            format!("[{root}] = y"),
            format!("[a, ({root}) = 2] = y"),
            format!("[...{root}] = y"),
            format!("({{a: {root}}} = y)"),
            format!("({{a: [{root} = 1]}} = y)"),
            format!("({{...{root}}} = y)"),
            format!("for ({root} of y);"),
            format!("for ({root} in y);"),
            format!("for ([{root}] of y);"),
        ] {
            let error = native(&source).expect_err(&source);
            assert!(error.contains("cannot write pro"), "{source}: {error}");
        }
    }
}

#[test]
fn allows_reads_inside_written_expressions() {
    for source in [
        "a[KEY] = 1",
        "a[KEY]++",
        "delete a[KEY]",
        "delete f(KEY)",
        "delete f(KEY).a",
        "a = KEY",
        "[a = KEY] = y",
        "[a[KEY]] = y",
        "[a[f(KEY, 1)]] = y",
        "[f(1, KEY).a] = y",
        "[a[`${KEY}`]] = y",
        "({[KEY]: a} = y)",
        "({a = KEY} = y)",
        "({b, [KEY]: a = KEY} = y)",
        "[(KEY).a] = y",
        "KEY.a = 1",
        "for (a[KEY] of y);",
    ] {
        let source = source.replace("KEY", "proscenium.env.API");
        let code = native(&source).expect(&source);
        assert!(code.contains("\"https://x.test\""), "{code}");
        assert!(!code.contains("proscenium"), "{code}");
    }
}

#[test]
fn folds_guards() {
    check(&[
        ("if (process.env.NODE_ENV !== 'test') { a() } b()", ";b()"),
        (
            "if (proscenium.env.RAILS_ENV === 'dev') { a() } b()",
            ";b()",
        ),
        (
            "if (proscenium.env.API === 'https://x.test') { a() }",
            "{a()}",
        ),
        (
            "if (proscenium.env.API !== 'https://x.test') { a() } b()",
            ";b()",
        ),
        ("if (proscenium.env.NOPE === 'undefined') { a() }", ";"),
        (
            "if (proscenium.env.PRECOMPILED) { a() } else { b() }",
            "{a()}",
        ),
        (
            "if (!proscenium.env.PRECOMPILED) { a() } else { b() }",
            "{b()}",
        ),
        (
            "if ('test' === process.env.NODE_ENV) { a() } else { b() }",
            "{a()}",
        ),
        (
            "if (proscenium.env['API'] !== 'https://x.test') { a() } else { b() }",
            "{b()}",
        ),
        ("if (0) { var a=b() } else { c() } x(a)", "var a;{c()}x(a)"),
        (
            "if (true) { a() } else { var b=c() } x(b)",
            "{a()}var b;x(b)",
        ),
    ]);
}

#[test]
fn an_unreachable_await_still_makes_a_native_module_async() {
    let code = native("if (false) { await a() } else { b() }").unwrap();
    assert!(
        code.contains("if(!1)") && code.contains("await a()") && code.contains("b()"),
        "{code}"
    );
}

#[test]
fn applies_the_config_to_native_and_linked_modules() {
    let read = "x(proscenium.env.RAILS_ENV,proscenium.env.API,proscenium.env.PRECOMPILED,proscenium.env.NOPE,process.env.NODE_ENV)";
    let dir = Dir::new(
        "environment",
        &[("a.js", &format!("import './b.js';{read}")), ("b.js", read)],
    );
    let load = |config: &str| {
        let config = format!(r#"{{"root":".",{config}}}"#);
        Snapshot::from_json(config.as_bytes(), &dir.0)
    };
    for (config, expected) in [
        (
            r#""environment":"test","env_vars":{"API":"u"},"precompiled":true"#,
            r#"x("test","u",true,(void 0),"test")"#,
        ),
        (
            r#""environment":"staging""#,
            r#"x("staging",(void 0),false,(void 0),"staging")"#,
        ),
    ] {
        let snapshot = load(config).unwrap();
        let code = split::module(&snapshot, "/a.js").unwrap();
        assert!(code.contains(expected), "{code}");
        // A second build reuses cached units.
        for _ in 0..2 {
            let files = split::group::compile(&snapshot, vec!["/a.js".into()]).unwrap();
            let code: String = files.into_values().collect();
            assert_eq!(code.matches(expected).count(), 2, "{code}");
        }
        fs_config(&dir, config);
        let output = dir.0.join("out.js");
        crate::linker::rails::build(&dir.0.join("config.json"), "a.js", &output).unwrap();
        let code = std::fs::read_to_string(output).unwrap();
        assert_eq!(code.matches(expected).count(), 2, "{code}");
    }
    assert!(load(r#""env_vars":{"API":1}"#).is_err());
}

fn fs_config(dir: &Dir, config: &str) {
    dir.write("config.json", &format!(r#"{{"root":".",{config}}}"#));
}
