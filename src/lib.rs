pub mod analysis;
pub mod backends;
pub mod boundary;
pub mod execution;
pub mod flow_contract;
pub mod format_files;
pub mod forms;
pub mod ide;
pub mod interaction;
pub mod language;
pub mod limits;
pub mod lsp;
pub mod mcp;
pub mod migration;
pub mod providers;
pub mod removed;
pub mod render;
pub mod resources;
pub mod runtime;
pub mod values;
// Compatibility exports; implementations live at their architectural boundary.
pub use backends::wasm;
pub use backends::web;
pub(crate) use language::actions;
pub use language::{ast, check, ir, lexer, parser, template, types};
pub use providers::fixture;
pub mod artifacts;
pub mod assets;
pub mod demo;
pub mod deployment;
pub mod emit;
pub mod server;
pub mod source_files;
pub use language::modules;

use serde::Serialize;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Diagnostic {
    pub code: String,
    pub message: String,
    #[serde(flatten)]
    details: Box<DiagnosticDetails>,
}

/// Keep optional source context out of every successful Result's stack layout.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DiagnosticDetails {
    pub severity: Severity,
    pub generated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub range: Option<language::source::ByteRange>,
    pub line: usize,
    pub column: usize,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub related: Vec<RelatedDiagnostic>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub wcag_sc: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quick_fix: Option<String>,
}

impl std::ops::Deref for Diagnostic {
    type Target = DiagnosticDetails;
    fn deref(&self) -> &Self::Target {
        &self.details
    }
}
impl std::ops::DerefMut for Diagnostic {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.details
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RelatedDiagnostic {
    pub message: String,
    pub file: Option<usize>,
    pub range: Option<language::source::ByteRange>,
    pub line: usize,
    pub column: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Error,
    Warning,
}

impl Diagnostic {
    pub fn warning(code: &str, message: impl Into<String>, span: ast::Span) -> Self {
        let mut diagnostic = Self::new(code, message, 0, 0).at_span(span);
        diagnostic.severity = Severity::Warning;
        diagnostic
    }
    pub(crate) fn locate(
        mut self,
        sources: &std::collections::BTreeMap<usize, language::source::SourceFile>,
    ) -> Self {
        if let Some(file) = self.file.and_then(|id| sources.get(&id)) {
            self.source = Some(file.path().into());
            if let Some((line, column)) = self.range.and_then(|range| file.position(range.start)) {
                self.line = line;
                self.column = column;
            }
        }
        for related in &mut self.related {
            if let Some(file) = related.file.and_then(|id| sources.get(&id)) {
                related.source = Some(file.path().into());
                if let Some((line, column)) =
                    related.range.and_then(|range| file.position(range.start))
                {
                    related.line = line;
                    related.column = column;
                }
            }
        }
        self
    }
    pub fn new(code: &str, message: impl Into<String>, line: usize, column: usize) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            details: Box::new(DiagnosticDetails {
                severity: Severity::Error,
                generated: true,
                file: None,
                source: None,
                range: None,
                line,
                column,
                related: vec![],
                wcag_sc: vec![],
                quick_fix: None,
            }),
        }
    }
    pub fn with_wcag(mut self, criteria: &[&str]) -> Self {
        self.wcag_sc = criteria.iter().map(|s| (*s).to_owned()).collect();
        self
    }
    pub fn with_quick_fix(mut self, hint: impl Into<String>) -> Self {
        self.quick_fix = Some(hint.into());
        self
    }
    pub fn at_span(mut self, span: ast::Span) -> Self {
        self.generated = span.generated;
        self.line = span.line;
        self.column = span.column;
        self.file = span.file;
        self.range = span.range;
        self
    }
    pub fn with_fallback_span(self, span: ast::Span) -> Self {
        if self.file.is_none() && self.range.is_none() {
            self.at_span(span)
        } else {
            self
        }
    }
    pub fn related_span(self, message: &str, span: ast::Span) -> Self {
        self.related_source_span(message, span, None)
    }
    pub(crate) fn related_source_span(
        mut self,
        message: &str,
        span: ast::Span,
        source: Option<&str>,
    ) -> Self {
        if self.related.len() < crate::limits::origin_chain()
            && !self.related.iter().any(|related| {
                related.message == message
                    && related.source.as_deref() == source
                    && related.file == span.file
                    && related.range == span.range
            })
        {
            self.related.push(RelatedDiagnostic {
                message: message.into(),
                file: span.file,
                range: span.range,
                line: span.line,
                column: span.column,
                source: source.map(str::to_owned),
            });
        }
        self
    }
}

impl std::fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if let Some(source) = &self.source {
            write!(f, "{source}: ")?;
        }
        write!(f, "{}", self.code)?;
        if !self.generated && self.line > 0 && self.column > 0 {
            write!(f, " at {}:{}", self.line, self.column)?;
        }
        write!(f, ": {}", self.message)?;
        if !self.wcag_sc.is_empty() {
            write!(f, " [WCAG {}]", self.wcag_sc.join(", "))?;
        }
        if let Some(hint) = &self.quick_fix {
            write!(f, " (fix: {hint})")?;
        }
        Ok(())
    }
}
impl std::error::Error for Diagnostic {}

/// Compile the wodget demo. Use parser::parse, check::check and web::emit
/// directly to emit the same application without the demo presentation.
pub fn compile_with_limits(
    source: &str,
    policy: &check::Policy,
    limits: &limits::CompilerLimits,
) -> Result<artifacts::Artifacts, Diagnostic> {
    limits.run(|| compile(source, policy))
}

pub fn compile(source: &str, policy: &check::Policy) -> Result<artifacts::Artifacts, Diagnostic> {
    let program = parser::parse(source)?;
    let checked = check::check(&program, policy)?;
    Ok(demo::emit(&checked))
}

pub use backends::web::styles as css;
