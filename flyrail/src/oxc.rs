//! BENCHMARK ONLY: finds the import edges of a JavaScript file with Oxc.
//!
//! Oxc's parser does the work. The AST is only walked when the file has a dynamic import or might
//! call `require`, and scopes are only resolved when the file also declares something named
//! `require`.

use std::borrow::Cow;

use memchr::memmem;
use oxc_allocator::Allocator;
use oxc_ast::ast::{
    Argument, BindingIdentifier, CallExpression, ExportAllDeclaration, ExportFromDeclaration,
    Expression, ImportDeclaration, ImportExpression, Program, Statement,
};
use oxc_ast_visit::{Visit, walk};
use oxc_parser::{ParseOptions, Parser, ParserReturn};
use oxc_semantic::SemanticBuilder;
use oxc_span::SourceType;
use oxc_str::JSStr;
use oxc_syntax::node::NodeId;

use crate::Edge;

/// Returns the edges in source order, or the syntax errors that the parser found.
pub fn parse<'a>(
    allocator: &'a Allocator,
    source: &'a str,
    jsx: bool,
) -> Result<Vec<Edge<'a>>, String> {
    let mut parsed = parse_program(allocator, source, jsx, false);
    // CommonJS allows a top-level `return`, but a module does not, and which of the two this is
    // is only known now.
    if parsed.diagnostics.has_errors() && !parsed.program.source_type.is_module() {
        parsed = parse_program(allocator, source, jsx, true);
    }
    if parsed.diagnostics.has_errors() {
        let messages: Vec<_> = parsed
            .diagnostics
            .errors()
            .map(ToString::to_string)
            .collect();
        return Err(messages.join("; "));
    }

    let has_dynamic_import = parsed
        .module_record
        .is_some_and(|record| !record.dynamic_imports.is_empty());
    let program: &'a Program<'a> = allocator.alloc(parsed.program);
    let mut finder = Finder::default();

    if has_dynamic_import || may_name_require(source) {
        finder.visit_program(program);
    } else {
        for statement in &program.body {
            match statement {
                Statement::ImportDeclaration(it) => finder.visit_import_declaration(it),
                Statement::ExportFromDeclaration(it) => finder.visit_export_from_declaration(it),
                Statement::ExportAllDeclaration(it) => finder.visit_export_all_declaration(it),
                _ => {}
            }
        }
    }

    if finder.declares_require && !finder.requires.is_empty() {
        finder.remove_shadowed(program);
    }
    Ok(finder.edges)
}

fn parse_program<'a>(
    allocator: &'a Allocator,
    source: &'a str,
    jsx: bool,
    allow_return_outside_function: bool,
) -> ParserReturn<'a> {
    Parser::new(allocator, source, SourceType::unambiguous().with_jsx(jsx))
        .with_options(ParseOptions {
            allow_return_outside_function,
            build_module_record: true,
            preserve_parens: false,
            ..ParseOptions::default()
        })
        .parse()
}

/// Whether the file could hold an identifier named `require`, which may be spelt with escapes.
fn may_name_require(source: &str) -> bool {
    let source = source.as_bytes();
    memmem::find(source, b"require").is_some() || memmem::find(source, b"\\u").is_some()
}

#[derive(Default)]
struct Finder<'a> {
    edges: Vec<Edge<'a>>,
    /// The index in `edges` of each `require` call, and the node of its callee.
    requires: Vec<(usize, NodeId)>,
    declares_require: bool,
}

impl<'a> Finder<'a> {
    fn push(&mut self, kind: &'static str, path: JSStr<'a>) {
        let path = match path.as_str() {
            Some(path) => Cow::Borrowed(path),
            None => Cow::Owned(
                char::decode_utf16(path.encode_utf16())
                    .map(|unit| unit.unwrap_or(char::REPLACEMENT_CHARACTER))
                    .collect(),
            ),
        };
        self.edges.push(Edge { kind, path });
    }

    /// Removes the calls whose `require` is declared in the file.
    fn remove_shadowed(&mut self, program: &'a Program<'a>) {
        let scoping = SemanticBuilder::new()
            .build(program)
            .semantic
            .into_scoping();
        let mut shadowed = Vec::new();
        for symbol in scoping
            .symbol_ids()
            .filter(|&id| scoping.symbol_name(id) == "require")
        {
            shadowed.extend(
                scoping
                    .get_resolved_references(symbol)
                    .map(|it| it.node_id()),
            );
        }
        shadowed.sort_unstable();

        let mut requires = self.requires.iter().peekable();
        let mut index = 0;
        self.edges.retain(|_| {
            let require = requires.next_if(|(at, _)| *at == index);
            index += 1;
            require.is_none_or(|(_, callee)| shadowed.binary_search(callee).is_err())
        });
    }
}

impl<'a> Visit<'a> for Finder<'a> {
    fn visit_import_declaration(&mut self, it: &ImportDeclaration<'a>) {
        self.push("static", it.source.value);
        walk::walk_import_declaration(self, it);
    }

    fn visit_export_from_declaration(&mut self, it: &ExportFromDeclaration<'a>) {
        self.push("static", it.source.value);
    }

    fn visit_export_all_declaration(&mut self, it: &ExportAllDeclaration<'a>) {
        self.push("static", it.source.value);
    }

    fn visit_import_expression(&mut self, it: &ImportExpression<'a>) {
        match &it.source {
            Expression::StringLiteral(path) => self.push("dynamic", path.value),
            Expression::TemplateLiteral(path) if path.expressions.is_empty() => {
                if let Some(path) = path.quasis[0].value.cooked {
                    self.push("dynamic", path);
                }
            }
            _ => {}
        }
        walk::walk_import_expression(self, it);
    }

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        if !it.optional
            && let Expression::Identifier(callee) = &it.callee
            && callee.name == "require"
        {
            let path = match it.arguments.as_slice() {
                [Argument::StringLiteral(s)] => Some(s.value),
                [Argument::TemplateLiteral(t)] if t.expressions.is_empty() => {
                    t.quasis[0].value.cooked
                }
                _ => None,
            };
            if let Some(path) = path {
                self.requires.push((self.edges.len(), callee.node_id.get()));
                self.push("require", path);
            }
        }
        walk::walk_call_expression(self, it);
    }

    fn visit_binding_identifier(&mut self, it: &BindingIdentifier<'a>) {
        self.declares_require |= it.name == "require";
    }
}
