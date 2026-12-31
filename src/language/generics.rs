//! Explicit, bounded specialization before behavior/component lowering.
use super::{
    ast::*,
    source_visit::{self, Visitor},
};
use crate::Diagnostic;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

// A single declaration cannot fan out without bound. Aggregate work and bytes
// also bound programs containing many independently small declarations.

#[derive(Clone, Debug, Default, Serialize)]
pub struct Statistics {
    pub phase: &'static str,
    pub instances: usize,
    pub cache_hits: usize,
    pub bytes: usize,
    pub work: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Type,
    Function,
    Component,
    Behavior,
}
#[derive(Clone, Serialize)]
enum Definition {
    Record(Box<Record>),
    Union(Box<Union>),
    Function(Box<Function>),
    Component(Box<Component>),
    Behavior(Box<Behavior>),
}
macro_rules! member {
    ($self:expr, $v:ident, $body:expr) => {
        match $self {
            Definition::Record($v) => $body,
            Definition::Union($v) => $body,
            Definition::Function($v) => $body,
            Definition::Component($v) => $body,
            Definition::Behavior($v) => $body,
        }
    };
}
impl Definition {
    fn name(&self) -> &str {
        member!(self, d, &d.name)
    }
    fn parameters(&self) -> &[TypeParameter] {
        member!(self, d, &d.type_parameters)
    }
    fn span(&self) -> Span {
        member!(self, d, d.span)
    }
    fn kind(&self) -> Kind {
        match self {
            Self::Record(_) | Self::Union(_) => Kind::Type,
            Self::Function(_) => Kind::Function,
            Self::Component(_) => Kind::Component,
            Self::Behavior(_) => Kind::Behavior,
        }
    }
    fn rename(&mut self, name: String) {
        member!(self, d, {
            d.name = name;
            d.type_parameters.clear();
        })
    }
    fn walk(&mut self, v: &mut impl Visitor) {
        match self {
            Self::Record(d) => {
                for p in &mut d.fields {
                    v.ty(&mut p.ty);
                }
            }
            Self::Union(d) => {
                for (_, t) in &mut d.variants {
                    if let Some(t) = t {
                        v.ty(t);
                    }
                }
            }
            Self::Function(d) => {
                for p in &mut d.parameters {
                    v.ty(&mut p.ty);
                }
                v.ty(&mut d.result);
                source_visit::expression(&mut d.body, v);
            }
            Self::Component(d) => source_visit::component_spans(d, v),
            Self::Behavior(d) => {
                for p in &mut d.parameters {
                    v.ty(&mut p.ty);
                }
                for op in &mut d.requires {
                    v.ty(&mut op.input);
                    v.ty(&mut op.output);
                }
                source_visit::actor_spans(&mut d.body, v);
            }
        }
    }
    fn push(self, p: &mut Program) {
        match self {
            Self::Record(d) => p.records.push(*d),
            Self::Union(d) => p.unions.push(*d),
            Self::Function(d) => p.functions.push(*d),
            Self::Component(d) => p.components.push(*d),
            Self::Behavior(d) => p.behaviors.push(*d),
        }
    }
}
fn error(message: impl Into<String>) -> Diagnostic {
    Diagnostic::new("GENERIC", message, 0, 0)
}
pub(crate) fn present(p: &Program) -> bool {
    p.records.iter().any(|d| !d.type_parameters.is_empty())
        || p.unions.iter().any(|d| !d.type_parameters.is_empty())
        || p.functions.iter().any(|d| !d.type_parameters.is_empty())
        || p.components.iter().any(|d| !d.type_parameters.is_empty())
        || p.behaviors.iter().any(|d| !d.type_parameters.is_empty())
}
struct Engine<'a> {
    source: &'a Program,
    definitions: BTreeMap<(Kind, String), Definition>,
    done: BTreeMap<String, Definition>,
    active: BTreeSet<(Kind, String)>,
    admitting: BTreeSet<String>,
    reserved: BTreeSet<String>,
    bytes: usize,
    work: usize,
    admission: BTreeMap<(String, Constraint), bool>,
    sizes: BTreeMap<(Kind, String), usize>,
    applications: BTreeMap<String, String>,
    counts: BTreeMap<(Kind, String), usize>,
    definition_bytes: BTreeMap<(Kind, String), usize>,
    phase: &'static str,
    cache_hits: usize,
    site: Span,
    application_site: Option<Span>,
    aliases: BTreeMap<String, String>,
}
impl<'a> Engine<'a> {
    fn new(source: &'a Program) -> Result<Self, Diagnostic> {
        let mut definitions = BTreeMap::new();
        for d in source
            .records
            .iter()
            .cloned()
            .map(|d| Definition::Record(Box::new(d)))
            .chain(
                source
                    .unions
                    .iter()
                    .cloned()
                    .map(|d| Definition::Union(Box::new(d))),
            )
            .chain(
                source
                    .functions
                    .iter()
                    .cloned()
                    .map(|d| Definition::Function(Box::new(d))),
            )
            .chain(
                source
                    .components
                    .iter()
                    .cloned()
                    .map(|d| Definition::Component(Box::new(d))),
            )
            .chain(
                source
                    .behaviors
                    .iter()
                    .cloned()
                    .map(|d| Definition::Behavior(Box::new(d))),
            )
        {
            let key = (d.kind(), d.name().to_owned());
            if !d.parameters().is_empty()
                && (super::modules::reserved_name(d.name())
                    || super::builtins::reserved(d.name())
                    || d.kind() == Kind::Component
                        && !d.name().starts_with(|c: char| c.is_ascii_uppercase()))
            {
                return Err(error("reserved or invalid generic declaration name").at_span(d.span()));
            }
            let mut names = BTreeSet::new();
            for parameter in d.parameters() {
                if !names.insert(&parameter.name)
                    || parameter.name == d.name()
                    || source.scalars.contains_key(&parameter.name)
                    || source.records.iter().any(|r| r.name == parameter.name)
                    || source.unions.iter().any(|r| r.name == parameter.name)
                    || super::modules::reserved_name(&parameter.name)
                {
                    return Err(
                        error("type parameters must be distinct and cannot shadow types")
                            .at_span(parameter.span),
                    );
                }
            }
            if d.parameters().len() > crate::limits::generic_parameters() {
                return Err(error("at most eight type parameters are permitted").at_span(d.span()));
            }
            if definitions.insert(key, d).is_some() {
                return Err(error("duplicate generic declaration identity"));
            }
        }
        Ok(Self {
            source,
            definitions,
            done: BTreeMap::new(),
            active: BTreeSet::new(),
            admitting: BTreeSet::new(),
            reserved: BTreeSet::new(),
            bytes: 0,
            work: 0,
            admission: BTreeMap::new(),
            sizes: BTreeMap::new(),
            applications: BTreeMap::new(),
            counts: BTreeMap::new(),
            definition_bytes: BTreeMap::new(),
            phase: "concrete specialization",
            cache_hits: 0,
            site: source.span,
            application_site: None,
            aliases: source.schema_names.clone(),
        })
    }
    fn charge(&mut self) -> Result<(), Diagnostic> {
        self.work += 1;
        let limit = if self.phase == "concrete specialization" {
            crate::limits::generic_concrete_work()
        } else {
            crate::limits::generic_abstract_work()
        };
        if self.work > limit {
            return Err(
                error(format!("{} traversal exceeds {limit} entries", self.phase))
                    .at_span(self.application_site.unwrap_or(self.site))
                    .related_span("expansion reached here", self.site),
            );
        }
        Ok(())
    }
    fn reserve_bytes(&mut self, size: usize) -> Result<(), Diagnostic> {
        let limit = self.byte_limit();
        if size > limit.saturating_sub(self.bytes) {
            return Err(error(format!(
                "{} exceeds aggregate {} MiB",
                self.phase,
                limit / (1024 * 1024)
            ))
            .at_span(self.application_site.unwrap_or(self.site))
            .related_span("expansion reached here", self.site));
        }
        self.bytes += size;
        Ok(())
    }
    fn byte_limit(&self) -> usize {
        if self.phase == "concrete specialization" {
            crate::limits::generic_concrete_bytes()
        } else {
            crate::limits::generic_abstract_bytes()
        }
    }
    fn admits(
        &mut self,
        ty: &Type,
        constraint: Constraint,
        depth: usize,
    ) -> Result<bool, Diagnostic> {
        self.charge()?;
        if depth > crate::limits::generic_depth() {
            return Err(error("generic type applications exceed depth 16"));
        }
        if let Type::Abstract(_, actual) = ty {
            return Ok(*actual == constraint
                || constraint == Constraint::Value
                || constraint == Constraint::Wire
                    && matches!(actual, Constraint::Key | Constraint::Ordered)
                || constraint == Constraint::Ordered && *actual == Constraint::Key);
        }
        Ok(match constraint {
            Constraint::Key => {
                matches!(ty, Type::Text | Type::Number)
                    || crate::values::scalar(self.source, ty).is_some()
            }
            Constraint::Ordered => {
                matches!(ty, Type::Text | Type::Number | Type::Bool)
                    || crate::values::scalar(self.source, ty).is_some()
            }
            Constraint::Value | Constraint::Wire => match ty {
                Type::Text | Type::Number | Type::Bool => true,
                Type::Local(_) | Type::Anchor => false,
                Type::Asset(_) | Type::ElementRef(_) => constraint == Constraint::Value,
                Type::Patch(t) => self.admits(t, Constraint::Wire, depth + 1)?,
                Type::Submission(t) | Type::Issue(t) | Type::Flags(t) => {
                    constraint == Constraint::Value
                        && self.admits(t, Constraint::Wire, depth + 1)?
                }
                Type::List(t)
                | Type::Option(t)
                | Type::Outcome(t)
                | Type::Snapshot(t)
                | Type::QueryEntry(t) => self.admits(t, constraint, depth + 1)?,
                Type::Record(n) => {
                    let key = (n.clone(), constraint);
                    if let Some(valid) = self.admission.get(&key) {
                        return Ok(*valid);
                    }
                    if crate::values::scalar(self.source, ty).is_some() {
                        true
                    } else {
                        let d = self
                            .done
                            .get(n)
                            .or_else(|| self.definitions.get(&(Kind::Type, n.clone())))
                            .cloned()
                            .or_else(|| {
                                super::builtins::record_for(self.source, n)
                                    .map(|d| Definition::Record(Box::new(d)))
                            });
                        let valid = match d {
                            Some(Definition::Record(r)) if r.type_parameters.is_empty() => {
                                let mut valid = true;
                                for mut p in r.fields {
                                    let mut mapper = Mapper {
                                        engine: self,
                                        substitutions: BTreeMap::new(),
                                        result: Ok(()),
                                    };
                                    mapper.map_type(&mut p.ty, 0)?;
                                    valid &= self.admits(&p.ty, constraint, depth + 1)?;
                                }
                                valid
                            }
                            Some(Definition::Union(u)) if u.type_parameters.is_empty() => {
                                let mut valid = true;
                                for (_, t) in u.variants {
                                    if let Some(mut t) = t {
                                        let mut mapper = Mapper {
                                            engine: self,
                                            substitutions: BTreeMap::new(),
                                            result: Ok(()),
                                        };
                                        mapper.map_type(&mut t, 0)?;
                                        valid &= self.admits(&t, constraint, depth + 1)?;
                                    }
                                }
                                valid
                            }
                            _ => false,
                        };
                        self.admission.insert(key, valid);
                        valid
                    }
                }
                _ => false,
            },
        })
    }
    fn instantiate(
        &mut self,
        kind: Kind,
        name: &str,
        arguments: &[Type],
    ) -> Result<String, Diagnostic> {
        self.charge()?;
        let key = (kind, name.to_owned());
        let Some(d) = self.definitions.get(&key) else {
            return if arguments.is_empty() {
                Ok(name.into())
            } else {
                Err(error(format!("unknown generic declaration {name}")))
            };
        };
        if d.parameters().is_empty() && arguments.is_empty() {
            return Ok(name.into());
        }
        if d.parameters().len() != arguments.len() {
            return Err(error(format!(
                "{name} requires {} explicit type arguments",
                d.parameters().len()
            ))
            .at_span(d.span()));
        }
        let canonical = format!("{kind:?}:{name}:{arguments:?}");
        let id = self
            .applications
            .entry(canonical.clone())
            .or_insert_with(|| format!("G${:x}", Sha256::digest(canonical.as_bytes())))
            .clone();
        if self.active.contains(&key) {
            return Err(error("recursive generic instantiation is not supported").at_span(d.span()));
        }
        if self.done.contains_key(&id) {
            self.cache_hits += 1;
            return Ok(id);
        }
        if self.admitting.contains(&id) {
            return Err(error("recursive generic constraint admission").at_span(d.span()));
        }
        if self.active.len() + self.admitting.len() >= crate::limits::generic_depth() {
            return Err(error("generic application nesting exceeds 16").at_span(d.span()));
        }
        if self.application_site.is_none() {
            self.application_site = Some(self.site);
        }
        // Reserve the body before cloning it. Substitution additionally reserves
        // each argument copy before materializing it; fan-out cannot allocate its
        // descendants before exhausting this aggregate allowance.
        let size = *self.sizes.entry(key.clone()).or_insert_with(|| {
            struct Counter(usize);
            impl std::io::Write for Counter {
                fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                    self.0 = self.0.saturating_add(bytes.len());
                    Ok(bytes.len())
                }
                fn flush(&mut self) -> std::io::Result<()> {
                    Ok(())
                }
            }
            let mut counter = Counter(0);
            serde_json::to_writer(&mut counter, d).expect("source definition serializes");
            counter.0
        });
        if self.counts.get(&key).copied().unwrap_or_default() >= crate::limits::generic_instances()
            || size
                > crate::limits::generic_definition_bytes()
                    .saturating_sub(self.definition_bytes.get(&key).copied().unwrap_or_default())
            || size > self.byte_limit().saturating_sub(self.bytes)
        {
            return Err(error(format!(
                "{} of {name} exceeds 256 instances / 8 MiB of base bodies per declaration or aggregate {} MiB ({} instances, {} bytes)", self.phase, self.byte_limit() / (1024 * 1024), self.reserved.len(), self.bytes
            )).at_span(self.application_site.unwrap_or(self.site)).related_span("generic declared here", d.span()));
        }
        self.bytes += size;
        *self.counts.entry(key.clone()).or_default() += 1;
        *self.definition_bytes.entry(key.clone()).or_default() += size;
        self.reserved.insert(id.clone());
        self.admitting.insert(id.clone());
        let mut definition = d.clone();
        let parameters = definition.parameters().to_vec();
        let span = definition.span();
        for (parameter, argument) in parameters.iter().zip(arguments) {
            if !self.admits(argument, parameter.constraint, 0)? {
                return Err(error(format!(
                    "type argument for {} does not satisfy {:?}",
                    parameter.name, parameter.constraint
                ))
                .at_span(span));
            }
        }
        self.admitting.remove(&id);
        self.active.insert(key.clone());
        let substitutions = parameters
            .iter()
            .zip(arguments)
            .map(|(p, t)| (p.name.clone(), t.clone()))
            .collect();
        let mut mapper = Mapper {
            engine: self,
            substitutions,
            result: Ok(()),
        };
        definition.walk(&mut mapper);
        mapper.result.map_err(|e| e.with_fallback_span(span))?;
        self.reserve_bytes(id.len() + 8)?;
        definition.rename(id.clone());
        self.active.remove(&key);
        self.done.insert(id.clone(), definition);
        if kind == Kind::Type && self.phase == "concrete specialization" {
            let arguments = arguments
                .iter()
                .map(|t| super::schema_policy::type_name(t, &self.aliases))
                .collect::<Vec<_>>()
                .join(",");
            // Policy names retain the defining module path. Entry import aliases
            // can be retargeted by source and must not silently move approval.
            let name = name.strip_prefix("M$").unwrap_or(name);
            let alias = format!("{name}<{arguments}>");
            self.reserve_bytes(alias.len() + id.len())?;
            self.aliases.insert(alias, id.clone());
        }
        if self.active.is_empty() && self.admitting.is_empty() {
            self.application_site = None;
        }
        Ok(id)
    }
    fn expand(mut self, abstract_bodies: bool) -> Result<Program, Diagnostic> {
        let mut p = self.source.clone();
        p.records.retain(|d| d.type_parameters.is_empty());
        p.unions.retain(|d| d.type_parameters.is_empty());
        p.functions.retain(|d| d.type_parameters.is_empty());
        p.components.retain(|d| d.type_parameters.is_empty());
        p.behaviors.retain(|d| d.type_parameters.is_empty());
        if abstract_bodies {
            self.phase = "abstract body checking";
            p.abstract_generics = true;
            p.actors.clear();
            p.operations.clear();
            p.data.clear();
            p.capabilities.clear();
            let seeds: Vec<_> = self
                .definitions
                .values()
                .filter(|d| !d.parameters().is_empty())
                .map(|d| {
                    (
                        d.kind(),
                        d.name().to_owned(),
                        d.parameters()
                            .iter()
                            .enumerate()
                            .map(|(index, p)| {
                                Type::Abstract(
                                    format!("$parameter{index}").into_boxed_str(),
                                    p.constraint,
                                )
                            })
                            .collect::<Vec<_>>(),
                    )
                })
                .collect();
            for (kind, name, types) in seeds {
                self.site = self.definitions[&(kind, name.clone())].span();
                self.instantiate(kind, &name, &types)?;
            }
        }
        let mut mapper = Mapper {
            engine: &mut self,
            substitutions: BTreeMap::new(),
            result: Ok(()),
        };
        source_visit::program(&mut p, &mut mapper);
        mapper.result?;
        p.generic_statistics = vec![Statistics {
            phase: self.phase,
            instances: self.done.len(),
            cache_hits: self.cache_hits,
            bytes: self.bytes,
            work: self.work,
        }];
        p.schema_names = self.aliases;
        for d in self.done.into_values() {
            d.push(&mut p);
        }
        Ok(p)
    }
}
struct Mapper<'a, 'b> {
    engine: &'a mut Engine<'b>,
    substitutions: BTreeMap<String, Type>,
    result: Result<(), Diagnostic>,
}
impl Mapper<'_, '_> {
    fn map_type(&mut self, ty: &mut Type, depth: usize) -> Result<(), Diagnostic> {
        self.engine.charge()?;
        if depth > crate::limits::generic_depth() {
            return Err(error("type application nesting exceeds 16"));
        }
        match ty {
            Type::Record(n) if self.substitutions.contains_key(n) => {
                let argument = &self.substitutions[n];
                // Debug also represents internal opaque types; this conservative
                // factor bounds the JSON representation used by concrete types.
                let size = 2 * format!("{argument:?}").len() + 32;
                self.engine.reserve_bytes(size)?;
                *ty = argument.clone();
            }
            Type::Record(n) => {
                *n = self.engine.instantiate(Kind::Type, n, &[])?;
            }
            Type::Application(application) => {
                for t in &mut application.arguments {
                    self.map_type(t, depth + 1)?;
                }
                let name = self.engine.instantiate(
                    Kind::Type,
                    &application.name,
                    &application.arguments,
                )?;
                self.engine.reserve_bytes(name.len() + 8)?;
                *ty = Type::Record(name);
            }
            Type::List(t)
            | Type::Option(t)
            | Type::Patch(t)
            | Type::Outcome(t)
            | Type::Form(t)
            | Type::Submission(t)
            | Type::Issue(t)
            | Type::Flags(t)
            | Type::Snapshot(t)
            | Type::QueryEntry(t) => self.map_type(t, depth + 1)?,
            _ => (),
        }
        Ok(())
    }
    fn use_(
        &mut self,
        kind: Kind,
        name: &mut String,
        arguments: &mut Vec<Type>,
    ) -> Result<(), Diagnostic> {
        for t in arguments.iter_mut() {
            self.map_type(t, 0)?;
        }
        // Typed builtins retain their explicit result type for ordinary resolution.
        if kind == Kind::Function
            && matches!(name.as_str(), "join" | "decode_json")
            && !self.engine.definitions.contains_key(&(kind, name.clone()))
        {
            return Ok(());
        }
        let specialized = self.engine.instantiate(kind, name, arguments)?;
        if specialized != *name {
            self.engine.reserve_bytes(specialized.len() + 8)?;
        }
        *name = specialized;
        arguments.clear();
        Ok(())
    }
}
impl Visitor for Mapper<'_, '_> {
    fn span(&mut self, span: &mut Span) {
        self.engine.site = *span;
    }
    fn ty(&mut self, ty: &mut Type) {
        if self.result.is_ok() {
            self.result = self.map_type(ty, 0);
        }
    }
    fn behavior_use(&mut self, u: &mut BehaviorUse) {
        if self.result.is_ok() {
            self.engine.site = u.span;
            self.result = self
                .use_(Kind::Behavior, &mut u.definition, &mut u.type_arguments)
                .map_err(|e| e.with_fallback_span(u.span));
        }
    }
    fn expression(&mut self, e: &mut Expr) {
        if self.result.is_err() {
            return;
        }
        self.engine.site = e.span;
        let named = match &mut e.kind {
            ExprKind::Transform { name, .. } if name == "group_by" => {
                for ty in &mut e.type_arguments {
                    if let Err(err) = self.map_type(ty, 0) {
                        self.result = Err(err);
                        break;
                    }
                }
                return;
            }
            ExprKind::Record(n, _) if n == "$with" => return,
            ExprKind::Call(n, _) => Some((Kind::Function, n)),
            ExprKind::Record(n, _)
            | ExprKind::Patch(n, _)
            | ExprKind::Variant { union: n, .. }
            | ExprKind::AssociatedCall { target: n, .. } => Some((Kind::Type, n)),
            _ => None,
        };
        if let Some((kind, name)) = named {
            self.result = self
                .use_(kind, name, &mut e.type_arguments)
                .map_err(|d| d.with_fallback_span(e.span));
        } else if !e.type_arguments.is_empty() {
            self.result =
                Err(error("type arguments require a named call or constructor").at_span(e.span));
        }
    }
    fn node(&mut self, n: &mut Node) {
        if self.result.is_err() {
            return;
        }
        if let Node::Element {
            tag,
            attributes,
            span,
            ..
        } = n
        {
            self.engine.site = *span;
            let mut arguments = Vec::new();
            let mut found = false;
            for attr in attributes.iter() {
                if let Attribute::Types { arguments: a, .. } = attr {
                    if found {
                        self.result = Err(error("duplicate types attribute").at_span(*span));
                        return;
                    }
                    found = true;
                    arguments = a.clone();
                }
            }
            if tag.starts_with(|c: char| c.is_ascii_uppercase()) {
                self.result = self
                    .use_(Kind::Component, tag, &mut arguments)
                    .map_err(|e| e.with_fallback_span(*span));
            } else if found {
                self.result =
                    Err(error("types belongs only to a generic component use").at_span(*span));
            }
            attributes.retain(|a| !matches!(a, Attribute::Types { .. }));
        }
    }
}

