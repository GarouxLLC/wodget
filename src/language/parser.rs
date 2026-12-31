use crate::{
    Diagnostic,
    ast::*,
    lexer::{self, Kind, Token},
};

/// Deterministic cap on collected syntax/lex diagnostics in recovering mode.
pub const MAX_RECOVERY_DIAGNOSTICS: usize = 256;

pub fn parse(source: &str) -> Result<Program, Diagnostic> {
    let unit = parse_unit(source)?;
    if unit.library || !unit.imports.is_empty() {
        return Err(Diagnostic::new(
            "MODULE_RESOLUTION",
            "use modules::link or the file-based CLI for module sources",
            0,
            0,
        )
        .at_span(unit.program.span));
    }
    let span = unit.program.span;
    super::behaviors::lower(unit.program).map_err(|error| error.with_fallback_span(span))
}

/// Error-recovering parser returning a partial `Program` (when recoverable) and
/// all collected lex/syntax diagnostics (capped at `MAX_RECOVERY_DIAGNOSTICS`).
pub fn parse_recovering(source: &str) -> (Option<Program>, Vec<Diagnostic>) {
    let (unit, mut diagnostics) = parse_unit_recovering(source);
    let Some(unit) = unit else {
        return (None, diagnostics);
    };
    if unit.library || !unit.imports.is_empty() {
        push_capped_diagnostic(
            &mut diagnostics,
            normalize_parse_diagnostic(
                Diagnostic::new(
                    "MODULE_RESOLUTION",
                    "use modules::link or the file-based CLI for module sources",
                    0,
                    0,
                )
                .at_span(unit.program.span),
                source,
            ),
        );
        return (Some(unit.program), diagnostics);
    }
    let span = unit.program.span;
    let fallback_program = unit.program.clone();
    match super::behaviors::lower(unit.program) {
        Ok(program) => (Some(program), diagnostics),
        Err(error) => {
            push_capped_diagnostic(
                &mut diagnostics,
                normalize_parse_diagnostic(error.with_fallback_span(span), source),
            );
            (Some(fallback_program), diagnostics)
        }
    }
}

/// Error-recovering unit parser returning a partial `Unit` (when recoverable)
/// and all collected lex/syntax diagnostics (capped at `MAX_RECOVERY_DIAGNOSTICS`).
pub fn parse_unit_recovering(source: &str) -> (Option<super::modules::Unit>, Vec<Diagnostic>) {
    if let Ok((unit, _, _)) = parse_source(source, None) {
        return (Some(unit), Vec::new());
    }
    if source.len() > crate::limits::source_file_bytes() {
        let diag = normalize_parse_diagnostic(
            Diagnostic::new("LEX_SIZE", "prototype source exceeds 512 KiB", 1, 1),
            source,
        );
        return (None, vec![diag]);
    }
    let mut diagnostics = Vec::new();
    let tokens = match lexer::lex(source) {
        Ok(tokens) => tokens,
        Err(_) => lex_recovering(source, &mut diagnostics),
    };
    let mut parser = Parser {
        tokens,
        at: 0,
        local_type_span: None,
        type_angles: Vec::new(),
        angle_splits: Vec::new(),
        migration: None,
        recover: true,
        diagnostics,
    };
    let mut unit = parser.program_recovering();
    if let Some(unit) = &mut unit {
        unit.program.sources.insert(
            0,
            super::source::SourceFile::new("input.ifc".into(), source),
        );
    }
    let file = super::source::SourceFile::new("input.ifc".into(), source);
    let mut normalized = Vec::new();
    for diag in parser.diagnostics {
        push_capped_diagnostic(
            &mut normalized,
            normalize_parse_diagnostic_with_file(diag, &file),
        );
    }
    if normalized.is_empty()
        && let Err(diag) = parse_source(source, None)
    {
        normalized.push(diag);
    }
    (unit, normalized)
}

fn normalize_parse_diagnostic(error: Diagnostic, source: &str) -> Diagnostic {
    let file = super::source::SourceFile::new("input.ifc".into(), source);
    normalize_parse_diagnostic_with_file(error, &file)
}

fn normalize_parse_diagnostic_with_file(
    mut error: Diagnostic,
    file: &super::source::SourceFile,
) -> Diagnostic {
    if error.range.is_none() {
        error.range = file.point(error.line, error.column);
    }
    if error.range.is_some() {
        error.file = Some(0);
        error.generated = false;
    }
    error.source = Some("input.ifc".into());
    error
}

fn push_capped_diagnostic(diagnostics: &mut Vec<Diagnostic>, diagnostic: Diagnostic) {
    if diagnostics.len() >= MAX_RECOVERY_DIAGNOSTICS {
        return;
    }
    if diagnostics.iter().any(|existing| {
        existing.code == diagnostic.code
            && existing.message == diagnostic.message
            && existing.line == diagnostic.line
            && existing.column == diagnostic.column
            && existing.range == diagnostic.range
    }) {
        return;
    }
    diagnostics.push(diagnostic);
}

pub(crate) fn parse_unit(source: &str) -> Result<super::modules::Unit, Diagnostic> {
    parse_unit_with_angles(source).map(|(unit, _)| unit)
}
/// Concrete type delimiters distinguish `option<T>=...` from comparisons when
/// formatting, without guessing from identifier spelling in expression scope.
pub(crate) fn parse_unit_with_angles(
    source: &str,
) -> Result<(super::modules::Unit, Vec<usize>), Diagnostic> {
    parse_source(source, None).map(|(unit, angles, _)| (unit, angles))
}
/// Parse label-era or label-free source for the migration command, returning
/// every construct of the removed label system in source order and every
/// place the source is not label-era. This is the only parse that accepts a
/// removed construct; the unit it returns is read for declaration names and
/// is never checked or compiled.
pub(crate) fn parse_unit_for_migration(
    source: &str,
) -> Result<(super::modules::Unit, Migration), Diagnostic> {
    parse_source(source, Some(Migration::default())).map(|(unit, _, found)| (unit, found))
}
fn parse_source(
    source: &str,
    migration: Option<Migration>,
) -> Result<(super::modules::Unit, Vec<usize>, Migration), Diagnostic> {
    let result = (|| {
        let mut parser = Parser {
            tokens: lexer::lex(source)?,
            at: 0,
            local_type_span: None,
            type_angles: Vec::new(),
            angle_splits: Vec::new(),
            migration,
            recover: false,
            diagnostics: Vec::new(),
        };
        let mut unit = parser.program()?;
        unit.program.sources.insert(
            0,
            super::source::SourceFile::new("input.ifc".into(), source),
        );
        Ok((
            unit,
            parser.type_angles,
            parser.migration.unwrap_or_default(),
        ))
    })();
    result.map_err(|error: Diagnostic| normalize_parse_diagnostic(error, source))
}
/// What a migration parse found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Migration {
    /// Constructs of the removed label system, in source order.
    pub removed: Vec<Removed>,
    /// Places the label-era grammar would have rejected: a position where it
    /// required a label and none is written, and the host contract
    /// declaration it did not have. Source with both lists non-empty is
    /// neither label-era nor label-free.
    pub foreign: Vec<Foreign>,
}
/// One place a source is not label-era.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Foreign {
    pub line: usize,
    pub column: usize,
    pub what: String,
}
/// Where a construct of the removed label system was written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RemovedKind {
    /// `public`/`private` after an action parameter's type.
    ParameterLabel,
    /// `public`/`private` in `data NAME <label> {`.
    DataLabel,
    /// `public`/`private` after a form state's type.
    FormStateLabel,
    /// `public`/`private` after a component or behavior state's type.
    ComponentStateLabel,
    /// `public`/`private` after an actor state's type.
    ActorStateLabel,
    /// The `accepts <label> returns <label>` clause of a host capability.
    HostLabels,
    /// The `browser presentation <label>;` statement.
    Presentation,
    /// The `disclosure` member of a host configuration that has other members.
    DisclosureMember,
    /// A host `configuration {...}` clause whose only member is `disclosure`.
    DisclosureConfiguration,
}
/// One construct of the removed label system, found by a migration parse.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Removed {
    pub kind: RemovedKind,
    pub line: usize,
    pub column: usize,
    /// Byte range of the construct in the source it was parsed from.
    pub start: usize,
    pub end: usize,
    /// End of the token before the construct; the bytes between are trivia.
    pub previous_end: usize,
    /// The declaration the construct belongs to: a parameter, store, state or
    /// capability name. Empty for the presentation statement.
    pub name: String,
    /// The label or setting words written, in source order. For a host
    /// capability the adapter name comes first.
    pub words: Vec<String>,
}
struct Parser {
    tokens: Vec<Token>,
    at: usize,
    local_type_span: Option<Span>,
    type_angles: Vec<usize>,
    angle_splits: Vec<(usize, Token)>,
    /// `Some` only in a migration parse, which records removed label-system
    /// constructs. Every other parse rejects them with `LABEL_REMOVED`.
    migration: Option<Migration>,
    recover: bool,
    diagnostics: Vec<Diagnostic>,
}
impl Parser {
    fn push_diagnostic(&mut self, diagnostic: Diagnostic) {
        push_capped_diagnostic(&mut self.diagnostics, diagnostic);
    }
    fn sync_until(&mut self, before: usize, is_stop: fn(&Kind) -> bool) {
        if self.at > before
            && self
                .tokens
                .get(self.at.saturating_sub(1))
                .is_some_and(|t| t.kind == Kind::Symbol(';'))
        {
            return;
        }
        if self.at == before && self.peek() != &Kind::End && self.peek() != &Kind::Symbol('}') {
            self.take();
        }
        let mut brace_depth = 0usize;
        while self.peek() != &Kind::End {
            if brace_depth == 0 {
                match self.peek() {
                    Kind::Symbol(';') => {
                        self.take();
                        return;
                    }
                    Kind::Symbol('}') => return,
                    other if is_stop(other) => return,
                    _ => {}
                }
            }
            match self.peek() {
                Kind::Symbol('{') => {
                    brace_depth += 1;
                    self.take();
                }
                Kind::Symbol('}') => {
                    brace_depth = brace_depth.saturating_sub(1);
                    self.take();
                    if brace_depth == 0 {
                        return;
                    }
                }
                _ => {
                    self.take();
                }
            }
        }
    }
    fn sync_top_level(&mut self, before: usize) {
        self.sync_until(before, is_top_level_starter);
    }
    fn sync_actor_member(&mut self, before: usize) {
        self.sync_until(before, is_actor_or_top_starter);
    }
    fn sync_component_member(&mut self, before: usize) {
        self.sync_until(before, is_component_or_top_starter);
    }
    fn sync_statement(&mut self, before: usize) {
        self.sync_until(before, is_statement_or_outer_starter);
    }
    fn parse_view_block(&mut self) -> Result<Vec<Node>, Diagnostic> {
        let (source, line, column, offset) = self.block()?;
        match crate::template::parse_at(&source, line, column, offset) {
            Ok(nodes) => Ok(nodes),
            Err(err) if self.recover => Ok(parse_template_recovering(
                &source,
                line,
                column,
                offset,
                &mut self.diagnostics,
                &err,
            )),
            Err(err) => Err(err),
        }
    }
    fn span(&self) -> Span {
        let token = &self.tokens[self.at];
        Span::parsed(token.line, token.column, token.start, token.end)
    }
    fn previous_span(&self) -> Span {
        let token = &self.tokens[self.at.saturating_sub(1)];
        Span::parsed(token.line, token.column, token.start, token.end)
    }
    fn parameter(&mut self, labelled: bool) -> Result<Parameter, Diagnostic> {
        let span = self.span();
        let name = self.ident()?;
        self.symbol(':')?;
        let ty = self.ty()?;
        if labelled {
            self.former_label(RemovedKind::ParameterLabel, "action parameter", &name)?;
        }
        Ok(Parameter {
            span: span.through(self.end()),
            name,
            ty,
        })
    }
    /// A `public` or `private` keyword where the removed label system took a
    /// label. It is rejected with `LABEL_REMOVED`; a migration parse records
    /// it instead. No other token is consumed, so label-free source parses.
    fn former_label(
        &mut self,
        kind: RemovedKind,
        construct: &str,
        name: &str,
    ) -> Result<(), Diagnostic> {
        let word = match self.peek() {
            Kind::Ident(word) if word == "public" || word == "private" => word.clone(),
            _ => {
                // The label-era grammar required a label everywhere but on an
                // action parameter.
                if kind != RemovedKind::ParameterLabel {
                    self.foreign(format!("{construct} `{name}` has no label"));
                }
                return Ok(());
            }
        };
        if self.migration.is_none() {
            return Err(self.removed(&format!("the `{word}` label of {construct} `{name}`")));
        }
        let token = self.tokens[self.at].clone();
        let previous_end = self.end();
        self.take();
        self.record(kind, &token, previous_end, name, vec![word]);
        Ok(())
    }
    fn label_word(&mut self) -> Result<String, Diagnostic> {
        match self.peek().clone() {
            Kind::Ident(word) if word == "public" || word == "private" => {
                self.take();
                Ok(word)
            }
            _ => Err(self.error("expected public or private")),
        }
    }
    /// Record a construct that began at `first` and ended at the last token
    /// taken. It does nothing outside a migration parse.
    fn record(
        &mut self,
        kind: RemovedKind,
        first: &Token,
        previous_end: usize,
        name: &str,
        words: Vec<String>,
    ) {
        let end = self.end();
        if let Some(found) = &mut self.migration {
            found.removed.push(Removed {
                kind,
                line: first.line,
                column: first.column,
                start: first.start,
                end,
                previous_end,
                name: name.into(),
                words,
            });
        }
    }
    /// Note that the next token is where the label-era grammar would have
    /// failed. It does nothing outside a migration parse.
    fn foreign(&mut self, what: String) {
        let (line, column) = (self.tokens[self.at].line, self.tokens[self.at].column);
        if let Some(found) = &mut self.migration {
            found.foreign.push(Foreign { line, column, what });
        }
    }
    fn removed(&self, construct: &str) -> Diagnostic {
        let t = &self.tokens[self.at];
        crate::removed::diagnostic(construct, t.line, t.column)
            .at_span(Span::parsed(t.line, t.column, t.start, t.end))
    }
    /// A host `configuration` value just parsed from tokens `from..self.at`.
    /// Its `disclosure` member belongs to the removed label system. A
    /// migration parse records it; any other parse rejects it with
    /// `LABEL_REMOVED` at the member, before any check compares the
    /// declaration with a policy binding. The adapter's configuration check
    /// rejects the member only when it reaches a binding some other way.
    fn record_disclosure(
        &mut self,
        keyword: &Token,
        previous_end: usize,
        from: usize,
        name: &str,
    ) -> Result<(), Diagnostic> {
        let to = self.at;
        if to < from + 2 || self.tokens[from].kind != Kind::Symbol('{') {
            return Ok(());
        }
        // Members of the outer object: (name token, last value token).
        let mut members: Vec<(usize, usize)> = vec![];
        let mut depth = 0usize;
        let mut start = None;
        for at in from + 1..to - 1 {
            match &self.tokens[at].kind {
                Kind::Symbol('{' | '[') => depth += 1,
                Kind::Symbol('}' | ']') => depth = depth.saturating_sub(1),
                Kind::Symbol(',') if depth == 0 => {
                    if let Some(first) = start.take() {
                        members.push((first, at - 1));
                    }
                    continue;
                }
                _ => {}
            }
            if start.is_none() {
                start = Some(at);
            }
        }
        if let Some(first) = start {
            members.push((first, to - 2));
        }
        let Some(index) = members
            .iter()
            .position(|(first, _)| self.tokens[*first].kind == Kind::Ident("disclosure".into()))
        else {
            return Ok(());
        };
        let (first, last) = members[index];
        if self.migration.is_none() {
            let t = &self.tokens[first];
            return Err(crate::removed::diagnostic(
                &format!(
                    "the `disclosure` member of the host configuration of capability `{name}`"
                ),
                t.line,
                t.column,
            )
            .at_span(Span::parsed(t.line, t.column, t.start, t.end)));
        }
        let word = match &self.tokens[last].kind {
            Kind::String(s) if last == first + 2 => s.clone(),
            _ => String::new(),
        };
        let token = self.tokens[first].clone();
        let (kind, start, end, previous_end) = if members.len() == 1 {
            (
                RemovedKind::DisclosureConfiguration,
                keyword.start,
                self.tokens[to - 1].end,
                previous_end,
            )
        } else if index + 1 < members.len() {
            let next = self.tokens[members[index + 1].0].start;
            (
                RemovedKind::DisclosureMember,
                token.start,
                next,
                token.start,
            )
        } else {
            let before = self.tokens[members[index - 1].1].end;
            (
                RemovedKind::DisclosureMember,
                before,
                self.tokens[last].end,
                before,
            )
        };
        if let Some(found) = &mut self.migration {
            found.removed.push(Removed {
                kind,
                line: token.line,
                column: token.column,
                start,
                end,
                previous_end,
                name: name.into(),
                words: vec![word],
            });
        }
        Ok(())
    }
    fn peek(&self) -> &Kind {
        &self.tokens[self.at].kind
    }
    fn error(&self, text: &str) -> Diagnostic {
        let t = &self.tokens[self.at];
        Diagnostic::new("PARSE", text, t.line, t.column)
            .at_span(Span::parsed(t.line, t.column, t.start, t.end))
    }
    fn end(&self) -> usize {
        self.tokens[self.at.saturating_sub(1)].end
    }
    fn take(&mut self) -> Kind {
        let result = self.peek().clone();
        if result != Kind::End {
            self.at += 1;
        }
        result
    }
    // Only commit to callback syntax after seeing the arrow. In particular,
    // map_indexed(a, (b)) can be an ordinary user function call.
    fn callback_head(&self) -> Option<(usize, bool)> {
        let kind = |i: usize| self.tokens.get(i).map(|token| &token.kind);
        let mut i = self.at;
        let parens = matches!(kind(i), Some(Kind::Symbol('(')));
        i += usize::from(parens);
        let mut bindings = 0;
        while matches!(kind(i), Some(Kind::Ident(_))) {
            bindings += 1;
            i += 1;
            if !parens || !matches!(kind(i), Some(Kind::Symbol(','))) {
                break;
            }
            i += 1;
        }
        if parens {
            if !matches!(kind(i), Some(Kind::Symbol(')'))) {
                return None;
            }
            i += 1;
        }
        (matches!(kind(i), Some(Kind::Symbol('=')))
            && matches!(kind(i + 1), Some(Kind::Symbol('>'))))
        .then_some((bindings, parens))
    }

