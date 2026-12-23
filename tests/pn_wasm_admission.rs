use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use wodget::{
    artifacts::Artifacts,
    boundary::admission as boundary,
    check::Policy,
    parser,
    providers::neutral::{
        Error,
        abi::{Delivery, InstanceScope, Trust},
        admission::{self, Inputs, Package},
        binding::{self, Configuration, Export, Manifest},
        contract::{self, Contract, Direction, EffectFamily, Kind, Limits, Operation, Port, Type},
        fetch_profile::{
            self, Execution, Reason, Report, SES_ASSUMPTIONS, Status, WASM_ASSUMPTIONS,
        },
    },
    web::profile::Profile,
};

const PURE_WASM_SOURCE: &str = r#"app "Pure WASM" {
 layout workspace;
 capability fetch_items query(text) -> text;
 actor main {
  uses fetch_items;
  state query_text:text="hello";
  state answer:text="";
  action go() {
   await settled result=fetch_items(query_text);
   match(result) {
    Returned(value)=>{set answer=value;}
    Failed(failure)=>{set answer="failed";}
    Cancelled=>{set answer="cancelled";}
    Unknown(receipt)=>{set answer="unknown";}
   }
  }
  view { <section><button on:click={go()}>Read</button><p>{answer}</p></section> }
 }
}"#;

const MIXED_SOURCE: &str = r#"app "Mixed WASM and JS" {
 layout workspace;
 capability fetch_items query(text) -> text;
 capability save_note mutation(text) -> text;
 actor main {
  uses fetch_items, save_note;
  state query_text:text="hello";
  state answer:text="";
  action go() {
   await settled result=fetch_items(query_text);
   match(result) {
    Returned(value)=>{set answer=value;}
    Failed(failure)=>{set answer="failed";}
    Cancelled=>{set answer="cancelled";}
    Unknown(receipt)=>{set answer="unknown";}
   }
  }
  action save() {
   await settled result=save_note(query_text);
   match(result) {
    Returned(value)=>{set answer=value;}
    Failed(failure)=>{set answer="failed";}
    Cancelled=>{set answer="cancelled";}
    Unknown(receipt)=>{set answer="unknown";}
   }
  }
  view { <section><button on:click={go()}>Read</button><button on:click={save()}>Save</button><p>{answer}</p></section> }
 }
}"#;

fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn hash_char(ch: char) -> String {
    ch.to_string().repeat(64)
}

fn transport_contract(op_name: &str, kind: Kind) -> Contract {
    Contract {
        schema_version: 1,
        abi: "pn2".into(),
        codec: "pn_value1".into(),
        schemas: BTreeMap::new(),
        operations: BTreeMap::from([(
            op_name.into(),
            Operation {
                kind,
                input: Type::Text,
                output: Type::Text,
                ports: vec![
                    Port {
                        id: "pn.identity".into(),
                        direction: Direction::Ingress,
                        family: EffectFamily::Identity,
                        schema: Type::Text,
                    },
                    Port {
                        id: "pn.completion".into(),
                        direction: Direction::Ingress,
                        family: EffectFamily::Completion,
                        schema: Type::Bool,
                    },
                    Port {
                        id: "wire.request".into(),
                        direction: Direction::Egress,
                        family: EffectFamily::Transport,
                        schema: Type::Text,
                    },
                    Port {
                        id: "wire.response".into(),
                        direction: Direction::Ingress,
                        family: EffectFamily::Transport,
                        schema: Type::Text,
                    },
                ],
                limits: Limits::default(),
                errors: "host_failure1".into(),
                retry: "no_automatic_retry".into(),
            },
        )]),
    }
}

fn port_grants_for(
    contract: &Contract,
    op_name: &str,
    audience: &str,
    dest: &str,
) -> BTreeMap<String, boundary::PortGrant> {
    contract.operations[op_name]
        .ports
        .iter()
        .map(|p| {
            let (aud, dst, plan) = if p.family == EffectFamily::Transport {
                (audience.to_owned(), dest.to_owned(), hash_char('c'))
            } else {
                (
                    "current_invocation".to_owned(),
                    "host:invocation".to_owned(),
                    hash_char('b'),
                )
            };
            (
                p.id.clone(),
                boundary::PortGrant {
                    direction: p.direction,
                    family: p.family,
                    audience: aud,
                    destination: dst,
                    plan_digest: plan,
                },
            )
        })
        .collect()
}

struct ManifestSpec<'a> {
    id: &'a str,
    contract_digest: &'a str,
    export_name: &'a str,
    op_name: &'a str,
    ports: BTreeMap<String, boundary::PortGrant>,
    delivery: Delivery,
    trust: Trust,
    source_digest: Option<String>,
    allowed_imports: Vec<String>,
}

fn make_manifest(spec: ManifestSpec<'_>) -> Manifest {
    Manifest {
        schema_version: 1,
        id: spec.id.into(),
        abi: "pn2".into(),
        codec: "pn_value1".into(),
        delivery: spec.delivery,
        trust: spec.trust,
        instance_scope: InstanceScope::Invocation,
        implementation_digest: hash_char('a'),
        source_digest: spec.source_digest,
        allowed_imports: spec.allowed_imports,
        configuration: Configuration {
            contract_digest: spec.contract_digest.into(),
            schema: Type::Bool,
            custody: json!("browser"),
            value: json!({"tag": "bool", "value": false}),
        },
        exports: BTreeMap::from([(
            spec.export_name.into(),
            Export {
                contract_digest: spec.contract_digest.into(),
                operation: spec.op_name.into(),
                ports: spec.ports,
            },
        )]),
    }
}

