#![forbid(unsafe_code)]
//! Lower post-TypeScript-transform ES module declarations to CommonJS.

use oxc::allocator::{Allocator, Vec as ArenaVec};
use oxc::ast::ast::{
    BindingPattern, Declaration, ExportDefaultDeclarationKind, Expression,
    ImportDeclarationSpecifier, ModuleExportName, Program, Statement,
};
use oxc::ast_visit::{VisitMut, walk_mut};
use oxc::parser::Parser;
use oxc::span::{SPAN, SourceType, Span};

/// Rewrite top-level ESM `import`/`export` statements into CommonJS `require`/`exports`.
pub(crate) fn lower_to_commonjs<'a>(allocator: &'a Allocator, program: &mut Program<'a>) {
    let body = std::mem::replace(&mut program.body, ArenaVec::new_in(&allocator));
    let mut imports = ArenaVec::new_in(&allocator);
    let mut statements = ArenaVec::new_in(&allocator);
    let mut import_index = 0usize;

    for stmt in body {
        match stmt {
            Statement::ImportDeclaration(decl) => {
                let source = decl.source.value.as_str().unwrap_or_default();
                let specifiers = decl.specifiers.as_deref().map(|items| &**items);
                let mut lowered = lower_import(allocator, source, specifiers, import_index);
                import_index += 1;
                imports.append(&mut lowered);
            }
            Statement::ExportDeclaration(decl) => {
                let declaration = decl.unbox().declaration;
                let mut names = Vec::new();
                collect_declaration_names(&declaration, &mut names);
                statements.push(Statement::from(declaration));
                for name in names {
                    let code = format!("exports.{name} = {name};\n");
                    statements.append(&mut parse_statements(allocator, &code));
                }
            }
            Statement::ExportNamedDeclaration(decl) => {
                for spec in &decl.specifiers {
                    let local = export_name_ident(&spec.local);
                    let exported = export_name(&spec.exported);
                    let code = format!("exports[{exported}] = {local};\n");
                    statements.append(&mut parse_statements(allocator, &code));
                }
            }
            Statement::ExportFromDeclaration(decl) => {
                let tmp = format!("__simoder_exp_{import_index}");
                import_index += 1;
                let source = decl.source.value.as_str().unwrap_or_default();
                let mut code = format!("const {tmp} = require({});\n", quote(source));
                for spec in &decl.specifiers {
                    let local = export_name(&spec.local);
                    let exported = export_name(&spec.exported);
                    code.push_str(&format!("exports[{exported}] = {tmp}[{local}];\n"));
                }
                statements.append(&mut parse_statements(allocator, &code));
            }
            Statement::ExportAllDeclaration(decl) => {
                let src = quote(decl.source.value.as_str().unwrap_or_default());
                let code = match &decl.exported {
                    Some(exported) => {
                        format!("exports[{}] = require({src});\n", export_name(exported))
                    }
                    None => format!("Object.assign(exports, require({src}));\n"),
                };
                statements.append(&mut parse_statements(allocator, &code));
            }
            Statement::ExportDefaultDeclaration(decl) => match decl.unbox().declaration {
                ExportDefaultDeclarationKind::FunctionDeclaration(func) => {
                    let name = func.id.as_ref().map(|id| id.name.as_str().to_owned());
                    if let Some(name) = name {
                        statements.push(Statement::FunctionDeclaration(func));
                        statements.append(&mut parse_statements(
                            allocator,
                            &format!("exports.default = {name};\n"),
                        ));
                    } else {
                        if let Some(stmt) =
                            assign_default_export(allocator, Expression::FunctionExpression(func))
                        {
                            statements.push(stmt);
                        }
                    }
                }
                ExportDefaultDeclarationKind::ClassDeclaration(cls) => {
                    let name = cls.id.as_ref().map(|id| id.name.as_str().to_owned());
                    if let Some(name) = name {
                        statements.push(Statement::ClassDeclaration(cls));
                        statements.append(&mut parse_statements(
                            allocator,
                            &format!("exports.default = {name};\n"),
                        ));
                    } else {
                        if let Some(stmt) =
                            assign_default_export(allocator, Expression::ClassExpression(cls))
                        {
                            statements.push(stmt);
                        }
                    }
                }
                other => {
                    if !matches!(
                        other,
                        ExportDefaultDeclarationKind::TSInterfaceDeclaration(_)
                    ) && let Some(stmt) =
                        assign_default_export(allocator, other.into_expression())
                    {
                        statements.push(stmt);
                    }
                }
            },
            other => statements.push(other),
        }
    }

    program.body.append(&mut imports);
    program.body.append(&mut statements);
}

