//! Local Sankey layout contract shared by explicit bindings and std/charts.
use super::{
    Result,
    admission::Package,
    contract::{Contract, Limits},
};
use crate::{boundary::admission as boundary, check::Policy};
use serde_json::json;

pub const BINDING_ID: &str = "platform.layout.sankey.v1";
pub const EXPORT: &str = "compute_sankey";

pub fn contract() -> Contract {
    serde_json::from_value(json!({
        "schema_version": 1,
        "abi": "pn2",
        "codec": "pn_value1",
        "schemas": {
            "SankeyRawNode": {
                "kind": "record",
                "fields": {
                    "id": {"kind": "text"},
                    "label": {"kind": "text"},
                    "stage": {"kind": "number"},
                    "group": {"kind": "text"}
                }
            },
            "SankeyRawLink": {
                "kind": "record",
                "fields": {
                    "id": {"kind": "text"},
                    "source": {"kind": "text"},
                    "target": {"kind": "text"},
                    "value": {"kind": "number"}
                }
            },
            "SankeyLayoutInput": {
                "kind": "record",
                "fields": {
                    "width": {"kind": "number"},
                    "height": {"kind": "number"},
                    "node_width": {"kind": "number"},
                    "node_padding": {"kind": "number"},
                    "iterations": {"kind": "number"},
                    "nodes": {"kind": "list", "item": {"kind": "named", "name": "SankeyRawNode"}},
                    "links": {"kind": "list", "item": {"kind": "named", "name": "SankeyRawLink"}}
                }
            },
            "SankeyNodeBox": {
                "kind": "record",
                "fields": {
                    "id": {"kind": "text"},
                    "stage": {"kind": "number"},
                    "value": {"kind": "number"},
                    "x": {"kind": "number"},
                    "y": {"kind": "number"},
                    "w": {"kind": "number"},
                    "h": {"kind": "number"},
                    "upstream_ids": {"kind": "list", "item": {"kind": "text"}},
                    "downstream_ids": {"kind": "list", "item": {"kind": "text"}}
                }
            },
            "SankeyLinkRibbon": {
                "kind": "record",
                "fields": {
                    "id": {"kind": "text"},
                    "source": {"kind": "text"},
                    "target": {"kind": "text"},
                    "value": {"kind": "number"},
                    "stroke_width": {"kind": "number"},
                    "y0": {"kind": "number"},
                    "y1": {"kind": "number"},
                    "path_d": {"kind": "text"}
                }
            },
            "SankeyLayoutOutput": {
                "kind": "record",
                "fields": {
                    "nodes": {"kind": "list", "item": {"kind": "named", "name": "SankeyNodeBox"}},
                    "links": {"kind": "list", "item": {"kind": "named", "name": "SankeyLinkRibbon"}}
                }
            }
        },
        "operations": {
            "compute_sankey": {
                "kind": "query",
                "input": {"kind": "named", "name": "SankeyLayoutInput"},
                "output": {"kind": "named", "name": "SankeyLayoutOutput"},
                "ports": [
                    {"id": "pn.identity", "direction": "ingress", "family": "identity", "schema": {"kind": "text"}},
                    {"id": "pn.completion", "direction": "ingress", "family": "completion", "schema": {"kind": "bool"}}
                ],
                "limits": Limits::default(),
                "errors": "host_failure1",
                "retry": "no_automatic_retry"
            }
        }
    }))
    .expect("valid static platform.layout.sankey.v1 contract")
}

pub fn package_and_approval_for_policy(
    policy: &Policy,
    wasm_digest: &str,
) -> Result<(Package, boundary::Policy)> {
    super::local_query::package(BINDING_ID, contract(), policy, wasm_digest)
}
