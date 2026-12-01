//! Deterministic nominal schema names for operator review. Inspection never
//! generates authority: exact schemas and every grant remain operator inputs.
use super::{ast::*, authority::Authority, generics};
use crate::Diagnostic;
use serde::Serialize;
use std::collections::BTreeMap;

fn preferred(identity: &str, names: &BTreeMap<String, String>) -> String {
    names
        .iter()
        .filter(|(_, id)| id.as_str() == identity)
        .map(|(name, _)| name)
        .min_by_key(|name| (name.contains("::"), name.len(), *name))
        .cloned()
        .unwrap_or_else(|| identity.strip_prefix("M$").unwrap_or(identity).into())
}

pub(crate) fn type_name(ty: &Type, names: &BTreeMap<String, String>) -> String {
    let wrapper = |name: &str, inner: &Type| format!("{name}<{}>", type_name(inner, names));
    match ty {
        Type::Record(name) => preferred(name, names),
        Type::Text => "text".into(),
        Type::Anchor => "anchor".into(),
        Type::Document => "document".into(),
        Type::DocumentValue => "document_value".into(),
        Type::DocText => "doc_text".into(),
        Type::Number => "number".into(),
        Type::Bool => "bool".into(),
        Type::ElementRef(kind) => format!(
            "element_ref<{}>",
            serde_json::to_value(kind)
                .expect("reference kind serializes")
                .as_str()
                .expect("reference kind string")
        ),
        Type::Asset(kind) => format!(
            "asset<{}>",
            serde_json::to_value(kind)
                .expect("asset kind serializes")
                .as_str()
                .expect("asset kind string")
        ),
        Type::List(t) => wrapper("list", t),
        Type::Option(t) => wrapper("option", t),
        Type::Patch(t) => wrapper("patch", t),
        Type::Outcome(t) => wrapper("outcome", t),
        Type::Form(t) => wrapper("form", t),
        Type::Submission(t) => wrapper("submission", t),
        Type::Flags(t) => wrapper("flags", t),
        Type::Issue(t) => wrapper("issue", t),
        Type::Snapshot(t) => wrapper("snapshot", t),
        Type::QueryEntry(t) => wrapper("query_entry", t),
        Type::Application(a) => format!(
            "{}<{}>",
            preferred(&a.name, names),
            a.arguments
                .iter()
                .map(|t| type_name(t, names))
                .collect::<Vec<_>>()
                .join(",")
        ),
        _ => format!("{ty:?}"),
    }
}

pub(crate) fn names(program: &Program) -> BTreeMap<String, String> {
    let mut names = program.schema_names.clone();
    for name in program
        .records
        .iter()
        .map(|r| &r.name)
        .chain(program.unions.iter().map(|u| &u.name))
        .chain(program.scalars.keys())
    {
        if !name.starts_with("G$") {
            names.insert(name.strip_prefix("M$").unwrap_or(name).into(), name.clone());
        }
    }
    names
}

