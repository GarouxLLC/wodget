//! Compiler-generated MCP resources and prompts derived directly from compiler metadata tables.

use crate::{
    backends::wasm::{DOM_VOCAB_ABI_VERSION, WFRM_ABI_VERSION, WIR_VERSION},
    check::POLICY_SCHEMA_VERSION,
    flow_contract::{AdapterEffect, Code as FlowCode, HostEffect, host_adapter_effect},
    ide::{
        dom_vocab::{all_html_tags, all_svg_tags},
        symbols::COMPILER_VERSION,
        types::IdeError,
    },
    providers::host::HostAdapter,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use wodget_dom_vocab::{HTML_VOID_ELEMENTS, URL_ATTRS};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResourceDescriptor {
    pub uri: String,
    pub name: String,
    pub description: String,
    pub mime_type: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResourceContent {
    pub uri: String,
    pub mime_type: String,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PromptDescriptor {
    pub name: String,
    pub description: String,
    pub arguments: Vec<PromptArgument>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PromptArgument {
    pub name: String,
    pub description: String,
    pub required: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PromptMessage {
    pub role: String,
    pub content: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PromptTemplate {
    pub name: String,
    pub description: String,
    pub messages: Vec<PromptMessage>,
}

struct ErrorEntry {
    code: &'static str,
    category: &'static str,
    cause: &'static str,
    remediation: &'static str,
}

const ERROR_CATALOG: &[ErrorEntry] = &[
    ErrorEntry {
        code: "PARSE",
        category: "syntax",
        cause: "Malformed Wodget syntax, unexpected token, or unterminated block.",
        remediation: "Check matching braces, semicolons, and valid top-level declarations.",
    },
    ErrorEntry {
        code: "TYPE",
        category: "typecheck",
        cause: "Expression or initializer type does not match the declared target type.",
        remediation: "Align field, state, or operation argument types with their declarations.",
    },
    ErrorEntry {
        code: "AUTHORITY",
        category: "isolation",
        cause: "Actor reads a store or invokes a capability not declared in its `reads`/`uses` grants or policy.",
        remediation: "Declare the store in `reads` or capability in `uses` and mirror it in policy.json.",
    },
    ErrorEntry {
        code: "POLICY",
        category: "policy",
        cause: "Malformed policy JSON, duplicate key, or unknown field.",
        remediation: "Validate policy JSON against schema_version 3 using `describe_policy`.",
    },
    ErrorEntry {
        code: "POLICY_VERSION",
        category: "policy",
        cause: "Policy schema_version is not 3.",
        remediation: "Set `\"schema_version\": 3` and remove legacy label-era fields.",
    },
    ErrorEntry {
        code: "DOM_TAG_DISALLOWED",
        category: "dom_vocab",
        cause: "View template uses a tag outside the closed HTML/SVG allowlist.",
        remediation: "Query `query_dom_vocab` for admitted tags and replace the disallowed element.",
    },
    ErrorEntry {
        code: "FLOW_CONTRACT_VIOLATION",
        category: "flow_contract",
        cause: "A restricted source reaches a forbidden or non-allowed outward sink.",
        remediation: "Call `explain_flow_violation` to inspect the witness chain and break the flow or narrow `allow_only`.",
    },
    ErrorEntry {
        code: "FLOW_CONTRACT_UNRESOLVED",
        category: "flow_contract",
        cause: "A contract node references a missing input site, capability, port, or field path.",
        remediation: "Call `list_flow_endpoints` to copy exact valid endpoint IDs and paths.",
    },
    ErrorEntry {
        code: "FLOW_CONTRACT_INVALID",
        category: "flow_contract",
        cause: "Flow contract JSON violates schema_version 1/2 structure or identifier rules.",
        remediation: "Check the RFC 6901 pointer in the message and verify endpoint kinds.",
    },
    ErrorEntry {
        code: "FLOW_CONTRACT_INCOMPLETE",
        category: "flow_contract",
        cause: "Flow graph or solver exceeded operational bounds (fail-closed).",
        remediation: "Simplify flow paths or raise limits explicitly where appropriate.",
    },
    ErrorEntry {
        code: "FLOW_CONTRACT_REQUIRED",
        category: "flow_contract",
        cause: "Analysis required a non-empty flow contract, but none or an empty contract was provided.",
        remediation: "Provide a schema_version 2 flow contract with at least one `forbid` or `allow_only` rule.",
    },
    ErrorEntry {
        code: "INPUT_SITE",
        category: "flow_contract",
        cause: "Invalid `input=\"...\"` declaration on a view element.",
        remediation: "Use a lowercase identifier on a native control with a binding/event or host view.",
    },
    ErrorEntry {
        code: "MODULE_NOT_FOUND",
        category: "modules",
        cause: "Imported relative module path does not exist in the workspace.",
        remediation: "Verify the relative `./` or `../` path and `.wodget` extension.",
    },
    ErrorEntry {
        code: "MODULE_CYCLE",
        category: "modules",
        cause: "Circular import chain across workspace modules.",
        remediation: "Extract shared types or helpers into an acyclic leaf module.",
    },
];

/// Available synthetic example names for `wodget://examples/{name}`.
pub const EXAMPLE_NAMES: &[&str] = &[
    "hello",
    "crm",
    "plan-review",
    "document-editor",
    "sankey",
    "layout-slots",
];

/// Lists all compiler-generated MCP resources.
pub fn list_resources() -> Vec<ResourceDescriptor> {
    let mut resources = vec![
        ResourceDescriptor {
            uri: "wodget://docs/builtins".into(),
            name: "Wodget builtins".into(),
            description: "Free call signatures, callback bindings and language profiles.".into(),
            mime_type: "application/json".into(),
        },
        ResourceDescriptor {
            uri: "wodget://docs/overview".into(),
            name: "Wodget Language Overview".into(),
            description: "Syntax, web-uix-1 profile, actors, stores, layout slots, and combinators.".into(),
            mime_type: "text/markdown".into(),
        },
        ResourceDescriptor {
            uri: "wodget://docs/flow-contracts".into(),
            name: "Flow Contracts v2 Reference".into(),
            description: "schema_version 2 grammar: forbid, allow_only, allow_lists, grouped from, capability_occurrence.".into(),
            mime_type: "text/markdown".into(),
        },
        ResourceDescriptor {
            uri: "wodget://docs/dom-vocabulary".into(),
            name: "Closed DOM Vocabulary Reference".into(),
            description: "Live summary generated from wodget-dom-vocab.".into(),
            mime_type: "text/markdown".into(),
        },
        ResourceDescriptor {
            uri: "wodget://docs/capabilities".into(),
            name: "Capabilities and Host Adapters".into(),
            description: "ConfinedWasm Tier 1 and OP_SYNC_HOST Tier 2 adapter catalog.".into(),
            mime_type: "text/markdown".into(),
        },
        ResourceDescriptor {
            uri: "wodget://errors/index".into(),
            name: "Compiler Error Catalog".into(),
            description: "Stable compiler, DOM-vocab, and flow-contract diagnostic codes.".into(),
            mime_type: "application/json".into(),
        },
    ];
    for &name in EXAMPLE_NAMES {
        resources.push(ResourceDescriptor {
            uri: format!("wodget://examples/{name}"),
            name: format!("Synthetic Example: {name}"),
            description: format!("Self-contained local synthetic `{name}` Wodget example."),
            mime_type: "application/json".into(),
        });
    }
    resources
}

/// Reads a compiler-generated MCP resource by URI.
pub fn read_resource(uri: &str) -> Result<ResourceContent, IdeError> {
    if uri == "wodget://docs/builtins" {
        let calls: Vec<_> = crate::language::calls::ALL.iter().filter(|c| c.available(true)).map(|c| serde_json::json!({
            "name": c.name, "signature": c.signature, "callback": c.callback,
            "min_arity": c.min_arity(), "max_arity": c.arity,
            "profiles": if c.available(false) { vec!["web-legacy","web-uix-1"] } else { vec!["web-uix-1"] },
            "reserved_function": {"web-legacy": c.reserved_function(false), "web-uix-1": c.reserved_function(true)},
            "reserved_module": c.reserved_module(),
        })).collect();
        return Ok(ResourceContent {
            uri: uri.into(),
            mime_type: "application/json".into(),
            text: serde_json::json!({"schema_version": 1, "calls": calls}).to_string(),
        });
    }
    if uri == "wodget://docs/overview" {
        return Ok(ResourceContent {
            uri: uri.to_owned(),
            mime_type: "text/markdown".into(),
            text: render_overview_doc(),
        });
    }
    if uri == "wodget://docs/flow-contracts" {
        return Ok(ResourceContent {
            uri: uri.to_owned(),
            mime_type: "text/markdown".into(),
            text: render_flow_contracts_doc(),
        });
    }
    if uri == "wodget://docs/dom-vocabulary" {
        return Ok(ResourceContent {
            uri: uri.to_owned(),
            mime_type: "text/markdown".into(),
            text: render_dom_vocab_doc(),
        });
    }
    if uri == "wodget://docs/capabilities" {
        return Ok(ResourceContent {
            uri: uri.to_owned(),
            mime_type: "text/markdown".into(),
            text: render_capabilities_doc(),
        });
    }
    if uri == "wodget://errors/index" {
        let mut entries: Vec<serde_json::Value> = ERROR_CATALOG
            .iter()
            .map(|e| {
                serde_json::json!({
                    "code": e.code,
                    "category": e.category,
                    "cause": e.cause,
                    "remediation": e.remediation,
                    "uri": format!("wodget://errors/{}", e.code),
                })
            })
            .collect();
        for &code in FlowCode::ALL {
            let name = code.name();
            if !ERROR_CATALOG.iter().any(|e| e.code == name) {
                entries.push(serde_json::json!({
                    "code": name,
                    "category": "flow_contract",
                    "cause": format!("Flow-contract diagnostic `{name}`."),
                    "remediation": "Inspect flow contract syntax and endpoints via `check_flow_contract`.",
                    "uri": format!("wodget://errors/{name}"),
                }));
            }
        }
        let text = serde_json::to_string_pretty(&serde_json::json!({
            "compiler_version": COMPILER_VERSION,
            "errors": entries,
        }))
        .unwrap_or_default();
        return Ok(ResourceContent {
            uri: uri.to_owned(),
            mime_type: "application/json".into(),
            text,
        });
    }
    if let Some(code) = uri.strip_prefix("wodget://errors/") {
        if let Some(entry) = ERROR_CATALOG.iter().find(|e| e.code == code) {
            let text = serde_json::to_string_pretty(&serde_json::json!({
                "code": entry.code,
                "category": entry.category,
                "cause": entry.cause,
                "remediation": entry.remediation,
            }))
            .unwrap_or_default();
            return Ok(ResourceContent {
                uri: uri.to_owned(),
                mime_type: "application/json".into(),
                text,
            });
        }
        if let Some(fc) = FlowCode::parse(code) {
            let text = serde_json::to_string_pretty(&serde_json::json!({
                "code": fc.name(),
                "category": "flow_contract",
                "cause": format!("Stable flow-contract diagnostic `{}`.", fc.name()),
                "remediation": "Run `check_flow_contract` and `list_flow_endpoints` to resolve.",
            }))
            .unwrap_or_default();
            return Ok(ResourceContent {
                uri: uri.to_owned(),
                mime_type: "application/json".into(),
                text,
            });
        }
        return Err(IdeError::new(
            "RESOURCE_NOT_FOUND",
            format!("unknown error code `{code}`"),
        ));
    }
    if let Some(name) = uri.strip_prefix("wodget://examples/") {
        let example = synthetic_example(name).ok_or_else(|| {
            IdeError::new(
                "RESOURCE_NOT_FOUND",
                format!(
                    "unknown example `{name}`; available: {}",
                    EXAMPLE_NAMES.join(", ")
                ),
            )
        })?;
        return Ok(ResourceContent {
            uri: uri.to_owned(),
            mime_type: "application/json".into(),
            text: serde_json::to_string_pretty(&example).unwrap_or_default(),
        });
    }

    Err(IdeError::new(
        "RESOURCE_NOT_FOUND",
        format!("unknown resource URI `{uri}`"),
    ))
}

/// Lists built-in MCP prompts.
pub fn list_prompts() -> Vec<PromptDescriptor> {
    vec![PromptDescriptor {
        name: "wodget_build_app".into(),
        description: "Guided Wodget authoring loop using semantic inspection, flow-contract checks, and compile preview.".into(),
        arguments: vec![PromptArgument {
            name: "goal".into(),
            description: "Optional description of the Wodget application or change to build.".into(),
            required: false,
        }],
    }]
}

/// Renders a built-in MCP prompt by name.
pub fn get_prompt(name: &str, args: &BTreeMap<String, String>) -> Result<PromptTemplate, IdeError> {
    if name != "wodget_build_app" {
        return Err(IdeError::new(
            "PROMPT_NOT_FOUND",
            format!("unknown prompt `{name}`"),
        ));
    }
    let goal = args
        .get("goal")
        .map(String::as_str)
        .unwrap_or("Build or update the Wodget workspace application");
    let body = format!(
        "Goal: {goal}\n\n\
         Follow the deterministic Wodget authoring loop:\n\
         1. Inspect the workspace with `workspace_summary` and `describe_policy`.\n\
         2. Check allowed HTML/SVG tags and attributes with `query_dom_vocab` before writing views.\n\
         3. Author or patch `.wodget`, `policy.json` (schema_version {POLICY_SCHEMA_VERSION}), and `flow.contract.json` (schema_version 2).\n\
         4. Run `diagnose` and `check_flow_contract` (using overlays for speculative edits).\n\
         5. For any flow-contract violation, call `explain_flow_violation` to inspect the exact witness hops and apply either a code fix or narrow `allow_only` / `capability_occurrence` entry.\n\
         6. Run `compile_summary` (target: \"wasm\", per_actor_isolation: true) to verify actors, layout slots, relay counts, and `fetch_profile` confinement eligibility."
    );
    Ok(PromptTemplate {
        name: "wodget_build_app".into(),
        description: "Deterministic Wodget build and verification workflow.".into(),
        messages: vec![PromptMessage {
            role: "user".into(),
            content: body,
        }],
    })
}

fn render_overview_doc() -> String {
    format!(
        "# Wodget Language Overview (v{COMPILER_VERSION})\n\n\
         - **Default Profile:** `web-uix-1`\n\
         - **Policy Schema Version:** `{POLICY_SCHEMA_VERSION}`\n\
         - **ABI Versions:** WIR v{WIR_VERSION}, WFRM v{WFRM_ABI_VERSION}, DOM-Vocab v{DOM_VOCAB_ABI_VERSION}\n\n\
         ## Core Constructs\n\
         - `app \"Title\" {{ ... }}` and `module {{ export ... }}` for modular workspaces.\n\
         - `layout workspace {{ ... <actor-slot name=\"slot_id\" /> ... }}` for static shell slots.\n\
         - `data store {{ field: type = initial; }}` for shared stores.\n\
         - `capability cap writes store.field;` and `operation` (`query`/`mutation`/`stream`/`view`).\n\
         - `actor name {{ reads ...; uses ...; state ...; derive ...; action ...; view {{ ... }} }}` and `headless actor`.\n\
         - `component Name {{ prop ...; event ...; slot ...; view {{ ... }} }}`.\n\
         - `record` and `union` algebraic types with exhaustive `match`.\n"
    )
}

fn render_flow_contracts_doc() -> String {
    let effects: Vec<&str> = HostEffect::ALL.iter().map(|e| e.name()).collect();
    let codes: Vec<&str> = FlowCode::ALL.iter().map(|c| c.name()).collect();
    format!(
        "# Wodget Flow Contracts (`schema_version: 2`)\n\n\
         ## Endpoint Kinds\n\
         - Sources: `user_input`, `capability_result` (`result` default, or `port`: `item` | `error` | `terminal`)\n\
         - Sinks: `capability_argument` (with `field_path`), `capability_occurrence`, `host_effect`\n\n\
         ## Host Effects\n\
         `{}`\n\n\
         ## Rules\n\
         - `edges`: `{{ id, from, to, label: \"forbid\" }}`\n\
         - `restrictions`: `{{ id, from: \"src\" | [\"src1\", ...], label: \"allow_only\", allow: [...] | allow_ref: \"list_id\" }}`\n\
         - `allow_lists`: `{{ id, allow: [...] }}`\n\n\
         ## Diagnostic Codes\n\
         `{}`\n",
        effects.join("`, `"),
        codes.join("`, `")
    )
}

fn render_dom_vocab_doc() -> String {
    let html = all_html_tags();
    let svg = all_svg_tags();
    format!(
        "# Closed DOM Vocabulary (ABI v{DOM_VOCAB_ABI_VERSION})\n\n\
         - **HTML tags ({}):** `{}`\n\
         - **SVG tags ({}):** `{}`\n\
         - **HTML void elements:** `{}`\n\
         - **URL attributes:** `{}` (schemes: `http://`, `https://`, or relative)\n\
         - **Reserved attributes:** `data-wodget`, `data-wodget-*`, `data-actor-root`, `data-compartment`, `data-ifc-actor` (`data-wodget-cid` controlled only in `wfrm` / `ssr_adopt`)\n\
         - **Style attribute:** Forbidden in templates/SSR; `--*` custom properties only in `wfrm`\n",
        html.len(),
        html.join("`, `"),
        svg.len(),
        svg.join("`, `"),
        HTML_VOID_ELEMENTS.join("`, `"),
        URL_ATTRS.join("`, `")
    )
}

fn render_capabilities_doc() -> String {
    let mut out = String::from(
        "# Capabilities & Host Adapters\n\n\
         - **Tier 1 (`ConfinedWasm`):** `transport: \"neutral\"` capabilities executed in isolated WASM with brokered imports.\n\
         - **Tier 2 (`OP_SYNC_HOST`):** Built-in `transport: \"host\"` adapters below:\n\n\
         | Adapter | Boundaries | Flow Effect |\n\
         |---|---|---|\n",
    );
    for &adapter in HostAdapter::ALL {
        let eff = match host_adapter_effect(adapter) {
            AdapterEffect::Selectable(e) => format!("host_effect:{}", e.name()),
            AdapterEffect::OutsideContract(r) => format!("outside_contract ({r})"),
            AdapterEffect::NoOutwardEffect => "no_outward_effect".into(),
        };
        out.push_str(&format!(
            "| `{}` | `{}` | {} |\n",
            adapter.name(),
            adapter.boundaries().join(", "),
            eff
        ));
    }
    out
}

fn synthetic_example(name: &str) -> Option<serde_json::Value> {
    match name {
        "hello" => Some(serde_json::json!({
            "name": "hello",
            "app.wodget": "app \"Hello\" {\n  layout workspace;\n  data board { message: text = \"Hi\"; }\n  capability post writes board.message;\n  actor greeter {\n    uses post;\n    state draft: text = \"World\";\n    action send() { invoke post(draft); }\n    view { <section><input input=\"draft\" bind:value={draft}><button on:click={send()}>Send</button></section> }\n  }\n  actor viewer {\n    reads board;\n    view { <p>{board.message}</p> }\n  }\n}\n",
            "policy.json": {
                "schema_version": 3,
                "data": { "board": { "fields": { "message": "text" } } },
                "capabilities": { "post": { "store": "board", "field": "message" } },
                "actors": {
                    "greeter": { "reads": [], "uses": ["post"] },
                    "viewer": { "reads": ["board"], "uses": [] }
                }
            }
        })),
        "layout-slots" => Some(serde_json::json!({
            "name": "layout-slots",
            "app.wodget": "app \"Slots\" {\n  layout workspace { <main><actor-slot name=\"main_slot\" /></main> }\n  data status { label: text = \"Ready\"; }\n  capability set_status writes status.label;\n  headless actor monitor { reads status; derive ok: bool = status.label == \"Ready\"; }\n  actor panel {\n    reads status;\n    uses set_status;\n    action mark() { invoke set_status(\"Done\"); }\n    view in main_slot { <section><p>{status.label}</p><button on:click={mark()}>Done</button></section> }\n  }\n}\n",
            "policy.json": {
                "schema_version": 3,
                "data": { "status": { "fields": { "label": "text" } } },
                "capabilities": { "set_status": { "store": "status", "field": "label" } },
                "actors": {
                    "monitor": { "reads": ["status"], "uses": [] },
                    "panel": { "reads": ["status"], "uses": ["set_status"] }
                }
            }
        })),
        "crm" | "plan-review" | "document-editor" | "sankey" => Some(serde_json::json!({
            "name": name,
            "note": format!("Synthetic minimal starter template for `{name}` (local-only)."),
            "app.wodget": format!(
                "app \"{name}\" {{\n  layout workspace;\n  data items {{ selected: text = \"none\"; }}\n  capability select_item writes items.selected;\n  actor workspace_actor {{\n    reads items;\n    uses select_item;\n    state filter: text = \"\";\n    action pick() {{ invoke select_item(filter); }}\n    view {{ <section><input input=\"filter\" bind:value={{filter}}><button on:click={{pick()}}>Select</button><p>{{items.selected}}</p></section> }}\n  }}\n}}\n"
            ),
            "policy.json": {
                "schema_version": 3,
                "data": { "items": { "fields": { "selected": "text" } } },
                "capabilities": { "select_item": { "store": "items", "field": "selected" } },
                "actors": { "workspace_actor": { "reads": ["items"], "uses": ["select_item"] } }
            }
        })),
        _ => None,
    }
}
