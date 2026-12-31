//! Closed, offline standard package resolution. No package-controlled paths or code loading.
use crate::{
    Diagnostic,
    ast::{self, Span},
    check::{OperationPolicy, Policy},
    lexer::{self, Kind, Token},
    modules::LinkedProgram,
    providers::{
        Binding, Transport,
        neutral::{admission, contract, doc_markdown as md, sankey},
    },
};
use serde::Deserialize;
use std::{collections::BTreeSet, path::Path};

pub const MANIFEST_BYTES: usize = 16 * 1024;
pub const MARKDOWN_SHA256: &str =
    "e9e2964adfb31d5ea95893e031237355db8726cb644b502ab98ef6c29f2935db";
pub const MARKDOWN_WASM: &[u8] = include_bytes!("../../stdlib/markdown/1.0.0/doc_markdown_v1.wasm");
pub const CHARTS_SHA256: &str = "9a0c09e75cbc793ea0bb90fc8d79dee3298b24346600b8cd66ed19a62448733e";
pub const CHARTS_WASM: &[u8] = include_bytes!("../../stdlib/charts/1.0.1/sankey_layout_v1.wasm");

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Library {
    Markdown,
    Charts,
}

impl Library {
    pub(crate) fn named(namespace: &str) -> Option<Self> {
        match namespace {
            "markdown" => Some(Self::Markdown),
            "charts" => Some(Self::Charts),
            _ => None,
        }
    }
    pub(crate) fn namespace(self) -> &'static str {
        match self {
            Self::Markdown => "markdown",
            Self::Charts => "charts",
        }
    }
    fn artifact(self) -> (&'static [u8], &'static str, &'static str) {
        match self {
            Self::Markdown => (MARKDOWN_WASM, MARKDOWN_SHA256, md::BINDING_ID),
            Self::Charts => (CHARTS_WASM, CHARTS_SHA256, sankey::BINDING_ID),
        }
    }
    pub(crate) fn contract(self) -> contract::Contract {
        match self {
            Self::Markdown => md::contract(),
            Self::Charts => sankey::contract(),
        }
    }
    pub(crate) fn query(self, export: &str) -> &str {
        match self {
            Self::Charts if export == sankey::EXPORT => "sankey",
            _ => export,
        }
    }
    fn export(self, query: &str) -> Option<&str> {
        match self {
            Self::Markdown => md::op_id_for_export(query).map(|_| query),
            Self::Charts => (query == "sankey").then_some(sankey::EXPORT),
        }
    }
}

type Libraries = BTreeSet<Library>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    schema_version: u32,
    dependencies: Vec<Pin>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Pin {
    name: String,
    version: String,
    sha256: String,
}

fn error(code: &str, message: impl Into<String>) -> Diagnostic {
    Diagnostic::new(code, message, 1, 1)
}
fn at(t: &Token, code: &str, message: &str) -> Diagnostic {
    Diagnostic::new(code, message, t.line, t.column)
        .at_span(Span::parsed(t.line, t.column, t.start, t.end))
}

fn selection(bytes: &[u8]) -> Result<Libraries, Diagnostic> {
    if bytes.len() > MANIFEST_BYTES {
        return Err(error("STD_MANIFEST", "manifest exceeds 16 KiB"));
    }
    let manifest: Manifest = serde_json::from_slice(bytes)
        .map_err(|e| Diagnostic::new("STD_MANIFEST", e.to_string(), e.line(), e.column()))?;
    if manifest.schema_version != 1 {
        return Err(error("STD_VERSION", "expected manifest schema_version 1"));
    }
    let mut selected = Libraries::new();
    for pin in manifest.dependencies {
        let lib = pin
            .name
            .strip_prefix("std/")
            .and_then(Library::named)
            .ok_or_else(|| error("STD_PACKAGE", "unknown standard package"))?;
        if !selected.insert(lib) {
            return Err(error(
                "STD_DUPLICATE",
                format!("duplicate {} dependency", pin.name),
            ));
        }
        let version = match lib {
            Library::Markdown => "1.0.0",
            Library::Charts => "1.0.1",
        };
        if pin.version != version {
            return Err(error(
                "STD_VERSION",
                format!("{} requires exactly {version}", pin.name),
            ));
        }
        if pin.sha256 != lib.artifact().1 {
            return Err(error(
                "STD_DIGEST",
                format!("{} digest differs from toolchain", pin.name),
            ));
        }
    }
    Ok(selected)
}