fn pure_wasm_fixture(
    delivery: Delivery,
    wasm_bytes: &[u8],
    allowed_imports: Vec<String>,
) -> (Package, Policy, boundary::Policy) {
    let c = transport_contract("list", Kind::Query);
    let checked_c = contract::validate(c.clone()).unwrap();
    let cid = checked_c.digest();
    let ports = port_grants_for(&c, "list", "items-api", "https://items.invalid/api");
    let manifest = make_manifest(ManifestSpec {
        id: "cap.wasm_gateway",
        contract_digest: &cid,
        export_name: "list",
        op_name: "list",
        ports: ports.clone(),
        delivery,
        trust: Trust::ConfinedWasm,
        source_digest: Some(sha256_hex(wasm_bytes)),
        allowed_imports,
    });
    let checked_b = binding::validate(
        manifest.clone(),
        &BTreeMap::from([(cid.clone(), checked_c)]),
    )
    .unwrap();
    let package = Package {
        schema_version: 1,
        contracts: BTreeMap::from([(cid.clone(), c)]),
        bindings: BTreeMap::from([("cap.wasm_gateway".into(), manifest)]),
    };
    let policy = Policy::from_value(json!({
        "schema_version": 3,
        "data": {},
        "capabilities": {},
        "actors": {
            "main": {"reads": [], "uses": ["fetch_items"]}
        },
        "operations": {
            "fetch_items": {
                "kind": "query",
                "input": "text",
                "output": "text",
                "binding": "items_binding"
            }
        },
        "providers": {
            "items_binding": {
                "transport": "neutral",
                "configuration": {"binding": "cap.wasm_gateway", "export": "list"}
            }
        }
    }))
    .unwrap();
    let approval = boundary::Policy {
        schema_version: boundary::SCHEMA_VERSION,
        relays: vec![],
        bindings: BTreeMap::from([(
            "cap.wasm_gateway".into(),
            boundary::BindingGrant {
                digest: checked_b.digest().into(),
                delivery,
                trust: Trust::ConfinedWasm,
                exports: BTreeMap::from([(
                    "list".into(),
                    boundary::ExportGrant {
                        contract_digest: cid,
                        operation: "list".into(),
                        kind: Kind::Query,
                        limits: Limits::default(),
                        ports,
                    },
                )]),
            },
        )]),
        actors: BTreeMap::from([(
            "main".into(),
            BTreeMap::from([(
                "fetch_items".into(),
                boundary::UseGrant {
                    binding: "cap.wasm_gateway".into(),
                    export: "list".into(),
                },
            )]),
        )]),
    };
    (package, policy, approval)
}

fn mixed_wasm_and_js_fixture(
    wasm_bytes: &[u8],
    allowed_imports: Vec<String>,
) -> (Package, Policy, boundary::Policy) {
    let query_c = transport_contract("list", Kind::Query);
    let checked_q = contract::validate(query_c.clone()).unwrap();
    let qid = checked_q.digest();
    let q_ports = port_grants_for(&query_c, "list", "items-api", "https://items.invalid/api");

    let mut_c = transport_contract("save", Kind::Mutation);
    let checked_m = contract::validate(mut_c.clone()).unwrap();
    let mid = checked_m.digest();
    let m_ports = port_grants_for(&mut_c, "save", "notes-api", "https://notes.invalid/api");

    let contracts = BTreeMap::from([(qid.clone(), checked_q), (mid.clone(), checked_m)]);

    let wasm_manifest = make_manifest(ManifestSpec {
        id: "cap.wasm_gateway",
        contract_digest: &qid,
        export_name: "list",
        op_name: "list",
        ports: q_ports.clone(),
        delivery: Delivery::Runtime,
        trust: Trust::ConfinedWasm,
        source_digest: Some(sha256_hex(wasm_bytes)),
        allowed_imports,
    });
    let js_manifest = make_manifest(ManifestSpec {
        id: "cap.js_host",
        contract_digest: &mid,
        export_name: "save",
        op_name: "save",
        ports: m_ports.clone(),
        delivery: Delivery::Runtime,
        trust: Trust::TrustedHost,
        source_digest: None,
        allowed_imports: vec![],
    });
    let checked_wasm = binding::validate(wasm_manifest.clone(), &contracts).unwrap();
    let checked_js = binding::validate(js_manifest.clone(), &contracts).unwrap();

    let package = Package {
        schema_version: 1,
        contracts: BTreeMap::from([(qid.clone(), query_c), (mid.clone(), mut_c)]),
        bindings: BTreeMap::from([
            ("cap.wasm_gateway".into(), wasm_manifest),
            ("cap.js_host".into(), js_manifest),
        ]),
    };
    let policy = Policy::from_value(json!({
        "schema_version": 3,
        "data": {},
        "capabilities": {},
        "actors": {
            "main": {"reads": [], "uses": ["fetch_items", "save_note"]}
        },
        "operations": {
            "fetch_items": {
                "kind": "query",
                "input": "text",
                "output": "text",
                "binding": "items_binding"
            },
            "save_note": {
                "kind": "mutation",
                "input": "text",
                "output": "text",
                "binding": "notes_binding"
            }
        },
        "providers": {
            "items_binding": {
                "transport": "neutral",
                "configuration": {"binding": "cap.wasm_gateway", "export": "list"}
            },
            "notes_binding": {
                "transport": "neutral",
                "configuration": {"binding": "cap.js_host", "export": "save"}
            }
        }
    }))
    .unwrap();
    let approval = boundary::Policy {
        schema_version: boundary::SCHEMA_VERSION,
        relays: vec![],
        bindings: BTreeMap::from([
            (
                "cap.wasm_gateway".into(),
                boundary::BindingGrant {
                    digest: checked_wasm.digest().into(),
                    delivery: Delivery::Runtime,
                    trust: Trust::ConfinedWasm,
                    exports: BTreeMap::from([(
                        "list".into(),
                        boundary::ExportGrant {
                            contract_digest: qid,
                            operation: "list".into(),
                            kind: Kind::Query,
                            limits: Limits::default(),
                            ports: q_ports,
                        },
                    )]),
                },
            ),
            (
                "cap.js_host".into(),
                boundary::BindingGrant {
                    digest: checked_js.digest().into(),
                    delivery: Delivery::Runtime,
                    trust: Trust::TrustedHost,
                    exports: BTreeMap::from([(
                        "save".into(),
                        boundary::ExportGrant {
                            contract_digest: mid,
                            operation: "save".into(),
                            kind: Kind::Mutation,
                            limits: Limits::default(),
                            ports: m_ports,
                        },
                    )]),
                },
            ),
        ]),
        actors: BTreeMap::from([(
            "main".into(),
            BTreeMap::from([
                (
                    "fetch_items".into(),
                    boundary::UseGrant {
                        binding: "cap.wasm_gateway".into(),
                        export: "list".into(),
                    },
                ),
                (
                    "save_note".into(),
                    boundary::UseGrant {
                        binding: "cap.js_host".into(),
                        export: "save".into(),
                    },
                ),
            ]),
        )]),
    };
    (package, policy, approval)
}

