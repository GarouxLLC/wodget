//! Pure syntax admission for an independently pinned, self-contained factory
//! expression. Parsing is not execution and does not establish host-code safety.
use super::{Error, Result};
use oxc_allocator::Allocator;
use oxc_ast::ast::{ImportExpression, MetaProperty, Statement};
use oxc_ast_visit::Visit;
use oxc_parser::{ParseOptions, Parser};
use oxc_semantic::SemanticBuilder;
use oxc_span::SourceType;

pub fn validate(source: &str) -> Result<()> {
    if source.is_empty()
        || source.len() > crate::limits::provider_source_bytes()
        || source.contains('\0')
    {
        return Err(Error::Budget);
    }
    let allocator = Allocator::default();
    // Match the generated synchronous factory context, including await/yield
    // restrictions. Parser alone intentionally omits some ECMAScript early errors.
    let wrapped = format!("const pnFactory = () => (\n{source}\n);");
    let parsed = Parser::new(&allocator, &wrapped, SourceType::mjs())
        .with_options(ParseOptions {
            parse_regular_expression: true,
            ..ParseOptions::default()
        })
        .parse();
    if !parsed.errors.is_empty() || parsed.panicked || parsed.program.body.len() != 1 {
        return Err(Error::Encoding);
    }
    if !SemanticBuilder::new()
        .with_check_syntax_error(true)
        .build(&parsed.program)
        .errors
        .is_empty()
    {
        return Err(Error::Encoding);
    }
    let Statement::VariableDeclaration(declaration) = &parsed.program.body[0] else {
        return Err(Error::Encoding);
    };
    if declaration.declarations.len() != 1 {
        return Err(Error::Encoding);
    }
    let expression = declaration.declarations[0]
        .init
        .as_ref()
        .ok_or(Error::Encoding)?;
    let mut imports = Imports(false);
    imports.visit_expression(expression);
    if imports.0 {
        return Err(Error::Schema);
    }
    Ok(())
}

struct Imports(bool);
impl<'a> Visit<'a> for Imports {
    fn visit_import_expression(&mut self, _: &ImportExpression<'a>) {
        self.0 = true;
    }
    fn visit_meta_property(&mut self, property: &MetaProperty<'a>) {
        if property.meta.name == "import" {
            self.0 = true;
        }
    }
}
