//! Shared invocation-only approval for built-in zero-import query modules.
use super::{
    Error, Result,
    abi::{Delivery, Trust},
    admission::{self, Package},
    binding::{self, Manifest},
    contract::{self, Contract},
};
use crate::{boundary::admission as boundary, check::Policy, providers::Transport};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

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

pub(crate) fn package(
    binding_id: &str,
    contract: Contract,
    policy: &Policy,
    wasm_digest: &str,
) -> Result<(Package, boundary::Policy)> {
    let checked_contract = contract::validate(contract.clone())?;
    let contract_digest = checked_contract.digest();
    let grants = local_only_grants();

    let mut manifest_exports = serde_json::Map::new();
    let mut approval_exports = serde_json::Map::new();
    for (exp, operation) in &contract.operations {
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
                "limits": operation.limits,
                "ports": &grants,
            }),
        );
    }

    let manifest: Manifest = serde_json::from_value(json!({
        "schema_version": 1,
        "id": binding_id,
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
            if sel.binding == binding_id {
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
        contracts: BTreeMap::from([(contract_digest, contract)]),
        bindings: BTreeMap::from([(binding_id.to_owned(), manifest)]),
    };

    let approval: boundary::Policy = serde_json::from_value(json!({
        "schema_version": 2,
        "bindings": {
            binding_id: {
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