#[test]
fn trust_confined_wasm_serde_and_predicates_are_backwards_compatible() {
    assert_eq!(
        serde_json::to_string(&Trust::TrustedHost).unwrap(),
        "\"trusted_host\""
    );
    assert_eq!(
        serde_json::to_string(&Trust::ConfinedAdapter).unwrap(),
        "\"confined_adapter\""
    );
    assert_eq!(
        serde_json::to_string(&Trust::ConfinedWasm).unwrap(),
        "\"confined_wasm\""
    );
    assert_eq!(
        serde_json::from_str::<Trust>("\"confined_wasm\"").unwrap(),
        Trust::ConfinedWasm
    );
    assert!(!Trust::TrustedHost.requires_source_digest());
    assert!(Trust::ConfinedAdapter.requires_source_digest());
    assert!(Trust::ConfinedWasm.requires_source_digest());
    assert!(!Trust::TrustedHost.is_confined_wasm());
    assert!(!Trust::ConfinedAdapter.is_confined_wasm());
    assert!(Trust::ConfinedWasm.is_confined_wasm());
}

#[test]
fn confined_wasm_binding_validation_pins_digest_and_enforces_allowed_imports() {
    let c = transport_contract("list", Kind::Query);
    let checked_c = contract::validate(c.clone()).unwrap();
    let cid = checked_c.digest();
    let contracts = BTreeMap::from([(cid.clone(), checked_c)]);
    let ports = port_grants_for(&c, "list", "items-api", "https://items.invalid/api");
    let wasm_digest = sha256_hex(b"\0asm\x01\0\0\0");

    // 1. ConfinedWasm accepts both Runtime and Bundled when source_digest is pinned,
    //    defaulting allowed_imports to [] (zero ambient imports) and omitting it from canonical JSON.
    for delivery in [Delivery::Runtime, Delivery::Bundled] {
        let m = make_manifest(ManifestSpec {
            id: "cap.wasm_gateway",
            contract_digest: &cid,
            export_name: "list",
            op_name: "list",
            ports: ports.clone(),
            delivery,
            trust: Trust::ConfinedWasm,
            source_digest: Some(wasm_digest.clone()),
            allowed_imports: vec![],
        });
        let checked = binding::validate(m.clone(), &contracts).unwrap();
        assert!(checked.manifest().allowed_imports.is_empty());
        let json_str = serde_json::to_string(checked.manifest()).unwrap();
        assert!(!json_str.contains("allowed_imports"));
        let reparsed = binding::parse(&json_str, &contracts).unwrap();
        assert_eq!(reparsed.digest(), checked.digest());
    }

    // 2. Explicit allowed_imports changes binding_digest deterministically.
    let base = make_manifest(ManifestSpec {
        id: "cap.wasm_gateway",
        contract_digest: &cid,
        export_name: "list",
        op_name: "list",
        ports: ports.clone(),
        delivery: Delivery::Runtime,
        trust: Trust::ConfinedWasm,
        source_digest: Some(wasm_digest.clone()),
        allowed_imports: vec![],
    });
    let with_imports = make_manifest(ManifestSpec {
        id: "cap.wasm_gateway",
        contract_digest: &cid,
        export_name: "list",
        op_name: "list",
        ports: ports.clone(),
        delivery: Delivery::Runtime,
        trust: Trust::ConfinedWasm,
        source_digest: Some(wasm_digest.clone()),
        allowed_imports: vec![
            "wasi_snapshot_preview1.proc_exit".into(),
            "wasi_snapshot_preview1:fd_write".into(),
        ],
    });
    let d_base = binding::validate(base.clone(), &contracts).unwrap();
    let d_imports = binding::validate(with_imports.clone(), &contracts).unwrap();
    assert_ne!(d_base.digest(), d_imports.digest());
    assert_eq!(d_imports.manifest().allowed_imports.len(), 2);

    // 3. Missing or invalid .wasm source_digest is rejected with Error::Identity.
    for bad_digest in [None, Some("not-a-sha256".into()), Some("A".repeat(64))] {
        let mut bad = base.clone();
        bad.source_digest = bad_digest;
        assert_eq!(
            binding::validate(bad, &contracts).err(),
            Some(Error::Identity)
        );
    }

    // 4. Invalid or duplicate allowed_imports are rejected with Error::Schema.
    let too_long = "a".repeat(wodget::limits::provider_identifier_bytes() + 1);
    for bad_list in [
        vec!["".into()],
        vec!["env fetch".into()],
        vec!["env<fetch>".into()],
        vec!["env\nfetch".into()],
        vec![too_long],
        vec![
            "wasi_snapshot_preview1.proc_exit".into(),
            "wasi_snapshot_preview1.proc_exit".into(),
        ],
    ] {
        let mut bad = base.clone();
        bad.allowed_imports = bad_list;
        assert_eq!(
            binding::validate(bad, &contracts).err(),
            Some(Error::Schema)
        );
    }

    // 4b. Exceeding provider_declarations() in allowed_imports is rejected with Error::Budget.
    let mut too_many = base.clone();
    too_many.allowed_imports = (0..=wodget::limits::provider_declarations())
        .map(|i| format!("wasi.fn_{i}"))
        .collect();
    assert_eq!(
        binding::validate(too_many, &contracts).err(),
        Some(Error::Budget)
    );

    // 5. Non-WASM bindings reject allowed_imports in BOTH validate() and parse() (even when []).
    for (trust, src_digest) in [
        (Trust::TrustedHost, None),
        (Trust::ConfinedAdapter, Some(wasm_digest.clone())),
    ] {
        let mut m = make_manifest(ManifestSpec {
            id: "cap.non_wasm",
            contract_digest: &cid,
            export_name: "list",
            op_name: "list",
            ports: ports.clone(),
            delivery: Delivery::Runtime,
            trust,
            source_digest: src_digest.clone(),
            allowed_imports: vec!["wasi_snapshot_preview1.proc_exit".into()],
        });
        assert_eq!(
            binding::validate(m.clone(), &contracts).err(),
            Some(Error::Schema)
        );

        m.allowed_imports.clear();
        let mut raw_json: Value = serde_json::to_value(&m).unwrap();
        assert!(raw_json.get("allowed_imports").is_none());
        // Valid without allowed_imports:
        assert!(binding::parse(&raw_json.to_string(), &contracts).is_ok());
        // Rejected when explicitly set to [] in JSON on non-WASM binding:
        raw_json["allowed_imports"] = json!([]);
        assert_eq!(
            binding::parse(&raw_json.to_string(), &contracts).err(),
            Some(Error::Schema)
        );
        // Rejected when explicitly set to non-empty in JSON on non-WASM binding:
        raw_json["allowed_imports"] = json!(["env.memory"]);
        assert_eq!(
            binding::parse(&raw_json.to_string(), &contracts).err(),
            Some(Error::Schema)
        );
    }
}

