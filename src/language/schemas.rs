//! One bounded graph admission pass, before expression/component checking.
use super::transfer::{self, Locality};
use crate::{Diagnostic, ast::*};
use std::collections::{BTreeMap, BTreeSet};

fn error(code: &str, message: impl Into<String>) -> Diagnostic {
    Diagnostic::new(code, message, 1, 1)
}

#[derive(Clone, Copy, Default)]
struct Height {
    named: usize,
    total: usize,
    // Cache local-value classification with graph height; never expand the same
    // record/union tree again merely to classify a wire boundary.
    local_reference: bool,
    local: Locality,
    asset: bool,
    content: bool,
    editor_value: bool,
}
impl Height {
    fn join(&mut self, other: Self) {
        self.named = self.named.max(other.named);
        self.total = self.total.max(other.total);
        self.local_reference |= other.local_reference;
        self.local.merge(other.local);
        self.asset |= other.asset;
        self.content |= other.content;
        self.editor_value |= other.editor_value;
    }
}

struct Validator<'a> {
    records: BTreeMap<&'a str, &'a Record>,
    unions: BTreeMap<&'a str, &'a Union>,
    builtins: BTreeSet<String>,
    scalars: BTreeSet<String>,
    visiting: BTreeSet<String>,
    heights: BTreeMap<String, Height>,
    work: usize,
    has_references: bool,
    has_assets: bool,
    has_formatting: bool,
    has_content: bool,
    has_editor_value: bool,
    native_profile: bool,
    abstract_generics: bool,
    inspect_local: bool,
}
impl<'a> Validator<'a> {
    fn new(p: &'a Program) -> Result<Self, Diagnostic> {
        let mut this = Self {
            records: BTreeMap::new(),
            unions: BTreeMap::new(),
            builtins: super::builtins::records_for(p)
                .into_keys()
                .chain(p.native_profile.then(|| "FractionRule".to_owned()))
                .collect(),
            scalars: p
                .scalars
                .keys()
                .chain(super::builtins::scalars_for(p).keys())
                .cloned()
                .collect(),
            visiting: BTreeSet::new(),
            heights: BTreeMap::new(),
            work: 0,
            has_references: false,
            has_assets: false,
            has_formatting: false,
            has_content: false,
            has_editor_value: false,
            native_profile: p.native_profile,
            abstract_generics: p.abstract_generics,
            inspect_local: false,
        };
        for r in &p.records {
            this.charge()?;
            if super::builtins::reserved_for(p, &r.name)
                || this.records.insert(&r.name, r).is_some()
            {
                return Err(error("DUPLICATE", "duplicate record").at_span(r.span));
            }
        }
        for (name, s) in &p.scalars {
            this.charge()?;
            if !s.valid()
                || super::builtins::reserved_for(p, name)
                || this.records.contains_key(name.as_str())
                || this.builtins.contains(name)
                || super::modules::reserved_name(name)
                || p.functions.iter().any(|f| &f.name == name)
            {
                return Err(error("TYPE", "invalid or shadowed scalar type")
                    .at_span(p.scalar_spans.get(name).copied().unwrap_or_default()));
            }
        }
        for u in &p.unions {
            this.charge()?;
            if super::builtins::reserved_for(p, &u.name)
                || this.records.contains_key(u.name.as_str())
                || this.scalars.contains(&u.name)
                || this.unions.insert(&u.name, u).is_some()
            {
                return Err(error("DUPLICATE", "duplicate type").at_span(u.span));
            }
        }
        // Non-breaking fallback built-in types are registered only after user
        // declaration duplicate checks so author declarations keep precedence.
        if super::builtins::fallback_scalar(p, "Rounding").is_some() {
            this.scalars.insert("Rounding".into());
        }
        if super::builtins::fallback_record(p, "DateParts").is_some() {
            this.builtins.insert("DateParts".into());
        }
        Ok(this)
    }
    fn charge(&mut self) -> Result<(), Diagnostic> {
        self.work += 1;
        if self.work > crate::limits::schema_work() {
            return Err(error(
                "TYPE_SIZE",
                "schema traversal exceeds 50000 declarations/type entries",
            ));
        }
        Ok(())
    }
    fn visit(&mut self, ty: &Type, named: usize, depth: usize) -> Result<Height, Diagnostic> {
        self.has_formatting |= self.native_profile
            && matches!(ty,Type::Record(name) if super::formatting::type_name(name));
        self.has_assets |=
            self.native_profile && matches!(ty,Type::Record(name) if name=="ImageEvent");
        self.charge()?;
        if depth > crate::limits::schema_depth() || named > crate::limits::schema_named_depth() {
            return Err(error(
                "TYPE_CYCLE",
                "recursive/deep schemas are not supported",
            ));
        }
        let height = match ty {
            Type::Local(LocalKind::File) if self.inspect_local => Height {
                local: Locality::FILE,
                ..Height::default()
            },
            Type::Local(_) => return Err(transfer::profile()),
            Type::Anchor => {
                if depth != 0 || !self.native_profile {
                    return Err(error(
                        "TYPE",
                        "anchor requires a direct web-uix-1 view relationship",
                    ));
                }
                Height {
                    local_reference: true,
                    ..Height::default()
                }
            }
            Type::Application(..) => {
                return Err(error("GENERIC", "type application was not specialized"));
            }
            Type::Abstract(_, constraint) if self.abstract_generics => Height {
                local_reference: *constraint == Constraint::Value,
                ..Height::default()
            },
            Type::Abstract(..) => {
                return Err(error(
                    "GENERIC",
                    "abstract type cannot cross the checked program boundary",
                ));
            }
            Type::Asset(_) => {
                if !self.native_profile {
                    return Err(error("UIX_PROFILE", "asset types require web-uix-1"));
                }
                Height {
                    asset: true,
                    ..Height::default()
                }
            }
            Type::ElementRef(_) => Height {
                local_reference: true,
                ..Height::default()
            },
            Type::Record(name) if self.scalars.contains(name) => Height::default(),
            Type::Record(name) if self.builtins.contains(name) => Height::default(),
            Type::Record(name) => {
                if self.visiting.contains(name) {
                    return Err(error("TYPE_CYCLE", "recursive schemas are not supported"));
                }
                if let Some(height) = self.heights.get(name) {
                    *height
                } else {
                    self.visiting.insert(name.clone());
                    let mut height = Height::default();
                    let mut seen = BTreeSet::new();
                    if let Some(u) = self.unions.get(name.as_str()).copied() {
                        if u.variants.is_empty() {
                            return Err(error("TYPE", "union requires at least one variant"));
                        }
                        for (index, (variant, payload)) in u.variants.iter().enumerate() {
                            let span = u.variant_spans.get(index).copied().unwrap_or(u.span);
                            self.charge()?;
                            if variant == "_" {
                                return Err(error(
                                    "MATCH",
                                    "_ is reserved for the default match arm",
                                )
                                .at_span(span));
                            }
                            if !seen.insert(variant) {
                                return Err(
                                    error("DUPLICATE", "duplicate union variant").at_span(span)
                                );
                            }
                            if let Some(t) = payload {
                                if crate::forms::language::contains_form(t) {
                                    return Err(error(
                                        "FORM_STATE",
                                        "forms require their own actor/component state declaration, not a union payload",
                                    ));
                                }
                                let payload = self
                                    .visit(t, named + 1, depth + 1)
                                    .map_err(|error| error.with_fallback_span(span))?;
                                payload.local.reject("union payload", span)?;
                                height.join(payload);
                            }
                        }
                    } else {
                        let r = self
                            .records
                            .get(name.as_str())
                            .copied()
                            .ok_or_else(|| error("UNKNOWN_TYPE", name))?;
                        for f in &r.fields {
                            self.charge()?;
                            if crate::forms::language::contains_form(&f.ty) {
                                return Err(error(
                                    "FORM_STATE",
                                    "forms require their own actor/component state declaration, not a nested record field",
                                ));
                            }
                            if !seen.insert(&f.name) {
                                return Err(error(
                                    "DUPLICATE",
                                    format!("duplicate record field {}", f.name),
                                ));
                            }
                            height.join(
                                self.visit(&f.ty, named + 1, depth + 1)
                                    .map_err(|error| error.with_fallback_span(f.span))?,
                            );
                        }
                    }
                    self.visiting.remove(name);
                    height.named += 1;
                    height.total += 1;
                    self.heights.insert(name.clone(), height);
                    height
                }
            }
            Type::Option(t) if matches!(**t, Type::Option(_)) => {
                return Err(error(
                    "TYPE",
                    "nested options have no distinct representation; use a named record",
                ));
            }
            Type::Patch(t)
            | Type::Form(t)
            | Type::Submission(t)
            | Type::Issue(t)
            | Type::Flags(t) => {
                if !matches!(t.as_ref(), Type::Record(n) if self.records.contains_key(n.as_str())) {
                    return Err(error(
                        "TYPE",
                        "patch requires a declared closed editable record",
                    ));
                }
                let mut height = self.visit(t, named, depth + 1)?;
                height
                    .local
                    .reject("editable record or form", Span::default())?;
                if height.asset {
                    return Err(error(
                        "ASSET_LOCAL_ONLY",
                        "editable wire records and forms cannot contain bundled assets",
                    ));
                }
                if height.local_reference {
                    return Err(error(
                        "REFERENCE_LOCAL_ONLY",
                        "editable wire records and owned form schemas cannot contain element references",
                    ));
                }
                if height.editor_value {
                    return Err(error(
                        "DOCUMENT_LOCAL_ONLY",
                        "wire forms cannot contain document_value; use document_snapshot",
                    ));
                }
                height.total += 1;
                height
            }
            Type::List(t)
            | Type::Option(t)
            | Type::Outcome(t)
            | Type::Snapshot(t)
            | Type::QueryEntry(t) => {
                let mut height = self.visit(t, named, depth + 1)?;
                if !matches!(ty, Type::List(_) | Type::Option(_)) {
                    height.local.reject("non-local wrapper", Span::default())?;
                }
                height.total += 1;
                height
            }
            Type::Null | Type::Never => {
                return Err(error(
                    "TYPE",
                    "inferred null/empty types cannot be declared",
                ));
            }
            _ => Height::default(),
        };
        // Cached DAG nodes still contribute their longest path at every use.
        if named + height.named > crate::limits::schema_named_depth()
            || depth + height.total > crate::limits::schema_depth()
        {
            return Err(error(
                "TYPE_CYCLE",
                "recursive/deep schemas are not supported",
            ));
        }
        self.has_references |= height.local_reference;
        self.has_assets |= height.asset;
        self.has_content |= height.content;
        self.has_editor_value |= height.editor_value;
        Ok(height)
    }
    fn root(&mut self, ty: &Type) -> Result<(), Diagnostic> {
        if *ty == Type::Anchor {
            return Err(error(
                "TYPE",
                "anchor is allowed only in view attributes, component props and scoped-slot parameters",
            ));
        }
        self.visit(ty, 0, 0).map(|_| ())
    }
    fn wire_root(&mut self, ty: &Type, boundary: &str) -> Result<(), Diagnostic> {
        if *ty == Type::Anchor {
            return Err(error("TYPE", format!("{boundary} cannot contain anchor")));
        }
        let height = self.visit(ty, 0, 0)?;
        transfer::reject_paths(
            height.local,
            ty,
            boundary,
            Span::default(),
            |name| self.heights.get(name).map(|h| h.local).unwrap_or_default(),
            |name| self.records.get(name).copied(),
        )?;
        if height.editor_value {
            return Err(error(
                "DOCUMENT_LOCAL_ONLY",
                format!("{boundary} cannot contain actor-local document_value"),
            ));
        }
        if height.asset {
            return Err(error(
                "ASSET_LOCAL_ONLY",
                format!("{boundary} cannot contain bundle-local asset values"),
            ));
        }
        if height.local_reference {
            return Err(error(
                "REFERENCE_LOCAL_ONLY",
                format!("{boundary} cannot contain actor-local element references"),
            ));
        }
        Ok(())
    }
}