struct Normalizer<'a> {
    names: &'a BTreeMap<String, String>,
    work: usize,
}
impl Normalizer<'_> {
    fn charge(&mut self) -> Result<(), Diagnostic> {
        self.work += 1;
        if self.work > crate::limits::policy_schema_work() {
            return Err(Diagnostic::new(
                "SCHEMA_AUTHORITY",
                "policy schema normalization exceeds 50000 entries",
                0,
                0,
            ));
        }
        Ok(())
    }
    fn ty(&mut self, ty: &mut Type, depth: usize) -> Result<(), Diagnostic> {
        self.charge()?;
        if depth > crate::limits::policy_schema_depth() {
            return Err(Diagnostic::new(
                "SCHEMA_AUTHORITY",
                "policy schema normalization exceeds depth 64",
                0,
                0,
            ));
        }
        match ty {
            Type::Record(name) => {
                if let Some(identity) = self.names.get(name) {
                    *name = identity.clone();
                }
            }
            Type::List(t)
            | Type::Option(t)
            | Type::Patch(t)
            | Type::Outcome(t)
            | Type::Form(t)
            | Type::Submission(t)
            | Type::Flags(t)
            | Type::Issue(t)
            | Type::Snapshot(t)
            | Type::QueryEntry(t) => self.ty(t, depth + 1)?,
            Type::Application(a) => {
                let name = type_name(&Type::Application(a.clone()), self.names);
                if let Some(identity) = self.names.get(&name) {
                    *ty = Type::Record(identity.clone());
                } else {
                    return Err(Diagnostic::new(
                        "SCHEMA_AUTHORITY",
                        format!(
                            "unknown concrete source schema {name}; inspect schema-policy output"
                        ),
                        0,
                        0,
                    ));
                }
            }
            _ => (),
        }
        Ok(())
    }
    fn keys<T>(&mut self, entries: BTreeMap<String, T>) -> Result<BTreeMap<String, T>, Diagnostic> {
        let mut result = BTreeMap::new();
        for (name, entry) in entries {
            self.charge()?;
            let identity = self.names.get(&name).cloned().unwrap_or(name);
            if result.insert(identity.clone(), entry).is_some() {
                return Err(Diagnostic::new(
                    "SCHEMA_AUTHORITY",
                    format!("multiple operator schema names resolve to {identity}"),
                    0,
                    0,
                ));
            }
        }
        Ok(result)
    }
}