#[test]
fn pure_confined_wasm_passes_full_admission_and_verified_effect_plan() {
    for delivery in [Delivery::Runtime, Delivery::Bundled] {
        let (package, policy, approval) = pure_wasm_fixture(
            delivery,
            b"\0asm\x01\0\0\0gateway",
            vec!["wasi_snapshot_preview1.proc_exit".into()],
        );
        let raw_pkg = serde_json::to_string(&package).unwrap();
        let inputs = Inputs::parse(&raw_pkg).unwrap();
        let program = parser::parse(PURE_WASM_SOURCE).unwrap();
        let checked =
            admission::check(&program, &policy, Profile::Uix1, &inputs, &approval).unwrap();

        assert_eq!(checked.bindings().len(), 1);
        let admitted = &checked.bindings()["cap.wasm_gateway"];
        assert_eq!(admitted.manifest().trust, Trust::ConfinedWasm);
        assert_eq!(
            admitted.manifest().allowed_imports,
            vec!["wasi_snapshot_preview1.proc_exit".to_owned()]
        );

        let artifacts = checked.inspection_artifacts();
        let reqs: Value =
            serde_json::from_str(&artifacts.files["capabilities.requirements.json"]).unwrap();
        assert_eq!(reqs["operations"][0]["trust"], json!("confined_wasm"));
        let fetch_plan: Value =
            serde_json::from_str(&artifacts.files["capabilities.fetch-plan.json"]).unwrap();
        assert_eq!(fetch_plan["model"], json!("actor-fetch-model-v1"));
        assert_eq!(fetch_plan["operations"], json!(1));
        assert_eq!(fetch_plan["transport_ports"], json!(2));
        assert_eq!(fetch_plan["declared_sha256"], fetch_plan["approved_sha256"]);
    }
}

