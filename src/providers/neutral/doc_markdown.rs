//! Standalone `ConfinedWasm` provider-neutral contract and admission helpers
//! for `platform.doc.markdown.v1` (`doc_markdown_v1.wasm`).
//!
//! All four exports (`parse_document`, `export_document`, `normalize_command`,
//! `validate_range`) are local-only (`pn.identity` + `pn.completion`, zero
//! transport ports, `allowed_imports: []`) and operate strictly over ordinary
//! closed Wodget records (`DocDocument`, `DocBlock`, `DocInline`, etc.).

use super::{
    Error, Result,
    abi::{Delivery, Trust},
    admission::{self, Inputs, Package},
    binding::{self, Manifest},
    contract::{self, Contract, Limits},
};
use crate::{boundary::admission as boundary, check::Policy, providers::Transport};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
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

fn local_only_grants() -> Value {
    let inv_plan = json!({
        "schema_version": 1,
        "family": "invocation",
        "audience": "current_invocation",
        "destination": "host:invocation"
    });
    let inv_digest = format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&inv_plan).expect("serialize invocation plan"))
    );
    json!({
        "pn.identity": {
            "direction": "ingress",
            "family": "identity",
            "audience": "current_invocation",
            "destination": "host:invocation",
            "plan_digest": inv_digest
        },
        "pn.completion": {
            "direction": "ingress",
            "family": "completion",
            "audience": "current_invocation",
            "destination": "host:invocation",
            "plan_digest": inv_digest
        }
    })
}

/// Builds a serializable `(Package, boundary::Policy)` pair pinning
/// `platform.doc.markdown.v1` to `wasm_digest` (`Trust::ConfinedWasm`,
/// `allowed_imports: []`) for every `Transport::Neutral` operation in `policy`
/// that selects `platform.doc.markdown.v1`.
pub fn package_and_approval_for_policy(
    policy: &Policy,
    wasm_digest: &str,
) -> Result<(Package, boundary::Policy)> {
    let doc_contract = contract();
    let checked_contract = contract::validate(doc_contract.clone())?;
    let contract_digest = checked_contract.digest();
    let grants = local_only_grants();

    let exports_all = [
        EXPORT_PARSE_DOCUMENT,
        EXPORT_EXPORT_DOCUMENT,
        EXPORT_NORMALIZE_COMMAND,
        EXPORT_VALIDATE_RANGE,
    ];
    let mut manifest_exports = serde_json::Map::new();
    let mut approval_exports = serde_json::Map::new();
    for exp in exports_all {
        manifest_exports.insert(
            exp.to_owned(),
            json!({
                "contract_digest": &contract_digest,
                "operation": exp,
                "ports": &grants,
            }),
        );
        approval_exports.insert(
            exp.to_owned(),
            json!({
                "contract_digest": &contract_digest,
                "operation": exp,
                "kind": "query",
                "limits": Limits::default(),
                "ports": &grants,
            }),
        );
    }

    let manifest: Manifest = serde_json::from_value(json!({
        "schema_version": 1,
        "id": BINDING_ID,
        "abi": "pn2",
        "codec": "pn_value1",
        "delivery": Delivery::Runtime,
        "trust": Trust::ConfinedWasm,
        "instance_scope": "invocation",
        "implementation_digest": wasm_digest,
        "source_digest": wasm_digest,
        "allowed_imports": [],
        "configuration": {
            "contract_digest": &contract_digest,
            "schema": {"kind": "bool"},
            "custody": "browser",
            "value": {"tag": "bool", "value": false}
        },
        "exports": manifest_exports
    }))
    .map_err(|_| Error::Schema)?;

    let checked_contracts = BTreeMap::from([(contract_digest.clone(), checked_contract)]);
    let checked_binding = binding::validate(manifest.clone(), &checked_contracts)?;

    let mut actor_grants = serde_json::Map::new();
    for (actor_name, actor_pol) in &policy.actors {
        let mut op_map = serde_json::Map::new();
        for op_name in &actor_pol.uses {
            let Some(op_pol) = policy.operations.get(op_name) else {
                continue;
            };
            let Some(prov) = policy.providers.get(&op_pol.binding) else {
                continue;
            };
            if prov.transport != Transport::Neutral {
                continue;
            }
            let sel = admission::selection(prov)?;
            if sel.binding == BINDING_ID {
                op_map.insert(
                    op_name.clone(),
                    json!({
                        "binding": sel.binding,
                        "export": sel.export,
                    }),
                );
            }
        }
        if !op_map.is_empty() {
            actor_grants.insert(actor_name.clone(), Value::Object(op_map));
        }
    }

    let package = Package {
        schema_version: 1,
        contracts: BTreeMap::from([(contract_digest, doc_contract)]),
        bindings: BTreeMap::from([(BINDING_ID.to_owned(), manifest)]),
    };

    let approval: boundary::Policy = serde_json::from_value(json!({
        "schema_version": 2,
        "bindings": {
            BINDING_ID: {
                "digest": checked_binding.digest(),
                "delivery": Delivery::Runtime,
                "trust": Trust::ConfinedWasm,
                "exports": approval_exports
            }
        },
        "actors": actor_grants
    }))
    .map_err(|_| Error::Schema)?;

    Ok((package, approval))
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