pub(super) fn transfer_wire(p: &Program, ty: &Type) -> Result<(), Diagnostic> {
    let mut validator = Validator::new(p)?;
    validator.inspect_local = true;
    validator.wire_root(ty, "portable transfer fields")
}

/// Standalone type admission; whole-program checking uses one shared context.
pub fn validate(p: &Program, ty: &Type, path: &[String]) -> Result<(), Diagnostic> {
    let mut validator = Validator::new(p)?;
    validator.visiting.extend(path.iter().cloned());
    if validator.visit(ty, path.len(), path.len())?.local_reference && !p.native_profile {
        return Err(error(
            "UIX_PROFILE",
            "element references require the web-uix-1 target profile",
        ));
    }
    Ok(())
}

pub(crate) fn validate_program(
    p: &Program,
    policy: &crate::check::Policy,
    authority: &super::authority::Authority<'_>,
    target: &super::target::Target,
) -> Result<(bool, bool, bool, bool, bool), Diagnostic> {
    validate_with_ports(p, &mut |op| {
        let approved = authority
            .operations
            .get(&op.name)
            .ok_or_else(|| error("CAP_AUTHORITY", format!("unapproved operation {}", op.name)))?;
        if approved.kind != op.kind
            || approved.input != op.input
            || approved.output != op.output
            || approved.invalidates != op.invalidates
        {
            return Err(error(
                "CAP_AUTHORITY",
                "operation signature differs from policy",
            ));
        }
        let binding = policy
            .providers
            .get(&policy.operations[&op.name].binding)
            .ok_or_else(|| error("PROVIDER_BINDING", "unknown provider binding"))?;
        Ok((target.input_port)(binding, op.kind))
    })
    .map(|(_, references, assets, formatting, content, editor)| {
        (references, assets, formatting, content, editor)
    })
}
#[cfg(test)]
fn validate_all(p: &Program) -> Result<usize, Diagnostic> {
    validate_with_ports(p, &mut |_| Ok(crate::providers::InputPort::Portable))
        .map(|(work, _, _, _, _, _)| work)
}
pub(crate) fn validate_with_ports(
    p: &Program,
    input_port: &mut impl FnMut(&Operation) -> Result<crate::providers::InputPort, Diagnostic>,
) -> Result<(usize, bool, bool, bool, bool, bool), Diagnostic> {
    validate_graph(p, input_port, None)
}

