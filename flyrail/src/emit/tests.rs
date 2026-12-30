use super::environment::Environment;
use super::{NODE_PATHS, REACT};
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