    fn symbol(&mut self, c: char) -> Result<(), Diagnostic> {
        if c == '>' && self.peek() == &Kind::Operator(">=".into()) {
            self.angle_splits
                .push((self.at, self.tokens[self.at].clone()));
            self.tokens[self.at].kind = Kind::Symbol('=');
            self.tokens[self.at].column += 1;
            self.tokens[self.at].start += 1;
            return Ok(());
        }
        if self.peek() != &Kind::Symbol(c) {
            return Err(self.error(&format!("expected '{c}'")));
        }
        self.take();
        Ok(())
    }
    fn eat(&mut self, c: char) -> bool {
        if self.peek() == &Kind::Symbol(c) {
            self.take();
            true
        } else {
            false
        }
    }
    fn keyword(&mut self, word: &str) -> Result<(), Diagnostic> {
        if self.peek() != &Kind::Ident(word.into()) {
            return Err(self.error(&format!("expected '{word}'")));
        }
        self.take();
        Ok(())
    }
    fn ident(&mut self) -> Result<String, Diagnostic> {
        if let Kind::Ident(name) = self.peek().clone() {
            if [
                "__proto__",
                "null",
                "as",
                "prototype",
                "constructor",
                "if",
                "then",
                "else",
                "true",
                "false",
            ]
            .contains(&name.as_str())
            {
                return Err(self.error("reserved identifier"));
            }
            self.take();
            Ok(name)
        } else {
            Err(self.error("expected identifier"))
        }
    }
    fn string(&mut self) -> Result<String, Diagnostic> {
        if let Kind::String(s) = self.peek().clone() {
            self.take();
            Ok(s)
        } else {
            Err(self.error("expected quoted string"))
        }
    }
    fn ty(&mut self) -> Result<Type, Diagnostic> {
        self.type_at(0)
    }
    fn type_parameters(&mut self) -> Result<Vec<TypeParameter>, Diagnostic> {
        let mut result = Vec::new();
        if self.peek() != &Kind::Symbol('<') {
            return Ok(result);
        }
        self.type_angles.push(self.tokens[self.at].start);
        self.symbol('<')?;
        loop {
            let span = self.span();
            let name = self.ident()?;
            self.symbol(':')?;
            let constraint = match self.ident()?.as_str() {
                "Value" => Constraint::Value,
                "Wire" => Constraint::Wire,
                "Key" => Constraint::Key,
                "Ordered" => Constraint::Ordered,
                _ => return Err(self.error("expected Value, Wire, Key or Ordered constraint")),
            };
            if result.len() == crate::limits::generic_parameters()
                || result.iter().any(|p: &TypeParameter| p.name == name)
            {
                return Err(
                    self.error("generic declarations require 1..8 distinct type parameters")
                );
            }
            result.push(TypeParameter {
                name,
                constraint,
                span: span.through(self.end()),
            });
            if !self.eat(',') {
                break;
            }
        }
        self.type_angles.push(self.tokens[self.at].start);
        self.symbol('>')?;
        Ok(result)
    }
    fn type_arguments(&mut self, depth: usize) -> Result<Vec<Type>, Diagnostic> {
        let mut result = Vec::new();
        if self.peek() != &Kind::Symbol('<') {
            return Ok(result);
        }
        self.type_angles.push(self.tokens[self.at].start);
        self.symbol('<')?;
        loop {
            if result.len() == crate::limits::generic_parameters() {
                return Err(self.error("at most 8 type arguments are permitted"));
            }
            result.push(self.type_at(depth + 1)?);
            if !self.eat(',') {
                break;
            }
        }
        self.type_angles.push(self.tokens[self.at].start);
        self.symbol('>')?;
        Ok(result)
    }
    fn type_at(&mut self, depth: usize) -> Result<Type, Diagnostic> {
        if depth > crate::limits::type_syntax_depth() {
            return Err(self.error("type nesting exceeds 16"));
        }
        let name = self.ident()?;
        Ok(match name.as_str() {
            "asset" => {
                self.type_angles.push(self.tokens[self.at].start);
                self.symbol('<')?;
                let kind = match self.ident()?.as_str() {
                    "image" => crate::assets::bundle::AssetKind::Image,
                    "font" => crate::assets::bundle::AssetKind::Font,
                    _ => return Err(self.error("asset type must be image or font")),
                };
                self.type_angles.push(self.tokens[self.at].start);
                self.symbol('>')?;
                Type::Asset(kind)
            }
            "element_ref" => {
                self.type_angles.push(self.tokens[self.at].start);
                self.symbol('<')?;
                let kind = crate::values::references::Kind::parse(&self.ident()?)
                    .ok_or_else(|| self.error("unknown element reference kind"))?;
                self.type_angles.push(self.tokens[self.at].start);
                self.symbol('>')?;
                Type::ElementRef(kind)
            }
            "text" => Type::Text,
            "anchor" => Type::Anchor,
            "local"
                if self.peek() == &Kind::Symbol(':')
                    && self.tokens.get(self.at + 1).is_some_and(|t| {
                        t.kind == Kind::Symbol(':') && self.tokens[self.at].end == t.start
                    }) =>
            {
                let start = self.previous_span();
                self.take();
                self.take();
                let at = self.span();
                let kind = match self.ident()?.as_str() {
                    "file" => LocalKind::File,
                    "upload_grant" => LocalKind::UploadGrant,
                    _ => {
                        return Err(Diagnostic::new(
                            "TRANSFER_TYPE",
                            "expected local::file or local::upload_grant",
                            at.line,
                            at.column,
                        )
                        .at_span(at));
                    }
                };
                if self.peek() == &Kind::Symbol('<') {
                    return Err(Diagnostic::new(
                        "TRANSFER_TYPE",
                        "local types take no arguments",
                        at.line,
                        at.column,
                    )
                    .at_span(self.span()));
                }
                self.local_type_span
                    .get_or_insert(start.through(self.end()));
                Type::Local(kind)
            }
            "number" => Type::Number,
            "bool" => Type::Bool,
            "list" | "option" | "patch" | "outcome" | "form" | "submission" | "issue"
            | "snapshot" | "query_entry" => {
                self.type_angles.push(self.tokens[self.at].start);
                self.symbol('<')?;
                let inner = self.type_at(depth + 1)?;
                self.type_angles.push(self.tokens[self.at].start);
                self.symbol('>')?;
                match name.as_str() {
                    "list" => Type::List(Box::new(inner)),
                    "option" => Type::Option(Box::new(inner)),
                    "patch" => Type::Patch(Box::new(inner)),
                    "form" => Type::Form(Box::new(inner)),
                    "submission" => Type::Submission(Box::new(inner)),
                    "issue" => Type::Issue(Box::new(inner)),
                    "snapshot" => Type::Snapshot(Box::new(inner)),
                    "query_entry" => Type::QueryEntry(Box::new(inner)),
                    _ => Type::Outcome(Box::new(inner)),
                }
            }
            _ => {
                let arguments = self.type_arguments(depth)?;
                if arguments.is_empty() {
                    Type::Record(name)
                } else {
                    Type::Application(Box::new(TypeApplication { name, arguments }))
                }
            }
        })
    }
    fn value(&mut self) -> Result<Value, Diagnostic> {
        self.value_at(0)
    }
    fn value_at(&mut self, depth: usize) -> Result<Value, Diagnostic> {
        if depth > crate::limits::literal_syntax_depth() {
            return Err(self.error("literal nesting exceeds 32"));
        }
        let start = self.tokens[self.at].clone();
        if self.eat('-') {
            let invalid = self.error("expected number after '-'");
            return if let Kind::Number(n) = self.peek().clone() {
                self.take();
                Ok(Value::Number(-n))
            } else {
                Err(invalid)
            };
        }
        if matches!(self.peek(), Kind::Symbol(';' | '}' | ')' | ',') | Kind::End) {
            return Err(
                Diagnostic::new("PARSE", "expected literal", start.line, start.column).at_span(
                    Span::parsed(start.line, start.column, start.start, start.end),
                ),
            );
        }
        match self.take() {
            Kind::String(s) => Ok(Value::Text(s)),
            Kind::Number(n) => Ok(Value::Number(n)),
            Kind::Ident(s) if s == "true" || s == "false" => Ok(Value::Bool(s == "true")),
            Kind::Ident(s) if s == "null" => Ok(Value::Null),
            Kind::Symbol('[') => {
                let mut values = vec![];
                if !self.eat(']') {
                    loop {
                        values.push(self.value_at(depth + 1)?);
                        if self.eat(']') {
                            break;
                        }
                        self.symbol(',')?;
                    }
                }
                Ok(Value::List(values))
            }
            Kind::Symbol('{') => {
                let mut fields = std::collections::BTreeMap::new();
                if !self.eat('}') {
                    loop {
                        let name = self.ident()?;
                        self.symbol(':')?;
                        if fields.insert(name, self.value_at(depth + 1)?).is_some() {
                            return Err(self.error("duplicate object field"));
                        }
                        if self.eat('}') {
                            break;
                        }
                        self.symbol(',')?;
                    }
                }
                Ok(Value::Object(fields))
            }
            _ => Err(
                Diagnostic::new("PARSE", "expected literal", start.line, start.column).at_span(
                    Span::parsed(start.line, start.column, start.start, start.end),
                ),
            ),
        }
    }
    fn program(&mut self) -> Result<super::modules::Unit, Diagnostic> {
        let program_span = self.span();
        if matches!(self.peek(), Kind::Ident(name) if name == "use") {
            return Err(Diagnostic::new(
                "STD_MANIFEST",
                "standard packages require an entry app and --std-manifest=PATH",
                program_span.line,
                program_span.column,
            ));
        }
        let library = self.peek() == &Kind::Ident("module".into());
        self.keyword(if library { "module" } else { "app" })?;
        let title = if library {
            String::new()
        } else {
            self.string()?
        };
        self.symbol('{')?;
        let mut p = Program {
            span: program_span,
            host_contract: None,
            host_contract_span: None,
            local_records: Default::default(),
            local_type_span: None,
            assets: vec![],
            fonts: vec![],
            asset_snapshots: Default::default(),
            scalar_spans: Default::default(),
            sources: Default::default(),
            native_profile: false,
            abstract_generics: false,
            visible_types: Default::default(),
            schema_names: Default::default(),
            generic_statistics: Vec::new(),
            formatting: None,
            document: None,
            behaviors: vec![],
            scalars: Default::default(),
            functions: vec![],
            unions: vec![],
            title,
            layout: String::new(),
            layout_nodes: vec![],
            tokens: vec![],
            queries: vec![],
            styles: vec![],
            data: vec![],
            capabilities: vec![],
            actors: vec![],
            records: vec![],
            operations: vec![],
            components: vec![],
        };
        let mut imports = vec![];
        let mut exports = vec![];
        let mut browser_declared = false;
        while !self.eat('}') {
            self.parse_top_level_declaration(
                &mut p,
                library,
                &mut imports,
                &mut exports,
                &mut browser_declared,
            )?;
        }
        p.local_type_span = self.local_type_span;
        p.span = program_span.through(self.end());
        if self.peek() != &Kind::End {
            return Err(self.error("unexpected content after app"));
        }
        Ok(super::modules::Unit {
            program: p,
            library,
            imports,
            exports,
        })
    }

    fn program_recovering(&mut self) -> Option<super::modules::Unit> {
        let program_span = self.span();
        if self.peek() == &Kind::End {
            self.push_diagnostic(self.error("expected 'app'"));
            return None;
        }
        let mut saw_header = false;
        let library = if self.peek() == &Kind::Ident("module".into()) {
            self.take();
            saw_header = true;
            true
        } else if self.peek() == &Kind::Ident("app".into()) {
            self.take();
            saw_header = true;
            false
        } else {
            self.push_diagnostic(self.error("expected 'app'"));
            while self.peek() != &Kind::End
                && self.peek() != &Kind::Symbol('{')
                && !is_top_level_starter(self.peek())
            {
                if self.peek() == &Kind::Ident("app".into())
                    || self.peek() == &Kind::Ident("module".into())
                {
                    break;
                }
                self.take();
            }
            if self.peek() == &Kind::Ident("module".into()) {
                self.take();
                saw_header = true;
                true
            } else if self.peek() == &Kind::Ident("app".into()) {
                self.take();
                saw_header = true;
                false
            } else {
                false
            }
        };
        let title = if library {
            String::new()
        } else if saw_header {
            match self.string() {
                Ok(t) => t,
                Err(err) => {
                    self.push_diagnostic(err);
                    String::new()
                }
            }
        } else {
            String::new()
        };
        if !self.eat('{') {
            if saw_header {
                self.push_diagnostic(self.error("expected '{'"));
                while self.peek() != &Kind::End
                    && self.peek() != &Kind::Symbol('{')
                    && !is_top_level_starter(self.peek())
                {
                    self.take();
                }
                let _ = self.eat('{');
            } else if !is_top_level_starter(self.peek()) {
                return None;
            }
        }
        let mut p = Program {
            span: program_span,
            host_contract: None,
            host_contract_span: None,
            local_records: Default::default(),
            local_type_span: None,
            assets: vec![],
            fonts: vec![],
            asset_snapshots: Default::default(),
            scalar_spans: Default::default(),
            sources: Default::default(),
            native_profile: false,
            abstract_generics: false,
            visible_types: Default::default(),
            schema_names: Default::default(),
            generic_statistics: Vec::new(),
            formatting: None,
            document: None,
            behaviors: vec![],
            scalars: Default::default(),
            functions: vec![],
            unions: vec![],
            title,
            layout: String::new(),
            layout_nodes: vec![],
            queries: vec![],
            tokens: vec![],
            styles: vec![],
            data: vec![],
            capabilities: vec![],
            actors: vec![],
            records: vec![],
            operations: vec![],
            components: vec![],
        };
        let mut imports = vec![];
        let mut exports = vec![];
        let mut browser_declared = false;
        let mut saw_closing_brace = false;
        while self.peek() != &Kind::End {
            if self.eat('}') {
                saw_closing_brace = true;
                break;
            }
            let before = self.at;
            if let Err(err) = self.parse_top_level_declaration(
                &mut p,
                library,
                &mut imports,
                &mut exports,
                &mut browser_declared,
            ) {
                self.push_diagnostic(err);
                self.sync_top_level(before);
            }
        }
        if !saw_closing_brace && saw_header {
            self.push_diagnostic(self.error("expected '}'"));
        }
        p.local_type_span = self.local_type_span;
        p.span = program_span.through(self.end());
        if self.peek() != &Kind::End {
            self.push_diagnostic(self.error("unexpected content after app"));
        }
        let has_any = saw_header
            || !p.actors.is_empty()
            || !p.components.is_empty()
            || !p.records.is_empty()
            || !p.unions.is_empty()
            || !p.data.is_empty()
            || !p.capabilities.is_empty()
            || !p.operations.is_empty()
            || !p.functions.is_empty()
            || !p.behaviors.is_empty()
            || !p.queries.is_empty()
            || !p.scalars.is_empty()
            || !p.styles.is_empty()
            || !p.assets.is_empty()
            || !p.fonts.is_empty()
            || !imports.is_empty()
            || !exports.is_empty();
        has_any.then_some(super::modules::Unit {
            program: p,
            library,
            imports,
            exports,
        })
    }

