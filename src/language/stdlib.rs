//! Closed, offline standard package resolution. No package-controlled paths or code loading.
use crate::{
    Diagnostic,
    ast::{self, Span},
    check::{OperationPolicy, Policy},
    lexer::{self, Kind, Token},
    modules::LinkedProgram,
    providers::{
        Binding, Transport,
        neutral::{admission, contract, doc_markdown as md},
    },
};
use serde::Deserialize;
use std::{collections::BTreeSet, path::Path};

pub const MANIFEST_BYTES: usize = 16 * 1024;
pub const MARKDOWN_SHA256: &str =
    "e9e2964adfb31d5ea95893e031237355db8726cb644b502ab98ef6c29f2935db";
pub const MARKDOWN_WASM: &[u8] = include_bytes!("../../stdlib/markdown/1.0.0/doc_markdown_v1.wasm");
const PACKAGE: &str = "std/markdown";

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

fn selection(bytes: &[u8]) -> Result<bool, Diagnostic> {
    if bytes.len() > MANIFEST_BYTES {
        return Err(error("STD_MANIFEST", "manifest exceeds 16 KiB"));
    }
    let manifest: Manifest = serde_json::from_slice(bytes)
        .map_err(|e| Diagnostic::new("STD_MANIFEST", e.to_string(), e.line(), e.column()))?;
    if manifest.schema_version != 1 {
        return Err(error("STD_VERSION", "expected manifest schema_version 1"));
    }
    let mut selected = false;
    for pin in manifest.dependencies {
        if pin.name != PACKAGE {
            return Err(error("STD_PACKAGE", "unknown standard package"));
        }
        if selected {
            return Err(error("STD_DUPLICATE", "duplicate std/markdown dependency"));
        }
        if pin.version != "1.0.0" {
            return Err(error("STD_VERSION", "std/markdown requires exactly 1.0.0"));
        }
        if pin.sha256 != MARKDOWN_SHA256 {
            return Err(error(
                "STD_DIGEST",
                "std/markdown digest differs from toolchain",
            ));
        }
        selected = true;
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

// Only the prelude and qualified operation tokens change. Strings, comments,
// view blocks and all ranges in the captured app retain their original positions.
pub(super) fn lower_entry(source: &mut String) -> Result<Option<usize>, Diagnostic> {
    let tokens = lexer::lex(source)?;
    if !ident(&tokens[0], "use") {
        return Ok(None);
    }
    let Some([_, std, slash, name, semi, next]) = tokens.get(..6) else {
        return Err(at(
            &tokens[0],
            "STD_USE",
            "expected use std/markdown; before app",
        ));
    };
    if !ident(std, "std") || slash.kind != Kind::Symbol('/') || semi.kind != Kind::Symbol(';') {
        return Err(at(std, "STD_USE", "expected use std/markdown; before app"));
    }
    if !ident(name, "markdown") {
        return Err(at(name, "STD_PACKAGE", "unknown standard package"));
    }
    if ident(next, "use") {
        return Err(at(
            next,
            "STD_DUPLICATE",
            "only one std/markdown import is supported",
        ));
    }
    if !ident(next, "app") {
        return Err(at(next, "STD_USE", "use is restricted to the entry app"));
    }
    for t in &tokens[..5] {
        source.replace_range(t.start..t.end, &" ".repeat(t.end - t.start));
    }
    for (i, t) in tokens.iter().enumerate().skip(5) {
        if matches!(&t.kind,Kind::Ident(s) if s.starts_with("markdown_")) {
            return Err(at(
                t,
                "STD_COLLISION",
                "markdown_ is reserved by use std/markdown",
            ));
        }
        if !ident(t, "markdown") {
            continue;
        }
        let Some([dot, op]) = tokens.get(i + 1..i + 3) else {
            return Err(at(t, "STD_COLLISION", "markdown is a package name"));
        };
        if tokens[i - 1].kind == Kind::Symbol('.')
            || dot.kind != Kind::Symbol('.')
            || dot.start != t.end
            || dot.end != op.start
        {
            return Err(at(t, "STD_COLLISION", "expected markdown.operation"));
        }
        if !matches!(&op.kind,Kind::Ident(s) if md::op_id_for_export(s).is_some()) {
            return Err(at(op, "STD_EXPORT", "unknown std/markdown query"));
        }
        source.replace_range(dot.start..dot.end, "_");
    }
    Ok(Some(semi.end))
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
    policy: Policy,
    manifest: &[u8],
) -> Result<Resolved, Diagnostic> {
    let selected = selection(manifest)?;
    let mut used = false;
    let linked = crate::source_files::load_with_entry(entry, root, |text| {
        used = lower_entry(text)?.is_some();
        if used != selected {
            return Err(error(
                "STD_SELECTION",
                "use declarations and manifest dependencies must match exactly",
            ));
        }
        Ok(())
    })?;
    if !used {
        return Ok(Resolved {
            linked,
            policy,
            admission: None,
        });
    }
    bind(linked, policy)
}

fn bind(mut linked: LinkedProgram, mut policy: Policy) -> Result<Resolved, Diagnostic> {
    if crate::artifacts::digest(MARKDOWN_WASM) != MARKDOWN_SHA256 {
        return Err(error(
            "STD_DIGEST",
            "bundled std/markdown differs from toolchain pin",
        ));
    }
    confined(MARKDOWN_WASM)?;
    let contract = md::contract();
    let p = &mut linked.program;
    let collision = |name: &str| {
        error(
            "STD_COLLISION",
            format!("reserved standard declaration {name}"),
        )
    };
    if policy
        .providers
        .values()
        .any(|b| b.transport == Transport::Neutral)
    {
        return Err(error(
            "STD_COLLISION",
            "manual neutral providers cannot override standard bindings",
        ));
    }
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
    let requested: BTreeSet<_> = policy
        .actors
        .values()
        .flat_map(|a| &a.uses)
        .filter(|s| s.starts_with("markdown_"))
        .cloned()
        .collect();
    if requested.is_empty() {
        return Err(error(
            "STD_GRANT",
            "policy must explicitly permit a markdown query",
        ));
    }
    for name in requested {
        let export = &name["markdown_".len()..];
        let op = contract
            .operations
            .get(export)
            .ok_or_else(|| error("STD_EXPORT", "unknown markdown query in policy"))?;
        if policy.operations.contains_key(&name)
            || policy.capabilities.contains_key(&name)
            || policy.providers.contains_key(&name)
            || p.operations.iter().any(|o| o.name == name)
            || p.functions.iter().any(|f| f.name == name)
        {
            return Err(collision(&name));
        }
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
                configuration: Some(serde_json::json!({"binding":md::BINDING_ID,"export":export})),
            },
        );
    }
    let admission = md::admission_for_policy(&policy, MARKDOWN_SHA256)
        .map_err(|e| error("STD_ADMISSION", format!("standard binding rejected: {e:?}")))?;
    Ok(Resolved {
        linked,
        policy,
        admission: Some(admission),
    })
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
