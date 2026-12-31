use super::environment::Environment;
use super::{COMPUTED, NODE_PATHS, REACT, Request};
use crate::flyrail;
use crate::linker::COMMONJS;
use std::collections::BTreeMap;

const NODE_GLOBALS: [(&str, &str); 5] = [
    ("require", COMMONJS),
    ("module", COMMONJS),
    ("exports", COMMONJS),
    ("__dirname", NODE_PATHS),
    ("__filename", NODE_PATHS),
];

/// The result of emitting a native module, and of preparing the same source for a bundle.
fn emit(source: &str) -> [Result<(), String>; 2] {
    let vars = BTreeMap::new();
    let environment = Environment {
        name: "test",
        vars: &vars,
        precompiled: false,
    };
    let jsx = source.contains("/>");
    let react = jsx.then_some(&REACT);
    [
        flyrail::native(source, react, environment, |_| Ok("x".into()), None).map(drop),
        flyrail::link(source, jsx).map(drop),
    ]
}

/// Compiles the dynamic imports of a native module. `F` stands for the list of matching files.
fn dynamic(source: &str) -> Result<String, String> {
    let vars = BTreeMap::new();
    let environment = Environment {
        name: "test",
        vars: &vars,
        precompiled: false,
    };
    let resolve = |request: Request<'_>| {
        Ok(match request {
            Request::Literal(path) => format!("/out{path}"),
            Request::Pattern(prefix, suffix) => format!("F[{prefix}*{suffix}]"),
        })
    };
    let react = source.contains("/>").then_some(&REACT);
    flyrail::native(source, react, environment, resolve, None)
}

#[test]
fn short_jsx_imports_never_capture_plain_or_escaped_names() {
    let compact = dynamic("export default <i/>").unwrap();
    assert!(compact.starts_with("import{jsx}from"), "{compact}");
    for source in [
        "const jsx=1;export default <i a={jsx}/>",
        r"const j\u0073x=1;export default <i a={j\u0073x}/>",
        r"export default <i a={j\u0073x}/>",
        "export default function Item(jsx){return <i a={jsx}/>}",
    ] {
        let code = dynamic(source).unwrap();
        assert!(code.starts_with("import{jsx as "), "{code}");
    }
}

#[test]
fn jsx_fallbacks_move_with_keys_and_shorthand_keeps_renamed_props() {
    let code = dynamic("export default (x,y,longName)=><Item key={x?x:y} x={x} longName={longName}>{y?<i/>:y}</Item>").unwrap();
    assert!(code.contains("{x,longName:"), "{code}");
    assert!(code.contains("children:y&&"), "{code}");
    assert!(code.ends_with(",x||y)"), "{code}");
}

#[test]
fn native_joins_stop_at_exports_and_guard_chains_require_a_fallback() {
    let code = dynamic("const a=1; const b=2; export const c=3; const d=4; const e=5;").unwrap();
    assert_eq!(code, "const a=1,b=2;export const c=3;const d=4,e=5");
    let code =
        dynamic("function f(x){if(x===1)return 'a';if(x===2)return 'b';return 'c'}").unwrap();
    assert_eq!(code, "function f(x){return(x===1)?'a':(x===2)?'b':'c'}");
    let code = dynamic("function f(x){if(x===1)return 'a';if(x===2)return 'b';log(x)}").unwrap();
    assert!(code.contains("return'a';if"), "{code}");
}

#[test]
fn leaves_runtime_dynamic_imports_to_the_browser() {
    for source in [
        "x(a=>import(a))",
        "x(import(a))",
        "x(import(a.b))",
        "x(import(a[\"./b.js\"]))",
        "x(import(a(\"./b.js\")))",
        "x(import(a+\"/b.js\"))",
        "x(import(a+(b?\"c\":\"d\")))",
        "x(import(a===\"b\"?c:d))",
        "x(import(await a))",
        "x(import(`${a}/b.js`))",
        "x(import(`${a}/${b}.js`))",
        "x(import(\"https://x.test/\"+a))",
        "x(import(`https://x.test/${a}.js?b=%20#c`))",
        "x(import(`//x.test/${a}/${b?\"c\":\"d\"}.js`))",
        "x(import(`/data/${a}.rjs?b=1`))",
        "x(import(`/data/a.rjs?b=${b}`))",
        "x(import(new URL(\"/a.js\",import.meta.url)))",
        "const a=\"https://x.test/a.js\";x(import(a))",
        "let a=\"\";a=b();x(import(a))",
        "const a=`https://x.test/${b}.js`;x(import(a))",
        // Only the outer variable names files.
        "const a=`./b/${c}.js`;x(a=>import(a))",
        "const a=\"./b.js\";x(a=>import(a+c))",
        "const a=\"b\";x(import(a===c?d:e))",
        "const a=\"b\";x(import(d+a))",
    ] {
        assert_eq!(dynamic(source).as_deref(), Ok(source), "{source}");
    }
}