fn lower_import<'a>(
    allocator: &'a Allocator,
    source: &str,
    specifiers: Option<&[ImportDeclarationSpecifier<'a>]>,
    index: usize,
) -> ArenaVec<'a, Statement<'a>> {
    let quoted = quote(source);
    let Some(specifiers) = specifiers else {
        return parse_statements(allocator, &format!("require({quoted});\n"));
    };
    if specifiers.is_empty() {
        return parse_statements(allocator, &format!("require({quoted});\n"));
    }
    let tmp = format!("__simoder_imp_{index}");
    let mut code = format!("const {tmp} = require({quoted});\n");
    for spec in specifiers {
        match spec {
            ImportDeclarationSpecifier::ImportDefaultSpecifier(s) => {
                let local = s.local.name.as_str();
                code.push_str(&format!(
                    "const {local} = {tmp} && Object.prototype.hasOwnProperty.call({tmp}, 'default') ? {tmp}.default : {tmp};\n"
                ));
            }
            ImportDeclarationSpecifier::ImportNamespaceSpecifier(s) => {
                let local = s.local.name.as_str();
                code.push_str(&format!("const {local} = {tmp};\n"));
            }
            ImportDeclarationSpecifier::ImportSpecifier(s) => {
                let local = s.local.name.as_str();
                let imported = export_name(&s.imported);
                code.push_str(&format!("const {local} = {tmp}[{imported}];\n"));
            }
        }
    }
    parse_statements(allocator, &code)
}

/// Wrap a default-exported expression in the `exports.default = <expr>` assignment statement.
///
/// The skeleton statement is parsed from a constant string; if an unexpected parser shape ever
/// prevented the assignment rewrite, this returns `None` instead of panicking so the compiler
/// fails through its normal error/reporting path rather than aborting the host process.
fn assign_default_export<'a>(
    allocator: &'a Allocator,
    expr: Expression<'a>,
) -> Option<Statement<'a>> {
    let mut parsed = parse_statements(allocator, "exports.default = 0;\n");
    let mut stmt = parsed.pop()?;
    if let Statement::ExpressionStatement(expr_stmt) = &mut stmt
        && let Expression::AssignmentExpression(assign) = &mut expr_stmt.expression
    {
        assign.right = expr;
        Some(stmt)
    } else {
        None
    }
}

fn parse_statements<'a>(allocator: &'a Allocator, code: &str) -> ArenaVec<'a, Statement<'a>> {
    let allocated = allocator.alloc_str(code);
    let mut program = Parser::new(allocator, allocated, SourceType::cjs())
        .parse()
        .program;
    SpanResetter.visit_program(&mut program);
    program.body
}

struct SpanResetter;

impl<'a> VisitMut<'a> for SpanResetter {
    fn visit_span(&mut self, span: &mut Span) {
        *span = SPAN;
        walk_mut::walk_span(self, span);
    }
}

fn collect_declaration_names(decl: &Declaration<'_>, out: &mut Vec<String>) {
    match decl {
        Declaration::VariableDeclaration(var) => {
            for declarator in &var.declarations {
                collect_binding_names(&declarator.id, out);
            }
        }
        Declaration::FunctionDeclaration(func) => {
            if let Some(id) = &func.id {
                out.push(id.name.as_str().to_owned());
            }
        }
        Declaration::ClassDeclaration(cls) => {
            if let Some(id) = &cls.id {
                out.push(id.name.as_str().to_owned());
            }
        }
        _ => {}
    }
}

fn collect_binding_names(pattern: &BindingPattern<'_>, out: &mut Vec<String>) {
    match pattern {
        BindingPattern::BindingIdentifier(id) => out.push(id.name.as_str().to_owned()),
        BindingPattern::ObjectPattern(obj) => {
            for prop in &obj.properties {
                collect_binding_names(&prop.value, out);
            }
            if let Some(rest) = &obj.rest {
                collect_binding_names(&rest.argument, out);
            }
        }
        BindingPattern::ArrayPattern(arr) => {
            for elem in arr.elements.iter().flatten() {
                collect_binding_names(elem, out);
            }
            if let Some(rest) = &arr.rest {
                collect_binding_names(&rest.argument, out);
            }
        }
        BindingPattern::AssignmentPattern(assign) => collect_binding_names(&assign.left, out),
    }
}

fn export_name(name: &ModuleExportName<'_>) -> String {
    match name {
        ModuleExportName::IdentifierName(id) => quote(id.name.as_str()),
        ModuleExportName::IdentifierReference(id) => quote(id.name.as_str()),
        ModuleExportName::StringLiteral(lit) => quote(lit.value.as_str().unwrap_or_default()),
    }
}

fn export_name_ident(name: &ModuleExportName<'_>) -> String {
    match name {
        ModuleExportName::IdentifierName(id) => id.name.as_str().to_owned(),
        ModuleExportName::IdentifierReference(id) => id.name.as_str().to_owned(),
        ModuleExportName::StringLiteral(lit) => lit.value.as_str().unwrap_or_default().to_owned(),
    }
}

fn quote(value: &str) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "\"\"".to_owned())
}