    fn parse_top_level_declaration(
        &mut self,
        p: &mut Program,
        library: bool,
        imports: &mut Vec<super::modules::Import>,
        exports: &mut Vec<(String, String, Span)>,
        browser_declared: &mut bool,
    ) -> Result<(), Diagnostic> {
        let declaration_span = self.span();
        let mut declaration = self.ident()?;
        let exported = declaration == "export";
        if exported {
            if !library {
                return Err(self.error("exports belong in a module"));
            }
            if self.peek() == &Kind::Symbol('{') {
                let names = self.module_names()?;
                if self.peek() == &Kind::Ident("from".into()) {
                    self.take();
                    let path = self.string()?;
                    self.symbol(';')?;
                    imports.push(super::modules::Import {
                        span: declaration_span.through(self.end()),
                        path,
                        names,
                        reexport: true,
                    });
                } else {
                    self.symbol(';')?;
                    exports.extend(names);
                }
                return Ok(());
            }
            declaration = self.ident()?;
            if ![
                "component",
                "fn",
                "record",
                "union",
                "type",
                "querydef",
                "behavior",
                "asset",
                "font",
            ]
            .contains(&declaration.as_str())
            {
                return Err(self.error("only library declarations can be exported"));
            }
            let Kind::Ident(name) = self.peek() else {
                return Err(self.error("expected exported declaration name"));
            };
            exports.push((name.clone(), name.clone(), self.span()));
        }
        if declaration == "browser" && !library {
            let first = self.tokens[self.at - 1].clone();
            let previous_end = self.tokens[self.at.saturating_sub(2)].end;
            if self.peek() == &Kind::Ident("presentation".into()) {
                if self.migration.is_none() {
                    return Err(self.removed("the `browser presentation` statement"));
                }
                if *browser_declared {
                    return Err(self.error("browser presentation may be declared only once"));
                }
                self.take();
                let word = self.label_word()?;
                self.symbol(';')?;
                if word == "private" {
                    p.host_contract = Some(HostContract::TrustedDocumentObservers);
                    p.host_contract_span = Some(
                        Span::parsed(first.line, first.column, first.start, first.end)
                            .through(self.end()),
                    );
                }
                self.record(
                    RemovedKind::Presentation,
                    &first,
                    previous_end,
                    "",
                    vec![word],
                );
                *browser_declared = true;
                return Ok(());
            }
            if *browser_declared {
                return Err(self.error("browser host contract may be declared only once"));
            }
            self.foreign("the `browser host contract` declaration is not label-era source".into());
            self.keyword("host")?;
            self.keyword("contract")?;
            let name = self.ident()?;
            p.host_contract = Some(HostContract::parse(&name).ok_or_else(|| {
                self.at -= 1;
                self.error(
                    "unknown browser host contract; the only host contract is trusted_document_observers",
                )
            })?);
            self.symbol(';')?;
            p.host_contract_span = Some(
                Span::parsed(first.line, first.column, first.start, first.end).through(self.end()),
            );
            *browser_declared = true;
            return Ok(());
        }
        if declaration == "import" {
            let names = if matches!(self.peek(), Kind::String(_)) {
                vec![]
            } else {
                let names = self.module_names()?;
                self.keyword("from")?;
                names
            };
            let path = self.string()?;
            self.symbol(';')?;
            imports.push(super::modules::Import {
                span: declaration_span.through(self.end()),
                path,
                names,
                reexport: false,
            });
            return Ok(());
        }
        if library
            && ![
                "component",
                "fn",
                "record",
                "union",
                "type",
                "tokens",
                "style",
                "querydef",
                "behavior",
                "asset",
                "font",
            ]
            .contains(&declaration.as_str())
        {
            return Err(self.error("libraries may declare components, pure functions, types, queries, behaviors, assets, fonts, styles, tokens and imports/exports"));
        }
        match declaration.as_str() {
            "asset" => {
                let name = self.ident()?;
                self.symbol(':')?;
                let kind = match self.ident()?.as_str() {
                    "image" => crate::assets::bundle::AssetKind::Image,
                    "font" => crate::assets::bundle::AssetKind::Font,
                    _ => return Err(self.error("asset kind must be image or font")),
                };
                self.keyword("from")?;
                let path = self.string()?;
                let mut licenses = vec![];
                if self.peek() == &Kind::Ident("licenses".into()) {
                    self.take();
                    self.symbol('[')?;
                    if !self.eat(']') {
                        loop {
                            licenses.push(self.string()?);
                            if licenses.len() > crate::limits::asset_licenses() {
                                return Err(self.error("at most eight license files per asset"));
                            }
                            if self.eat(']') {
                                break;
                            }
                            self.symbol(',')?;
                        }
                    }
                }
                self.symbol(';')?;
                p.assets.push(Asset {
                    span: declaration_span.through(self.end()),
                    name,
                    kind,
                    path,
                    licenses,
                });
                if p.assets.len() > crate::limits::asset_count() {
                    return Err(self.error("at most 256 asset declarations"));
                }
            }
            "font" => {
                let name = self.ident()?;
                self.symbol('{')?;
                let mut regular = None;
                let mut weight = None;
                let mut style = None;
                let mut display = None;
                let mut seen = std::collections::BTreeSet::new();
                while !self.eat('}') {
                    if self.recover && self.peek() == &Kind::End {
                        self.push_diagnostic(self.error("expected '}'"));
                        break;
                    }
                    let before = self.at;
                    let step = (|| -> Result<(), Diagnostic> {
                        let field = self.ident()?;
                        if !seen.insert(field.clone()) {
                            return Err(self.error("duplicate font descriptor"));
                        }
                        self.symbol(':')?;
                        match field.as_str() {
                            "regular" => regular = Some(self.ident()?),
                            "weight" => {
                                let Kind::Number(n) = self.take() else {
                                    return Err(self.error("font weight must be an integer"));
                                };
                                if !(1.0..=1000.0).contains(&n) || n.fract() != 0.0 {
                                    return Err(self.error("font weight must be in 1..1000"));
                                }
                                weight = Some(n as u16);
                            }
                            "style" => {
                                let value = self.ident()?;
                                if !["normal", "italic"].contains(&value.as_str()) {
                                    return Err(self.error("font style must be normal or italic"));
                                }
                                style = Some(value);
                            }
                            "display" => {
                                let value = self.ident()?;
                                if !["auto", "block", "swap", "fallback", "optional"]
                                    .contains(&value.as_str())
                                {
                                    return Err(self.error("invalid font display policy"));
                                }
                                display = Some(value);
                            }
                            _ => return Err(self.error("unknown font descriptor")),
                        }
                        self.symbol(';')?;
                        Ok(())
                    })();
                    if let Err(err) = step {
                        if self.recover {
                            self.push_diagnostic(err);
                            self.sync_top_level(before);
                        } else {
                            return Err(err);
                        }
                    }
                }
                p.fonts.push(Font {
                    span: declaration_span.through(self.end()),
                    name,
                    regular: regular.ok_or_else(|| self.error("font requires regular"))?,
                    weight: weight.ok_or_else(|| self.error("font requires weight"))?,
                    style: style.ok_or_else(|| self.error("font requires style"))?,
                    display: display.ok_or_else(|| self.error("font requires display"))?,
                });
                if p.fonts.len() > crate::limits::asset_count() {
                    return Err(self.error("at most 256 font faces"));
                }
            }
            "behavior" => p.behaviors.push(self.behavior()?),
            "querydef" => {
                let token = &self.tokens[self.at];
                let span = Span::parsed(token.line, token.column, token.start, token.end);
                let name = self.ident()?;
                self.symbol('(')?;
                let parameter = self.ident()?;
                self.symbol(':')?;
                let input = self.ty()?;
                self.symbol(')')?;
                self.symbol('-')?;
                self.symbol('>')?;
                let output = self.ty()?;
                self.symbol('{')?;
                self.keyword("requires")?;
                let hole = self.ident()?;
                self.symbol(':')?;
                self.keyword("query")?;
                self.symbol('(')?;
                let required_input = self.ty()?;
                self.symbol(')')?;
                self.symbol('-')?;
                self.symbol('>')?;
                let required_output = self.ty()?;
                self.symbol(';')?;
                self.keyword("request")?;
                let request = self.ident()?;
                self.symbol('(')?;
                let arg = self.ident()?;
                self.symbol(')')?;
                self.symbol(';')?;
                self.symbol('}')?;
                if request != hole
                    || arg != parameter
                    || input != required_input
                    || output != required_output
                {
                    return Err(self.error("query definition must forward its typed parameter to its matching query requirement"));
                }
                p.queries.push(QueryDefinition {
                    name,
                    input,
                    output,
                    hole,
                    span: span.through(self.end()),
                });
            }
            "type" => {
                let name = self.ident()?;
                self.symbol('=')?;
                let kind = self.ident()?;
                let mut fields = serde_json::Map::new();
                fields.insert("kind".into(), serde_json::Value::String(kind));
                if self.eat('{') {
                    while !self.eat('}') {
                        let key = self.ident()?;
                        self.symbol(':')?;
                        let value = self.value()?;
                        self.symbol(';')?;
                        if fields
                            .insert(
                                key,
                                serde_json::to_value(value)
                                    .map_err(|_| self.error("invalid scalar constraint"))?,
                            )
                            .is_some()
                        {
                            return Err(self.error("duplicate scalar constraint"));
                        }
                    }
                }
                self.symbol(';')?;
                for v in fields.values_mut() {
                    if let Some(n) = v.as_f64() {
                        if n < 0.0 || n.fract() != 0.0 || n > u32::MAX as f64 {
                            return Err(self.error("invalid scalar constraint"));
                        }
                        *v = serde_json::json!(n as u64);
                    }
                }
                let scalar: crate::values::Scalar =
                    serde_json::from_value(serde_json::Value::Object(fields))
                        .map_err(|_| self.error("unknown, missing or invalid scalar constraint"))?;
                p.scalar_spans
                    .insert(name.clone(), declaration_span.through(self.end()));
                if !scalar.valid() || p.scalars.insert(name, scalar).is_some() {
                    return Err(self.error("invalid or duplicate scalar type"));
                }
            }
            "fn" => {
                let name = self.ident()?;
                let type_parameters = self.type_parameters()?;
                self.symbol('(')?;
                let mut parameters = vec![];
                if !self.eat(')') {
                    loop {
                        parameters.push(self.parameter(false)?);
                        if self.eat(')') {
                            break;
                        }
                        self.symbol(',')?;
                    }
                }
                self.symbol('-')?;
                self.symbol('>')?;
                let result = self.ty()?;
                self.symbol('=')?;
                let body = self.expr(0)?;
                self.symbol(';')?;
                p.functions.push(Function {
                    type_parameters,
                    span: declaration_span.through(self.end()),
                    name,
                    parameters,
                    result,
                    body,
                });
            }
            "union" => {
                let name = self.ident()?;
                let type_parameters = self.type_parameters()?;
                self.symbol('{')?;
                let mut variants = vec![];
                let mut variant_spans = vec![];
                while !self.eat('}') {
                    if self.recover
                        && (self.peek() == &Kind::End || is_top_level_starter(self.peek()))
                    {
                        self.push_diagnostic(self.error("expected '}'"));
                        break;
                    }
                    let before = self.at;
                    let step = (|| -> Result<(), Diagnostic> {
                        let span = self.span();
                        let variant = self.ident()?;
                        let ty = if self.eat('(') {
                            let t = self.ty()?;
                            self.symbol(')')?;
                            Some(t)
                        } else {
                            None
                        };
                        self.symbol(';')?;
                        variants.push((variant, ty));
                        variant_spans.push(span.through(self.end()));
                        Ok(())
                    })();
                    if let Err(err) = step {
                        if self.recover {
                            self.push_diagnostic(err);
                            self.sync_top_level(before);
                        } else {
                            return Err(err);
                        }
                    }
                }
                p.unions.push(Union {
                    type_parameters,
                    span: declaration_span.through(self.end()),
                    name,
                    variants,
                    variant_spans,
                });
            }
            "layout" => {
                if !p.layout.is_empty() {
                    let err = self.error("duplicate layout");
                    if self.recover {
                        self.push_diagnostic(err);
                    } else {
                        return Err(err);
                    }
                }
                p.layout = self.ident()?;
                if matches!(self.peek(), Kind::Block(_)) {
                    let (source, line, column, offset) = self.block()?;
                    match parse_layout_nodes(&source, line, column, offset) {
                        Ok(nodes) => {
                            p.layout_nodes = nodes;
                            if p.layout_nodes.is_empty() {
                                let err = Diagnostic::new(
                                    "PARSE",
                                    "static layout block cannot be empty; use `layout <name>;` instead",
                                    line,
                                    column,
                                );
                                if self.recover {
                                    self.push_diagnostic(err);
                                } else {
                                    return Err(err);
                                }
                            }
                        }
                        Err(err) if self.recover => self.push_diagnostic(err),
                        Err(err) => return Err(err),
                    }
                } else {
                    self.symbol(';')?;
                }
            }
            "tokens" => {
                let (source, line, column, offset) = self.block()?;
                p.tokens.push(crate::css::tokens::parse_at(
                    &source,
                    line,
                    column,
                    offset,
                    declaration_span.through(self.end()),
                )?);
            }
            "style" => {
                let (source, line, column, offset) = self.block()?;
                match crate::css::parse_at(&source, line, column, offset) {
                    Ok(styles) => p.styles.extend(styles),
                    Err(err) if self.recover => self.push_diagnostic(err),
                    Err(err) => return Err(err),
                }
            }
            "data" => {
                let name = self.ident()?;
                self.former_label(RemovedKind::DataLabel, "data compartment", &name)?;
                self.symbol('{')?;
                let mut fields = vec![];
                while !self.eat('}') {
                    if self.recover
                        && (self.peek() == &Kind::End || is_top_level_starter(self.peek()))
                    {
                        self.push_diagnostic(self.error("expected '}'"));
                        break;
                    }
                    let before = self.at;
                    let step = (|| -> Result<(), Diagnostic> {
                        let field_span = self.span();
                        let name = self.ident()?;
                        self.symbol(':')?;
                        let ty = self.ty()?;
                        self.symbol('=')?;
                        let initial = self.value()?;
                        self.symbol(';')?;
                        fields.push(Field {
                            span: field_span.through(self.end()),
                            name,
                            ty,
                            initial,
                        });
                        Ok(())
                    })();
                    if let Err(err) = step {
                        if self.recover {
                            self.push_diagnostic(err);
                            self.sync_top_level(before);
                        } else {
                            return Err(err);
                        }
                    }
                }
                p.data.push(DataCompartment {
                    span: declaration_span.through(self.end()),
                    name,
                    fields,
                });
            }
            "component" => p.components.push(self.component()?),
            "record" => {
                let name = self.ident()?;
                let type_parameters = self.type_parameters()?;
                self.symbol('{')?;
                let mut fields = vec![];
                while !self.eat('}') {
                    if self.recover
                        && (self.peek() == &Kind::End || is_top_level_starter(self.peek()))
                    {
                        self.push_diagnostic(self.error("expected '}'"));
                        break;
                    }
                    let before = self.at;
                    let step = (|| -> Result<(), Diagnostic> {
                        let mut parameter = self.parameter(false)?;
                        self.symbol(';')?;
                        parameter.span = parameter.span.through(self.end());
                        fields.push(parameter);
                        Ok(())
                    })();
                    if let Err(err) = step {
                        if self.recover {
                            self.push_diagnostic(err);
                            self.sync_top_level(before);
                        } else {
                            return Err(err);
                        }
                    }
                }
                p.records.push(Record {
                    type_parameters,
                    span: declaration_span.through(self.end()),
                    name,
                    fields,
                });
            }
            "capability" => {
                let name = self.ident()?;
                if matches!(self.peek(), Kind::Ident(s) if s == "query" || s == "mutation" || s == "stream" || s == "view")
                {
                    let kind = match self.ident()?.as_str() {
                        "view" => OperationKind::View,
                        "query" => OperationKind::Query,
                        "stream" => OperationKind::Stream,
                        _ => OperationKind::Mutation,
                    };
                    self.symbol('(')?;
                    let input = self.ty()?;
                    self.symbol(')')?;
                    self.symbol('-')?;
                    self.symbol('>')?;
                    let output = self.ty()?;
                    let host = if self.peek() == &Kind::Ident("host".into()) {
                        let span = self.span();
                        self.take();
                        let adapter = self.ident()?;
                        let adapter = SourceHostAdapter::parse(&adapter).ok_or_else(|| {
                            Diagnostic::new("HOST_DECLARATION", "unknown source-owned browser adapter; supported services are scroll_to, focus, relative_clock, shortcut, visibility, external_open, history_watch, history_push, history_replace, navigation_guard, preference_read, preference_write, timer_once and timer_countdown; use a policy-bound host view or selected PN operation for document/editor/identity capabilities", span.line, span.column).at_span(span)
                        })?;
                        if self.peek() == &Kind::Ident("accepts".into()) {
                            if self.migration.is_none() {
                                return Err(self.removed(&format!(
                                    "the `accepts ... returns ...` clause of host capability `{name}`"
                                )));
                            }
                            let first = self.tokens[self.at].clone();
                            let previous_end = self.end();
                            self.take();
                            let accepts = self.label_word()?;
                            self.keyword("returns")?;
                            let returns = self.label_word()?;
                            self.record(
                                RemovedKind::HostLabels,
                                &first,
                                previous_end,
                                &name,
                                vec![adapter.name().into(), accepts, returns],
                            );
                        } else {
                            self.foreign(format!(
                                "host capability `{name}` has no `accepts ... returns ...` clause"
                            ));
                        }
                        let configuration = if self.peek() == &Kind::Ident("configuration".into()) {
                            let keyword = self.tokens[self.at].clone();
                            let previous_end = self.end();
                            self.take();
                            let from = self.at;
                            let value = self.value()?;
                            self.record_disclosure(&keyword, previous_end, from, &name)?;
                            Some(value)
                        } else {
                            None
                        };
                        Some(HostDeclaration {
                            span: span.through(self.end()),
                            adapter,
                            configuration,
                        })
                    } else {
                        None
                    };
                    let mut invalidates = vec![];
                    while self.peek() == &Kind::Ident("invalidates".into()) {
                        self.take();
                        if invalidates.len() >= crate::limits::invalidation_rules() {
                            return Err(self.error("too many invalidation rules"));
                        }
                        let mut queries = vec![self.ident()?];
                        while self.eat(',') {
                            queries.push(self.ident()?);
                        }
                        let when = if self.peek() == &Kind::Ident("when".into()) {
                            self.take();
                            Some(self.ident()?)
                        } else {
                            None
                        };
                        invalidates.push(Invalidation { queries, when });
                    }
                    self.symbol(';')?;
                    p.operations.push(Operation {
                        span: declaration_span.through(self.end()),
                        name,
                        kind,
                        input,
                        output,
                        invalidates,
                        host,
                    });
                    return Ok(());
                }
                self.keyword("writes")?;
                let store = self.ident()?;
                self.symbol('.')?;
                let field = self.ident()?;
                self.symbol(';')?;
                p.capabilities.push(Capability {
                    span: declaration_span.through(self.end()),
                    name,
                    store,
                    field,
                });
            }
            "headless" => {
                self.keyword("actor")?;
                let name = self.ident()?;
                let a = self.actor_body(name, None, declaration_span, true)?;
                p.actors.push(a);
            }
            "actor" => {
                let a = self.actor()?;
                p.actors.push(a);
            }
            _ => return Err(self.error("expected layout, style, data, capability or actor")),
        }
        Ok(())
    }
    fn module_names(&mut self) -> Result<Vec<(String, String, Span)>, Diagnostic> {
        self.symbol('{')?;
        let mut names = vec![];
        if !self.eat('}') {
            loop {
                let span = self.span();
                let original = self.ident()?;
                let alias = if self.peek() == &Kind::Ident("as".into()) {
                    self.take();
                    self.ident()?
                } else {
                    original.clone()
                };
                names.push((original, alias, span.through(self.end())));
                if self.eat('}') {
                    break;
                }
                self.symbol(',')?;
                if self.eat('}') {
                    break;
                }
            }
        }
        Ok(names)
    }
    fn names(&mut self) -> Result<Vec<String>, Diagnostic> {
        let mut names = vec![self.ident()?];
        while self.eat(',') {
            names.push(self.ident()?);
        }
        self.symbol(';')?;
        Ok(names)
    }
    fn form_state(&mut self) -> Result<State, Diagnostic> {
        let span = self.previous_span();
        let name = self.ident()?;
        self.symbol(':')?;
        let inner = self.ty()?;
        self.former_label(RemovedKind::FormStateLabel, "form state", &name)?;
        self.symbol('=')?;
        let draft = self.value()?;
        self.symbol(';')?;
        if !matches!(draft, Value::Object(_)) {
            return Err(self.error("form initial value requires a record"));
        }
        let initial = serde_json::from_value(crate::forms::initial(
            serde_json::to_value(draft).unwrap(),
            0,
        ))
        .unwrap();
        Ok(State {
            field: Field {
                span: span.through(self.end()),
                name,
                ty: Type::Form(Box::new(inner)),
                initial,
            },
        })
    }
    fn reference(&mut self, keyed: bool) -> Result<Reference, Diagnostic> {
        let token = &self.tokens[self.at];
        let span = Span::parsed(token.line, token.column, token.start, token.end);
        let name = self.ident()?;
        self.symbol(':')?;
        let Type::ElementRef(kind) = self.ty()? else {
            return Err(self.error("reference declarations require element_ref<K>"));
        };
        let key = if keyed {
            self.keyword("keyed")?;
            Some(self.ty()?)
        } else {
            None
        };
        self.symbol(';')?;
        Ok(Reference {
            name,
            kind,
            key,
            span: span.through(self.end()),
        })
    }
    fn component(&mut self) -> Result<Component, Diagnostic> {
        let span = self.previous_span();
        let name = self.ident()?;
        let type_parameters = self.type_parameters()?;
        self.symbol('{')?;
        let mut c = Component {
            type_parameters,
            span,
            references: vec![],
            exported_references: Default::default(),
            optional_events: Default::default(),
            defaults: Default::default(),
            state: vec![],
            actions: vec![],
            name,
            props: vec![],
            events: vec![],
            slots: vec![],
            styles: vec![],
            view: vec![],
        };
        let mut seen = false;
        while !self.eat('}') {
            if self.recover {
                if self.peek() == &Kind::End
                    || (is_top_level_starter(self.peek()) && !self.is_component_export_ref())
                {
                    self.push_diagnostic(self.error("expected '}'"));
                    break;
                }
                let before = self.at;
                if let Err(err) = self.parse_component_member(&mut c, &mut seen) {
                    self.push_diagnostic(err);
                    self.sync_component_member(before);
                }
            } else {
                self.parse_component_member(&mut c, &mut seen)?;
            }
        }
        if !seen {
            let err = self.error("component requires view");
            if self.recover {
                self.push_diagnostic(err);
            } else {
                return Err(err);
            }
        }
        c.span = span.through(self.end());
        Ok(c)
    }