#[cfg(feature = "wasm-validate")]
fn confined(bytes: &[u8]) -> Result<(), Diagnostic> {
    use wasmparser::{Parser, Payload, Validator};
    let invalid = |_| error("STD_WASM", "invalid standard module");
    Validator::new().validate_all(bytes).map_err(invalid)?;
    for part in Parser::new(0).parse_all(bytes) {
        match part.map_err(invalid)? {
            Payload::ImportSection(s) if s.count() != 0 => {
                return Err(error(
                    "STD_IMPORTS",
                    "standard packages must have zero imports",
                ));
            }
            Payload::StartSection { .. } => {
                return Err(error("STD_START", "standard packages cannot auto-start"));
            }
            _ => {}
        }
    }
    Ok(())
}
#[cfg(not(feature = "wasm-validate"))]
fn confined(_: &[u8]) -> Result<(), Diagnostic> {
    Err(error("STD_WASM", "standard packages require wasm-validate"))
}

fn ident(t: &Token, name: &str) -> bool {
    matches!(&t.kind,Kind::Ident(s) if s==name)
}

pub(crate) fn prelude(source: &str, tokens: &[Token]) -> Result<(usize, Libraries), Diagnostic> {
    let mut libs = Libraries::new();
    let mut start = 0;
    while ident(&tokens[start], "use") {
        let bad = || {
            at(
                &tokens[start],
                "STD_USE",
                "expected use std/<package>; before app",
            )
        };
        let Some([_, std, slash, name, semi, _]) = tokens.get(start..start + 6) else {
            return Err(bad());
        };
        if !ident(std, "std") || slash.kind != Kind::Symbol('/') || semi.kind != Kind::Symbol(';') {
            return Err(bad());
        }
        let lib = Library::named(&source[name.start..name.end])
            .ok_or_else(|| at(name, "STD_PACKAGE", "unknown standard package"))?;
        if !libs.insert(lib) {
            return Err(at(
                name,
                "STD_DUPLICATE",
                "duplicate standard package import",
            ));
        }
        start += 5;
    }
    if libs.is_empty() {
        return Ok((0, libs));
    }
    if !ident(&tokens[start], "app") {
        return Err(at(
            &tokens[start],
            "STD_USE",
            "use is restricted to the entry app",
        ));
    }
    Ok((start, libs))
}

// Only the prelude and qualified operation tokens change. Strings, comments,
// view blocks and all ranges in the captured app retain their original positions.
pub(super) fn lower_entry(source: &mut String) -> Result<Option<(usize, Libraries)>, Diagnostic> {
    let tokens = lexer::lex(source)?;
    let (start, libs) = prelude(source, &tokens)?;
    if start == 0 {
        return Ok(None);
    }
    for t in &tokens[..start] {
        source.replace_range(t.start..t.end, &" ".repeat(t.end - t.start));
    }
    for (i, t) in tokens.iter().enumerate().skip(start) {
        let Kind::Ident(s) = &t.kind else { continue };
        for &lib in &libs {
            let ns = lib.namespace();
            if s.strip_prefix(ns)
                .is_some_and(|suffix| suffix.starts_with('_'))
            {
                return Err(at(
                    t,
                    "STD_COLLISION",
                    "identifier uses a reserved package prefix",
                ));
            }
            if s != ns {
                continue;
            }
            let Some([dot, op]) = tokens.get(i + 1..i + 3) else {
                return Err(at(t, "STD_COLLISION", "reserved package name"));
            };
            if tokens[i - 1].kind == Kind::Symbol('.')
                || dot.kind != Kind::Symbol('.')
                || dot.start != t.end
                || dot.end != op.start
            {
                return Err(at(t, "STD_COLLISION", "expected package.operation"));
            }
            if !matches!(&op.kind,Kind::Ident(q) if lib.export(q).is_some()) {
                return Err(at(op, "STD_EXPORT", "unknown standard query"));
            }
            source.replace_range(dot.start..dot.end, "_");
        }
    }
    Ok(Some((tokens[start - 1].end, libs)))
}

pub type Admission = (admission::Inputs, crate::boundary::admission::Policy);
pub struct Resolved {
    pub linked: LinkedProgram,
    pub policy: Policy,
    pub admission: Option<Admission>,
}