#[test]
fn mixed_confined_wasm_and_trusted_host_pass_independent_admission_and_reject_mutations() {
    let wasm_bytes = b"\0asm\x01\0\0\0mixed-gateway";
    let (package, policy, approval) =
        mixed_wasm_and_js_fixture(wasm_bytes, vec!["wasi_snapshot_preview1.proc_exit".into()]);
    let program = parser::parse(MIXED_SOURCE).unwrap();
    let pkg_json = serde_json::to_string(&package).unwrap();
    let inputs = Inputs::validate(package).unwrap();
    let checked = admission::check(&program, &policy, Profile::Uix1, &inputs, &approval).unwrap();

    assert_eq!(checked.bindings().len(), 2);
    assert_eq!(
        checked.bindings()["cap.wasm_gateway"].manifest().trust,
        Trust::ConfinedWasm
    );
    assert_eq!(
        checked.bindings()["cap.js_host"].manifest().trust,
        Trust::TrustedHost
    );

    let artifacts = checked.inspection_artifacts();
    let fetch_plan: Value =
        serde_json::from_str(&artifacts.files["capabilities.fetch-plan.json"]).unwrap();
    assert_eq!(fetch_plan["operations"], json!(2));
    assert_eq!(fetch_plan["transport_ports"], json!(4));
    assert_eq!(fetch_plan["declared_sha256"], fetch_plan["approved_sha256"]);

    // Mutation 1: operator approves TrustedHost or ConfinedAdapter while manifest declares ConfinedWasm -> rejected.
    for wrong_trust in [Trust::TrustedHost, Trust::ConfinedAdapter] {
        let mut bad_approval = approval.clone();
        bad_approval
            .bindings
            .get_mut("cap.wasm_gateway")
            .unwrap()
            .trust = wrong_trust;
        assert!(
            admission::check(&program, &policy, Profile::Uix1, &inputs, &bad_approval).is_err()
        );
    }

    // Mutation 2: tampered .wasm source_digest (changes binding_digest) without updating operator approval -> rejected.
    let (mut tampered_pkg, _, _) =
        mixed_wasm_and_js_fixture(wasm_bytes, vec!["wasi_snapshot_preview1.proc_exit".into()]);
    tampered_pkg
        .bindings
        .get_mut("cap.wasm_gateway")
        .unwrap()
        .source_digest = Some(sha256_hex(b"\0asm\x01\0\0\0TAMPERED"));
    let tampered_inputs = Inputs::validate(tampered_pkg).unwrap();
    assert!(
        admission::check(
            &program,
            &policy,
            Profile::Uix1,
            &tampered_inputs,
            &approval
        )
        .is_err()
    );

    // Mutation 3: tampered allowed_imports without updating operator approval -> rejected.
    let (mut tampered_imports_pkg, _, _) =
        mixed_wasm_and_js_fixture(wasm_bytes, vec!["wasi_snapshot_preview1.proc_exit".into()]);
    tampered_imports_pkg
        .bindings
        .get_mut("cap.wasm_gateway")
        .unwrap()
        .allowed_imports
        .push("env.fetch".into());
    let tampered_imports_inputs = Inputs::validate(tampered_imports_pkg).unwrap();
    assert!(
        admission::check(
            &program,
            &policy,
            Profile::Uix1,
            &tampered_imports_inputs,
            &approval
        )
        .is_err()
    );

    // Mutation 4: tampered transport destination on JS capability -> rejected.
    let mut bad_dest = approval.clone();
    bad_dest
        .bindings
        .get_mut("cap.js_host")
        .unwrap()
        .exports
        .get_mut("save")
        .unwrap()
        .ports
        .get_mut("wire.request")
        .unwrap()
        .destination = "https://evil.invalid/steal".into();
    assert!(admission::check(&program, &policy, Profile::Uix1, &inputs, &bad_dest).is_err());

    // Mutation 5: missing actor grant for save_note -> rejected.
    let mut missing_grant = approval.clone();
    missing_grant
        .actors
        .get_mut("main")
        .unwrap()
        .remove("save_note");
    assert!(admission::check(&program, &policy, Profile::Uix1, &inputs, &missing_grant).is_err());

    // Mutation 6: non-WASM binding in package JSON carrying explicit allowed_imports: [] -> rejected by Inputs::parse.
    let mut bad_pkg_json: Value = serde_json::from_str(&pkg_json).unwrap();
    bad_pkg_json["bindings"]["cap.js_host"]["allowed_imports"] = json!([]);
    assert_eq!(
        Inputs::parse(&bad_pkg_json.to_string()).err(),
        Some(Error::Schema)
    );
}