    fn is_component_export_ref(&self) -> bool {
        self.peek() == &Kind::Ident("export".into())
            && self
                .tokens
                .get(self.at + 1)
                .is_some_and(|t| t.kind == Kind::Ident("ref".into()))
    }

    fn parse_component_member(
        &mut self,
        c: &mut Component,
        seen: &mut bool,
    ) -> Result<(), Diagnostic> {
        let member_span = self.span();
        match self.ident()?.as_str() {
            "ref" => c.references.push(self.reference(false)?),
            "refs" => c.references.push(self.reference(true)?),
            "export" => {
                self.keyword("ref")?;
                let name = self.ident()?;
                if !c.exported_references.insert(name) {
                    return Err(self.error("duplicate reference export"));
                }
                self.symbol(';')?;
            }
            "form" => c.state.push(self.form_state()?),
            "state" => {
                let name = self.ident()?;
                self.symbol(':')?;
                let ty = self.ty()?;
                if matches!(ty, Type::Form(_)) {
                    return Err(self.error("initialize owned forms with a form declaration"));
                }
                self.former_label(RemovedKind::ComponentStateLabel, "component state", &name)?;
                self.symbol('=')?;
                let initial = self.value()?;
                self.symbol(';')?;
                c.state.push(State {
                    field: Field {
                        span: member_span.through(self.end()),
                        name,
                        ty,
                        initial,
                    },
                });
            }
            "action" => c.actions.push(self.action()?),
            "prop" | "event" => {
                let event = matches!(&self.tokens[self.at-1].kind,Kind::Ident(s) if s=="event");
                let name = self.ident()?;
                let optional = self.eat('?');
                let token = &self.tokens[self.at];
                let span = Span::parsed(token.line, token.column, token.start, token.end);
                if optional && event {
                    c.optional_events.insert(name.clone());
                }
                self.symbol(':')?;
                let mut ty = self.ty()?;
                if optional && !event {
                    ty = Type::Option(Box::new(ty));
                }
                let default = if self.eat('=') {
                    if optional || event {
                        return Err(self.error("only a prop without '?' may declare a default"));
                    }
                    Some(self.expr(0)?)
                } else if optional && !event {
                    Some(Expr {
                        type_arguments: vec![],
                        origins: vec![],
                        kind: ExprKind::Literal(Value::Null),
                        span,
                    })
                } else {
                    None
                };
                if let Some(default) = default
                    && c.defaults.insert(name.clone(), default).is_some()
                {
                    return Err(self.error("duplicate prop default"));
                }
                self.symbol(';')?;
                let p = Parameter {
                    span: member_span.through(self.end()),
                    name,
                    ty,
                };
                if event {
                    c.events.push(p)
                } else {
                    c.props.push(p)
                }
            }
            "slot" => {
                let name = self.ident()?;
                let mut parameters = vec![];
                if self.eat('(') && !self.eat(')') {
                    loop {
                        parameters.push(self.parameter(false)?);
                        if self.eat(')') {
                            break;
                        }
                        self.symbol(',')?;
                    }
                }
                let required = self.peek() == &Kind::Ident("required".into());
                if required {
                    self.take();
                }
                self.symbol(';')?;
                c.slots.push(Slot {
                    span: member_span.through(self.end()),
                    name,
                    parameters,
                    required,
                });
            }
            "scoped" => {
                self.keyword("style")?;
                let (source, line, column, offset) = self.block()?;
                let mut parsed = crate::css::parse_at(&source, line, column, offset)?;
                for style in &mut parsed {
                    style.scope_token_requested = true;
                }
                c.styles.extend(parsed);
            }
            "view" => {
                if *seen {
                    return Err(self.error("duplicate component view"));
                }
                *seen = true;
                c.view = self.parse_view_block()?;
            }
            _ => {
                return Err(self.error("component accepts prop, event, slot and view declarations"));
            }
        }
        Ok(())
    }

    fn action(&mut self) -> Result<Action, Diagnostic> {
        let span = self.previous_span();
        let name = self.ident()?;
        let mut parameters = vec![];
        if self.eat('(') && !self.eat(')') {
            loop {
                parameters.push(self.parameter(true)?);
                if self.eat(')') {
                    break;
                }
                self.symbol(',')?;
            }
        }
        let mut concurrency = Concurrency::Drop;
        let mut lifetime = Lifetime::Scope;
        let mut options = std::collections::BTreeSet::new();
        while self.peek() != &Kind::Symbol('{') {
            let option = self.ident()?;
            if !options.insert(option.clone()) {
                return Err(self.error("duplicate action option"));
            }
            match option.as_str() {
                "concurrency" => {
                    concurrency = match self.ident()?.as_str() {
                        "drop" => Concurrency::Drop,
                        "latest" => Concurrency::Latest,
                        "queue" => Concurrency::Queue,
                        "parallel" => Concurrency::Parallel,
                        _ => return Err(self.error("unknown concurrency policy")),
                    }
                }
                "lifetime" => {
                    lifetime = match self.ident()?.as_str() {
                        "scope" => Lifetime::Scope,
                        "actor" => Lifetime::Actor,
                        _ => return Err(self.error("unknown action lifetime")),
                    }
                }
                _ => return Err(self.error("expected concurrency, lifetime or action body")),
            }
        }
        let body = self.statements(0)?;
        Ok(Action {
            origins: vec![],
            span: span.through(self.end()),
            concurrency,
            lifetime,
            name,
            parameters,
            body,
        })
    }
    fn actor(&mut self) -> Result<Actor, Diagnostic> {
        let span = self.previous_span();
        let name = self.ident()?;
        let isolated_style = if self.peek() == &Kind::Ident("isolated_style".into()) {
            self.take();
            true
        } else {
            false
        };
        let mut actor = self.actor_body(name, None, span, false)?;
        actor.isolated_style |= isolated_style;
        Ok(actor)
    }
    fn behavior(&mut self) -> Result<Behavior, Diagnostic> {
        let t = &self.tokens[self.at];
        let span = Span::parsed(t.line, t.column, t.start, t.end);
        let name = self.ident()?;
        let type_parameters = self.type_parameters()?;
        self.symbol('(')?;
        let mut parameters = vec![];
        if !self.eat(')') {
            loop {
                parameters.push(self.parameter(false)?);
                if self.eat(')') {
                    break;
                }
                self.symbol(',')?;
            }
        }
        let mut b = Behavior {
            type_parameters,
            name: name.clone(),
            parameters,
            requires: vec![],
            outputs: vec![],
            actions: vec![],
            body: Actor::default(),
            span,
        };
        b.body = self.actor_body(name, Some(&mut b), span, false)?;
        b.span = span.through(self.end());
        Ok(b)
    }
    fn behavior_use(&mut self) -> Result<BehaviorUse, Diagnostic> {
        let t = &self.tokens[self.at];
        let span = Span::parsed(t.line, t.column, t.start, t.end);
        let name = self.ident()?;
        self.symbol('=')?;
        let definition = self.ident()?;
        let type_arguments = self.type_arguments(0)?;
        self.symbol('(')?;
        let mut arguments = vec![];
        if !self.eat(')') {
            loop {
                arguments.push(self.expr(0)?);
                if self.eat(')') {
                    break;
                }
                self.symbol(',')?;
            }
        }
        // Instances own actor state; individual action invocations retain their
        // explicitly declared actor/scope lifetime.
        self.keyword("lifetime")?;
        let view_owned = match self.ident()?.as_str() {
            "actor" => false,
            "view" => true,
            _ => return Err(self.error("behavior lifetime must be actor or view")),
        };
        self.symbol('{')?;
        let mut u = BehaviorUse {
            type_arguments,
            origins: vec![],
            view_owned,
            name,
            definition,
            arguments,
            bindings: vec![],
            outputs: vec![],
            actions: vec![],
            span,
        };
        while !self.eat('}') {
            let kind = self.ident()?;
            let source = self.ident()?;
            self.symbol('=')?;
            let target = self.ident()?;
            self.symbol(';')?;
            match kind.as_str() {
                "bind" => u.bindings.push((source, target)),
                "output" => u.outputs.push((source, target)),
                "action" => u.actions.push((source, target)),
                _ => return Err(self.error("expected bind, output or action")),
            }
        }
        u.span = span.through(self.end());
        Ok(u)
    }
    fn actor_body(
        &mut self,
        name: String,
        mut behavior: Option<&mut Behavior>,
        span: Span,
        headless: bool,
    ) -> Result<Actor, Diagnostic> {
        self.symbol('{')?;
        let mut a = Actor {
            span,
            references: vec![],
            behavior_scopes: vec![],
            behavior_uses: vec![],
            interactions: vec![],
            name,
            reads: vec![],
            uses: vec![],
            state: vec![],
            derived: vec![],
            actions: vec![],
            resources: vec![],
            styles: vec![],
            isolated_style: false,
            view: vec![],
            headless,
            surfaces: vec![],
        };
        let mut seen_view = false;
        while !self.eat('}') {
            if self.recover {
                if self.peek() == &Kind::End
                    || (is_top_level_starter(self.peek()) && !is_actor_member_starter(self.peek()))
                {
                    self.push_diagnostic(self.error("expected '}'"));
                    break;
                }
                let before = self.at;
                if let Err(err) = self.parse_actor_member(
                    &mut a,
                    behavior.as_deref_mut(),
                    headless,
                    &mut seen_view,
                ) {
                    self.push_diagnostic(err);
                    self.sync_actor_member(before);
                }
            } else {
                self.parse_actor_member(&mut a, behavior.as_deref_mut(), headless, &mut seen_view)?;
            }
        }
        if behavior.is_some()
            && (seen_view
                || !a.surfaces.is_empty()
                || !a.reads.is_empty()
                || !a.uses.is_empty()
                || !a.interactions.is_empty())
        {
            let err = self.error("behaviors cannot declare views, authority or interactions");
            if self.recover {
                self.push_diagnostic(err);
            } else {
                return Err(err);
            }
        }
        if !headless && !seen_view && a.surfaces.is_empty() && behavior.is_none() {
            let err = self.error("actor requires a view");
            if self.recover {
                self.push_diagnostic(err);
            } else {
                return Err(err);
            }
        }
        a.span = span.through(self.end());
        Ok(a)
    }

