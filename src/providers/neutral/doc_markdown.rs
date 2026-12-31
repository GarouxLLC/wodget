//! Standalone `ConfinedWasm` provider-neutral contract and admission helpers
//! for `platform.doc.markdown.v1` (`doc_markdown_v1.wasm`).
//!
//! All four exports (`parse_document`, `export_document`, `normalize_command`,
//! `validate_range`) are local-only (`pn.identity` + `pn.completion`, zero
//! transport ports, `allowed_imports: []`) and operate strictly over ordinary
//! closed Wodget records (`DocDocument`, `DocBlock`, `DocInline`, etc.).

use super::{
    Result,
    admission::{self, Inputs, Package},
    contract::{Contract, Limits},
};
use crate::{boundary::admission as boundary, check::Policy, providers::Transport};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

pub const BINDING_ID: &str = "platform.doc.markdown.v1";

pub const EXPORT_PARSE_DOCUMENT: &str = "parse_document";
pub const EXPORT_EXPORT_DOCUMENT: &str = "export_document";
pub const EXPORT_NORMALIZE_COMMAND: &str = "normalize_command";
pub const EXPORT_VALIDATE_RANGE: &str = "validate_range";

pub const OP_PARSE_DOCUMENT: u32 = 0;
pub const OP_EXPORT_DOCUMENT: u32 = 1;
pub const OP_NORMALIZE_COMMAND: u32 = 2;
pub const OP_VALIDATE_RANGE: u32 = 3;

/// Maps an exported `platform.doc.markdown.v1` operation name to its ABI v1 `op_id`.
pub fn op_id_for_export(export: &str) -> Option<u32> {
    match export {
        EXPORT_PARSE_DOCUMENT => Some(OP_PARSE_DOCUMENT),
        EXPORT_EXPORT_DOCUMENT => Some(OP_EXPORT_DOCUMENT),
        EXPORT_NORMALIZE_COMMAND => Some(OP_NORMALIZE_COMMAND),
        EXPORT_VALIDATE_RANGE => Some(OP_VALIDATE_RANGE),
        _ => None,
    }
}

/// Locates a built `doc_markdown_v1.wasm` binary from `WODGET_DOC_MARKDOWN_WASM`
/// or the standard Cargo release output under `crates/doc-capabilities/`.
pub fn locate_wasm(repo_root: &Path) -> Option<PathBuf> {
    if let Some(explicit) = std::env::var_os("WODGET_DOC_MARKDOWN_WASM") {
        let path = PathBuf::from(explicit);
        if path.is_file() {
            return Some(path);
        }
    }
    let built = repo_root
        .join("crates/doc-capabilities/target/wasm32-unknown-unknown/release/doc_markdown_v1.wasm");
    built.is_file().then_some(built)
}

