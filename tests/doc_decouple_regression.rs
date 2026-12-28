//! Pre-Stage 6 Deliverable 1 regression suite:
//! verifies zero `doc_engine` / `Type::Document*` / `CAP_DOC_ENGINE` / `actor_doc_call`
//! footprint in `actor-wasm-runtime`, emitted WIR, and `dom-shell.mjs`, and verifies
//! single unified `actor_wasm_runtime.wasm` selection across all bundles.

use std::{
    collections::BTreeSet,
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};
use wasmparser::{ExternalKind, Parser, Payload};
use wodget::{
    check::Policy,
    parser,
    providers::{host::HostAdapter, neutral::doc_markdown},
    source_files,
    wasm::{WasmEmitOptions, compile_wasm, compile_wasm_linked, dom_shell},
    web::profile::Profile,
};

fn locate_or_build_wasm(
    repo_root: &Path,
    env_var: &str,
    crate_dir: &str,
    target: &str,
    wasm_name: &str,
) -> PathBuf {
    if let Some(explicit) = env::var_os(env_var) {
        let p = PathBuf::from(explicit);
        assert!(
            p.is_file(),
            "{env_var} points to missing WASM binary: {}",
            p.display()
        );
        return p;
    }
    let built = repo_root
        .join(crate_dir)
        .join("target")
        .join(target)
        .join("release")
        .join(wasm_name);
    if built.is_file() {
        return built;
    }
    let manifest = repo_root.join(crate_dir).join("Cargo.toml");
    assert!(
        manifest.is_file(),
        "missing {wasm_name} manifest at {}",
        manifest.display()
    );
    let status = Command::new("cargo")
        .args([
            "build",
            "--locked",
            "--release",
            "--target",
            target,
            "--manifest-path",
        ])
        .arg(&manifest)
        .status()
        .unwrap_or_else(|e| panic!("failed to invoke cargo build for {wasm_name}: {e}"));
    assert!(
        status.success(),
        "failed to build {wasm_name} ({target}) from {}",
        manifest.display()
    );
    assert!(
        built.is_file(),
        "cargo build succeeded but {wasm_name} is missing at {}",
        built.display()
    );
    built
}

#[test]
fn actor_wasm_runtime_source_has_zero_doc_engine_footprint() {
    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let rt_dir = repo_root.join("crates/actor-wasm-runtime");
    assert!(
        !rt_dir.join("src/doc_engine.rs").exists(),
        "crates/actor-wasm-runtime/src/doc_engine.rs must be deleted"
    );
    let cargo_toml = fs::read_to_string(rt_dir.join("Cargo.toml")).unwrap();
    assert!(
        !cargo_toml.contains("doc-engine"),
        "actor-wasm-runtime Cargo.toml must not define a doc-engine feature"
    );

    let forbidden = [
        "actor_doc_call",
        "CAP_DOC_ENGINE",
        "DOC_MAX_RETAINED_HANDLES",
        "doc_engine",
    ];
    for entry in fs::read_dir(rt_dir.join("src")).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().and_then(|e| e.to_str()) != Some("rs") {
            continue;
        }
        let text = fs::read_to_string(&path).unwrap();
        let non_comment_code: String = text
            .lines()
            .filter(|line| !line.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n");
        for token in forbidden {
            assert!(
                !non_comment_code.contains(token),
                "{} still references retired token `{token}`",
                path.display()
            );
        }
    }
}