    fn parse_actor_member(
        &mut self,
        a: &mut Actor,
        mut behavior: Option<&mut Behavior>,
        headless: bool,
        seen_view: &mut bool,
    ) -> Result<(), Diagnostic> {
        let member_span = self.span();
        match self.ident()?.as_str() {
            "ref" if behavior.is_none() => {
                if headless {
                    return Err(self.error("headless actor cannot declare references"));
                }
                a.references.push(self.reference(false)?);
            }
            "refs" if behavior.is_none() => {
                if headless {
                    return Err(self.error("headless actor cannot declare references"));
                }
                a.references.push(self.reference(true)?);
            }
            "use" if behavior.is_none() => {
                let u = self.behavior_use()?;
                if headless && u.view_owned {
                    return Err(self.error("headless actor cannot use view-owned behaviors"));
                }
                a.behavior_uses.push(u);
            }
            "requires" if behavior.is_some() => {
                let name = self.ident()?;
                self.symbol(':')?;
                let kind = match self.ident()?.as_str() {
                    "query" => OperationKind::Query,
                    "mutation" => OperationKind::Mutation,
                    "stream" => OperationKind::Stream,
                    _ => return Err(self.error("behavior requires query, mutation or stream")),
                };
                self.symbol('(')?;
                let input = self.ty()?;
                self.symbol(')')?;
                self.symbol('-')?;
                self.symbol('>')?;
                let output = self.ty()?;
                self.symbol(';')?;
                behavior.as_mut().unwrap().requires.push(Operation {
                    span: member_span.through(self.end()),
                    name,
                    kind,
                    input,
                    output,
                    invalidates: vec![],
                    host: None,
                });
            }
            "output" if behavior.is_some() => {
                let name = self.ident()?;
                self.symbol(':')?;
                let ty = self.ty()?;
                self.symbol('=')?;
                let value = self.expr(0)?;
                self.symbol(';')?;
                behavior.as_mut().unwrap().outputs.push(name.clone());
                a.derived.push(Derived {
                    span: member_span.through(self.end()),
                    name,
                    ty,
                    value,
                });
            }
            "expose" if behavior.is_some() => {
                behavior.as_mut().unwrap().actions.push(self.ident()?);
                self.symbol(';')?;
            }
            "form" => a.state.push(self.form_state()?),
            "reads" => a.reads.extend(self.names()?),
            "uses" => a.uses.extend(self.names()?),
            "state" => {
                let name = self.ident()?;
                self.symbol(':')?;
                let ty = self.ty()?;
                if matches!(ty, Type::Form(_)) {
                    return Err(self.error("initialize owned forms with a form declaration"));
                }
                self.former_label(RemovedKind::ActorStateLabel, "actor state", &name)?;
                self.symbol('=')?;
                let initial = self.value()?;
                self.symbol(';')?;
                a.state.push(State {
                    field: Field {
                        span: member_span.through(self.end()),
                        name,
                        ty,
                        initial,
                    },
                });
            }
            "derive" => {
                let name = self.ident()?;
                self.symbol(':')?;
                let ty = self.ty()?;
                self.symbol('=')?;
                let value = self.expr(0)?;
                self.symbol(';')?;
                a.derived.push(Derived {
                    span: member_span.through(self.end()),
                    name,
                    ty,
                    value,
                });
            }
            "resource" => {
                let family = self.peek() == &Kind::Ident("family".into());
                if family {
                    self.take();
                }
                let name = self.ident()?;
                self.symbol(':')?;
                let ty = self.ty()?;
                self.symbol('=')?;
                let mut operation = self.ident()?;
                let query = if operation == "use" {
                    Some(self.ident()?)
                } else {
                    None
                };
                self.symbol('(')?;
                let argument = self.expr(0)?;
                self.symbol(')')?;
                let mut options = QueryOptions::default();
                if self.eat('{') {
                    while !self.eat('}') {
                        let clause = self.ident()?;
                        if clause == "bind" && options.binding.is_none() {
                            options.binding = Some(self.ident()?);
                            self.symbol('=')?;
                            operation = self.ident()?;
                            self.symbol(';')?;
                            continue;
                        }
                        self.symbol('{')?;
                        let mut fields = std::collections::BTreeMap::new();
                        while !self.eat('}') {
                            let key = self.ident()?;
                            self.symbol(':')?;
                            let value = match self.take() {
                                Kind::Ident(v) => v,
                                Kind::Number(n)
                                    if n >= 0.0
                                        && n.fract() == 0.0
                                        && n <= crate::limits::resource_declared_bytes() as f64 =>
                                {
                                    format!("{n:.0}")
                                }
                                _ => {
                                    return Err(
                                        self.error("expected field name or bounded integer")
                                    );
                                }
                            };
                            self.symbol(';')?;
                            if fields.insert(key, value).is_some() {
                                return Err(self.error("duplicate query option"));
                            }
                        }
                        let take = |fields: &mut std::collections::BTreeMap<String, String>,
                                    k: &str| {
                            fields
                                .remove(k)
                                .ok_or_else(|| self.error(&format!("missing {k}")))
                        };
                        let number = |fields: &mut std::collections::BTreeMap<String, String>,
                                      k: &str| {
                            take(fields, k)?
                                .parse::<usize>()
                                .map_err(|_| self.error("expected integer budget"))
                        };
                        match clause.as_str() {
                            "cache" if options.cache.is_none() => {
                                options.cache = Some(CacheOptions {
                                    entries: number(&mut fields, "entries")?,
                                    max_bytes: number(&mut fields, "max_bytes")?,
                                    stale_ms: number(&mut fields, "stale_ms")?,
                                })
                            }
                            "family" if options.family.is_none() => {
                                options.family = Some(FamilyOptions {
                                    key: take(&mut fields, "key")?,
                                    max_instances: number(&mut fields, "max_instances")?,
                                })
                            }
                            "cursor" if options.cursor.is_none() => {
                                options.cursor = Some(CursorOptions {
                                    revision: fields.remove("revision"),
                                    input: take(&mut fields, "input")?,
                                    items: take(&mut fields, "items")?,
                                    key: take(&mut fields, "key")?,
                                    next: take(&mut fields, "next")?,
                                    more: take(&mut fields, "more")?,
                                    max_pages: number(&mut fields, "max_pages")?,
                                    max_items: number(&mut fields, "max_items")?,
                                    max_bytes: number(&mut fields, "max_bytes")?,
                                })
                            }
                            _ => return Err(self.error("unknown or repeated query clause")),
                        }
                        if !fields.is_empty() {
                            return Err(self.error("unknown query option"));
                        }
                    }
                }
                if family != options.family.is_some()
                    || query.is_some() != options.binding.is_some()
                {
                    return Err(self.error(
                        "family requires family options; use requires one operation binding",
                    ));
                }
                let mut when = None;
                let mut watch = None;
                let mut ready = None;
                while !self.eat(';') {
                    match self.ident()?.as_str() {
                        "when" if when.is_none() => when = Some(self.expr(0)?),
                        "watch" if watch.is_none() => watch = Some(self.expr(0)?),
                        "ready" if ready.is_none() => ready = Some(self.ident()?),
                        _ => {
                            return Err(self.error("expected unique when, watch or ready clause"));
                        }
                    }
                }
                a.resources.push(Resource {
                    span: member_span.through(self.end()),
                    query,
                    options,
                    name,
                    ty,
                    operation,
                    argument,
                    when,
                    watch,
                    ready,
                });
            }
            "action" => a.actions.push(self.action()?),
            "interaction" => {
                if headless {
                    return Err(self.error("headless actor cannot declare interactions"));
                }
                a.interactions.push(self.interaction()?);
            }
            "isolated_style" if behavior.is_none() => {
                if headless {
                    return Err(self.error("headless actor cannot declare isolated_style"));
                }
                self.symbol(';')?;
                a.isolated_style = true;
            }
            "scoped" if behavior.is_none() => {
                if headless {
                    return Err(self.error("headless actor cannot declare scoped style"));
                }
                self.keyword("style")?;
                let (source, line, column, offset) = self.block()?;
                let mut parsed = crate::css::parse_at(&source, line, column, offset)?;
                for style in &mut parsed {
                    style.scope_token_requested = true;
                }
                a.styles.extend(parsed);
            }
            "style" if behavior.is_none() => {
                if headless {
                    return Err(self.error("headless actor cannot declare style"));
                }
                let (source, line, column, offset) = self.block()?;
                let parsed = crate::css::parse_at(&source, line, column, offset)?;
                a.styles.extend(parsed);
            }
            "view" => {
                if headless {
                    return Err(self.error("headless actor cannot declare a view"));
                }
                if self.peek() == &Kind::Ident("in".into()) {
                    if behavior.is_some() {
                        return Err(
                            self.error("behaviors cannot declare views, authority or interactions")
                        );
                    }
                    if *seen_view {
                        return Err(
                            self.error("cannot mix bare view and named view in the same actor")
                        );
                    }
                    self.take();
                    let slot_span = self.span();
                    let slot = self.ident()?;
                    if !is_valid_slot_name(&slot) {
                        return Err(Diagnostic::new(
                            "PARSE",
                            "invalid actor slot name; expected [A-Za-z_][A-Za-z0-9_-]* (1..=64 chars)",
                            slot_span.line,
                            slot_span.column,
                        )
                        .at_span(slot_span));
                    }
                    if a.surfaces.iter().any(|s| s.slot == slot) {
                        return Err(Diagnostic::new(
                            "DUPLICATE_SLOT",
                            format!("duplicate view in slot `{slot}`"),
                            slot_span.line,
                            slot_span.column,
                        )
                        .at_span(slot_span));
                    }
                    let view = self.parse_view_block()?;
                    a.surfaces.push(SurfaceView {
                        span: member_span.through(self.end()),
                        slot,
                        view,
                    });
                } else {
                    if !a.surfaces.is_empty() {
                        return Err(
                            self.error("cannot mix bare view and named view in the same actor")
                        );
                    }
                    if *seen_view {
                        return Err(self.error("duplicate view"));
                    }
                    *seen_view = true;
                    a.view = self.parse_view_block()?;
                }
            }
            _ => return Err(self.error("expected reads, uses, state, derive, action or view")),
        }
        Ok(())
    }
    fn interaction(&mut self) -> Result<Interaction, Diagnostic> {
        let span = self.previous_span();
        let name = self.ident()?;
        self.symbol('{')?;
        let (mut source, mut target, mut action) = (None, None, None);
        let (mut placement, mut keyboard, mut preview) = (
            "container".to_string(),
            "linear-horizontal".to_string(),
            "clone".to_string(),
        );
        let mut accept = None;
        let mut seen = std::collections::BTreeSet::new();
        while !self.eat('}') {
            let key = self.ident()?;
            if !seen.insert(key.clone()) {
                return Err(self.error("duplicate interaction clause"));
            }
            match key.as_str() {
                "source" => source = Some(self.ty()?),
                "target" => target = Some(self.ty()?),
                "drop" => action = Some(self.ident()?),
                "placement" => placement = self.ident()?,
                "keyboard" => keyboard = self.ident()?,
                "preview" => preview = self.ident()?,
                "accept" => {
                    self.symbol('(')?;
                    let a = self.ident()?;
                    self.symbol(',')?;
                    let b = self.ident()?;
                    self.symbol(')')?;
                    self.symbol('=')?;
                    accept = Some((a, b, self.expr(0)?));
                }
                _ => return Err(self.error("unknown interaction clause")),
            }
            self.symbol(';')?;
        }
        Ok(Interaction {
            span: span.through(self.end()),
            name,
            source: source.ok_or_else(|| self.error("interaction requires source"))?,
            target: target.ok_or_else(|| self.error("interaction requires target"))?,
            action: action.ok_or_else(|| self.error("interaction requires drop action"))?,
            placement,
            keyboard,
            preview,
            accept,
        })
    }
    fn statements(&mut self, depth: usize) -> Result<Vec<Statement>, Diagnostic> {
        if depth > crate::limits::action_syntax_depth() {
            return Err(self.error("action nesting exceeds 16"));
        }
        self.symbol('{')?;
        let mut body = vec![];
        while !self.eat('}') {
            if self.recover {
                if self.peek() == &Kind::End
                    || is_actor_member_starter(self.peek())
                    || is_top_level_starter(self.peek())
                {
                    self.push_diagnostic(self.error("expected '}'"));
                    break;
                }
                let before = self.at;
                if let Err(err) = self.parse_statement(depth, &mut body) {
                    self.push_diagnostic(err);
                    self.sync_statement(before);
                }
            } else {
                self.parse_statement(depth, &mut body)?;
            }
        }
        Ok(body)
    }