pub(super) fn validate_graph(
    p: &Program,
    input_port: &mut impl FnMut(&Operation) -> Result<crate::providers::InputPort, Diagnostic>,
    mut design: Option<&mut transfer::Design<'_>>,
) -> Result<(usize, bool, bool, bool, bool, bool), Diagnostic> {
    let mut v = Validator::new(p)?;
    v.inspect_local = design.is_some();
    crate::check::unique(
        p.queries.iter().map(|q| q.name.as_str()),
        "query definition",
    )?;
    for q in &p.queries {
        v.wire_root(&q.input, "query definition inputs/keys")
            .map_err(|error| error.with_fallback_span(q.span))?;
        v.wire_root(&q.output, "query definition results")
            .map_err(|error| error.with_fallback_span(q.span))?;
    }
    for (name, span) in p
        .records
        .iter()
        .map(|r| (&r.name, r.span))
        .chain(p.unions.iter().map(|u| (&u.name, u.span)))
    {
        v.root(&Type::Record(name.clone()))
            .map_err(|error| error.with_fallback_span(span))?;
    }
    for f in &p.functions {
        v.root(&f.result)
            .map_err(|error| error.with_fallback_span(f.span))?;
        for parameter in &f.parameters {
            v.root(&parameter.ty)
                .map_err(|error| error.with_fallback_span(parameter.span))?;
        }
    }
    for op in &p.operations {
        if op.input == Type::Anchor || op.output == Type::Anchor {
            return Err(error("TYPE", "operation contracts cannot contain anchor").at_span(op.span));
        }
        if let Some(trial) = &design {
            let input = v
                .visit(&op.input, 0, 0)
                .map_err(|e| e.with_fallback_span(op.span))?;
            let output = v
                .visit(&op.output, 0, 0)
                .map_err(|e| e.with_fallback_span(op.span))?;
            if input.local.any() || output.local.any() {
                trial.port(p, op)?;
                if !output.local.any() {
                    v.wire_root(&op.output, "transfer results")
                        .map_err(|e| e.with_fallback_span(op.span))?;
                }
                continue;
            }
        }
        let port = input_port(op).map_err(|error| error.with_fallback_span(op.span))?;
        let height = v
            .visit(&op.input, 0, 0)
            .map_err(|error| error.with_fallback_span(op.span))?;
        if height.editor_value && port != crate::providers::InputPort::EditorView {
            return Err(error(
                "DOCUMENT_LOCAL_ONLY",
                "document_value inputs require a registered editor view",
            )
            .at_span(op.span));
        }
        if height.asset && port != crate::providers::InputPort::EditorView {
            return Err(error(
                "ASSET_LOCAL_ONLY",
                "operation inputs cannot contain bundled assets",
            )
            .at_span(op.span));
        }
        if height.local_reference
            && input_port(op).map_err(|error| error.with_fallback_span(op.span))?
                != crate::providers::InputPort::ActorLocal
        {
            return Err(error(
                "REFERENCE_LOCAL_ONLY",
                format!(
                    "operation {} requires a portable input; its provider has no registered actor-local input port",
                    op.name
                ),
            ));
        }
        if port == crate::providers::InputPort::EditorView {
            let output = v.visit(&op.output, 0, 0)?;
            if output.asset || output.local_reference {
                return Err(error(
                    "DOCUMENT_LOCAL_ONLY",
                    "editor events cannot expose assets or element references",
                )
                .at_span(op.span));
            }
        } else {
            v.wire_root(&op.output, "operation results")
                .map_err(|error| error.with_fallback_span(op.span))?;
        }
    }
    for data in &p.data {
        for field in &data.fields {
            if v.visit(&field.ty, 0, 0)?.content {
                return Err(error(
                    "DOCUMENT_OWNER",
                    "shared state cannot retain actor-owned document values",
                )
                .at_span(field.span));
            }
            v.wire_root(&field.ty, "shared state")
                .map_err(|error| error.with_fallback_span(field.span))?;
        }
    }
    for c in &p.components {
        if v.inspect_local {
            for parameter in c
                .props
                .iter()
                .chain(&c.events)
                .chain(c.slots.iter().flat_map(|s| &s.parameters))
                .chain(c.actions.iter().flat_map(|a| &a.parameters))
            {
                v.visit(&parameter.ty, 0, 0)
                    .map_err(|e| e.with_fallback_span(parameter.span))?
                    .local
                    .reject("component boundary", parameter.span)?;
            }
            for state in &c.state {
                v.visit(&state.field.ty, 0, 0)
                    .map_err(|e| e.with_fallback_span(state.field.span))?
                    .local
                    .reject("component state", state.field.span)?;
            }
        }
        for reference in &c.references {
            if let Some(key) = &reference.key {
                if v.inspect_local {
                    v.visit(key, 0, 0)
                        .map_err(|e| e.with_fallback_span(reference.span))?
                        .local
                        .reject("reference key", reference.span)?;
                }
                v.root(key)
                    .map_err(|error| error.with_fallback_span(reference.span))?;
            }
        }
        for slot in &c.slots {
            for parameter in &slot.parameters {
                v.visit(&parameter.ty, 0, 0)
                    .map_err(|error| error.with_fallback_span(parameter.span))?;
            }
        }
        for parameter in &c.props {
            v.visit(&parameter.ty, 0, 0)
                .map_err(|error| error.with_fallback_span(parameter.span))?;
        }
        for parameter in &c.events {
            v.root(&parameter.ty)
                .map_err(|error| error.with_fallback_span(parameter.span))?;
        }
        for s in &c.state {
            if !matches!(s.field.ty, Type::Form(_))
                && crate::forms::language::contains_form(&s.field.ty)
            {
                return Err(error(
                    "FORM_STATE",
                    "form owners cannot be initialized inside a collection",
                ));
            }
            v.root(&s.field.ty)
                .map_err(|error| error.with_fallback_span(s.field.span))?;
        }
        for a in &c.actions {
            for parameter in &a.parameters {
                v.root(&parameter.ty)
                    .map_err(|error| error.with_fallback_span(parameter.span))?;
            }
        }
    }
    for a in &p.actors {
        for reference in &a.references {
            if let Some(key) = &reference.key {
                if v.inspect_local {
                    v.visit(key, 0, 0)
                        .map_err(|e| e.with_fallback_span(reference.span))?
                        .local
                        .reject("reference key", reference.span)?;
                }
                v.root(key)
                    .map_err(|error| error.with_fallback_span(reference.span))?;
            }
        }
        for s in &a.state {
            if !matches!(s.field.ty, Type::Form(_))
                && crate::forms::language::contains_form(&s.field.ty)
            {
                return Err(error(
                    "FORM_STATE",
                    "form owners cannot be initialized inside a collection",
                ));
            }
            v.root(&s.field.ty)
                .map_err(|error| error.with_fallback_span(s.field.span))?;
        }
        for d in &a.derived {
            v.root(&d.ty)
                .map_err(|error| error.with_fallback_span(d.span))?;
        }
        for r in &a.resources {
            v.wire_root(&r.ty, "resource results")
                .map_err(|error| error.with_fallback_span(r.span))?;
        }
        for action in &a.actions {
            for parameter in &action.parameters {
                if let Some(trial) = &design
                    && trial.picker_handler(a, action, parameter)
                {
                    continue;
                }
                v.root(&parameter.ty)
                    .map_err(|error| error.with_fallback_span(parameter.span))?;
            }
        }
        for i in &a.interactions {
            v.wire_root(&i.source, "interaction source tokens")
                .map_err(|error| error.with_fallback_span(i.span))?;
            v.wire_root(&i.target, "interaction target tokens")
                .map_err(|error| error.with_fallback_span(i.span))?;
        }
    }
    if let Some(trial) = design.as_mut() {
        trial.records = v
            .heights
            .into_iter()
            .filter(|(_, h)| h.local.any())
            .map(|(name, h)| (name, h.local))
            .collect();
    }
    if v.has_references && !p.native_profile {
        return Err(error(
            "UIX_PROFILE",
            "element references require the web-uix-1 target profile",
        ));
    }
    Ok((
        v.work,
        v.has_references,
        v.has_assets,
        v.has_formatting,
        v.has_content,
        v.has_editor_value,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn graph(levels: usize) -> Program {
        let mut source = String::from("app \"DAG\" { layout workspace; record R0 { value: text; }");
        for level in 1..=levels {
            source.push_str(&format!("record R{level} {{"));
            for field in 0..5 {
                source.push_str(&format!("f{field}:R{};", level - 1));
            }
            source.push('}');
        }
        source.push_str("actor main { view { <p>OK</p> } } }");
        crate::parser::parse(&source).unwrap()
    }
    #[test]
    fn shared_schema_edges_are_visited_once_and_cached_heights_still_reject_deep_paths() {
        let small = validate_all(&graph(6)).unwrap();
        let large = validate_all(&graph(15)).unwrap();
        assert!(large < 250 && large < small * 3, "{small}, {large}");
        assert_eq!(validate_all(&graph(16)).unwrap_err().code, "TYPE_CYCLE");
        let mut cycle = graph(2);
        cycle.records[0].fields[0].ty = Type::Record("R2".into());
        assert_eq!(validate_all(&cycle).unwrap_err().code, "TYPE_CYCLE");
    }
    #[test]
    fn aggregate_schema_budget_includes_declarations_and_reference_uses() {
        let mut p = graph(0);
        let field = p.records[0].fields[0].clone();
        p.records[0].fields = (0..crate::limits::schema_work())
            .map(|i| {
                let mut f = field.clone();
                f.name = format!("f{i}");
                f
            })
            .collect();
        assert_eq!(validate_all(&p).unwrap_err().code, "TYPE_SIZE");
    }

    #[test]
    fn local_reference_classification_reuses_the_bounded_schema_graph() {
        let mut p = graph(15);
        p.records[0].fields[0].ty = Type::Option(Box::new(Type::ElementRef(
            crate::values::references::Kind::Element,
        )));
        let mut validator = Validator::new(&p).unwrap();
        let root = Type::Record("R15".into());
        let summary = validator.visit(&root, 0, 0).unwrap();
        assert!(summary.local_reference);
        assert!(
            validator.work < 300,
            "classification must not unfold repeated references"
        );
        let work = validator.work;
        assert_eq!(
            validator
                .wire_root(&root, "test wire boundary")
                .unwrap_err()
                .code,
            "REFERENCE_LOCAL_ONLY"
        );
        assert_eq!(
            validator.work,
            work + 1,
            "wire boundary uses the cached summary"
        );
        assert_eq!(validate(&p, &root, &[]).unwrap_err().code, "UIX_PROFILE");
        p.native_profile = true;
        validate(&p, &root, &[]).unwrap();
    }
}
