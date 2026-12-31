//! BENCHMARK ONLY: compiles a JavaScript or JSX module to standalone ESM with Oxc.
//!
//! The target is esnext, so the only syntax that is transformed is JSX, to `react/jsx-runtime`.
//! There is no compression, tree shaking or source map.

use std::path::Path;

use oxc_allocator::Allocator;
use oxc_codegen::{Codegen, CodegenOptions};
use oxc_diagnostics::Diagnostics;
use oxc_mangler::{Mangler, ManglerReturn};
use oxc_parser::Parser;
use oxc_semantic::SemanticBuilder;
use oxc_span::SourceType;
use oxc_transformer::{JsxOptions, JsxRuntime, TransformOptions, Transformer};

/// Returns the compiled module, or the errors found in it. All working memory that Oxc allows to be
/// supplied comes from `arena`, which the caller resets between files.
pub fn transform(
    arena: &Allocator,
    source: &str,
    path: &str,
    compact: bool,
) -> Result<String, String> {
    let path = Path::new(path);
    let jsx = path.extension().is_some_and(|extension| extension == "jsx");

    let parsed = Parser::new(arena, source, SourceType::mjs().with_jsx(jsx)).parse();
    check(&parsed.diagnostics)?;
    let mut program = parsed.program;

    // A plain JavaScript file reaches the mangler as it was parsed, so one analysis serves both the
    // syntax checks and the mangler. JSX needs a second one, after its transform.
    let mangle_directly = compact && !jsx;
    let analysed = SemanticBuilder::new()
        .with_check_syntax_error(true)
        .with_build_nodes(mangle_directly)
        .with_class_table(mangle_directly)
        .build(&program);
    check(&analysed.diagnostics)?;

    let mangled = if mangle_directly {
        let mut semantic = analysed.semantic;
        let class_private_mappings =
            Mangler::new_with_temp_allocator(arena).build_with_semantic(&mut semantic, &program);
        Some(ManglerReturn {
            scoping: semantic.into_scoping(),
            class_private_mappings,
        })
    } else {
        if jsx {
            let scoping = analysed.semantic.into_scoping();
            let transformed = Transformer::new(arena, path, &transform_options())
                .build_with_scoping(scoping, &mut program);
            check(&transformed.diagnostics)?;
        }
        compact.then(|| Mangler::new_with_temp_allocator(arena).build(&program))
    };

    let codegen = match mangled {
        Some(mangled) => Codegen::new()
            .with_options(CodegenOptions::minify())
            .with_scoping(Some(mangled.scoping))
            .with_private_member_mappings(Some(mangled.class_private_mappings)),
        None => Codegen::new(),
    };
    Ok(codegen.build(&program).code)
}

/// The default `env` is esnext: it lowers nothing.
fn transform_options() -> TransformOptions {
    TransformOptions {
        jsx: JsxOptions {
            jsx_plugin: true,
            runtime: JsxRuntime::Automatic,
            // `pure: false`, from `disable`, only drops the tree shaking annotations when an import
            // source is named. This is the default one.
            import_source: Some("react".into()),
            ..JsxOptions::disable()
        },
        ..TransformOptions::default()
    }
}

fn check(diagnostics: &Diagnostics) -> Result<(), String> {
    if !diagnostics.has_errors() {
        return Ok(());
    }
    let messages: Vec<_> = diagnostics.errors().map(ToString::to_string).collect();
    Err(messages.join("; "))
}