    fn parse_statement(
        &mut self,
        depth: usize,
        body: &mut Vec<Statement>,
    ) -> Result<(), Diagnostic> {
        let statement_span = self.span();
        if body.len() >= crate::limits::action_block_statements() {
            return Err(self.error("too many action statements"));
        }
        if self.peek() == &Kind::Ident("for".into()) {
            self.take();
            let binding = self.ident()?;
            self.keyword("in")?;
            let items = self.expr(0)?;
            self.keyword("limit")?;
            let limit = match self.take() {
                Kind::Number(n)
                    if (1.0..=crate::limits::action_loop_iterations() as f64).contains(&n)
                        && n.fract() == 0.0 =>
                {
                    n as usize
                }
                _ => return Err(self.error("for limit must be an integer in 1..100")),
            };
            let nested = self.statements(depth + 1)?;
            body.push(Statement::For {
                span: Default::default(),
                binding,
                items,
                limit,
                body: nested,
            });
            *body.last_mut().expect("parsed statement").span_mut() =
                statement_span.through(self.end());
            return Ok(());
        }
        if self.peek() == &Kind::Ident("match".into()) {
            self.take();
            self.symbol('(')?;
            let value = self.expr(0)?;
            self.symbol(')')?;
            self.symbol('{')?;
            let mut arms = vec![];
            while !self.eat('}') {
                let arm_span = self.span();
                let variant = self.ident()?;
                let binding = if self.eat('(') {
                    let n = self.ident()?;
                    self.symbol(')')?;
                    Some(n)
                } else {
                    None
                };
                self.symbol('=')?;
                self.symbol('>')?;
                let body = self.statements(depth + 1)?;
                arms.push(StatementArm {
                    span: arm_span.through(self.end()),
                    variant,
                    binding,
                    body,
                });
            }
            body.push(Statement::Match {
                span: Default::default(),
                value,
                arms,
            });
            *body.last_mut().expect("parsed statement").span_mut() =
                statement_span.through(self.end());
            return Ok(());
        }
        if self.peek() == &Kind::Ident("if".into()) {
            self.take();
            self.symbol('(')?;
            let condition = self.expr(0)?;
            self.symbol(')')?;
            let yes = self.statements(depth + 1)?;
            let no = if self.peek() == &Kind::Ident("else".into()) {
                self.take();
                self.statements(depth + 1)?
            } else {
                vec![]
            };
            body.push(Statement::If {
                span: Default::default(),
                condition,
                yes,
                no,
            });
            *body.last_mut().expect("parsed statement").span_mut() =
                statement_span.through(self.end());
            return Ok(());
        }
        match self.ident()?.as_str() {
            "update" => {
                let mut path = vec![self.ident()?];
                while self.eat('.') {
                    path.push(self.ident()?);
                }
                self.keyword("using")?;
                let binding = self.ident()?;
                self.symbol('=')?;
                self.symbol('>')?;
                body.push(Statement::Update {
                    span: Default::default(),
                    path,
                    binding,
                    value: self.expr(0)?,
                });
            }
            "set" => {
                let mut path = vec![self.ident()?];
                while self.eat('.') {
                    path.push(self.ident()?);
                }
                self.symbol('=')?;
                body.push(Statement::Set {
                    span: Default::default(),
                    path,
                    value: self.expr(0)?,
                });
            }
            command @ ("refresh" | "append") => {
                let name = self.ident()?;
                let key = if self.eat('(') {
                    let e = self.expr(0)?;
                    self.symbol(')')?;
                    Some(e)
                } else {
                    None
                };
                if command == "refresh" && key.is_none() {
                    body.push(Statement::Refresh(name, Default::default()));
                } else {
                    body.push(Statement::ResourceCommand {
                        span: Default::default(),
                        command: command.into(),
                        name,
                        key,
                    });
                }
            }
            "invalidate" => {
                let query = self.ident()?;
                self.keyword("where")?;
                self.symbol('(')?;
                let input = self.ident()?;
                self.symbol(',')?;
                let result = self.ident()?;
                self.symbol(')')?;
                self.symbol('=')?;
                self.symbol('>')?;
                let predicate = self.expr(0)?;
                body.push(Statement::Invalidate {
                    span: Default::default(),
                    query,
                    input,
                    result,
                    predicate,
                });
            }
            "cancel" => {
                if self.peek() == &Kind::Ident("action".into()) {
                    self.take();
                    body.push(Statement::CancelAction(self.ident()?, Default::default()));
                } else {
                    body.push(Statement::Cancel(self.ident()?, Default::default()));
                }
            }
            "emit" => {
                let event = self.ident()?;
                self.symbol('(')?;
                let argument = self.expr(0)?;
                self.symbol(')')?;
                body.push(Statement::Emit {
                    span: Default::default(),
                    event,
                    argument,
                });
            }
            word @ ("invoke" | "await" | "let") => {
                if word == "await" && self.peek() == &Kind::Ident("settled".into()) {
                    self.take();
                    let name = self.ident()?;
                    self.symbol('=')?;
                    let capability = self.ident()?;
                    self.symbol('(')?;
                    let argument = self.expr(0)?;
                    self.symbol(')')?;
                    self.symbol(';')?;
                    body.push(Statement::Await {
                        span: Default::default(),
                        settled: true,
                        name: Some(name),
                        capability,
                        argument,
                    });
                    *body.last_mut().expect("parsed statement").span_mut() =
                        statement_span.through(self.end());
                    return Ok(());
                }
                let name = if word == "let" {
                    let name = self.ident()?;
                    self.symbol('=')?;
                    self.keyword("await")?;
                    Some(name)
                } else {
                    None
                };
                let capability = self.ident()?;
                if word == "invoke" && self.peek() == &Kind::Ident("using".into()) {
                    self.keyword("using")?;
                    let binding = self.ident()?;
                    self.symbol('=')?;
                    self.symbol('>')?;
                    body.push(Statement::InvokeUpdate {
                        span: Default::default(),
                        capability,
                        binding,
                        value: self.expr(0)?,
                    });
                    self.symbol(';')?;
                    *body.last_mut().expect("parsed statement").span_mut() =
                        statement_span.through(self.end());
                    return Ok(());
                }
                self.symbol('(')?;
                let argument = self.expr(0)?;
                self.symbol(')')?;
                body.push(if word == "invoke" {
                    Statement::Invoke {
                        span: Default::default(),
                        capability,
                        argument,
                    }
                } else {
                    Statement::Await {
                        span: Default::default(),
                        settled: false,
                        name,
                        capability,
                        argument,
                    }
                });
            }
            _ => {
                return Err(self.error(
                    "expected set, update, emit, invoke, await, let, refresh, cancel or if",
                ));
            }
        }
        self.symbol(';')?;
        *body.last_mut().expect("parsed statement").span_mut() = statement_span.through(self.end());
        Ok(())
    }
    fn expr(&mut self, depth: usize) -> Result<Expr, Diagnostic> {
        let result = self.binary(0, depth)?;
        let mut pending = vec![(&result, 0_usize)];
        while let Some((expr, height)) = pending.pop() {
            if height > crate::limits::expression_tree_depth() {
                return Err(self.error("expression tree exceeds prototype depth limit"));
            }
            match &expr.kind {
                ExprKind::PairTransform {
                    items, other, body, ..
                } => {
                    pending.push((items, height + 1));
                    pending.push((body, height + 1));
                    if let Some(other) = other {
                        pending.push((other, height + 1));
                    }
                }
                ExprKind::Fold {
                    items,
                    initial,
                    body,
                    ..
                } => {
                    pending.extend([
                        (items.as_ref(), height + 1),
                        (initial.as_ref(), height + 1),
                        (body.as_ref(), height + 1),
                    ]);
                }
                ExprKind::Transform { items, body, .. } => {
                    pending.push((items, height + 1));
                    pending.push((body, height + 1));
                }
                ExprKind::Variant {
                    value: Some(value), ..
                } => pending.push((value, height + 1)),
                ExprKind::Match { value, arms } => {
                    pending.push((value, height + 1));
                    pending.extend(arms.iter().map(|a| (&a.body, height + 1)));
                }
                ExprKind::Binary(_, a, b) | ExprKind::Index(a, b) => {
                    pending.push((a, height + 1));
                    pending.push((b, height + 1));
                }
                ExprKind::If(c, a, b) => {
                    pending.push((c, height + 1));
                    pending.push((a, height + 1));
                    pending.push((b, height + 1));
                }
                ExprKind::Length(a) | ExprKind::Unary(_, a) => pending.push((a, height + 1)),
                ExprKind::Field(a, _) => pending.push((a, height + 1)),
                ExprKind::Record(_, fields) | ExprKind::Patch(_, fields) => {
                    pending.extend(fields.iter().map(|(_, e)| (e, height + 1)))
                }
                ExprKind::List(items)
                | ExprKind::Call(_, items)
                | ExprKind::AssociatedCall {
                    arguments: items, ..
                } => pending.extend(items.iter().map(|e| (e, height + 1))),
                _ => (),
            }
        }
        Ok(result)
    }
    fn operator(&self) -> Option<(BinaryOp, u8)> {
        Some(match self.peek() {
            Kind::Operator(s) => match s.as_str() {
                "||" => (BinaryOp::Or, 1),
                "&&" => (BinaryOp::And, 2),
                "==" => (BinaryOp::Equal, 3),
                "!=" => (BinaryOp::NotEqual, 3),
                "<=" => (BinaryOp::LessEqual, 4),
                ">=" => (BinaryOp::GreaterEqual, 4),
                _ => return None,
            },
            Kind::Symbol(c) => match c {
                '<' => (BinaryOp::Less, 4),
                '>' => (BinaryOp::Greater, 4),
                '+' => (BinaryOp::Add, 5),
                '-' => (BinaryOp::Subtract, 5),
                '*' => (BinaryOp::Multiply, 6),
                '/' => (BinaryOp::Divide, 6),
                _ => return None,
            },
            _ => return None,
        })
    }
    fn binary(&mut self, minimum: u8, depth: usize) -> Result<Expr, Diagnostic> {
        let mut left = self.postfix(depth)?;
        let mut terms = 0;
        while let Some((operator, precedence)) = self.operator() {
            if precedence < minimum {
                break;
            }
            terms += 1;
            if terms > crate::limits::expression_binary_terms() {
                return Err(self.error("expression is too complex"));
            }
            self.take();
            let right = self.binary(precedence + 1, depth + 1)?;
            let span = left.span.through(self.end());
            left = Expr {
                type_arguments: vec![],
                origins: vec![],
                kind: ExprKind::Binary(operator, Box::new(left), Box::new(right)),
                span,
            };
        }
        Ok(left)
    }
    fn atom(&mut self, depth: usize) -> Result<Expr, Diagnostic> {
        if depth > crate::limits::expression_syntax_depth() {
            return Err(self.error("expression nesting exceeds prototype limit"));
        }
        let token = &self.tokens[self.at];
        let span = Span::parsed(token.line, token.column, token.start, token.end);
        let mut type_arguments = Vec::new();
        let kind = match self.peek() {
            // A lexical binder has the same source scope as a single callback.
            // The internal tags cannot be spelled by an author. The resolver
            // eliminates both before collection IR or backend selection.
            Kind::Ident(s)
                if s == "let"
                    && matches!(
                        self.tokens.get(self.at + 1).map(|t| &t.kind),
                        Some(Kind::Ident(_))
                    )
                    && matches!(
                        self.tokens.get(self.at + 2).map(|t| &t.kind),
                        Some(Kind::Symbol('='))
                    )
                    && !matches!(
                        self.tokens.get(self.at + 3).map(|t| &t.kind),
                        Some(Kind::Symbol('>'))
                    ) =>
            {
                self.take();
                let binder = self.span();
                let binding = self.ident()?;
                self.symbol('=')?;
                let items = Box::new(self.expr(depth + 1)?);
                self.keyword("in")?;
                ExprKind::Transform {
                    name: "$let".into(),
                    syntax_spans: vec![binder],
                    items,
                    binding,
                    body: Box::new(self.expr(depth + 1)?),
                }
            }
            Kind::Ident(s) if s == "patch" => {
                self.take();
                let name = self.ident()?;
                type_arguments = self.type_arguments(0)?;
                self.symbol('{')?;
                let mut fields = vec![];
                if !self.eat('}') {
                    loop {
                        let key = self.ident()?;
                        self.symbol(':')?;
                        fields.push((key, self.expr(depth + 1)?));
                        if self.eat('}') {
                            break;
                        }
                        self.symbol(',')?;
                    }
                }
                ExprKind::Patch(name, fields)
            }
            Kind::Ident(s) if s == "match" => {
                self.take();
                self.symbol('(')?;
                let value = self.expr(depth + 1)?;
                self.symbol(')')?;
                self.symbol('{')?;
                let mut arms = vec![];
                while !self.eat('}') {
                    let arm_span = self.span();
                    let variant = self.ident()?;
                    let binding = if self.eat('(') {
                        let name = self.ident()?;
                        self.symbol(')')?;
                        Some(name)
                    } else {
                        None
                    };
                    self.symbol('=')?;
                    self.symbol('>')?;
                    let body = self.expr(depth + 1)?;
                    self.symbol(';')?;
                    arms.push(MatchArm {
                        span: arm_span.through(self.end()),
                        variant,
                        binding,
                        body,
                    });
                }
                ExprKind::Match {
                    value: Box::new(value),
                    arms,
                }
            }
            Kind::String(_) | Kind::Number(_) => ExprKind::Literal(self.value()?),
            Kind::Ident(s) if s == "true" || s == "false" => ExprKind::Literal(self.value()?),
            Kind::Ident(s) if s == "null" => {
                self.take();
                ExprKind::Literal(Value::Null)
            }
            Kind::Symbol('[') => {
                self.take();
                let mut values = vec![];
                if !self.eat(']') {
                    loop {
                        values.push(self.expr(depth + 1)?);
                        if self.eat(']') {
                            break;
                        }
                        self.symbol(',')?;
                    }
                }
                ExprKind::List(values)
            }
            Kind::Ident(s) if s == "if" => {
                self.take();
                let condition = self.expr(depth + 1)?;
                self.keyword("then")?;
                let yes = self.expr(depth + 1)?;
                self.keyword("else")?;
                let no = self.expr(depth + 1)?;
                ExprKind::If(Box::new(condition), Box::new(yes), Box::new(no))
            }
            Kind::Symbol('!' | '-') => {
                let op = if self.take() == Kind::Symbol('!') {
                    UnaryOp::Not
                } else {
                    UnaryOp::Negate
                };
                ExprKind::Unary(op, Box::new(self.postfix(depth + 1)?))
            }
            Kind::Ident(_) => {
                let name = self.ident()?;
                // Calls require an explicit separator: bare `a<b,c>(d)` is
                // two comparison arguments inside `both(a<b,c>(d))`.
                // Constructors remain unambiguous because neither `{` nor `::`
                // can start the right operand of a comparison.
                if self.peek() == &Kind::Symbol(':')
                    && self
                        .tokens
                        .get(self.at + 1)
                        .is_some_and(|t| t.kind == Kind::Symbol(':'))
                    && self
                        .tokens
                        .get(self.at + 2)
                        .is_some_and(|t| t.kind == Kind::Symbol('<'))
                {
                    self.symbol(':')?;
                    self.symbol(':')?;
                    type_arguments = self.type_arguments(0)?;
                    if self.peek() != &Kind::Symbol('(') {
                        return Err(self.error("explicit function type arguments require a call"));
                    }
                } else if self.peek() == &Kind::Symbol('<') {
                    let saved = (
                        self.at,
                        self.type_angles.len(),
                        self.angle_splits.len(),
                        self.local_type_span,
                    );
                    match self.type_arguments(0) {
                        Ok(types)
                            if self.peek() == &Kind::Symbol('{')
                                || (self.peek() == &Kind::Symbol(':')
                                    && self
                                        .tokens
                                        .get(self.at + 1)
                                        .is_some_and(|t| t.kind == Kind::Symbol(':'))) =>
                        {
                            type_arguments = types
                        }
                        _ => {
                            self.at = saved.0;
                            self.type_angles.truncate(saved.1);
                            self.local_type_span = saved.3;
                            for (index, token) in self.angle_splits.drain(saved.2..).rev() {
                                self.tokens[index] = token;
                            }
                        }
                    }
                }
                if self.eat(':') {
                    self.symbol(':')?;
                    let variant = self.ident()?;
                    self.symbol('(')?;
                    let mut args = vec![];
                    if !self.eat(')') {
                        loop {
                            args.push(self.expr(depth + 1)?);
                            if self.eat(')') {
                                break;
                            }
                            self.symbol(',')?;
                        }
                    }
                    match args.len() {
                        0 => ExprKind::Variant {
                            union: name,
                            variant,
                            value: None,
                        },
                        1 => ExprKind::Variant {
                            union: name,
                            variant,
                            value: Some(Box::new(args.remove(0))),
                        },
                        _ => ExprKind::AssociatedCall {
                            target: name,
                            method: variant,
                            arguments: args,
                        },
                    }
                } else if self.eat('(') {
                    use super::calls::Callback;
                    let call = super::calls::lookup(&name);
                    let mut args = vec![];
                    if !self.eat(')') {
                        loop {
                            let callback = if let Some((bindings, parenthesized)) =
                                self.callback_head()
                            {
                                let Some(spec) =
                                    call.filter(|spec| spec.callback != Callback::Ordinary)
                                else {
                                    return Err(self.error(&format!("{name} does not support inline callbacks. Use a collection operation such as map(items, item => value)")));
                                };
                                let valid_shape = match spec.callback {
                                    Callback::Single => bindings == 1 && !parenthesized,
                                    Callback::Pair | Callback::Fold => {
                                        bindings == 2 && parenthesized
                                    }
                                    Callback::Ordinary => false,
                                };
                                if !valid_shape || args.len() + 1 != spec.arity {
                                    return Err(self.error(&format!("expected {}", spec.signature)));
                                }
                                Some(spec.callback)
                            } else {
                                None
                            };
                            if callback == Some(Callback::Pair) {
                                self.symbol('(')?;
                                let first = self.ident()?;
                                self.symbol(',')?;
                                let second = self.ident()?;
                                self.symbol(')')?;
                                self.symbol('=')?;
                                self.symbol('>')?;
                                let body = self.expr(depth + 1)?;
                                self.symbol(')')?;
                                let items = Box::new(args.remove(0));
                                let other = if args.is_empty() {
                                    None
                                } else {
                                    Some(Box::new(args.remove(0)))
                                };
                                return Ok(Expr {
                                    type_arguments,
                                    origins: vec![],
                                    kind: ExprKind::PairTransform {
                                        name: Box::new(name),
                                        items,
                                        other,
                                        first,
                                        second,
                                        body: Box::new(body),
                                    },
                                    span: span.through(self.end()),
                                });
                            }
                            if callback == Some(Callback::Fold) {
                                self.symbol('(')?;
                                let accumulator = self.ident()?;
                                self.symbol(',')?;
                                let binding = self.ident()?;
                                self.symbol(')')?;
                                self.symbol('=')?;
                                self.symbol('>')?;
                                let body = self.expr(depth + 1)?;
                                self.symbol(')')?;
                                return Ok(Expr {
                                    type_arguments,
                                    origins: vec![],
                                    kind: ExprKind::Fold {
                                        items: Box::new(args.remove(0)),
                                        initial: Box::new(args.remove(0)),
                                        accumulator,
                                        binding,
                                        body: Box::new(body),
                                    },
                                    span: span.through(self.end()),
                                });
                            }
                            if callback == Some(Callback::Single) {
                                let binding = self.ident()?;
                                self.symbol('=')?;
                                self.symbol('>')?;
                                let body = self.expr(depth + 1)?;
                                self.symbol(')')?;
                                return Ok(Expr {
                                    type_arguments,
                                    origins: vec![],
                                    kind: ExprKind::Transform {
                                        name,
                                        syntax_spans: vec![],
                                        items: Box::new(args.remove(0)),
                                        binding,
                                        body: Box::new(body),
                                    },
                                    span: span.through(self.end()),
                                });
                            }
                            args.push(self.expr(depth + 1)?);
                            if self.eat(')') {
                                break;
                            }
                            self.symbol(',')?;
                        }
                    }
                    if name == "length" && args.len() == 1 {
                        ExprKind::Length(Box::new(args.remove(0)))
                    } else {
                        ExprKind::Call(name, args)
                    }
                } else if self.eat('{') {
                    let mut fields = vec![];
                    if !self.eat('}') {
                        loop {
                            let field = self.ident()?;
                            self.symbol(':')?;
                            fields.push((field, self.expr(depth + 1)?));
                            if self.eat('}') {
                                break;
                            }
                            self.symbol(',')?;
                        }
                    }
                    ExprKind::Record(name, fields)
                } else {
                    ExprKind::Name(name)
                }
            }
            Kind::Symbol('(') => {
                self.take();
                let mut value = self.expr(depth + 1)?;
                self.symbol(')')?;
                value.span = span.through(self.end());
                return Ok(value);
            }
            _ => return Err(self.error("expected expression")),
        };
        Ok(Expr {
            type_arguments,
            origins: vec![],
            kind,
            span: span.through(self.end()),
        })
    }
    fn postfix(&mut self, depth: usize) -> Result<Expr, Diagnostic> {
        let mut value = self.atom(depth)?;
        let mut count = 0;
        while matches!(self.peek(), Kind::Symbol('.' | '['))
            || (matches!(self.peek(),Kind::Ident(n) if n=="with")
                && matches!(
                    self.tokens.get(self.at + 1).map(|t| &t.kind),
                    Some(Kind::Symbol('{'))
                ))
        {
            count += 1;
            if count > crate::limits::expression_postfix_depth() {
                return Err(self.error("field path exceeds 16"));
            }
            let span = value.span;
            let kind = if matches!(self.peek(),Kind::Ident(n) if n=="with") {
                let start = self.span();
                self.take();
                self.symbol('{')?;
                let mut fields = Vec::new();
                let mut syntax_spans = vec![];
                let mut seen = std::collections::BTreeSet::new();
                loop {
                    let at = self.span();
                    syntax_spans.push(at);
                    let field = self.ident()?;
                    if !seen.insert(field.clone()) {
                        return Err(Diagnostic::new(
                            "DUPLICATE",
                            "duplicate replacement",
                            at.line,
                            at.column,
                        )
                        .at_span(at));
                    }
                    self.symbol(':')?;
                    fields.push((field, self.expr(depth + 1)?));
                    if self.eat('}') {
                        break;
                    }
                    self.symbol(',')?;
                }
                ExprKind::Transform {
                    name: "$with".into(),
                    syntax_spans,
                    items: Box::new(value),
                    binding: "$base".into(),
                    body: Box::new(Expr {
                        kind: ExprKind::Record("$with".into(), fields),
                        span: start.through(self.end()),
                        origins: vec![],
                        type_arguments: vec![],
                    }),
                }
            } else if self.eat('.') {
                let field = self.ident()?;
                ExprKind::Field(Box::new(value), field)
            } else {
                self.symbol('[')?;
                let key = self.expr(depth + 1)?;
                self.symbol(']')?;
                ExprKind::Index(Box::new(value), Box::new(key))
            };
            value = Expr {
                type_arguments: vec![],
                origins: vec![],
                kind,
                span: span.through(self.end()),
            };
        }
        Ok(value)
    }
    fn block(&mut self) -> Result<(String, usize, usize, usize), Diagnostic> {
        let token = self.tokens[self.at].clone();
        match self.take() {
            Kind::Block(source) => Ok((source, token.line, token.column + 1, token.start + 1)),
            _ => Err(self.error("expected view/style block")),
        }
    }
}

fn fragment_tokens(
    source: &str,
    line: usize,
    column: usize,
    offset: usize,
) -> Result<Vec<Token>, Diagnostic> {
    let mut tokens = lexer::lex(source).map_err(|mut e| {
        if e.line == 1 {
            e.column += column - 1;
        }
        e.line += line - 1;
        e
    })?;
    for token in &mut tokens {
        if token.line == 1 {
            token.column += column - 1;
        }
        token.line += line - 1;
        token.start += offset;
        token.end += offset;
    }
    Ok(tokens)
}

pub(crate) fn expression(
    source: &str,
    line: usize,
    column: usize,
    offset: usize,
) -> Result<Expr, Diagnostic> {
    let tokens = fragment_tokens(source, line, column, offset)?;
    let mut p = Parser {
        tokens,
        at: 0,
        local_type_span: None,
        type_angles: Vec::new(),
        angle_splits: Vec::new(),
        migration: None,
        recover: false,
        diagnostics: Vec::new(),
    };
    let expr = p.expr(0)?;
    if p.peek() != &Kind::End {
        return Err(p.error("unexpected content after expression"));
    }
    Ok(expr)
}

pub(crate) fn template_types(
    source: &str,
    line: usize,
    column: usize,
    offset: usize,
) -> Result<Vec<Type>, Diagnostic> {
    let mut p = Parser {
        tokens: fragment_tokens(source, line, column, offset)?,
        at: 0,
        local_type_span: None,
        type_angles: Vec::new(),
        angle_splits: Vec::new(),
        migration: None,
        recover: false,
        diagnostics: Vec::new(),
    };
    let mut types = Vec::new();
    loop {
        if types.len() == crate::limits::generic_parameters() {
            return Err(p.error("at most 8 type arguments are permitted"));
        }
        types.push(p.ty()?);
        if !p.eat(',') {
            break;
        }
    }
    if p.peek() != &Kind::End {
        return Err(p.error("unexpected content after type arguments"));
    }
    Ok(types)
}

pub(crate) fn event_policy(
    source: &str,
    line: usize,
    column: usize,
    offset: usize,
) -> Result<Expr, Diagnostic> {
    let tokens = fragment_tokens(source, line, column, offset)?;
    let mut p = Parser {
        tokens,
        at: 0,
        local_type_span: None,
        type_angles: Vec::new(),
        angle_splits: Vec::new(),
        migration: None,
        recover: false,
        diagnostics: Vec::new(),
    };
    let mut fields = std::collections::BTreeMap::new();
    while p.peek() != &Kind::End {
        let name = p.ident()?;
        if !["prevent", "stop"].contains(&name.as_str()) || fields.contains_key(&name) {
            return Err(p.error("event policy requires exactly prevent and stop"));
        }
        p.symbol(':')?;
        fields.insert(name, p.expr(0)?);
        if p.peek() != &Kind::End {
            p.symbol(',')?;
        }
    }
    let (Some(prevent), Some(stop)) = (fields.remove("prevent"), fields.remove("stop")) else {
        return Err(p.error("event policy requires both prevent and stop"));
    };
    Ok(Expr {
        type_arguments: vec![],
        origins: vec![],
        kind: ExprKind::List(vec![prevent, stop]),
        span: Span::parsed(line, column, offset, offset + source.len()),
    })
}

pub(crate) fn each_expression(
    source: &str,
    line: usize,
    column: usize,
    offset: usize,
) -> Result<(Expr, String, Expr), Diagnostic> {
    let tokens = fragment_tokens(source, line, column, offset)?;
    let mut p = Parser {
        tokens,
        at: 0,
        local_type_span: None,
        type_angles: Vec::new(),
        angle_splits: Vec::new(),
        migration: None,
        recover: false,
        diagnostics: Vec::new(),
    };
    let items = p.expr(0)?;
    p.keyword("as")?;
    let name = p.ident()?;
    p.keyword("key")?;
    let key = p.expr(0)?;
    if p.peek() != &Kind::End {
        return Err(p.error("unexpected each header content"));
    }
    Ok((items, name, key))
}

const MAX_LAYOUT_SLOTS: usize = 64;
const MAX_LAYOUT_DEPTH: usize = 32;
const MAX_LAYOUT_NODES: usize = 512;
const MAX_LAYOUT_ATTR_NAME_BYTES: usize = 64;

pub(crate) fn is_valid_slot_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 64
        && (bytes[0].is_ascii_alphabetic() || bytes[0] == b'_')
        && bytes[1..]
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || *b == b'_' || *b == b'-')
}

fn is_allowed_layout_tag(tag: &str) -> bool {
    matches!(
        tag,
        "div"
            | "section"
            | "main"
            | "header"
            | "footer"
            | "nav"
            | "aside"
            | "article"
            | "span"
            | "p"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "ul"
            | "ol"
            | "li"
            | "figure"
            | "figcaption"
            | "actor-slot"
    )
}

fn is_allowed_layout_attr(name: &str) -> bool {
    if name.is_empty() || name.len() > MAX_LAYOUT_ATTR_NAME_BYTES {
        return false;
    }
    if matches!(name, "class" | "id" | "role") {
        return true;
    }
    if let Some(suffix) = name.strip_prefix("aria-") {
        return !suffix.is_empty()
            && suffix
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    }
    if let Some(suffix) = name.strip_prefix("data-") {
        if name == "data-wodget"
            || name.starts_with("data-wodget-")
            || matches!(
                name,
                "data-actor-root" | "data-compartment" | "data-ifc-actor"
            )
        {
            return false;
        }
        return !suffix.is_empty()
            && suffix
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_');
    }
    false
}