#[test]
fn treats_strings_in_shortened_import_conditions_as_tests_not_paths() {
    let code = dynamic("import('string'===typeof url?url:fallback,)").unwrap();
    assert_eq!(code, "import('string'==typeof url?url:fallback)");
    assert_eq!(
        dynamic("import('string'===typeof url?url:'./other.js')"),
        Err(COMPUTED.into())
    );
}

#[test]
fn compiles_bounded_dynamic_imports() {
    for (source, expected) in [
        ("x(import(`./a/${b}.js`))", "x(F[./a/*.js](`./a/${b}.js`))"),
        ("x(import(`/a/${b}.js`))", "x(F[/a/*.js](`/a/${b}.js`))"),
        (
            "x(()=>import(a));const a=`./b/${c}.js`",
            "x(()=>F[./b/*.js](a));const a=`./b/${c}.js`",
        ),
        (
            "x(import('/a.js'),import('https://x.test/a.js'))",
            "x(import(\"/out/a.js\"),import(\"/outhttps://x.test/a.js\"))",
        ),
    ] {
        assert_eq!(dynamic(source).as_deref(), Ok(expected), "{source}");
    }
}

#[test]
fn rejects_dynamic_imports_that_need_the_compiler() {
    for source in [
        "x(import('./a/'+b))",
        "x(import('/a/'+b))",
        "x(import('a/'+b))",
        "x(import('\\x2e/a/'+b))",
        "x(import(('../a/')+b))",
        "x(import(a?'./b.js':c))",
        "x(import(a||'./b.js'))",
        "x(import(['./a.js','./b.js'][c]))",
        "x(import({a:'./a.js',b:'./b.js'}[c]))",
        "x(import('./{}.js'.replace('{}',a)))",
        "x(import(`./${a}/${b}.js`))",
        "x(import(`${'./a'}/${b}.js`))",
        "x(import(new URL('./a.js',import.meta.url)))",
        "x(import(new URL(`a/${b}.js`,import.meta.url).href))",
        "let a=`./b/${c}.js`;x(import(a))",
        "var a='./b.js';x(import(a))",
        "const a='./b/'+c;x(import(a))",
        "const a=`./b/${c}.js`;x(import(a+d))",
        "const a='./b/',d=a+c;x(import(d))",
        "x(()=>import(d));const d=a,a=`./b/${c}.js`",
        "x(<a b={()=>{const c='./d.js';return import(c)}} key='e'/>)",
        "x(<a key='e' b={()=>{const c='./d.js';return import(c)}}/>)",
    ] {
        assert_eq!(dynamic(source), Err(COMPUTED.into()), "{source}");
    }
}

#[test]
fn rejects_free_node_globals() {
    for (name, advice) in NODE_GLOBALS {
        // `@` is the free name.
        for template in [
            "x(@)",
            "x(typeof @)",
            "x(@.a)",
            "x(`${@}`)",
            "x({@})",
            "x({[@]: 1})",
            "x({NAME: @})",
            "@ = 1",
            "x(<a b={@}/>)",
            "function f(){return @}x(f)",
            "{let NAME=1;x(NAME)}x(@)",
            "function f(a=@){var NAME;x(a,NAME)}x(f)",
        ] {
            let template = template.replace("NAME", name);
            let at = template.find('@').unwrap();
            let source = template.replace('@', name);
            let expected = Err(format!("{advice}: free {name} at byte {at}"));
            for result in emit(&source) {
                assert_eq!(result, expected, "{source}");
            }
        }
        let escaped = format!("x(\\u{:04x}{})", name.as_bytes()[0], &name[1..]);
        for result in emit(&escaped) {
            let expected = Err(format!("{advice}: free {name} at byte 2"));
            assert_eq!(result, expected, "{escaped}");
        }
    }
}

#[test]
fn allows_bound_node_global_names_and_property_names() {
    for (name, _) in NODE_GLOBALS {
        for template in [
            "const NAME=1;x(NAME)",
            "export const NAME=1",
            "import NAME from 'p';x(NAME)",
            "import {a as NAME} from 'p';x(NAME)",
            "import {NAME as a} from 'p';x(a)",
            "const a=1;export {a as NAME}",
            "function NAME(){}x(NAME)",
            "class NAME{}x(NAME)",
            "x(function NAME(){return NAME})",
            "function f(){x(NAME);var NAME}x(f)",
            "x(NAME=>NAME)",
            "x(({NAME})=>NAME)",
            "try{y()}catch(NAME){x(NAME)}",
            "x({NAME:1})",
            "x({NAME(){}})",
            "const {NAME:a}=y;x(a)",
            "x(class{NAME(){} static NAME=1})",
            "x(a.NAME)",
            "x(a?.NAME)",
            "a.NAME=1",
            "x(<a NAME='b'/>)",
            "NAME:for(;;){break NAME}",
            "x('NAME',`NAME`)/* NAME */",
        ] {
            let source = template.replace("NAME", name);
            for result in emit(&source) {
                assert_eq!(result, Ok(()), "{source}");
            }
        }
    }
}