// Reserve a finite amount of input syntax before copying operator maps. Iteration
// over children is incremental, so an oversized map is not first collected into
// an unbounded pending vector. Application rendering happens only after this pass.
fn preflight(authority: &Authority<'_>) -> Result<(), Diagnostic> {
    fn visit_type(value: &Type, depth: usize, work: &mut usize) -> Result<(), Diagnostic> {
        *work = work.saturating_add(1);
        if *work > crate::limits::policy_schema_work()
            || depth > crate::limits::policy_schema_depth()
        {
            return Err(Diagnostic::new(
                "SCHEMA_AUTHORITY",
                "policy schema normalization exceeds 50000 entries or depth 64",
                0,
                0,
            ));
        }
        match value {
            Type::List(t)
            | Type::Option(t)
            | Type::Patch(t)
            | Type::Outcome(t)
            | Type::Form(t)
            | Type::Submission(t)
            | Type::Flags(t)
            | Type::Issue(t)
            | Type::Snapshot(t)
            | Type::QueryEntry(t) => visit_type(t, depth + 1, work),
            Type::Application(a) => {
                for argument in &a.arguments {
                    visit_type(argument, depth + 1, work)?;
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }
    let mut work = 0usize;
    for fields in authority.records.values() {
        visit_type(&Type::Never, 0, &mut work)?;
        for field in fields.values() {
            visit_type(field, 0, &mut work)?;
        }
    }
    for variants in authority.unions.values() {
        visit_type(&Type::Never, 0, &mut work)?;
        for variant in variants.values() {
            visit_type(variant.as_ref().unwrap_or(&Type::Never), 0, &mut work)?;
        }
    }
    for _ in authority.scalars.values() {
        visit_type(&Type::Never, 0, &mut work)?;
    }
    for store in authority.data.values() {
        visit_type(&Type::Never, 0, &mut work)?;
        for field in store.fields.values() {
            visit_type(field, 0, &mut work)?;
        }
    }
    for operation in authority.operations.values() {
        visit_type(&operation.input, 0, &mut work)?;
        visit_type(&operation.output, 0, &mut work)?;
    }
    Ok(())
}

pub(crate) fn normalize_authority(
    program: &Program,
    authority: &mut Authority<'_>,
) -> Result<(), Diagnostic> {
    let names = names(program);
    if names.is_empty() {
        return Ok(());
    }
    preflight(authority)?;
    let mut normalizer = Normalizer {
        names: &names,
        work: 0,
    };
    let mut records = normalizer.keys(authority.records.as_ref().clone())?;
    for fields in records.values_mut() {
        for ty in fields.values_mut() {
            normalizer.ty(ty, 0)?;
        }
    }
    authority.records = std::borrow::Cow::Owned(records);
    let mut unions = normalizer.keys(authority.unions.as_ref().clone())?;
    for variants in unions.values_mut() {
        for ty in variants.values_mut().flatten() {
            normalizer.ty(ty, 0)?;
        }
    }
    authority.unions = std::borrow::Cow::Owned(unions);
    let scalars = normalizer.keys(authority.scalars.as_ref().clone())?;
    authority.scalars = std::borrow::Cow::Owned(scalars);
    for store in authority.data.to_mut().values_mut() {
        normalizer.charge()?;
        for ty in store.fields.values_mut() {
            normalizer.ty(ty, 0)?;
        }
    }
    for (name, operation) in &mut authority.operations {
        let span = program
            .operations
            .iter()
            .find(|op| &op.name == name)
            .map(|op| op.span)
            .unwrap_or_default();
        normalizer
            .ty(&mut operation.input, 0)
            .map_err(|error| error.with_fallback_span(span))?;
        normalizer
            .ty(&mut operation.output, 0)
            .map_err(|error| error.with_fallback_span(span))?;
    }
    Ok(())
}

#[derive(Serialize)]
pub struct Inspection {
    pub schema_version: u32,
    pub purpose: &'static str,
    pub aliases: BTreeMap<String, String>,
    pub scalars: BTreeMap<String, crate::values::Scalar>,
    pub records: BTreeMap<String, BTreeMap<String, Type>>,
    pub unions: BTreeMap<String, BTreeMap<String, Option<Type>>>,
    pub specialization: Vec<generics::Statistics>,
}

/// Inspect supplied linked source. This is a review aid, not a checked program,
/// approved schema, or policy. Only compile/check performs admission.
pub fn inspect(program: &Program) -> Result<Inspection, Diagnostic> {
    let (program, statistics) = if generics::present(program) {
        let (concrete, abstract_) = generics::expand(program)?;
        let mut statistics = concrete.generic_statistics.clone();
        statistics.extend(abstract_.generic_statistics.clone());
        (concrete, statistics)
    } else {
        (program.clone(), Vec::new())
    };
    let aliases = names(&program);
    let display: BTreeMap<_, _> = aliases
        .values()
        .map(|identity| (identity.clone(), preferred(identity, &aliases)))
        .collect();
    let mut normalizer = Normalizer {
        names: &display,
        work: 0,
    };
    let mut records = BTreeMap::new();
    for record in &program.records {
        normalizer.charge()?;
        let mut fields = BTreeMap::new();
        for field in &record.fields {
            let mut ty = field.ty.clone();
            normalizer.ty(&mut ty, 0)?;
            fields.insert(field.name.clone(), ty);
        }
        records.insert(preferred(&record.name, &aliases), fields);
    }
    let mut unions = BTreeMap::new();
    for union in &program.unions {
        normalizer.charge()?;
        let mut variants = BTreeMap::new();
        for (name, ty) in &union.variants {
            let mut ty = ty.clone();
            if let Some(ty) = &mut ty {
                normalizer.ty(ty, 0)?;
            }
            variants.insert(name.clone(), ty);
        }
        unions.insert(preferred(&union.name, &aliases), variants);
    }
    let scalars = program
        .scalars
        .iter()
        .map(|(name, scalar)| (preferred(name, &aliases), scalar.clone()))
        .collect();
    Ok(Inspection {
        schema_version: 1,
        purpose: "Source schema inspection only; operator review and exact schema approval required. No grants generated.",
        aliases,
        scalars,
        records,
        unions,
        specialization: statistics,
    })
}