fn decode_layout_entities(source: &str) -> Result<String, &'static str> {
    let mut out = String::new();
    let mut rest = source;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i + 1..];
        let end = rest
            .find(';')
            .ok_or("entity requires a semicolon (use &amp; for &)")?;
        let name = &rest[..end];
        let c = match name {
            "amp" => '&',
            "lt" => '<',
            "gt" => '>',
            "quot" => '"',
            "apos" => '\'',
            "nbsp" => '\u{a0}',
            _ => {
                let n = if let Some(hex) = name.strip_prefix("#x") {
                    u32::from_str_radix(hex, 16).ok()
                } else {
                    name.strip_prefix('#').and_then(|n| n.parse::<u32>().ok())
                };
                n.and_then(char::from_u32)
                    .filter(|c| !c.is_control())
                    .ok_or("unsupported HTML entity")?
            }
        };
        out.push(c);
        rest = &rest[end + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

fn parse_layout_nodes(
    source: &str,
    line: usize,
    column: usize,
    offset: usize,
) -> Result<Vec<LayoutNode>, Diagnostic> {
    struct LayoutParser<'a> {
        source: &'a str,
        offset: usize,
        at: usize,
        line: usize,
        column: usize,
        nodes: usize,
        slots: usize,
    }
    impl LayoutParser<'_> {
        fn rest(&self) -> &str {
            &self.source[self.at..]
        }
        fn span(&self) -> Span {
            Span::parsed(
                self.line,
                self.column,
                self.offset + self.at,
                self.offset + self.at,
            )
        }
        fn error(&self, text: &str) -> Diagnostic {
            Diagnostic::new("PARSE", text, self.line, self.column).at_span(self.span().through(
                self.offset + self.at + self.rest().chars().next().map_or(0, char::len_utf8),
            ))
        }
        fn advance(&mut self, bytes: usize) {
            for c in self.source[self.at..self.at + bytes].chars() {
                if c == '\n' {
                    self.line += 1;
                    self.column = 1;
                } else {
                    self.column += 1;
                }
            }
            self.at += bytes;
        }
        fn eat(&mut self, text: &str) -> bool {
            if self.rest().starts_with(text) {
                self.advance(text.len());
                true
            } else {
                false
            }
        }
        fn expect(&mut self, text: &str) -> Result<(), Diagnostic> {
            if self.eat(text) {
                Ok(())
            } else {
                Err(self.error(&format!("expected {text}")))
            }
        }
        fn space(&mut self) {
            let bytes = self
                .rest()
                .chars()
                .take_while(|c| c.is_whitespace())
                .map(char::len_utf8)
                .sum();
            self.advance(bytes);
        }
        fn name(&mut self) -> Result<String, Diagnostic> {
            let bytes = self
                .rest()
                .bytes()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == b'-' || *c == b'_')
                .count();
            if bytes == 0 {
                return Err(self.error("expected element or attribute name in static layout"));
            }
            let name = self.rest()[..bytes].to_owned();
            self.advance(bytes);
            Ok(name)
        }
        fn charge_node(&mut self) -> Result<(), Diagnostic> {
            self.nodes += 1;
            if self.nodes > MAX_LAYOUT_NODES {
                return Err(self.error("static layout exceeds maximum of 512 nodes"));
            }
            Ok(())
        }
        fn parse_list(
            &mut self,
            parent: Option<&str>,
            depth: usize,
        ) -> Result<Vec<LayoutNode>, Diagnostic> {
            let mut out = Vec::new();
            while !self.rest().is_empty() {
                if self.rest().starts_with('{') || self.rest().starts_with('}') {
                    return Err(self
                        .error("expressions and control blocks are not allowed in static layout"));
                }
                if self.eat("</") {
                    let closing = self.name()?;
                    self.space();
                    self.expect(">")?;
                    if parent != Some(closing.as_str()) {
                        return Err(self.error("mismatched closing tag in static layout"));
                    }
                    return Ok(out);
                }
                if self.eat("<") {
                    let start_span = Span::parsed(
                        self.line,
                        self.column - 1,
                        self.offset + self.at - 1,
                        self.offset + self.at,
                    );
                    let elem_depth = depth + 1;
                    if elem_depth > MAX_LAYOUT_DEPTH {
                        return Err(self.error("static layout exceeds maximum nesting depth of 32"));
                    }
                    let tag = self.name()?;
                    if !is_allowed_layout_tag(&tag) {
                        return Err(self.error(&format!("disallowed tag `{tag}` in static layout")));
                    }
                    let mut attrs: Vec<(String, String)> = Vec::new();
                    let mut seen_attrs = std::collections::BTreeSet::new();
                    let mut self_closing = false;
                    loop {
                        let before = self.at;
                        self.space();
                        if self.eat("/>") {
                            self_closing = true;
                            break;
                        }
                        if self.eat(">") {
                            break;
                        }
                        if self.at == before {
                            return Err(self.error(
                                "attributes in static layout require whitespace separation",
                            ));
                        }
                        if attrs.len() >= crate::limits::element_attributes() {
                            return Err(self.error("too many attributes in static layout"));
                        }
                        let attr_name = self.name()?;
                        if self.rest().starts_with(':') {
                            return Err(self.error(
                                "directives (on:*, bind:*, etc.) are not allowed in static layout",
                            ));
                        }
                        self.space();
                        self.expect("=")?;
                        self.space();
                        if self.rest().starts_with('{') {
                            return Err(self.error(
                                "dynamic attribute expressions are not allowed in static layout",
                            ));
                        }
                        if !self.eat("\"") {
                            return Err(self.error(
                                "static layout attributes must be double-quoted string literals",
                            ));
                        }
                        let end = self
                            .rest()
                            .find('"')
                            .ok_or_else(|| self.error("unterminated attribute in static layout"))?;
                        let raw_val = &self.rest()[..end];
                        if raw_val.bytes().any(|b| b.is_ascii_control()) {
                            return Err(self.error(
                                "control characters are not allowed in static layout attributes",
                            ));
                        }
                        let value =
                            decode_layout_entities(raw_val).map_err(|msg| self.error(msg))?;
                        if value.len() > crate::limits::attribute_bytes() {
                            return Err(
                                self.error("static layout attribute exceeds maximum byte length")
                            );
                        }
                        self.advance(end + 1);
                        if !seen_attrs.insert(attr_name.clone()) {
                            return Err(self.error(&format!(
                                "duplicate attribute `{attr_name}` in static layout"
                            )));
                        }
                        if tag == "actor-slot" {
                            if attr_name != "name" && attr_name != "overlay" {
                                return Err(self.error(
                                    "actor-slot only permits the `name` and `overlay` attributes",
                                ));
                            }
                            if attr_name == "overlay" && value != "true" && value != "false" {
                                return Err(self.error(
                                    "actor-slot `overlay` attribute must be \"true\" or \"false\"",
                                ));
                            }
                        } else if !is_allowed_layout_attr(&attr_name) {
                            return Err(self.error(&format!(
                                "disallowed attribute `{attr_name}` in static layout"
                            )));
                        }
                        attrs.push((attr_name, value));
                    }
                    self.charge_node()?;
                    if tag == "actor-slot" {
                        let mut name: Option<String> = None;
                        let mut overlay = false;
                        for (k, v) in attrs {
                            if k == "name" {
                                name = Some(v);
                            } else if k == "overlay" {
                                overlay = v == "true";
                            }
                        }
                        let name = name
                            .ok_or_else(|| self.error("actor-slot requires a `name` attribute"))?;
                        if !is_valid_slot_name(&name) {
                            return Err(self.error(
                                "invalid actor-slot name; expected [A-Za-z_][A-Za-z0-9_-]* (1..=64 chars)",
                            ));
                        }
                        if !self_closing {
                            self.space();
                            if !self.eat("</actor-slot") {
                                return Err(self.error("actor-slot cannot have children"));
                            }
                            self.space();
                            self.expect(">")?;
                        }
                        self.slots += 1;
                        if self.slots > MAX_LAYOUT_SLOTS {
                            return Err(
                                self.error("static layout exceeds maximum of 64 actor slots")
                            );
                        }
                        out.push(LayoutNode::ActorSlot {
                            name,
                            overlay,
                            span: start_span.through(self.offset + self.at),
                        });
                    } else {
                        let children = if self_closing {
                            Vec::new()
                        } else {
                            self.parse_list(Some(&tag), elem_depth)?
                        };
                        out.push(LayoutNode::Element {
                            tag,
                            attributes: attrs,
                            children,
                            span: start_span.through(self.offset + self.at),
                        });
                    }
                } else {
                    let end = self
                        .rest()
                        .find(['<', '{', '}'])
                        .unwrap_or(self.rest().len());
                    let text_span = self.span().through(self.offset + self.at + end);
                    let decoded = {
                        let raw = &self.rest()[..end];
                        if raw
                            .bytes()
                            .any(|b| b.is_ascii_control() && !matches!(b, b'\t' | b'\n' | b'\r'))
                        {
                            return Err(self.error(
                                "control characters are not allowed in static layout text",
                            ));
                        }
                        if raw.trim().is_empty() {
                            None
                        } else {
                            Some(decode_layout_entities(raw).map_err(|msg| self.error(msg))?)
                        }
                    };
                    self.advance(end);
                    if let Some(value) = decoded {
                        self.charge_node()?;
                        out.push(LayoutNode::Text {
                            value,
                            span: text_span,
                        });
                    }
                }
            }
            if parent.is_some() {
                Err(self.error("missing closing tag in static layout"))
            } else {
                Ok(out)
            }
        }
    }
    let mut parser = LayoutParser {
        source,
        offset,
        at: 0,
        line,
        column,
        nodes: 0,
        slots: 0,
    };
    parser.parse_list(None, 0)
}

fn is_top_level_starter(kind: &Kind) -> bool {
    matches!(
        kind,
        Kind::Ident(s)
            if matches!(
                s.as_str(),
                "actor"
                    | "headless"
                    | "component"
                    | "record"
                    | "union"
                    | "data"
                    | "store"
                    | "fn"
                    | "function"
                    | "import"
                    | "export"
                    | "capability"
                    | "behavior"
                    | "querydef"
                    | "query"
                    | "type"
                    | "layout"
                    | "tokens"
                    | "style"
                    | "asset"
                    | "font"
                    | "browser"
            )
    )
}

fn is_actor_member_starter(kind: &Kind) -> bool {
    matches!(
        kind,
        Kind::Ident(s)
            if matches!(
                s.as_str(),
                "ref"
                    | "refs"
                    | "use"
                    | "requires"
                    | "output"
                    | "expose"
                    | "form"
                    | "reads"
                    | "uses"
                    | "state"
                    | "derive"
                    | "resource"
                    | "action"
                    | "interaction"
                    | "style"
                    | "isolated_style"
                    | "scoped"
                    | "view"
            )
    )
}

fn is_actor_or_top_starter(kind: &Kind) -> bool {
    is_actor_member_starter(kind) || is_top_level_starter(kind)
}

fn is_component_member_starter(kind: &Kind) -> bool {
    matches!(
        kind,
        Kind::Ident(s)
            if matches!(
                s.as_str(),
                "ref"
                    | "refs"
                    | "export"
                    | "form"
                    | "state"
                    | "action"
                    | "prop"
                    | "event"
                    | "slot"
                    | "scoped"
                    | "view"
            )
    )
}

fn is_component_or_top_starter(kind: &Kind) -> bool {
    is_component_member_starter(kind) || is_top_level_starter(kind)
}

fn is_statement_starter(kind: &Kind) -> bool {
    matches!(
        kind,
        Kind::Ident(s)
            if matches!(
                s.as_str(),
                "set"
                    | "update"
                    | "emit"
                    | "invoke"
                    | "await"
                    | "let"
                    | "refresh"
                    | "append"
                    | "invalidate"
                    | "cancel"
                    | "if"
                    | "for"
                    | "match"
            )
    )
}

fn is_statement_or_outer_starter(kind: &Kind) -> bool {
    is_statement_starter(kind) || is_actor_member_starter(kind) || is_top_level_starter(kind)
}

/// Error-collecting lexer mirroring `lexer::lex`, invoked only when strict
/// lexing fails in recovering mode.
fn lex_recovering(input: &str, diagnostics: &mut Vec<Diagnostic>) -> Vec<Token> {
    let mut iter = input.char_indices().peekable();
    let (mut line, mut column) = (1usize, 1usize);
    let mut out: Vec<Token> = Vec::new();
    while let Some((start, c)) = iter.next() {
        let (ln, col) = (line, column);
        column += 1;
        if c == '\n' {
            line += 1;
            column = 1;
            continue;
        }
        if c.is_whitespace() {
            continue;
        }
        if c == '/' && iter.peek().is_some_and(|(_, n)| *n == '/') {
            for (_, n) in iter.by_ref() {
                if n == '\n' {
                    line += 1;
                    column = 1;
                    break;
                }
                column += 1;
            }
            continue;
        }
        let is_boundary = |idx: usize| {
            matches!(
                out[idx].kind,
                Kind::Symbol('{' | '}' | ';') | Kind::Block(_)
            )
        };
        let raw_view_or_style = out.len() >= 2
            && is_boundary(out.len() - 2)
            && matches!(&out[out.len() - 1].kind, Kind::Ident(s) if s == "view" || s == "style" || s == "tokens");
        let raw_scoped_style = out.len() >= 3
            && is_boundary(out.len() - 3)
            && matches!(&out[out.len() - 2].kind, Kind::Ident(s) if s == "scoped")
            && matches!(&out[out.len() - 1].kind, Kind::Ident(s) if s == "style");
        let raw_layout = out.len() >= 3
            && is_boundary(out.len() - 3)
            && matches!(&out[out.len() - 2].kind, Kind::Ident(s) if s == "layout")
            && matches!(&out[out.len() - 1].kind, Kind::Ident(_));
        let raw_surface_view = out.len() >= 4
            && is_boundary(out.len() - 4)
            && matches!(&out[out.len() - 3].kind, Kind::Ident(s) if s == "view")
            && matches!(&out[out.len() - 2].kind, Kind::Ident(s) if s == "in")
            && matches!(&out[out.len() - 1].kind, Kind::Ident(_));
        let raw = raw_view_or_style || raw_scoped_style || raw_layout || raw_surface_view;
        let kind = if c == '{' && raw {
            let css = raw_scoped_style
                || (raw_view_or_style
                    && matches!(&out.last().unwrap().kind, Kind::Ident(s) if s == "style" || s == "tokens"));
            let mut depth = 1usize;
            let mut quoted = false;
            let mut quote_char = '"';
            let mut escaped = false;
            let mut quote_escapes = false;
            let mut tag = false;
            let mut end = None;
            let mut comment = false;
            let mut previous = '\0';
            let mut depth_error_reported = false;
            for (index, n) in iter.by_ref() {
                if n == '\n' {
                    line += 1;
                    column = 1;
                } else {
                    column += 1;
                }
                if comment {
                    if previous == '*' && n == '/' {
                        comment = false;
                    }
                    previous = n;
                    continue;
                }
                if quoted {
                    if n == quote_char && !escaped {
                        quoted = false;
                    }
                    escaped = quote_escapes && n == '\\' && !escaped;
                    continue;
                }
                if css && previous == '/' && n == '*' {
                    comment = true;
                    previous = n;
                    continue;
                }
                if (n == '"' || css && n == '\'') && (css || tag || depth > 1) {
                    quoted = true;
                    quote_char = n;
                    escaped = false;
                    quote_escapes = css || depth > 1;
                } else if n == '<' && !css && depth == 1 {
                    tag = true;
                } else if n == '>' && !css && depth == 1 {
                    tag = false;
                } else if n == '{' {
                    depth += 1;
                    if depth > crate::limits::lexer_block_depth() && !depth_error_reported {
                        depth_error_reported = true;
                        push_capped_diagnostic(
                            diagnostics,
                            Diagnostic::new(
                                "PARSE",
                                "block nesting exceeds prototype limit",
                                ln,
                                col,
                            )
                            .at_span(Span::parsed(
                                ln,
                                col,
                                start,
                                start + 1,
                            )),
                        );
                    }
                } else if n == '}' {
                    depth -= 1;
                    if depth == 0 {
                        end = Some(index);
                        break;
                    }
                }
                previous = n;
            }
            match end {
                Some(end) => Kind::Block(input[start + 1..end].to_owned()),
                None => {
                    push_capped_diagnostic(
                        diagnostics,
                        Diagnostic::new("PARSE", "unterminated view/style block", ln, col)
                            .at_span(Span::parsed(ln, col, start, start + 1)),
                    );
                    Kind::Block(input[start + 1..].to_owned())
                }
            }
        } else if c == '"' {
            let mut escaped = false;
            let mut end = None;
            let mut hit_newline = false;
            while let Some(&(index, n)) = iter.peek() {
                if n == '\n' || n == '\r' {
                    hit_newline = true;
                    push_capped_diagnostic(
                        diagnostics,
                        Diagnostic::new("LEX_STRING", "use escaped newlines in strings", ln, col)
                            .at_span(Span::parsed(ln, col, start, index)),
                    );
                    break;
                }
                iter.next();
                column += 1;
                if n == '"' && !escaped {
                    end = Some(index + 1);
                    break;
                }
                escaped = n == '\\' && !escaped;
            }
            if hit_newline {
                Kind::String(String::new())
            } else if let Some(end) = end {
                match serde_json::from_str::<String>(&input[start..end]) {
                    Ok(value) => Kind::String(value),
                    Err(_) => {
                        push_capped_diagnostic(
                            diagnostics,
                            Diagnostic::new("LEX_STRING", "invalid JSON string escape", ln, col)
                                .at_span(Span::parsed(ln, col, start, end)),
                        );
                        Kind::String(input[start + 1..end.saturating_sub(1)].to_owned())
                    }
                }
            } else {
                push_capped_diagnostic(
                    diagnostics,
                    Diagnostic::new("LEX_STRING", "unterminated string", ln, col)
                        .at_span(Span::parsed(ln, col, start, input.len())),
                );
                Kind::String(String::new())
            }
        } else if c.is_ascii_alphabetic() || c == '_' {
            let mut name = String::from(c);
            while let Some((_, n)) = iter.peek() {
                if !n.is_ascii_alphanumeric() && *n != '_' && *n != '-' {
                    break;
                }
                name.push(*n);
                iter.next();
                column += 1;
            }
            Kind::Ident(name)
        } else if c.is_ascii_digit() {
            let mut text = String::from(c);
            while let Some((_, n)) = iter.peek() {
                if !n.is_ascii_digit() && *n != '.' {
                    break;
                }
                text.push(*n);
                iter.next();
                column += 1;
            }
            let end_byte = iter.peek().map_or(input.len(), |(i, _)| *i);
            match text.parse::<f64>() {
                Ok(n) if n.is_finite() => Kind::Number(n),
                Ok(_) => {
                    push_capped_diagnostic(
                        diagnostics,
                        Diagnostic::new("LEX_NUMBER", "number must be finite", ln, col)
                            .at_span(Span::parsed(ln, col, start, end_byte)),
                    );
                    Kind::Number(0.0)
                }
                Err(_) => {
                    push_capped_diagnostic(
                        diagnostics,
                        Diagnostic::new("LEX_NUMBER", "invalid number", ln, col)
                            .at_span(Span::parsed(ln, col, start, end_byte)),
                    );
                    Kind::Number(0.0)
                }
            }
        } else if "=!<>&|".contains(c)
            && iter.peek().is_some_and(|(_, n)| {
                (*n == '=' && "=!<>".contains(c)) || (*n == c && "&|".contains(c))
            })
        {
            let (_, next) = iter.next().unwrap();
            column += 1;
            Kind::Operator(format!("{c}{next}"))
        } else if "{}[]():;,.=+-*/!<>?".contains(c) {
            Kind::Symbol(c)
        } else {
            let end_byte = start + c.len_utf8();
            push_capped_diagnostic(
                diagnostics,
                Diagnostic::new(
                    "LEX_CHARACTER",
                    format!("unexpected character {c:?}"),
                    ln,
                    col,
                )
                .at_span(Span::parsed(ln, col, start, end_byte)),
            );
            continue;
        };
        out.push(Token {
            kind,
            line: ln,
            column: col,
            start,
            end: iter.peek().map_or(input.len(), |(i, _)| *i),
        });
        if out.len() > crate::limits::lexer_tokens() {
            push_capped_diagnostic(
                diagnostics,
                Diagnostic::new("LEX_SIZE", "too many tokens", ln, col).at_span(Span::parsed(
                    ln,
                    col,
                    start,
                    input.len(),
                )),
            );
            break;
        }
    }
    out.push(Token {
        kind: Kind::End,
        line,
        column,
        start: input.len(),
        end: input.len(),
    });
    out
}