#[test]
fn wasm_fetch_profile_classifies_pure_wasm_applicable_and_mixed_wasm_js_ineligible() {
    let wasm_bytes = b"\0asm\x01\0\0\0profile-gateway";

    // A. Pure ConfinedWasm -> ApplicableConditional (zero SES required!) for both WasmEmbed & WasmStandalone.
    let (pure_pkg, pure_pol, pure_app) = pure_wasm_fixture(
        Delivery::Runtime,
        wasm_bytes,
        vec!["wasi_snapshot_preview1.proc_exit".into()],
    );
    let pure_program = parser::parse(PURE_WASM_SOURCE).unwrap();
    let pure_inputs = Inputs::validate(pure_pkg).unwrap();
    let pure_checked = admission::check(
        &pure_program,
        &pure_pol,
        Profile::Uix1,
        &pure_inputs,
        &pure_app,
    )
    .unwrap();

    for exec in [Execution::WasmEmbed, Execution::WasmStandalone] {
        let cls = fetch_profile::classify_wasm_checked(&pure_checked, exec).unwrap();
        assert_eq!(cls.scope, fetch_profile::SCOPE_WASM);
        assert_eq!(cls.execution, exec);
        assert_eq!(cls.status, Status::ApplicableConditional);
        assert!(cls.reasons.is_empty());
        assert!(!cls.ses_required);
        assert_eq!(
            cls.isolation_mechanism,
            "wasm_linear_memory_and_import_table_check"
        );
        assert_eq!(cls.broker, "fetch_broker_wasm.wasm");
        assert_eq!(
            cls.assumptions,
            WASM_ASSUMPTIONS
                .iter()
                .map(|s| (*s).to_owned())
                .collect::<Vec<_>>()
        );

        // Build full report with a matching source-pin fixture to verify ApplicableConditional round-trip.
        let mut bundle = Artifacts {
            limits: Default::default(),
            files: BTreeMap::from([
                ("dom-shell.mjs".into(), "export function mount(){}".into()),
                ("manifest.json".into(), "{}".into()),
            ]),
            binary_files: BTreeMap::new(),
            warnings: vec![],
        };
        let emitted = fetch_profile::emit_wasm(&pure_checked, exec, &mut bundle).unwrap();
        let parsed = Report::parse(&bundle.files[fetch_profile::FILE]).unwrap();
        assert_eq!(parsed.scope, fetch_profile::SCOPE_WASM);
        assert_eq!(parsed.execution, exec);
        assert!(!parsed.reasons.contains(&Reason::TrustedProvider));
        assert!(!parsed.reasons.contains(&Reason::IncompatibleTrust));
        assert!(!parsed.reasons.contains(&Reason::UnmappedHost));
        assert!(!parsed.reasons.contains(&Reason::LegacyTransport));
        assert_eq!(
            parsed.providers["cap.wasm_gateway"].trust,
            Trust::ConfinedWasm
        );
        assert_eq!(
            parsed.providers["cap.wasm_gateway"].allowed_imports,
            vec!["wasi_snapshot_preview1.proc_exit".to_owned()]
        );

        // With matching pins -> ApplicableConditional; with mismatched pins -> Incomplete (SourceInventory).
        let matching_pins = json!({
            "schema_version": 1,
            "normalization": "utf8-crlf-to-lf",
            "sources": emitted.compiler_sources,
        })
        .to_string();
        let clean_report =
            fetch_profile::build_wasm_report(&pure_checked, exec, &bundle, Some(&matching_pins))
                .unwrap();
        assert_eq!(clean_report.status, Status::ApplicableConditional);
        assert!(clean_report.reasons.is_empty());
        let reparsed = Report::parse(&serde_json::to_string(&clean_report).unwrap()).unwrap();
        assert_eq!(reparsed.status, Status::ApplicableConditional);

        let mismatched_report =
            fetch_profile::build_wasm_report(&pure_checked, exec, &bundle, Some("{}")).unwrap();
        assert_eq!(mismatched_report.status, Status::Incomplete);
        assert_eq!(
            mismatched_report.reasons.into_iter().collect::<Vec<_>>(),
            vec![Reason::SourceInventory]
        );
    }

    // Rejects non-WASM execution modes in WASM helpers.
    for non_wasm in [Execution::EmbedSes, Execution::Static] {
        assert!(fetch_profile::classify_wasm_checked(&pure_checked, non_wasm).is_err());
        assert!(
            fetch_profile::classify_wasm_trusts(non_wasm, [Trust::ConfinedWasm], [], false)
                .is_err()
        );
    }

    // B. Mixed ConfinedWasm + TrustedHost (injected JS) -> Ineligible + Reason::TrustedProvider (honest claim hygiene!).
    let (mixed_pkg, mixed_pol, mixed_app) = mixed_wasm_and_js_fixture(wasm_bytes, vec![]);
    let mixed_program = parser::parse(MIXED_SOURCE).unwrap();
    let mixed_inputs = Inputs::validate(mixed_pkg).unwrap();
    let mixed_checked = admission::check(
        &mixed_program,
        &mixed_pol,
        Profile::Uix1,
        &mixed_inputs,
        &mixed_app,
    )
    .unwrap();

    let mixed_cls =
        fetch_profile::classify_wasm_checked(&mixed_checked, Execution::WasmEmbed).unwrap();
    assert_eq!(mixed_cls.status, Status::Ineligible);
    assert!(mixed_cls.reasons.contains(&Reason::TrustedProvider));
    assert!(!mixed_cls.ses_required);
    assert!(mixed_cls.claim_summary.contains("trusted_host"));

    let mut mixed_bundle = Artifacts {
        limits: Default::default(),
        files: BTreeMap::from([("dom-shell.mjs".into(), "export function mount(){}".into())]),
        binary_files: BTreeMap::new(),
        warnings: vec![],
    };
    let mixed_emitted =
        fetch_profile::emit_wasm(&mixed_checked, Execution::WasmEmbed, &mut mixed_bundle).unwrap();
    assert_eq!(mixed_emitted.status, Status::Ineligible);
    assert!(mixed_emitted.reasons.contains(&Reason::TrustedProvider));
    let matching_pins = json!({
        "schema_version": 1,
        "normalization": "utf8-crlf-to-lf",
        "sources": mixed_emitted.compiler_sources,
    })
    .to_string();
    let mixed_pinned = fetch_profile::build_wasm_report(
        &mixed_checked,
        Execution::WasmEmbed,
        &mixed_bundle,
        Some(&matching_pins),
    )
    .unwrap();
    assert_eq!(mixed_pinned.status, Status::Ineligible);
    assert!(mixed_pinned.reasons.contains(&Reason::TrustedProvider));
    assert!(Report::parse(&serde_json::to_string(&mixed_pinned).unwrap()).is_ok());

    // C. Excluded trust/host/transport combinations in classify_wasm_trusts.
    let ses_in_wasm = fetch_profile::classify_wasm_trusts(
        Execution::WasmEmbed,
        [Trust::ConfinedWasm, Trust::ConfinedAdapter],
        [],
        false,
    )
    .unwrap();
    assert_eq!(ses_in_wasm.status, Status::Ineligible);
    assert!(ses_in_wasm.reasons.contains(&Reason::IncompatibleTrust));

    let fetch_host_adapter = fetch_profile::classify_wasm_trusts(
        Execution::WasmEmbed,
        [Trust::ConfinedWasm],
        [Some("session_info")],
        false,
    )
    .unwrap();
    assert_eq!(fetch_host_adapter.status, Status::Ineligible);
    assert!(fetch_host_adapter.reasons.contains(&Reason::UnmappedHost));

    let fetch_free_hosts = fetch_profile::classify_wasm_trusts(
        Execution::WasmStandalone,
        [Trust::ConfinedWasm],
        [Some("focus"), Some("timer_once"), Some("canvas_points")],
        false,
    )
    .unwrap();
    assert_eq!(fetch_free_hosts.status, Status::ApplicableConditional);

    let legacy_tx =
        fetch_profile::classify_wasm_trusts(Execution::WasmEmbed, [Trust::ConfinedWasm], [], true)
            .unwrap();
    assert_eq!(legacy_tx.status, Status::Ineligible);
    assert!(legacy_tx.reasons.contains(&Reason::LegacyTransport));
}