/// Canonical `pn2` / `pn_value1` contract for `platform.doc.markdown.v1`.
pub fn contract() -> Contract {
    let raw = json!({
        "schema_version": 1,
        "abi": "pn2",
        "codec": "pn_value1",
        "schemas": {
            "DocMark": {
                "kind": "record",
                "fields": {
                    "kind": {"kind": "text"},
                    "href": {"kind": "text"}
                }
            },
            "DocInline": {
                "kind": "record",
                "fields": {
                    "id": {"kind": "text"},
                    "kind": {"kind": "text"},
                    "text": {"kind": "text"},
                    "marks": {"kind": "list", "item": {"kind": "named", "name": "DocMark"}},
                    "key": {"kind": "text"},
                    "alt": {"kind": "text"}
                }
            },
            "DocListItem": {
                "kind": "record",
                "fields": {
                    "id": {"kind": "text"},
                    "text": {"kind": "text"},
                    "checked": {"kind": "bool"}
                }
            },
            "DocTableRow": {
                "kind": "record",
                "fields": {
                    "header": {"kind": "bool"},
                    "cells": {"kind": "list", "item": {"kind": "text"}}
                }
            },
            "DocBlock": {
                "kind": "record",
                "fields": {
                    "id": {"kind": "text"},
                    "kind": {"kind": "text"},
                    "level": {"kind": "number"},
                    "start": {"kind": "number"},
                    "language": {"kind": "text"},
                    "text": {"kind": "text"},
                    "inlines": {"kind": "list", "item": {"kind": "named", "name": "DocInline"}},
                    "items": {"kind": "list", "item": {"kind": "named", "name": "DocListItem"}},
                    "rows": {"kind": "list", "item": {"kind": "named", "name": "DocTableRow"}}
                }
            },
            "DocHeading": {
                "kind": "record",
                "fields": {
                    "node": {"kind": "text"},
                    "level": {"kind": "number"},
                    "text": {"kind": "text"}
                }
            },
            "DocDocument": {
                "kind": "record",
                "fields": {
                    "blocks": {"kind": "list", "item": {"kind": "named", "name": "DocBlock"}},
                    "outline": {"kind": "list", "item": {"kind": "named", "name": "DocHeading"}}
                }
            },
            "DocWarning": {
                "kind": "record",
                "fields": {
                    "code": {"kind": "text"},
                    "line": {"kind": "number"},
                    "column": {"kind": "number"}
                }
            },
            "ParseInput": {
                "kind": "record",
                "fields": {
                    "source": {"kind": "text"},
                    "format": {"kind": "text"},
                    "references": {"kind": "bool"}
                }
            },
            "ParseOutput": {
                "kind": "record",
                "fields": {
                    "document": {"kind": "named", "name": "DocDocument"},
                    "warnings": {"kind": "list", "item": {"kind": "named", "name": "DocWarning"}},
                    "omitted_warnings": {"kind": "number"}
                }
            },
            "ExportInput": {
                "kind": "record",
                "fields": {
                    "document": {"kind": "named", "name": "DocDocument"},
                    "format": {"kind": "text"},
                    "references": {"kind": "bool"}
                }
            },
            "ExportOutput": {
                "kind": "record",
                "fields": {
                    "text": {"kind": "text"}
                }
            },
            "DocEditCommand": {
                "kind": "record",
                "fields": {
                    "kind": {"kind": "text"},
                    "block_id": {"kind": "text"},
                    "index": {"kind": "number"},
                    "text": {"kind": "text"},
                    "level": {"kind": "number"},
                    "mark": {"kind": "text"},
                    "href": {"kind": "text"},
                    "language": {"kind": "text"}
                }
            },
            "NormalizeInput": {
                "kind": "record",
                "fields": {
                    "document": {"kind": "named", "name": "DocDocument"},
                    "command": {"kind": "named", "name": "DocEditCommand"}
                }
            },
            "NormalizeOutput": {
                "kind": "record",
                "fields": {
                    "document": {"kind": "named", "name": "DocDocument"},
                    "changed": {"kind": "bool"},
                    "normalized_kind": {"kind": "text"}
                }
            },
            "DocumentPosition": {
                "kind": "record",
                "fields": {
                    "node": {"kind": "text"},
                    "offset": {"kind": "number"}
                }
            },
            "DocumentRange": {
                "kind": "record",
                "fields": {
                    "revision": {"kind": "text"},
                    "start": {"kind": "named", "name": "DocumentPosition"},
                    "end": {"kind": "named", "name": "DocumentPosition"}
                }
            },
            "ValidateRangeInput": {
                "kind": "record",
                "fields": {
                    "document": {"kind": "named", "name": "DocDocument"},
                    "revision": {"kind": "text"},
                    "range": {"kind": "named", "name": "DocumentRange"}
                }
            },
            "ValidateRangeOutput": {
                "kind": "record",
                "fields": {
                    "valid": {"kind": "bool"},
                    "text": {"kind": "text"}
                }
            }
        },
        "operations": {
            "parse_document": {
                "kind": "query",
                "input": {"kind": "named", "name": "ParseInput"},
                "output": {"kind": "named", "name": "ParseOutput"},
                "ports": local_only_ports(),
                "limits": Limits::default(),
                "errors": "host_failure1",
                "retry": "no_automatic_retry"
            },
            "export_document": {
                "kind": "query",
                "input": {"kind": "named", "name": "ExportInput"},
                "output": {"kind": "named", "name": "ExportOutput"},
                "ports": local_only_ports(),
                "limits": Limits::default(),
                "errors": "host_failure1",
                "retry": "no_automatic_retry"
            },
            "normalize_command": {
                "kind": "query",
                "input": {"kind": "named", "name": "NormalizeInput"},
                "output": {"kind": "named", "name": "NormalizeOutput"},
                "ports": local_only_ports(),
                "limits": Limits::default(),
                "errors": "host_failure1",
                "retry": "no_automatic_retry"
            },
            "validate_range": {
                "kind": "query",
                "input": {"kind": "named", "name": "ValidateRangeInput"},
                "output": {"kind": "named", "name": "ValidateRangeOutput"},
                "ports": local_only_ports(),
                "limits": Limits::default(),
                "errors": "host_failure1",
                "retry": "no_automatic_retry"
            }
        }
    });
    serde_json::from_value(raw).expect("valid static platform.doc.markdown.v1 contract")
}

fn local_only_ports() -> Value {
    json!([
        {"id": "pn.identity", "direction": "ingress", "family": "identity", "schema": {"kind": "text"}},
        {"id": "pn.completion", "direction": "ingress", "family": "completion", "schema": {"kind": "bool"}}
    ])
}

/// Builds a serializable `(Package, boundary::Policy)` pair pinning
/// `platform.doc.markdown.v1` to `wasm_digest` (`Trust::ConfinedWasm`,
/// `allowed_imports: []`) for every `Transport::Neutral` operation in `policy`
/// that selects `platform.doc.markdown.v1`.
pub fn package_and_approval_for_policy(
    policy: &Policy,
    wasm_digest: &str,
) -> Result<(Package, boundary::Policy)> {
    super::local_query::package(BINDING_ID, contract(), policy, wasm_digest)
}

/// Validates and returns `(Inputs, boundary::Policy)` ready for
/// `neutral::admission::check` or `wasm::compile_wasm_neutral`.
pub fn admission_for_policy(
    policy: &Policy,
    wasm_digest: &str,
) -> Result<(Inputs, boundary::Policy)> {
    let (package, approval) = package_and_approval_for_policy(policy, wasm_digest)?;
    let inputs = Inputs::validate(package)?;
    Ok((inputs, approval))
}

/// Returns the `opIds` map (`operation_name -> ABI v1 op_id`) for a policy's
/// `platform.doc.markdown.v1` operations, suitable for passing into
/// `mount(..., { capabilities: { 'platform.doc.markdown.v1': { kind: 'wasm', ..., opIds } } })`.
pub fn op_ids_for_policy(policy: &Policy) -> BTreeMap<String, u32> {
    let mut map = BTreeMap::new();
    for (op_name, op_pol) in &policy.operations {
        let Some(prov) = policy.providers.get(&op_pol.binding) else {
            continue;
        };
        if prov.transport != Transport::Neutral {
            continue;
        }
        if let Ok(sel) = admission::selection(prov)
            && sel.binding == BINDING_ID
            && let Some(id) = op_id_for_export(&sel.export)
        {
            map.insert(op_name.clone(), id);
        }
    }
    map
}