/// Error-recovering template parser synchronized on tag (`>`, `<`, `</...>`)
/// and control-block (`{#...}`, `{:...}`, `{/...}`) boundaries.
fn parse_template_recovering(
    source: &str,
    line: usize,
    column: usize,
    offset: usize,
    diagnostics: &mut Vec<Diagnostic>,
    fallback_error: &Diagnostic,
) -> Vec<Node> {
    struct RecoveringTemplate<'a, 'd> {
        source: &'a str,
        offset: usize,
        at: usize,
        line: usize,
        column: usize,
        count: usize,
        diagnostics: &'d mut Vec<Diagnostic>,
        ancestors: Vec<String>,
    }
    impl RecoveringTemplate<'_, '_> {
        fn rest(&self) -> &str {
            &self.source[self.at..]
        }
        fn span(&self) -> Span {
            Span::parsed(
                self.line,
                self.column,
                self.offset + self.at,
                self.offset + self.at,
            )
        }
        fn error(&self, text: &str) -> Diagnostic {
            Diagnostic::new("PARSE", text, self.line, self.column).at_span(self.span().through(
                self.offset + self.at + self.rest().chars().next().map_or(0, char::len_utf8),
            ))
        }
        fn push_diag(&mut self, diag: Diagnostic) {
            push_capped_diagnostic(self.diagnostics, diag);
        }
        fn advance(&mut self, bytes: usize) {
            for c in self.source[self.at..self.at + bytes].chars() {
                if c == '\n' {
                    self.line += 1;
                    self.column = 1;
                } else {
                    self.column += 1;
                }
            }
            self.at += bytes;
        }
        fn eat(&mut self, text: &str) -> bool {
            if self.rest().starts_with(text) {
                self.advance(text.len());
                true
            } else {
                false
            }
        }
        fn space(&mut self) {
            let bytes = self
                .rest()
                .chars()
                .take_while(|c| c.is_whitespace())
                .map(char::len_utf8)
                .sum();
            self.advance(bytes);
        }
        fn name(&mut self) -> Result<String, Diagnostic> {
            let bytes = self
                .rest()
                .bytes()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == b'-' || *c == b'_')
                .count();
            if bytes == 0 {
                return Err(self.error("expected element/attribute name"));
            }
            let name = self.rest()[..bytes].to_owned();
            self.advance(bytes);
            Ok(name)
        }
        fn expression_body(&mut self) -> Result<(String, usize, usize, usize), Diagnostic> {
            let (line, column) = (self.line, self.column);
            let offset = self.offset + self.at;
            let mut quote = false;
            let mut escape = false;
            let mut braces = 0usize;
            let mut end = None;
            for (i, c) in self.rest().char_indices() {
                if quote {
                    if c == '"' && !escape {
                        quote = false;
                    }
                    escape = c == '\\' && !escape;
                } else if c == '"' {
                    quote = true;
                } else if c == '{' {
                    braces += 1;
                } else if c == '}' {
                    if braces == 0 {
                        end = Some(i);
                        break;
                    }
                    braces -= 1;
                }
            }
            let end = end.ok_or_else(|| self.error("unterminated expression"))?;
            let text = self.rest()[..end].to_owned();
            self.advance(end + 1);
            Ok((text, line, column, offset))
        }
        fn skip_to_tag_boundary(&mut self) {
            if let Some(pos) = self.rest().find(['>', '<']) {
                if self.rest().as_bytes()[pos] == b'>' {
                    self.advance(pos + 1);
                } else if pos > 0 {
                    self.advance(pos);
                } else {
                    self.advance(1);
                }
            } else {
                self.advance(self.rest().len());
            }
        }
        fn skip_to_attr_boundary(&mut self) {
            let bytes = self
                .rest()
                .char_indices()
                .find_map(|(i, c)| (c.is_whitespace() || c == '>' || c == '<').then_some(i))
                .unwrap_or(self.rest().len());
            if bytes == 0 && !self.rest().is_empty() && !self.rest().starts_with(['>', '<']) {
                let step = self.rest().chars().next().map_or(0, char::len_utf8);
                self.advance(step);
            } else {
                self.advance(bytes);
            }
        }
        fn nodes(&mut self, parent: Option<&str>, depth: usize) -> Vec<Node> {
            if depth > crate::limits::template_depth() {
                self.push_diag(self.error("view nesting exceeds prototype limit"));
                return vec![];
            }
            let mut nodes = vec![];
            while !self.rest().is_empty() {
                if self.rest().starts_with("{:else}")
                    || self.rest().starts_with("{/if}")
                    || self.rest().starts_with("{/each}")
                    || self.rest().starts_with("{/outlet}")
                {
                    if parent.is_some_and(|p| p.starts_with('#')) {
                        return nodes;
                    }
                    self.push_diag(self.error("unexpected view block terminator"));
                    if let Some(close) = self.rest().find('}') {
                        self.advance(close + 1);
                    } else {
                        self.advance(self.rest().len());
                    }
                    continue;
                }
                if self.rest().starts_with("</") {
                    let saved = (self.at, self.line, self.column);
                    self.advance(2);
                    let closing = match self.name() {
                        Ok(name) => name,
                        Err(err) => {
                            self.push_diag(err);
                            self.skip_to_tag_boundary();
                            continue;
                        }
                    };
                    self.space();
                    if !self.eat(">") {
                        self.push_diag(self.error("expected >"));
                        self.skip_to_tag_boundary();
                    }
                    if parent == Some(closing.as_str()) {
                        return nodes;
                    }
                    if self.ancestors.iter().any(|a| a == &closing) {
                        // Missing closing tag for `parent`: rewind so ancestor consumes `</closing>`.
                        self.at = saved.0;
                        self.line = saved.1;
                        self.column = saved.2;
                        self.push_diag(self.error("missing closing element"));
                        return nodes;
                    }
                    self.push_diag(self.error("mismatched closing element"));
                    continue;
                }
                self.count += 1;
                if self.count > crate::limits::template_nodes() {
                    self.push_diag(self.error("too many template nodes"));
                    return nodes;
                }
                let node_span = self.span();
                if self.eat("{#if ") {
                    match self.expression_body() {
                        Ok((text, ln, col, off)) => {
                            let cond_res = expression(&text, ln, col, off);
                            let yes = self.nodes(Some("#if"), depth + 1);
                            let no = if self.eat("{:else}") {
                                self.nodes(Some("#if"), depth + 1)
                            } else {
                                vec![]
                            };
                            if !self.eat("{/if}") {
                                self.push_diag(self.error("expected {/if}"));
                            }
                            match cond_res {
                                Ok(condition) => nodes.push(Node::If {
                                    span: node_span.through(self.offset + self.at),
                                    origins: vec![],
                                    condition,
                                    yes,
                                    no,
                                }),
                                Err(err) => self.push_diag(err),
                            }
                        }
                        Err(err) => {
                            self.push_diag(err);
                            self.advance(self.rest().len());
                        }
                    }
                    continue;
                }
                if self.eat("{#outlet ") {
                    match self.expression_body() {
                        Ok((text, ln, col, off)) => {
                            let header_res = each_expression(&text, ln, col, off);
                            let children = self.nodes(Some("#outlet"), depth + 1);
                            if !self.eat("{/outlet}") {
                                self.push_diag(self.error("expected {/outlet}"));
                            }
                            match header_res {
                                Ok((value, name, key)) => {
                                    let span = value.span;
                                    nodes.push(Node::Each {
                                        span: node_span.through(self.offset + self.at),
                                        origins: vec![],
                                        items: Expr {
                                            type_arguments: vec![],
                                            origins: vec![],
                                            kind: ExprKind::List(vec![value]),
                                            span,
                                        },
                                        name,
                                        key,
                                        children,
                                    });
                                }
                                Err(err) => self.push_diag(err),
                            }
                        }
                        Err(err) => {
                            self.push_diag(err);
                            self.advance(self.rest().len());
                        }
                    }
                    continue;
                }
                if self.eat("{#each ") {
                    match self.expression_body() {
                        Ok((text, ln, col, off)) => {
                            let header_res = each_expression(&text, ln, col, off);
                            let children = self.nodes(Some("#each"), depth + 1);
                            if !self.eat("{/each}") {
                                self.push_diag(self.error("expected {/each}"));
                            }
                            match header_res {
                                Ok((items, name, key)) => nodes.push(Node::Each {
                                    span: node_span.through(self.offset + self.at),
                                    origins: vec![],
                                    items,
                                    name,
                                    key,
                                    children,
                                }),
                                Err(err) => self.push_diag(err),
                            }
                        }
                        Err(err) => {
                            self.push_diag(err);
                            self.advance(self.rest().len());
                        }
                    }
                    continue;
                }
                if self.eat("<") {
                    let span = Span::parsed(
                        self.line,
                        self.column.saturating_sub(1),
                        self.offset + self.at - 1,
                        self.offset + self.at,
                    );
                    let tag = match self.name() {
                        Ok(tag) => tag,
                        Err(err) => {
                            self.push_diag(err);
                            self.skip_to_tag_boundary();
                            continue;
                        }
                    };
                    let mut attributes = vec![];
                    let mut closed_tag = false;
                    while !self.rest().is_empty() {
                        let before = self.at;
                        self.space();
                        if self.eat(">") {
                            closed_tag = true;
                            break;
                        }
                        if self.rest().starts_with('<') {
                            self.push_diag(self.error("expected >"));
                            break;
                        }
                        if self.at == before {
                            self.push_diag(
                                self.error("attributes require whitespace; void elements use >"),
                            );
                            self.skip_to_attr_boundary();
                            continue;
                        }
                        if attributes.len() >= crate::limits::element_attributes() {
                            self.push_diag(self.error("too many attributes"));
                            self.skip_to_tag_boundary();
                            closed_tag = true;
                            break;
                        }
                        let attribute_span = self.span();
                        let attr_res = self.parse_attribute(&tag, attribute_span);
                        match attr_res {
                            Ok(attr) => attributes.push(attr),
                            Err(err) => {
                                self.push_diag(err);
                                self.skip_to_attr_boundary();
                            }
                        }
                    }
                    if !closed_tag && self.rest().is_empty() {
                        self.push_diag(self.error("expected >"));
                    }
                    let children =
                        if !closed_tag || matches!(tag.as_str(), "input" | "br" | "hr" | "img") {
                            vec![]
                        } else {
                            if let Some(p) = parent {
                                self.ancestors.push(p.to_owned());
                            }
                            let children = self.nodes(Some(&tag), depth + 1);
                            if parent.is_some() {
                                self.ancestors.pop();
                            }
                            children
                        };
                    nodes.push(Node::Element {
                        origins: vec![],
                        span: span.through(self.offset + self.at),
                        tag,
                        attributes,
                        children,
                    });
                    continue;
                }
                if self.eat("{") {
                    match self.expression_body() {
                        Ok((text, ln, col, off)) => match expression(&text, ln, col, off) {
                            Ok(value) => nodes.push(Node::Text { value }),
                            Err(err) => self.push_diag(err),
                        },
                        Err(err) => {
                            self.push_diag(err);
                            self.advance(self.rest().len());
                        }
                    }
                    continue;
                }
                let end = self.rest().find(['<', '{']).unwrap_or(self.rest().len());
                let raw = self.rest()[..end].to_owned();
                let text = match decode_layout_entities(&raw) {
                    Ok(text) => text,
                    Err(msg) => {
                        self.push_diag(self.error(msg));
                        raw.clone()
                    }
                };
                let indentation = raw.trim().is_empty() && raw.contains('\n');
                let span = self.span().through(self.offset + self.at + end);
                self.advance(end);
                if !indentation {
                    nodes.push(Node::Text {
                        value: Expr {
                            type_arguments: vec![],
                            origins: vec![],
                            kind: ExprKind::Literal(Value::Text(text)),
                            span,
                        },
                    });
                }
            }
            if parent.is_some() {
                self.push_diag(self.error("missing closing element"));
            }
            nodes
        }

        fn parse_attribute(
            &mut self,
            tag: &str,
            attribute_span: Span,
        ) -> Result<Attribute, Diagnostic> {
            let name = self.name()?;
            let directive = if self.eat(":") {
                Some(self.name()?)
            } else {
                None
            };
            self.space();
            if !self.eat("=") {
                return Err(self.error("expected ="));
            }
            self.space();
            let mut attribute = if name == "let"
                && let Some(key) = &directive
            {
                if tag != "fill" {
                    return Err(self.error("let bindings belong to slot fills"));
                }
                if !self.eat("\"") {
                    return Err(self.error("expected \""));
                }
                let end = self
                    .rest()
                    .find('"')
                    .ok_or_else(|| self.error("unterminated fill binding"))?;
                let value = self.rest()[..end].to_string();
                self.advance(end + 1);
                Attribute::Static {
                    span: Default::default(),
                    name: format!("let:{key}"),
                    value,
                }
            } else if let Some(key) = directive {
                let expr = if name == "event" {
                    if !self.eat("{") {
                        return Err(self.error("expected {"));
                    }
                    let (body, ln, col, off) = self.expression_body()?;
                    event_policy(&body, ln, col, off)?
                } else if name == "drag" && self.eat("\"") {
                    let literal_span = self.span();
                    let end = self
                        .rest()
                        .find('"')
                        .ok_or_else(|| self.error("unterminated drag option"))?;
                    let text = self.rest()[..end].to_string();
                    self.advance(end + 1);
                    Expr {
                        type_arguments: vec![],
                        origins: vec![],
                        kind: ExprKind::Literal(Value::Text(text)),
                        span: literal_span.through(self.offset + self.at - 1),
                    }
                } else {
                    if !self.eat("{") {
                        return Err(self.error("expected {"));
                    }
                    let (body, ln, col, off) = self.expression_body()?;
                    expression(&body, ln, col, off)?
                };
                match name.as_str() {
                    "drag" | "route" | "external" | "event" | "ref" | "activate" | "style" => {
                        Attribute::Dynamic {
                            span: Default::default(),
                            name: format!("{name}:{key}"),
                            value: expr,
                        }
                    }
                    "bind" => {
                        fn path_of(e: &Expr) -> Option<Vec<String>> {
                            match &e.kind {
                                ExprKind::Name(n) => Some(vec![n.clone()]),
                                ExprKind::Field(base, f) => {
                                    let mut p = path_of(base)?;
                                    p.push(f.clone());
                                    Some(p)
                                }
                                _ => None,
                            }
                        }
                        Attribute::Bind {
                            span: Default::default(),
                            property: key,
                            state: path_of(&expr)
                                .ok_or_else(|| {
                                    self.error("binding requires a local state field path")
                                })?
                                .join("."),
                        }
                    }
                    "on" => {
                        if !expr.type_arguments.is_empty() {
                            return Err(self.error("action handlers do not take type arguments"));
                        }
                        let (action, arguments) = match expr.kind {
                            ExprKind::Name(n) => (n, vec![]),
                            ExprKind::Call(n, args) => (n, args),
                            _ => {
                                return Err(self.error(
                                    "event handler requires an action name or action(arguments)",
                                ));
                            }
                        };
                        Attribute::Event {
                            span: Default::default(),
                            event: key,
                            action,
                            arguments,
                        }
                    }
                    _ => return Err(self.error("unknown binding directive")),
                }
            } else if name == "types" && self.rest().starts_with('{') {
                self.advance(1);
                let (body, ln, col, off) = self.expression_body()?;
                Attribute::Types {
                    span: Default::default(),
                    arguments: template_types(&body, ln, col, off)?,
                }
            } else if self.rest().starts_with('{') {
                self.advance(1);
                let (body, ln, col, off) = self.expression_body()?;
                Attribute::Dynamic {
                    span: Default::default(),
                    name,
                    value: expression(&body, ln, col, off)?,
                }
            } else {
                if !self.eat("\"") {
                    return Err(self.error("expected \""));
                }
                let end = self
                    .rest()
                    .find('"')
                    .ok_or_else(|| self.error("unterminated attribute"))?;
                let value =
                    decode_layout_entities(&self.rest()[..end]).map_err(|s| self.error(s))?;
                self.advance(end + 1);
                Attribute::Static {
                    span: Default::default(),
                    name,
                    value,
                }
            };
            *attribute.span_mut() = attribute_span.through(self.offset + self.at);
            Ok(attribute)
        }
    }

    let before = diagnostics.len();
    let mut parser = RecoveringTemplate {
        source,
        offset,
        at: 0,
        line,
        column,
        count: 0,
        diagnostics,
        ancestors: Vec::new(),
    };
    let nodes = parser.nodes(None, 0);
    if parser.diagnostics.len() == before {
        push_capped_diagnostic(parser.diagnostics, fallback_error.clone());
    }
    nodes
}