#[test]
fn report_parse_rejects_forged_or_inconsistent_wasm_and_ses_profiles() {
    let wasm_bytes = b"\0asm\x01\0\0\0forged-check";
    let (mixed_pkg, mixed_pol, mixed_app) = mixed_wasm_and_js_fixture(wasm_bytes, vec![]);
    let mixed_program = parser::parse(MIXED_SOURCE).unwrap();
    let mixed_inputs = Inputs::validate(mixed_pkg).unwrap();
    let mixed_checked = admission::check(
        &mixed_program,
        &mixed_pol,
        Profile::Uix1,
        &mixed_inputs,
        &mixed_app,
    )
    .unwrap();
    let mut bundle = Artifacts {
        limits: Default::default(),
        files: BTreeMap::from([("dom-shell.mjs".into(), "export function mount(){}".into())]),
        binary_files: BTreeMap::new(),
        warnings: vec![],
    };
    let report =
        fetch_profile::emit_wasm(&mixed_checked, Execution::WasmEmbed, &mut bundle).unwrap();
    let base: Value = serde_json::to_value(&report).unwrap();

    // 1. Forged: claim ApplicableConditional while TrustedHost is present.
    let mut forged = base.clone();
    forged["status"] = json!("applicable_conditional");
    forged["reasons"] = json!([]);
    assert!(Report::parse(&forged.to_string()).is_err());

    // 2. Forged: ConfinedAdapter in WASM without IncompatibleTrust reason.
    let mut forged_ses_cap = base.clone();
    forged_ses_cap["providers"]["cap.js_host"]["trust"] = json!("confined_adapter");
    forged_ses_cap["providers"]["cap.js_host"]["source_sha256"] = json!(hash_char('9'));
    forged_ses_cap["status"] = json!("applicable_conditional");
    forged_ses_cap["reasons"] = json!([]);
    assert!(Report::parse(&forged_ses_cap.to_string()).is_err());

    // 3. Forged: ConfinedWasm missing source_sha256.
    let mut missing_src = base.clone();
    missing_src["providers"]["cap.wasm_gateway"]["source_sha256"] = Value::Null;
    assert!(Report::parse(&missing_src.to_string()).is_err());

    // 4. Forged: allowed_imports attached to TrustedHost provider.
    let mut js_imports = base.clone();
    js_imports["providers"]["cap.js_host"]["allowed_imports"] = json!(["env.memory"]);
    assert!(Report::parse(&js_imports.to_string()).is_err());

    // 5. Forged: scope / execution / assumptions mismatch.
    let mut wrong_scope = base.clone();
    wrong_scope["scope"] = json!(fetch_profile::SCOPE_SES);
    assert!(Report::parse(&wrong_scope.to_string()).is_err());

    let mut wrong_assumptions = base.clone();
    wrong_assumptions["assumptions"] = json!(SES_ASSUMPTIONS);
    assert!(Report::parse(&wrong_assumptions.to_string()).is_err());

    // 6. Forged: SES report carrying ConfinedWasm without IncompatibleTrust.
    let mut wasm_in_ses = base.clone();
    wasm_in_ses["execution"] = json!("embed_ses");
    wasm_in_ses["scope"] = json!(fetch_profile::SCOPE_SES);
    wasm_in_ses["assumptions"] = json!(SES_ASSUMPTIONS);
    wasm_in_ses["providers"]
        .as_object_mut()
        .unwrap()
        .remove("cap.js_host");
    wasm_in_ses["status"] = json!("applicable_conditional");
    wasm_in_ses["reasons"] = json!([]);
    assert!(Report::parse(&wasm_in_ses.to_string()).is_err());
}

#[test]
fn embed_static_still_rejects_confined_wasm() {
    let (pkg, pol, app) = pure_wasm_fixture(Delivery::Runtime, b"\0asm\x01\0\0\0static", vec![]);
    let program = parser::parse(PURE_WASM_SOURCE).unwrap();
    let inputs = Inputs::validate(pkg).unwrap();
    let checked = admission::check(&program, &pol, Profile::Uix1, &inputs, &app).unwrap();
    assert!(wodget::web::embed::emit_static_with_materials(&checked, &BTreeMap::new()).is_err());
}