pub(crate) fn expand(p: &Program) -> Result<(Program, Program), Diagnostic> {
    Ok((
        Engine::new(p)?.expand(false)?,
        Engine::new(p)?.expand(true)?,
    ))
}

/// These checks discard every abstract IR value. Only concrete specializations
/// enter the ordinary authority checks and checked-AST boundary.
pub(crate) fn check_bodies(
    p: &Program,
    target: &'static super::target::Target,
) -> Result<Vec<Diagnostic>, Diagnostic> {
    if p.local_type_span.is_some() {
        let mut specialized = p.clone();
        super::transfer::classify(&mut specialized, Default::default())?;
        return check_declarations(&specialized, target);
    }
    super::schemas::validate_with_ports(p, &mut |_| Ok(crate::providers::InputPort::Portable))?;
    check_declarations(p, target)
}

/// Check pure functions, component templates and behaviors after schema admission.
/// These checks never construct an executable program.
pub(super) fn check_declarations(
    p: &Program,
    target: &'static super::target::Target,
) -> Result<Vec<Diagnostic>, Diagnostic> {
    let mut warnings = vec![];
    let mut policy = crate::check::Policy {
        formatting: None,
        document: None,
        scalars: BTreeMap::new(),
        unions: BTreeMap::new(),
        schema_version: 3,
        data: BTreeMap::new(),
        capabilities: BTreeMap::new(),
        actors: BTreeMap::new(),
        operations: BTreeMap::new(),
        records: BTreeMap::new(),
        providers: BTreeMap::new(),
    };
    super::components::validate(p)?;
    super::references::declarations(p)?;
    let authority = super::authority::Authority::from(&policy);
    let mut resolution_work = super::resolver::WorkBudget::default();
    let compile_plan = super::check::plan_compile_shared_functions(p)?;
    let mut compile_shared = BTreeMap::new();
    let mut checked_fns = BTreeSet::new();
    for &(idx, call_depth) in &compile_plan.order {
        if crate::check::unique(
            p.functions[idx].parameters.iter().map(|p| p.name.as_str()),
            "parameter",
        )
        .is_ok()
            && let Some((shared, (budget_res, fn_budget, fn_warnings, _))) =
                super::check::precheck_shared_function(
                    p,
                    idx,
                    call_depth,
                    None,
                    &authority,
                    target,
                    &compile_shared,
                    Some(&compile_shared),
                    Some(&compile_plan.fn_info),
                )
        {
            let span = p.functions[idx].span;
            budget_res.map_err(|error| error.with_fallback_span(span))?;
            resolution_work
                .merge_budget(&fn_budget)
                .map_err(|error| error.with_fallback_span(span))?;
            warnings.extend(fn_warnings);
            checked_fns.insert(idx);
            compile_shared.insert(p.functions[idx].name.clone(), std::sync::Arc::new(shared));
        }
    }
    for (idx, f) in p.functions.iter().enumerate() {
        crate::check::unique(f.parameters.iter().map(|p| p.name.as_str()), "parameter")?;
        if checked_fns.contains(&idx) {
            continue;
        }
        let mut resolver = crate::ir::Resolver::in_environment(
            p,
            super::environment::Environment::function(f),
            &authority,
            target,
        )?
        .with_shared_functions(&compile_shared)
        .with_compile_shared_functions(&compile_shared)
        .with_function_info(&compile_plan.fn_info);
        for parameter in &f.parameters {
            resolver.locals.insert(
                parameter.name.clone(),
                crate::actions::local(
                    &parameter.name,
                    parameter.ty.clone(),
                    format!("parameter:{}", parameter.name),
                    parameter.span,
                ),
            );
        }
        resolver.function_stack.push(f.name.clone());
        let body = resolver.expression_expected(&f.body, &f.result)?;
        if !crate::types::assignable(&body.ty, &f.result) {
            return Err(
                error("generic function result does not match its declaration").at_span(f.span),
            );
        }
        resolution_work
            .retain(&resolver)
            .map_err(|error| error.with_fallback_span(f.span))?;
        warnings.extend(resolver.warnings);
    }
    super::components::check_templates_with_warnings(
        p,
        &authority,
        target,
        Some(&compile_shared),
        Some(&compile_shared),
        None,
        Some(&compile_plan.fn_info),
        &mut resolution_work,
        &mut warnings,
        &mut false,
    )?;
    for b in &p.behaviors {
        if !b.body.behavior_uses.is_empty()
            || !b.body.reads.is_empty()
            || !b.body.uses.is_empty()
            || !b.body.view.is_empty()
            || !b.body.surfaces.is_empty()
            || b.body.headless
            || !b.body.interactions.is_empty()
            || !b.body.references.is_empty()
        {
            return Err(error(
                "generic behaviors cannot declare authority, nested behaviors or views",
            )
            .at_span(b.span));
        }
        let mut probe = p.clone();
        crate::check::unique(
            b.parameters
                .iter()
                .map(|p| p.name.as_str())
                .chain(b.body.state.iter().map(|s| s.field.name.as_str()))
                .chain(b.body.derived.iter().map(|d| d.name.as_str()))
                .chain(b.body.resources.iter().map(|r| r.name.as_str()))
                .chain(b.body.actions.iter().map(|a| a.name.as_str())),
            "behavior member",
        )?;
        crate::check::unique(b.requires.iter().map(|o| o.name.as_str()), "operation hole")?;
        crate::check::unique(b.outputs.iter().map(String::as_str), "behavior output")?;
        crate::check::unique(b.actions.iter().map(String::as_str), "exposed action")?;
        if b.outputs
            .iter()
            .any(|n| !b.body.derived.iter().any(|d| &d.name == n))
            || b.actions
                .iter()
                .any(|n| !b.body.actions.iter().any(|a| &a.name == n))
        {
            return Err(
                error("behavior outputs/actions must name declared members").at_span(b.span)
            );
        }
        // Reuse actual behavior hygiene: action parameters can shadow captures,
        // which lowering qualifies into distinct actor member names.
        let parameter_name = |name: &str| format!("$generic$input${name}");
        probe.behaviors = vec![b.clone()];
        probe.actors = vec![Actor {
            name: "$generic$probe".into(),
            uses: b.requires.iter().map(|o| o.name.clone()).collect(),
            behavior_uses: vec![BehaviorUse {
                type_arguments: Vec::new(),
                origins: Vec::new(),
                view_owned: false,
                name: "probe".into(),
                definition: b.name.clone(),
                arguments: b
                    .parameters
                    .iter()
                    .map(|p| Expr {
                        type_arguments: Vec::new(),
                        origins: Vec::new(),
                        kind: ExprKind::Name(parameter_name(&p.name)),
                        span: p.span,
                    })
                    .collect(),
                bindings: b
                    .requires
                    .iter()
                    .map(|o| (o.name.clone(), o.name.clone()))
                    .collect(),
                outputs: Vec::new(),
                actions: Vec::new(),
                span: b.span,
            }],
            ..Actor::default()
        }];
        // This signature admits all unused parameter types in the shared schema
        // pass; its dummy expression is never evaluated or emitted.
        probe.functions.push(Function {
            type_parameters: Vec::new(),
            name: format!("{}$parameters", b.name),
            span: b.span,
            parameters: b.parameters.clone(),
            result: Type::Bool,
            body: Expr {
                type_arguments: Vec::new(),
                origins: Vec::new(),
                kind: ExprKind::Literal(Value::Bool(true)),
                span: b.span,
            },
        });
        probe.operations = b.requires.clone();
        for op in &b.requires {
            policy.operations.insert(
                op.name.clone(),
                crate::check::OperationPolicy {
                    kind: op.kind,
                    input: op.input.clone(),
                    output: op.output.clone(),
                    binding: String::new(),
                    invalidates: op.invalidates.clone(),
                },
            );
        }
        let probe = super::behaviors::lower(probe)?;
        super::schemas::validate_with_ports(&probe, &mut |_| {
            Ok(crate::providers::InputPort::Portable)
        })?;
        let actor = &probe.actors[0];
        for s in &actor.state {
            if !crate::types::value_matches(&probe, &s.field.initial, &s.field.ty, 0) {
                return Err(
                    error("generic state initializer does not fit every admitted type")
                        .at_span(s.field.span),
                );
            }
        }
        let authority = super::authority::Authority::from(&policy);
        let mut resolver = crate::ir::Resolver::in_environment(
            &probe,
            super::environment::Environment::actor(actor),
            &authority,
            target,
        )?
        .with_shared_functions(&compile_shared)
        .with_compile_shared_functions(&compile_shared)
        .with_function_info(&compile_plan.fn_info);
        for parameter in &b.parameters {
            resolver.locals.insert(
                parameter_name(&parameter.name),
                crate::actions::local(
                    &parameter_name(&parameter.name),
                    parameter.ty.clone(),
                    format!("parameter:{}", parameter.name),
                    parameter.span,
                ),
            );
        }
        resolver.definitions()?;
        crate::actions::resources(&mut resolver)?;
        for action in &actor.actions {
            crate::actions::compile(&mut resolver, action)?;
        }
        resolution_work
            .retain(&resolver)
            .map_err(|error| error.with_fallback_span(b.span))?;
        warnings.extend(resolver.warnings);
        policy.operations.clear();
    }
    Ok(warnings)
}