#[test]
fn built_unified_actor_wasm_omits_actor_doc_call_export() {
    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let wasm_path = locate_or_build_wasm(
        repo_root,
        "WODGET_ACTOR_WASM",
        "crates/actor-wasm-runtime",
        "wasm32-wasip1",
        "actor_wasm_runtime.wasm",
    );
    let bytes = fs::read(&wasm_path).unwrap();
    let mut exports = BTreeSet::new();
    for payload in Parser::new(0).parse_all(&bytes) {
        if let Payload::ExportSection(reader) = payload.expect("valid wasm") {
            for exp in reader {
                let exp = exp.expect("valid export");
                if exp.kind == ExternalKind::Func {
                    exports.insert(exp.name.to_owned());
                }
            }
        }
    }
    assert!(
        !exports.contains("actor_doc_call"),
        "unified actor_wasm_runtime.wasm must not export actor_doc_call"
    );
    assert!(
        exports.contains("actor_load_program") && exports.contains("actor_capabilities_flags"),
        "unified actor_wasm_runtime.wasm missing required core exports"
    );
}

#[test]
fn built_doc_markdown_capability_wasm_is_confined_zero_import_abi_v1() {
    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let wasm_path = locate_or_build_wasm(
        repo_root,
        "WODGET_DOC_MARKDOWN_WASM",
        "crates/doc-capabilities",
        "wasm32-unknown-unknown",
        "doc_markdown_v1.wasm",
    );
    let bytes = fs::read(&wasm_path).unwrap();
    let mut imports = Vec::new();
    let mut exports = BTreeSet::new();
    for payload in Parser::new(0).parse_all(&bytes) {
        match payload.expect("valid wasm") {
            Payload::ImportSection(reader) => {
                for imp in reader.into_imports() {
                    let imp = imp.expect("valid import");
                    imports.push(format!("{}.{}", imp.module, imp.name));
                }
            }
            Payload::ExportSection(reader) => {
                for exp in reader {
                    let exp = exp.expect("valid export");
                    exports.insert(exp.name.to_owned());
                }
            }
            _ => {}
        }
    }
    assert!(
        imports.is_empty(),
        "doc_markdown_v1.wasm must have zero host imports, got {imports:?}"
    );
    for required in [
        "memory",
        "cap_abi_version",
        "cap_input_ptr",
        "cap_output_ptr",
        "cap_output_len",
        "cap_start",
        "cap_dispose",
    ] {
        assert!(
            exports.contains(required),
            "doc_markdown_v1.wasm missing ABI v1 export `{required}`"
        );
    }
}

#[test]
fn retired_document_types_and_host_adapters_are_rejected() {
    for retired_adapter in [
        "document_reader",
        "document_reader_v2",
        "document_parse",
        "document_export",
        "editor_command",
        "editor_state",
    ] {
        assert!(
            HostAdapter::parse(retired_adapter).is_none(),
            "retired adapter `{retired_adapter}` must not parse as a HostAdapter"
        );
        let src = r#"app "RetiredAdapter" { layout main; capability p query(text) -> text; actor a { uses p; view { <p>{"ok"}</p> } } }"#;
        let program = parser::parse(src).unwrap();
        let policy_json = format!(
            r#"{{
  "schema_version": 3,
  "data": {{}},
  "capabilities": {{}},
  "providers": {{ "p": {{ "transport": "host", "adapter": "{retired_adapter}" }} }},
  "operations": {{ "p": {{ "kind": "query", "input": "text", "output": "text", "binding": "p" }} }},
  "actors": {{ "a": {{ "reads": [], "uses": ["p"] }} }}
}}"#
        );
        let rejected = match Policy::from_json(&policy_json) {
            Err(_) => true,
            Ok(pol) => wodget::check::check_profile(&program, &pol, Profile::Uix1).is_err(),
        };
        assert!(
            rejected,
            "compiler must reject retired adapter `{retired_adapter}`"
        );
    }

    assert_eq!(
        HostAdapter::parse("document_editor"),
        Some(HostAdapter::DocumentEditor),
        "Tier 2 document_editor host view adapter must remain supported"
    );

    for retired_ty in ["document", "document_value", "doc_text"] {
        let src = format!(
            r#"app "Retired" {{ layout main; record R {{ x: {retired_ty}; }} actor a {{ view {{ <p>{{"ok"}}</p> }} }} }}"#
        );
        // Either parser rejects the retired built-in or treats it as an undefined record type.
        if let Ok(program) = parser::parse(&src) {
            let policy = Policy::from_json(
                r#"{"schema_version":3,"data":{},"capabilities":{},"providers":{},"operations":{},"actors":{"a":{"reads":[],"uses":[]}}}"#,
            )
            .unwrap();
            assert!(
                wodget::check::check_profile(&program, &policy, Profile::Uix1).is_err(),
                "type checker must reject retired built-in type `{retired_ty}`"
            );
        }
    }
}