/// Filesystem adapter. Only the ordinary entry and its source dependencies are read.
pub fn load(
    entry: &Path,
    root: Option<&Path>,
    mut policy: Policy,
    manifest: &[u8],
) -> Result<Resolved, Diagnostic> {
    let selected = selection(manifest)?;

    let mut linked = crate::source_files::load_with_entry(
        entry,
        root,
        |text| {
            let used = lower_entry(text)?.map(|(_, libs)| libs).unwrap_or_default();
            if used != selected {
                return Err(error(
                    "STD_SELECTION",
                    "use declarations and manifest dependencies must match exactly",
                ));
            }
            Ok(())
        },
        |program| declare_packages(program, &mut policy, &selected),
    )?;
    let admission = bind(&mut linked.program, &mut policy, &selected)?;
    Ok(Resolved {
        linked,
        policy,
        admission,
    })
}

fn declare_packages(
    program: &mut ast::Program,
    policy: &mut Policy,
    selected: &Libraries,
) -> Result<(), Diagnostic> {
    if !selected.is_empty()
        && policy
            .providers
            .values()
            .any(|b| b.transport == Transport::Neutral)
    {
        return Err(error(
            "STD_COLLISION",
            "manual neutral providers cannot override standard bindings",
        ));
    }
    for &lib in selected {
        let (bytes, digest, binding) = lib.artifact();
        if crate::artifacts::digest(bytes) != digest {
            return Err(error(
                "STD_DIGEST",
                "bundled module differs from toolchain pin",
            ));
        }
        confined(bytes)?;
        declare(program, policy, lib, binding)?;
    }
    Ok(())
}

// Run after behavior expansion so nested actions and bound resources count,
// while an import or an unused permission cannot add a runtime route.
fn references(body: &[ast::Statement], name: &str) -> bool {
    use ast::Statement::*;
    body.iter().any(|statement| match statement {
        Await { capability, .. } | Invoke { capability, .. } | InvokeUpdate { capability, .. } => {
            capability == name
        }
        Invalidate { query, .. } => query == name,
        For { body, .. } => references(body, name),
        Match { arms, .. } => arms.iter().any(|arm| references(&arm.body, name)),
        If { yes, no, .. } => references(yes, name) || references(no, name),
        Emit { .. }
        | Deliver { .. }
        | ResourceCommand { .. }
        | Update { .. }
        | Set { .. }
        | Refresh(..)
        | Cancel(..)
        | CancelAction(..) => false,
    })
}

fn bind(
    program: &mut ast::Program,
    policy: &mut Policy,
    selected: &Libraries,
) -> Result<Option<Admission>, Diagnostic> {
    let rejected = |e| error("STD_ADMISSION", format!("standard binding rejected: {e:?}"));
    let mut combined: Option<(admission::Package, crate::boundary::admission::Policy)> = None;
    for &lib in selected {
        let (_, digest, _) = lib.artifact();
        let mut used = false;
        for export in lib.contract().operations.keys() {
            let name = format!("{}_{}", lib.namespace(), lib.query(export));
            let mut live = false;
            for actor in &mut program.actors {
                let called = actor.resources.iter().any(|r| r.operation == name)
                    || actor.actions.iter().any(|a| references(&a.body, &name));
                let grant = policy.actors.get_mut(&actor.name);
                if called {
                    if !actor.uses.contains(&name) || !grant.is_some_and(|a| a.uses.contains(&name))
                    {
                        return Err(error(
                            "STD_GRANT",
                            format!("{} must declare and be granted {name}", actor.name),
                        ));
                    }
                    live = true;
                } else {
                    actor.uses.retain(|op| op != &name);
                    if let Some(grant) = grant {
                        grant.uses.retain(|op| op != &name);
                    }
                }
            }
            if live {
                used = true;
            } else {
                program.operations.retain(|op| op.name != name);
                policy.operations.remove(&name);
                policy.providers.remove(&name);
            }
        }
        if !used {
            continue;
        }
        let (package, approval) = match lib {
            Library::Markdown => md::package_and_approval_for_policy(policy, digest),
            Library::Charts => sankey::package_and_approval_for_policy(policy, digest),
        }
        .map_err(rejected)?;
        if let Some((inputs, grants)) = &mut combined {
            inputs.contracts.extend(package.contracts);
            inputs.bindings.extend(package.bindings);
            grants.bindings.extend(approval.bindings);
            for (actor, uses) in approval.actors {
                grants.actors.entry(actor).or_default().extend(uses);
            }
        } else {
            combined = Some((package, approval));
        }
    }
    let Some((package, approval)) = combined else {
        return Ok(None);
    };
    let inputs = admission::Inputs::validate(package).map_err(rejected)?;
    Ok(Some((inputs, approval)))
}