#[test]
fn wasm_neutral_admission_supports_credential_headers_and_rejects_invalid_headers() {
    use wodget::providers::neutral::plans;
    use wodget::wasm::{WasmEmitOptions, compile_wasm_neutral};

    let origin = "http://127.0.0.1:43721";
    let valid_plan_json = json!({
        "schema_version": 2,
        "family": "transport",
        "audience": "items-api",
        "destination": origin,
        "transport": {
            "origin": origin,
            "path": [{"kind": "literal", "value": "api"}, {"kind": "literal", "value": "invoke"}],
            "query": {},
            "method": "POST",
            "headers": {
                "content-type": { "kind": "fixed", "value": "application/json" }
            },
            "credential_headers": {
                "authorization": 256,
                "x-session-token": 128
            },
            "credentials": "omit",
            "request_bytes": 0,
            "response_bytes": 0,
            "deadline_ms": 5000,
            "evaluator": {
                "schema_version": 1,
                "rules": [
                    {
                        "status": 200,
                        "body_sha256": null,
                        "headers": {},
                        "verdict": "applied",
                        "completion": { "tag": "ok", "variant": null }
                    },
                    {
                        "status": 404,
                        "body_sha256": null,
                        "headers": {},
                        "verdict": "indeterminate",
                        "completion": { "tag": "ok", "variant": null }
                    }
                ]
            }
        }
    });
    let checked_plan = plans::parse(&valid_plan_json.to_string()).expect("valid credential plan");
    let plan_digest = checked_plan.digest().to_owned();

    // Forbidden, uppercase, zero-length, or colliding credential_headers must fail neutral plan validation.
    for bad_creds in [
        json!({ "cookie": 64 }),
        json!({ "sec-fetch-mode": 64 }),
        json!({ "proxy-authorization": 64 }),
        json!({ "Authorization": 64 }),
        json!({ "x-token": 0 }),
        json!({ "content-type": 64 }),
    ] {
        let mut bad = valid_plan_json.clone();
        bad["transport"]["credential_headers"] = bad_creds;
        assert!(
            plans::parse(&bad.to_string()).is_err(),
            "invalid credential_headers must fail plan validation: {bad}"
        );
    }

    let inv_plan = plans::parse(
        r#"{"schema_version":1,"family":"invocation","audience":"current_invocation","destination":"host:invocation"}"#,
    )
    .unwrap();
    let inv_digest = inv_plan.digest().to_owned();

    let c = transport_contract("list", Kind::Query);
    let checked_c = contract::validate(c.clone()).unwrap();
    let cid = checked_c.digest();
    let ports = BTreeMap::from([
        (
            "pn.identity".to_owned(),
            boundary::PortGrant {
                direction: Direction::Ingress,
                family: EffectFamily::Identity,
                audience: "current_invocation".into(),
                destination: "host:invocation".into(),
                plan_digest: inv_digest.clone(),
            },
        ),
        (
            "pn.completion".to_owned(),
            boundary::PortGrant {
                direction: Direction::Ingress,
                family: EffectFamily::Completion,
                audience: "current_invocation".into(),
                destination: "host:invocation".into(),
                plan_digest: inv_digest,
            },
        ),
        (
            "wire.request".to_owned(),
            boundary::PortGrant {
                direction: Direction::Egress,
                family: EffectFamily::Transport,
                audience: "items-api".into(),
                destination: origin.into(),
                plan_digest: plan_digest.clone(),
            },
        ),
        (
            "wire.response".to_owned(),
            boundary::PortGrant {
                direction: Direction::Ingress,
                family: EffectFamily::Transport,
                audience: "items-api".into(),
                destination: origin.into(),
                plan_digest: plan_digest.clone(),
            },
        ),
    ]);
    let wasm_bytes = b"\0asm\x01\0\0\0cred-wasm";
    let manifest = make_manifest(ManifestSpec {
        id: "cap.wasm_gateway",
        contract_digest: &cid,
        export_name: "list",
        op_name: "list",
        ports: ports.clone(),
        delivery: Delivery::Runtime,
        trust: Trust::ConfinedWasm,
        source_digest: Some(sha256_hex(wasm_bytes)),
        allowed_imports: vec![],
    });
    let checked_b = binding::validate(
        manifest.clone(),
        &BTreeMap::from([(cid.clone(), checked_c)]),
    )
    .unwrap();
    let inputs = Inputs::validate(Package {
        schema_version: 1,
        contracts: BTreeMap::from([(cid.clone(), c)]),
        bindings: BTreeMap::from([("cap.wasm_gateway".into(), manifest)]),
    })
    .unwrap();
    let policy = Policy::from_value(json!({
        "schema_version": 3,
        "data": {},
        "capabilities": {},
        "actors": { "main": {"reads": [], "uses": ["fetch_items"]} },
        "operations": {
            "fetch_items": {
                "kind": "query",
                "input": "text",
                "output": "text",
                "binding": "items_binding"
            }
        },
        "providers": {
            "items_binding": {
                "transport": "neutral",
                "configuration": {"binding": "cap.wasm_gateway", "export": "list"}
            }
        }
    }))
    .unwrap();
    let approval = boundary::Policy {
        schema_version: boundary::SCHEMA_VERSION,
        relays: vec![],
        bindings: BTreeMap::from([(
            "cap.wasm_gateway".into(),
            boundary::BindingGrant {
                digest: checked_b.digest().into(),
                delivery: Delivery::Runtime,
                trust: Trust::ConfinedWasm,
                exports: BTreeMap::from([(
                    "list".into(),
                    boundary::ExportGrant {
                        contract_digest: cid,
                        operation: "list".into(),
                        kind: Kind::Query,
                        limits: Limits::default(),
                        ports,
                    },
                )]),
            },
        )]),
        actors: BTreeMap::from([(
            "main".into(),
            BTreeMap::from([(
                "fetch_items".into(),
                boundary::UseGrant {
                    binding: "cap.wasm_gateway".into(),
                    export: "list".into(),
                },
            )]),
        )]),
    };

    let bundle = compile_wasm_neutral(
        PURE_WASM_SOURCE,
        &policy,
        Profile::Uix1,
        &inputs,
        &approval,
        &WasmEmitOptions {
            neutral_plans: BTreeMap::from([(plan_digest.clone(), checked_plan)]),
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile_wasm_neutral must admit v2 complete-profile plan with credential_headers");

    let slot = bundle.manifest.op_to_slot["fetch_items"];
    let route = &bundle.manifest.routes[slot];
    assert_eq!(route.request_bytes, 0);
    assert_eq!(route.response_bytes, 0);
    assert_eq!(route.plan_digest.as_deref(), Some(plan_digest.as_str()));
    assert_eq!(
        route.credential_headers,
        BTreeMap::from([
            ("authorization".to_owned(), 256),
            ("x-session-token".to_owned(), 128),
        ])
    );
    assert!(
        !bundle.manifest_json.contains("Bearer "),
        "manifest.json must never contain credential values"
    );
}