#[test]
fn unified_actor_runtime_selected_for_plain_reader_and_editor_bundles() {
    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"));

    // 1. Plain app
    let plain_src = r#"app "Plain" { layout workspace; actor a { view { <p>{"ok"}</p> } } }"#;
    let plain_pol = Policy::from_json(
        r#"{"schema_version":3,"data":{},"capabilities":{},"providers":{},"operations":{},"actors":{"a":{"reads":[],"uses":[]}}}"#,
    )
    .unwrap();
    let plain_bundle = compile_wasm(
        plain_src,
        &plain_pol,
        Profile::Legacy,
        &WasmEmitOptions::default(),
    )
    .expect("compile plain app");
    assert_eq!(plain_bundle.manifest.runtime_profile, "core");
    assert_eq!(
        plain_bundle.manifest.runtime.actor_wasm,
        "./actor_wasm_runtime.wasm"
    );
    assert!(!plain_bundle.manifest.dom_shell_features.has_document_editor);

    // 2. Migrated read-only plan-review (ordinary .wodget components over DocDocument records)
    let pr_dir = repo_root.join("examples/plan-review");
    let pr_linked = source_files::load(&pr_dir.join("app.wodget"), Some(repo_root)).unwrap();
    let pr_pol =
        Policy::from_json(&fs::read_to_string(pr_dir.join("policy.json")).unwrap()).unwrap();
    let pr_bundle = compile_wasm_linked(
        &pr_linked,
        &pr_pol,
        Profile::Uix1,
        None,
        &WasmEmitOptions::default(),
    )
    .expect("compile plan-review");
    assert_eq!(pr_bundle.manifest.runtime_profile, "core");
    assert_eq!(
        pr_bundle.manifest.runtime.actor_wasm,
        "./actor_wasm_runtime.wasm"
    );
    assert!(!pr_bundle.manifest.dom_shell_features.has_document_editor);

    // 3. Migrated interactive document-editor (Tier 2 OP_SYNC_HOST view over ordinary DocDocument records)
    let ed_dir = repo_root.join("examples/document-editor");
    let ed_linked = source_files::load(&ed_dir.join("app.wodget"), Some(repo_root)).unwrap();
    let ed_pol =
        Policy::from_json(&fs::read_to_string(ed_dir.join("policy.json")).unwrap()).unwrap();
    let ed_bundle = compile_wasm_linked(
        &ed_linked,
        &ed_pol,
        Profile::Uix1,
        None,
        &WasmEmitOptions::default(),
    )
    .expect("compile document-editor");
    assert_eq!(ed_bundle.manifest.runtime_profile, "core");
    assert_eq!(
        ed_bundle.manifest.runtime.actor_wasm,
        "./actor_wasm_runtime.wasm"
    );
    assert!(ed_bundle.manifest.dom_shell_features.has_document_editor);
    assert!(!ed_bundle.dom_shell_mjs.contains("actor_doc_call"));
    assert!(!ed_bundle.dom_shell_mjs.contains("CAP_DOC_ENGINE"));

    // 4. Full unminified dom-shell has zero doc_engine / actor_doc_call footprint
    let full_shell = dom_shell::emit_all_unminified();
    for retired in [
        "actor_doc_call",
        "CAP_DOC_ENGINE",
        "callDocEngine",
        "document_reader_v2",
        "document_parse",
        "document_export",
    ] {
        assert!(
            !full_shell.contains(retired),
            "dom_shell::emit_all_unminified() must not contain `{retired}`"
        );
    }
}