fn declare(
    p: &mut ast::Program,
    policy: &mut Policy,
    lib: Library,
    binding: &str,
) -> Result<(), Diagnostic> {
    let contract = lib.contract();
    let collision = |name: &str| {
        error(
            "STD_COLLISION",
            format!("reserved standard declaration {name}"),
        )
    };
    for (name, definition) in contract.schemas {
        let contract::Definition::Record { fields } = definition else {
            return Err(error("STD_SCHEMA", "expected closed records"));
        };
        if policy.records.contains_key(&name)
            || policy.scalars.contains_key(&name)
            || policy.unions.contains_key(&name)
            || p.records.iter().any(|r| r.name == name)
            || p.scalars.contains_key(&name)
            || p.unions.iter().any(|r| r.name == name)
        {
            return Err(collision(&name));
        }
        let fields: Vec<_> = fields
            .into_iter()
            .map(|(name, ty)| ast::Parameter {
                span: Span::default(),
                name,
                ty: ty.to_language(),
            })
            .collect();
        policy.records.insert(
            name.clone(),
            fields
                .iter()
                .map(|f| (f.name.clone(), f.ty.clone()))
                .collect(),
        );
        p.records.push(ast::Record {
            name,
            fields,
            span: Span::default(),
            type_parameters: vec![],
        });
    }
    let prefix = format!("{}_", lib.namespace());
    let requested: BTreeSet<_> = policy
        .actors
        .values()
        .flat_map(|a| &a.uses)
        .filter(|s| s.starts_with(&prefix))
        .cloned()
        .collect();
    for export in contract.operations.keys() {
        let name = format!("{prefix}{}", lib.query(export));
        if policy.operations.contains_key(&name)
            || policy.capabilities.contains_key(&name)
            || policy.providers.contains_key(&name)
            || p.operations.iter().any(|o| o.name == name)
            || p.functions.iter().any(|f| f.name == name)
        {
            return Err(collision(&name));
        }
    }
    for name in requested {
        let export = lib
            .export(&name[prefix.len()..])
            .ok_or_else(|| error("STD_EXPORT", "unknown query in policy"))?;
        let op = contract
            .operations
            .get(export)
            .ok_or_else(|| error("STD_EXPORT", "unknown standard query in policy"))?;
        let l = op.limits;
        let cap = crate::limits::DEFAULT;
        if op.kind != contract::Kind::Query
            || l.validate().is_err()
            || l.bytes > cap.provider_value_bytes
            || l.nodes > cap.provider_value_nodes
            || l.items > cap.provider_value_items
            || l.depth > cap.provider_value_depth
            || op.ports.iter().any(|port| {
                port.direction != contract::Direction::Ingress
                    || !matches!(
                        port.family,
                        contract::EffectFamily::Identity | contract::EffectFamily::Completion
                    )
            })
        {
            return Err(error("STD_CONFINEMENT", "expected a bounded local query"));
        }
        let input = op.input.to_language();
        let output = op.output.to_language();
        let kind = ast::OperationKind::Query;
        p.operations.push(ast::Operation {
            span: Span::default(),
            name: name.clone(),
            kind,
            input: input.clone(),
            output: output.clone(),
            invalidates: vec![],
            host: None,
        });
        policy.operations.insert(
            name.clone(),
            OperationPolicy {
                kind,
                input,
                output,
                binding: name.clone(),
                invalidates: vec![],
            },
        );
        policy.providers.insert(
            name.clone(),
            Binding {
                transport: Transport::Neutral,
                path: String::new(),
                adapter: None,
                configuration: Some(serde_json::json!({"binding":binding,"export":export})),
            },
        );
    }
    Ok(())
}

#[cfg(all(test, feature = "wasm-validate"))]
mod tests {
    use super::*;
    #[test]
    fn inspect_the_module_even_when_metadata_says_no_imports() {
        confined(MARKDOWN_WASM).unwrap();
        let import = b"\0asm\x01\0\0\0\x01\x04\x01\x60\0\0\x02\x07\x01\x01x\x01y\0\0";
        assert_eq!(confined(import).unwrap_err().code, "STD_IMPORTS");
        let start =
            b"\0asm\x01\0\0\0\x01\x04\x01\x60\0\0\x03\x02\x01\0\x08\x01\0\x0a\x04\x01\x02\0\x0b";
        assert_eq!(confined(start).unwrap_err().code, "STD_START");
        assert_eq!(confined(b"bad").unwrap_err().code, "STD_WASM");
    }
}