#[test]
fn tier1_confined_wasm_doc_markdown_compiles_with_local_only_plan_and_unified_runtime() {
    use serde_json::json;
    use sha2::{Digest, Sha256};
    use std::collections::BTreeMap;
    use wodget::{
        boundary::admission as boundary,
        providers::neutral::{
            abi::{Delivery, Trust},
            admission::{Inputs as NeutralInputs, Package as NeutralPackage},
            binding::{self as neutral_binding, Manifest as NeutralManifest},
            contract::{
                self as neutral_contract, Contract as NeutralContract, Limits as NeutralLimits,
            },
            fetch_profile::Status as FetchProfileStatus,
        },
        wasm::compile_wasm_neutral,
    };

    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let wasm_path = locate_or_build_wasm(
        repo_root,
        "WODGET_DOC_MARKDOWN_WASM",
        "crates/doc-capabilities",
        "wasm32-unknown-unknown",
        "doc_markdown_v1.wasm",
    );
    let wasm_bytes = fs::read(&wasm_path).unwrap();
    let wasm_digest = format!("{:x}", Sha256::digest(&wasm_bytes));

    let source = r##"
app "Tier1 Doc Markdown Capability" {
  layout workspace;
  record ParseInput { source: text; format: text; references: bool; }
  record DocWarning { code: text; line: number; column: number; }
  record DocHeading { node: text; level: number; text: text; }
  record DocBlock { id: text; kind: text; level: number; text: text; }
  record DocDocument { blocks: list<DocBlock>; outline: list<DocHeading>; }
  record ParseOutput { document: DocDocument; warnings: list<DocWarning>; omitted_warnings: number; }
  capability parse_md query(ParseInput) -> ParseOutput;
  actor reader {
    uses parse_md;
    state source_text: text = "# Hello";
    resource parsed: ParseOutput = parse_md(ParseInput { source: source_text, format: "markdown", references: true });
    view { <p>{text(length(value_or(parsed.data, ParseOutput { document: DocDocument { blocks: [], outline: [] }, warnings: [], omitted_warnings: 0 }).document.blocks))}</p> }
  }
}
"##;
    let policy = Policy::from_json(
        r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "records": {
    "ParseInput": { "source": "text", "format": "text", "references": "bool" },
    "DocWarning": { "code": "text", "line": "number", "column": "number" },
    "DocHeading": { "node": "text", "level": "number", "text": "text" },
    "DocBlock": { "id": "text", "kind": "text", "level": "number", "text": "text" },
    "DocDocument": { "blocks": { "list": { "record": "DocBlock" } }, "outline": { "list": { "record": "DocHeading" } } },
    "ParseOutput": { "document": { "record": "DocDocument" }, "warnings": { "list": { "record": "DocWarning" } }, "omitted_warnings": "number" }
  },
  "operations": {
    "parse_md": { "kind": "query", "input": { "record": "ParseInput" }, "output": { "record": "ParseOutput" }, "binding": "parse_md" }
  },
  "providers": {
    "parse_md": { "transport": "neutral", "configuration": { "binding": "platform.doc.markdown.v1", "export": "parse_document" } }
  },
  "actors": { "reader": { "reads": [], "uses": ["parse_md"] } }
}"#,
    )
    .unwrap();

    let inv_plan = json!({
        "schema_version": 1,
        "family": "invocation",
        "audience": "current_invocation",
        "destination": "host:invocation"
    });
    let inv_digest = format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&inv_plan).unwrap())
    );

    let doc_contract: NeutralContract = serde_json::from_value(json!({
        "schema_version": 1,
        "abi": "pn2",
        "codec": "pn_value1",
        "schemas": {
            "ParseInput": {
                "kind": "record",
                "fields": {
                    "source": {"kind": "text"},
                    "format": {"kind": "text"},
                    "references": {"kind": "bool"}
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
            "DocHeading": {
                "kind": "record",
                "fields": {
                    "node": {"kind": "text"},
                    "level": {"kind": "number"},
                    "text": {"kind": "text"}
                }
            },
            "DocBlock": {
                "kind": "record",
                "fields": {
                    "id": {"kind": "text"},
                    "kind": {"kind": "text"},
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
            "ParseOutput": {
                "kind": "record",
                "fields": {
                    "document": {"kind": "named", "name": "DocDocument"},
                    "warnings": {"kind": "list", "item": {"kind": "named", "name": "DocWarning"}},
                    "omitted_warnings": {"kind": "number"}
                }
            }
        },
        "operations": {
            "parse_document": {
                "kind": "query",
                "input": {"kind": "named", "name": "ParseInput"},
                "output": {"kind": "named", "name": "ParseOutput"},
                "ports": [
                    {"id": "pn.identity", "direction": "ingress", "family": "identity", "schema": {"kind": "text"}},
                    {"id": "pn.completion", "direction": "ingress", "family": "completion", "schema": {"kind": "bool"}}
                ],
                "limits": NeutralLimits::default(),
                "errors": "host_failure1",
                "retry": "no_automatic_retry"
            }
        }
    }))
    .unwrap();
    let checked_contract = neutral_contract::validate(doc_contract.clone()).unwrap();
    let contract_digest = checked_contract.digest();

    let grants = json!({
        "pn.identity": {
            "direction": "ingress",
            "family": "identity",
            "audience": "current_invocation",
            "destination": "host:invocation",
            "plan_digest": &inv_digest
        },
        "pn.completion": {
            "direction": "ingress",
            "family": "completion",
            "audience": "current_invocation",
            "destination": "host:invocation",
            "plan_digest": &inv_digest
        }
    });
    let manifest: NeutralManifest = serde_json::from_value(json!({
        "schema_version": 1,
        "id": "platform.doc.markdown.v1",
        "abi": "pn2",
        "codec": "pn_value1",
        "delivery": Delivery::Runtime,
        "trust": Trust::ConfinedWasm,
        "instance_scope": "invocation",
        "implementation_digest": &wasm_digest,
        "source_digest": &wasm_digest,
        "allowed_imports": [],
        "configuration": {
            "contract_digest": &contract_digest,
            "schema": {"kind": "bool"},
            "custody": "browser",
            "value": {"tag": "bool", "value": false}
        },
        "exports": {
            "parse_document": {
                "contract_digest": &contract_digest,
                "operation": "parse_document",
                "ports": &grants
            }
        }
    }))
    .unwrap();
    let checked_contracts = BTreeMap::from([(contract_digest.clone(), checked_contract)]);
    let checked_binding = neutral_binding::validate(manifest.clone(), &checked_contracts).unwrap();

    let package = NeutralPackage {
        schema_version: 1,
        contracts: BTreeMap::from([(contract_digest.clone(), doc_contract)]),
        bindings: BTreeMap::from([("platform.doc.markdown.v1".to_owned(), manifest)]),
    };
    let inputs = NeutralInputs::validate(package).expect("validate neutral package");

    let approval: boundary::Policy = serde_json::from_value(json!({
        "schema_version": 2,
        "bindings": {
            "platform.doc.markdown.v1": {
                "digest": checked_binding.digest(),
                "delivery": Delivery::Runtime,
                "trust": Trust::ConfinedWasm,
                "exports": {
                    "parse_document": {
                        "contract_digest": &contract_digest,
                        "operation": "parse_document",
                        "kind": "query",
                        "limits": NeutralLimits::default(),
                        "ports": &grants
                    }
                }
            }
        },
        "actors": {
            "reader": {
                "parse_md": {
                    "binding": "platform.doc.markdown.v1",
                    "export": "parse_document"
                }
            }
        }
    }))
    .unwrap();

    let bundle = compile_wasm_neutral(
        source,
        &policy,
        Profile::Uix1,
        &inputs,
        &approval,
        &WasmEmitOptions {
            embed: true,
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile Tier 1 ConfinedWasm doc_markdown_v1 bundle");
    assert_eq!(bundle.manifest.runtime_profile, "core");
    assert_eq!(
        bundle.manifest.runtime.actor_wasm,
        "./actor_wasm_runtime.wasm"
    );
    assert_eq!(
        bundle.manifest.fetch_profile.status,
        FetchProfileStatus::ApplicableConditional
    );
    assert!(!bundle.dom_shell_mjs.contains("actor_doc_call"));
    assert!(!bundle.dom_shell_mjs.contains("CAP_DOC_ENGINE"));
}

#[test]
fn uix_document_editor_example_binds_doc_markdown_v1_confined_wasm_end_to_end() {
    use sha2::{Digest, Sha256};
    use wodget::wasm::compile_wasm_neutral;

    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let wasm_path = locate_or_build_wasm(
        repo_root,
        "WODGET_DOC_MARKDOWN_WASM",
        "crates/doc-capabilities",
        "wasm32-unknown-unknown",
        "doc_markdown_v1.wasm",
    );
    let wasm_bytes = fs::read(&wasm_path).unwrap();
    let wasm_digest = format!("{:x}", Sha256::digest(&wasm_bytes));

    let source = include_str!("../examples/uix-document-editor.wodget");
    let policy =
        Policy::from_json(include_str!("../examples/uix-document-editor-policy.json")).unwrap();
    let (inputs, approval) =
        doc_markdown::admission_for_policy(&policy, &wasm_digest).expect("doc_markdown admission");
    let bundle = compile_wasm_neutral(
        source,
        &policy,
        Profile::Uix1,
        &inputs,
        &approval,
        &WasmEmitOptions {
            embed: true,
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile examples/uix-document-editor.wodget with doc_markdown_v1.wasm");

    assert_eq!(bundle.manifest.runtime_profile, "core");
    assert_eq!(
        bundle.manifest.runtime.actor_wasm,
        "./actor_wasm_runtime.wasm"
    );
    assert!(bundle.manifest.dom_shell_features.has_document_editor);
    assert!(bundle.manifest.dom_shell_features.has_wasm_caps);
    let doc_cap = bundle
        .manifest
        .capabilities
        .approved
        .iter()
        .find(|c| c.binding == doc_markdown::BINDING_ID)
        .expect("approved platform.doc.markdown.v1 capability");
    assert_eq!(doc_cap.trust, "confined_wasm");
    assert!(doc_cap.allowed_imports.is_empty());
    assert_eq!(doc_cap.source_digest.as_deref(), Some(wasm_digest.as_str()));
    for op in ["parse", "export_doc", "normalize_cmd"] {
        let slot = *bundle
            .manifest
            .op_to_slot
            .get(op)
            .unwrap_or_else(|| panic!("missing route slot for `{op}`"));
        let route = &bundle.manifest.routes[slot];
        assert!(
            route.local_only && route.origin.is_none() && route.method == "NONE",
            "`{op}` must execute via local-only ConfinedWasm (got {:?})",
            route
        );
    }
    let op_ids = doc_markdown::op_ids_for_policy(&policy);
    assert_eq!(op_ids.get("parse"), Some(&doc_markdown::OP_PARSE_DOCUMENT));
    assert_eq!(
        op_ids.get("export_doc"),
        Some(&doc_markdown::OP_EXPORT_DOCUMENT)
    );
    assert_eq!(
        op_ids.get("normalize_cmd"),
        Some(&doc_markdown::OP_NORMALIZE_COMMAND)
    );
}
