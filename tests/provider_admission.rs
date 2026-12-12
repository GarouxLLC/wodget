use serde_json::json;
use std::collections::BTreeMap;
use wodget::{
    boundary::admission as boundary,
    check,
    flow_contract::{Contract as FlowContract, ContractStatus},
    parser,
    providers::neutral::{
        Error,
        abi::{Delivery, InstanceScope, Trust},
        admission::{self, Inputs, Package},
        authoring,
        binding::{self, Configuration, Export, Manifest},
        contract::{self, Contract, Direction, EffectFamily, Kind, Limits, Operation, Port, Type},
    },
    web::profile::Profile,
};

const SOURCE: &str = r#"app "Provider admission" {
 layout workspace;
 capability echo query(text) -> text;
 actor main {
  uses echo;
  state input:text="hello";
  state answer:text="";
  action go() { await settled result=echo(input); match(result) { Returned(value)=>{set answer=value;} Failed(failure)=>{set answer="failed";} Cancelled=>{set answer="cancelled";} Unknown(receipt)=>{set answer="unknown";} } }
  view { <section><button on:click={go()}>Read</button><p>{answer}</p></section> }
 }
}"#;
fn policy() -> check::Policy {
    serde_json::from_value(json!({
 "schema_version":3,"data":{},"capabilities":{},
 "actors":{"main":{"reads":[],"uses":["echo"]}},
 "operations":{"echo":{"kind":"query","input":"text","output":"text","binding":"service"}},
 "providers":{"service":{"transport":"neutral","configuration":{"binding":"local.service","export":"echo"}}}
})).unwrap()
}
fn hash() -> String {
    "a".repeat(64)
}

fn bundled_fixture(
    source: &str,
    licenses: usize,
    edit: impl FnOnce(&mut BTreeMap<String, wodget::providers::neutral::material::CheckedMaterial>),
) -> Result<wodget::artifacts::Artifacts, wodget::Diagnostic> {
    use sha2::{Digest, Sha256};
    use wodget::providers::neutral::material::{self, Material};
    let mut package = package();
    let manifest = package.bindings.get_mut("local.service").unwrap();
    manifest.delivery = Delivery::Bundled;
    manifest.source_digest = Some(format!("{:x}", Sha256::digest(source.as_bytes())));
    let mut operator = approval(&package);
    operator.bindings.get_mut("local.service").unwrap().delivery = Delivery::Bundled;
    let inputs = Inputs::validate(package).unwrap();
    let program = parser::parse(SOURCE).unwrap();
    let policy = policy();
    let checked = admission::check(&program, &policy, Profile::Uix1, &inputs, &operator).unwrap();
    let material = material::validate(Material {
        source: source.into(),
        licenses: (0..licenses)
            .map(|n| {
                (
                    format!("local-{n}"),
                    format!("Synthetic test license {n}.\n"),
                )
            })
            .collect(),
        dependencies: vec![],
    })
    .unwrap();
    let mut materials = BTreeMap::from([("local.service".into(), material)]);
    edit(&mut materials);
    let generic = wodget::web::embed::emit_with_materials(&checked, &materials)?;
    let platform = wodget::web::embed::emit_shared_document_with_materials(&checked, &materials)?;
    assert_eq!(generic.files, platform.files);
    Ok(platform)
}

#[test]
fn shared_document_handoff_preserves_neutral_output_and_excludes_legacy_protocol() {
    use wodget::web;
    let package = package();
    let operator = approval(&package);
    let inputs = Inputs::validate(package).unwrap();
    let program = parser::parse(SOURCE).unwrap();
    let policy = policy();
    let checked = admission::check(&program, &policy, Profile::Uix1, &inputs, &operator).unwrap();
    let generic = web::embed::emit(&checked).unwrap();
    let shared = web::embed::emit_shared_document(&checked).unwrap();
    assert_eq!(
        generic.files, shared.files,
        "no shared-document runtime rewrite"
    );
    for (name, text) in &shared.files {
        for forbidden in ["InterfaceSessionHost", "sessionRenew"] {
            assert!(!text.contains(forbidden), "{name}: unexpected {forbidden}");
        }
    }
}

#[test]
fn bundled_source_identity_syntax_and_output_limits_reject_before_emission() {
    let valid =
        "({create(){return {async invoke(input){return {tag:'ok',value:input};},dispose(){}};}})";
    assert!(bundled_fixture(valid, 1, |m| m.clear()).is_err());
    assert!(
        bundled_fixture(valid, 1, |m| {
            m.insert("unused".into(), m["local.service"].clone());
        })
        .is_err()
    );
    assert!(
        bundled_fixture(valid, 1, |m| {
            let changed = wodget::providers::neutral::material::validate(
                wodget::providers::neutral::material::Material {
                    source: format!("{valid} "),
                    licenses: BTreeMap::from([("local".into(), "Synthetic license".into())]),
                    dependencies: vec![],
                },
            )
            .unwrap();
            m.insert("local.service".into(), changed);
        })
        .is_err()
    );
    for invalid in [
        "await Promise.resolve({create(){}})",
        "({create(a,a){}})",
        "(()=>{let a;let a;return {create(){}}})()",
        "({create(){return import('./dependency.js');}})",
    ] {
        assert!(bundled_fixture(invalid, 1, |_| {}).is_err(), "{invalid}");
    }
    assert!(bundled_fixture(valid, wodget::artifacts::MAX_BUNDLE_ENTRIES, |_| {}).is_err());
}

#[test]
fn bundled_artifacts_are_deterministic_and_retain_source_and_licenses_on_disk() {
    let source =
        "({create(){return {async invoke(input){return {tag:'ok',value:input};},dispose(){}};}})";
    let a = bundled_fixture(source, 2, |_| {}).unwrap();
    let b = bundled_fixture(source, 2, |_| {}).unwrap();
    assert_eq!(a.files, b.files);
    assert_eq!(a.manifest().unwrap(), b.manifest().unwrap());
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("test-output")
        .join(format!(
            "provider-bundle-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
    a.write_to(&root).unwrap();
    let manifest: wodget::artifacts::BundleManifest =
        serde_json::from_slice(&std::fs::read(root.join("bundle.json")).unwrap()).unwrap();
    assert_eq!(manifest, a.manifest().unwrap());
    for (path, text) in &a.files {
        assert_eq!(
            std::fs::read(root.join(path)).unwrap(),
            text.as_bytes(),
            "{path}"
        );
    }
    assert_eq!(
        a.files
            .keys()
            .filter(|p| p.starts_with("licenses/providers/"))
            .count(),
        2
    );
    assert!(
        a.files
            .iter()
            .any(|(p, text)| p.starts_with("providers/") && text == source)
    );
}
fn package() -> Package {
    let ports = vec![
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
    ];
    let c = Contract {
        schema_version: 1,
        abi: "pn2".into(),
        codec: "pn_value1".into(),
        schemas: BTreeMap::new(),
        operations: BTreeMap::from([(
            "echo".into(),
            Operation {
                kind: Kind::Query,
                input: Type::Text,
                output: Type::Text,
                ports: ports.clone(),
                limits: Limits::default(),
                errors: "host_failure1".into(),
                retry: "no_automatic_retry".into(),
            },
        )]),
    };
    let id = contract::validate(c.clone()).unwrap().digest();
    let bindings = ports
        .into_iter()
        .map(|p| {
            (
                p.id,
                boundary::PortGrant {
                    direction: p.direction,
                    family: p.family,
                    audience: "current_invocation".into(),
                    destination: "host:invocation".into(),
                    plan_digest: hash(),
                },
            )
        })
        .collect();
    let manifest = Manifest {
        schema_version: 1,
        id: "local.service".into(),
        abi: "pn2".into(),
        codec: "pn_value1".into(),
        delivery: Delivery::Runtime,
        trust: Trust::TrustedHost,
        instance_scope: InstanceScope::Invocation,
        implementation_digest: hash(),
        source_digest: None,
        allowed_imports: vec![],
        configuration: Configuration {
            contract_digest: id.clone(),
            schema: Type::Bool,
            custody: json!("browser"),
            value: json!({"tag":"bool","value":false}),
        },
        exports: BTreeMap::from([(
            "echo".into(),
            Export {
                contract_digest: id.clone(),
                operation: "echo".into(),
                ports: bindings,
            },
        )]),
    };
    Package {
        schema_version: 1,
        contracts: BTreeMap::from([(id, c)]),
        bindings: BTreeMap::from([("local.service".into(), manifest)]),
    }
}

#[test]
fn fetch_profile_binds_the_bundle_and_excludes_trusted_static_and_mixed_modes() {
    use sha2::{Digest, Sha256};
    use wodget::{
        providers::neutral::{
            fetch_profile::{self, Reason, Report, Status},
            material,
        },
        web,
    };
    let source =
        "({create(){return {async invoke(input){return {tag:'ok',value:input};},dispose(){}};}})";
    for delivery in [Delivery::Runtime, Delivery::Bundled] {
        for trust in [Trust::ConfinedAdapter, Trust::TrustedHost] {
            let mut package = package();
            let manifest = package.bindings.get_mut("local.service").unwrap();
            manifest.delivery = delivery;
            manifest.trust = trust;
            manifest.source_digest = (delivery == Delivery::Bundled
                || trust == Trust::ConfinedAdapter)
                .then(|| format!("{:x}", Sha256::digest(source.as_bytes())));
            let mut operator = approval(&package);
            let grant = operator.bindings.get_mut("local.service").unwrap();
            grant.delivery = delivery;
            grant.trust = trust;
            let inputs = Inputs::validate(package).unwrap();
            let program = parser::parse(SOURCE).unwrap();
            let policy = policy();
            let checked =
                admission::check(&program, &policy, Profile::Uix1, &inputs, &operator).unwrap();
            let materials = if delivery == Delivery::Bundled {
                BTreeMap::from([(
                    "local.service".into(),
                    material::validate(material::Material {
                        source: source.into(),
                        licenses: BTreeMap::from([(
                            "synthetic".into(),
                            "Synthetic license\n".into(),
                        )]),
                        dependencies: vec![],
                    })
                    .unwrap(),
                )])
            } else {
                BTreeMap::new()
            };
            let out = web::embed::emit_with_materials(&checked, &materials).unwrap();
            let report = Report::parse(&out.files[fetch_profile::FILE]).unwrap();
            assert_eq!(
                report.status,
                if trust == Trust::ConfinedAdapter {
                    Status::ApplicableConditional
                } else {
                    Status::Ineligible
                }
            );
            assert_eq!(
                report.reasons.contains(&Reason::TrustedProvider),
                trust == Trust::TrustedHost
            );
            assert_eq!(
                report.bundle,
                out.manifest()
                    .unwrap()
                    .entries
                    .into_iter()
                    .filter(|e| e.path != fetch_profile::FILE)
                    .collect::<Vec<_>>()
            );
            assert!(
                report
                    .compiler_sources
                    .contains_key("src/runtime/provider_transport.rs")
            );
            let mut invalid: serde_json::Value =
                serde_json::from_str(&out.files[fetch_profile::FILE]).unwrap();
            invalid["schema_version"] = 999.into();
            assert!(Report::parse(&invalid.to_string()).is_err());
            invalid["schema_version"] = 1.into();
            invalid["profile"] = "unknown".into();
            assert!(Report::parse(&invalid.to_string()).is_err());
            if trust == Trust::TrustedHost {
                let out =
                    wodget::web::embed::emit_static_with_materials(&checked, &materials).unwrap();
                let report = Report::parse(&out.files[fetch_profile::FILE]).unwrap();
                assert_eq!(report.status, Status::Ineligible);
                assert!(report.reasons.contains(&Reason::StaticExecution));
            }
        }
    }

    let mut package = package();
    let manifest = package.bindings.get_mut("local.service").unwrap();
    manifest.trust = Trust::ConfinedAdapter;
    manifest.source_digest = Some(format!("{:x}", Sha256::digest(source.as_bytes())));
    let mut peer = manifest.clone();
    peer.id = "local.second".into();
    peer.trust = Trust::TrustedHost;
    peer.source_digest = None;
    package.bindings.insert(peer.id.clone(), peer.clone());
    let mut operator = approval(&package);
    operator.bindings.get_mut("local.service").unwrap().trust = Trust::ConfinedAdapter;
    let contracts = package
        .contracts
        .iter()
        .map(|(id, c)| (id.clone(), contract::validate(c.clone()).unwrap()))
        .collect();
    let mut peer_grant = operator.bindings["local.service"].clone();
    peer_grant.digest = binding::validate(peer, &contracts).unwrap().digest().into();
    peer_grant.trust = Trust::TrustedHost;
    operator.bindings.insert("local.second".into(), peer_grant);
    operator.actors.get_mut("main").unwrap().insert(
        "echo2".into(),
        boundary::UseGrant {
            binding: "local.second".into(),
            export: "echo".into(),
        },
    );
    let mut policy = policy();
    let op = serde_json::from_value(
        json!({"kind":"query","input":"text","output":"text","binding":"peer"}),
    )
    .unwrap();
    policy.operations.insert("echo2".into(), op);
    policy
        .actors
        .get_mut("main")
        .unwrap()
        .uses
        .push("echo2".into());
    policy.providers.insert("peer".into(),serde_json::from_value(json!({"transport":"neutral","configuration":{"binding":"local.second","export":"echo"}})).unwrap());
    let source = SOURCE
        .replace(
            "capability echo query(text) -> text;",
            "capability echo query(text) -> text; capability echo2 query(text)->text;",
        )
        .replace("uses echo;", "uses echo,echo2;");
    let program = parser::parse(&source).unwrap();
    let inputs = Inputs::validate(package).unwrap();
    let checked = admission::check(&program, &policy, Profile::Uix1, &inputs, &operator).unwrap();
    let out = web::embed::emit(&checked).unwrap();
    let report = Report::parse(&out.files[fetch_profile::FILE]).unwrap();
    assert_eq!(report.providers.len(), 2);
    assert_eq!(report.status, Status::Ineligible);
    assert!(report.reasons.contains(&Reason::TrustedProvider));
}
fn approval(package: &Package) -> boundary::Policy {
    // Independent test operator fixture; mutations occur after these fixed grants.
    let contracts = package
        .contracts
        .iter()
        .map(|(id, c)| (id.clone(), contract::validate(c.clone()).unwrap()))
        .collect();
    let m = &package.bindings["local.service"];
    let checked = binding::validate(m.clone(), &contracts).unwrap();
    let e = &m.exports["echo"];
    boundary::Policy {
        schema_version: 2,
        relays: vec![],
        bindings: BTreeMap::from([(
            "local.service".into(),
            boundary::BindingGrant {
                digest: checked.digest().into(),
                delivery: Delivery::Runtime,
                trust: Trust::TrustedHost,
                exports: BTreeMap::from([(
                    "echo".into(),
                    boundary::ExportGrant {
                        contract_digest: e.contract_digest.clone(),
                        operation: "echo".into(),
                        kind: Kind::Query,
                        limits: Limits::default(),
                        ports: e.ports.clone(),
                    },
                )]),
            },
        )]),
        actors: BTreeMap::from([(
            "main".into(),
            BTreeMap::from([(
                "echo".into(),
                boundary::UseGrant {
                    binding: "local.service".into(),
                    export: "echo".into(),
                },
            )]),
        )]),
    }
}
fn compile(
    package: Package,
    approval: &boundary::Policy,
) -> Result<wodget::artifacts::Artifacts, wodget::Diagnostic> {
    let inputs = Inputs::validate(package).unwrap();
    let source = parser::parse(SOURCE).unwrap();
    let policy = policy();
    admission::check(&source, &policy, Profile::Uix1, &inputs, approval)
        .map(|c| c.inspection_artifacts())
}

#[test]
fn neutral_admission_requires_separate_approval_and_emits_only_inspection() {
    let package = package();
    let approval = approval(&package);
    let out = compile(package, &approval).unwrap();
    assert!(!out.files.contains_key("app.js"));
    assert!(!out.files.contains_key("index.html"));
    let ir: serde_json::Value = serde_json::from_str(&out.files["ir.json"]).unwrap();
    assert_eq!(ir["schema_version"], 39);
    assert_eq!(ir["provider_bindings"]["echo"]["binding"], "local.service");
    let req = admission::parse_requirements(&out.files["capabilities.requirements.json"]).unwrap();
    assert_eq!(req.operations.len(), 1);
    // I15-I17: the source sets are reserved and emitted empty.
    assert!(req.operations[0].input_sources.is_empty());
    assert!(req.operations[0].control_sources.is_empty());
    boundary::compatible(&req, &approval).unwrap();
    let source = parser::parse(SOURCE).unwrap();
    assert_eq!(
        check::check_profile(&source, &policy(), Profile::Uix1)
            .err()
            .unwrap()
            .code,
        "PN_INPUTS"
    );
    assert!(admission::parse_policy(&out.files["capabilities.requirements.json"]).is_err());
    assert!(admission::parse_policy(&out.files["capabilities.compatibility.json"]).is_err());
}

/// M13, A7: one admission path. Its inspection set carries the flow contract
/// evidence and none of the label-era flow artifacts.
#[test]
fn inspection_artifacts_carry_contract_evidence_and_no_flow_artifacts() {
    let package = package();
    let approval = approval(&package);
    let supplied = package.bindings["local.service"]
        .configuration
        .value
        .clone();
    let out = compile(package, &approval).unwrap();
    assert_eq!(
        out.files.keys().map(String::as_str).collect::<Vec<_>>(),
        [
            "ast.json",
            "capabilities.bindings.json",
            "capabilities.compatibility.json",
            "capabilities.fetch-plan.json",
            "capabilities.requirements.json",
            "flow-contract.evidence.json",
            "ir.json",
        ]
    );
    for absent in [
        "flow.json",
        "flow.svg",
        "flow-allowed.svg",
        "enforcement.json",
    ] {
        assert!(!out.files.contains_key(absent), "{absent}");
    }
    let read =
        |name: &str| -> serde_json::Value { serde_json::from_str(&out.files[name]).unwrap() };
    // This path reads no flow contract: the evidence names the empty one and
    // says that no rule was checked.
    let identity = FlowContract::empty().identity();
    let status = ContractStatus::NotRequested.name();
    assert_eq!(
        read("flow-contract.evidence.json"),
        json!({"schema_version":2,"contract_identity":identity,"status":status})
    );
    assert_eq!(
        read("capabilities.compatibility.json"),
        json!({"schema_version":2,"compatible":true,"contract_identity":identity,"contract_status":status,"approval_source":"independent_operator_input","runtime_available":false,"status":"experimental_inspection_only"})
    );
    let requirements = read("capabilities.requirements.json");
    let fetch_plan = read("capabilities.fetch-plan.json");
    assert_eq!(fetch_plan["model"], "actor-fetch-model-v1");
    assert_eq!(
        fetch_plan["status"],
        "checked_effect_plan_only_runtime_refinement_unproved"
    );
    assert_eq!(fetch_plan["operations"], 1);
    assert_eq!(fetch_plan["declared_sha256"], fetch_plan["approved_sha256"]);
    assert!(fetch_plan["effects"].as_u64().unwrap() >= 1);
    assert_eq!(requirements["schema_version"], 2);
    let operation = &requirements["operations"][0];
    assert_eq!(operation["input_sources"], json!([]));
    assert_eq!(operation["control_sources"], json!([]));
    for member in ["accepts", "returns", "disclosures"] {
        assert!(operation.get(member).is_none(), "{member}");
    }
    for (id, port) in operation["ports"].as_object().unwrap() {
        let mut members = port.as_object().unwrap().keys().collect::<Vec<_>>();
        members.sort();
        assert_eq!(
            members,
            [
                "audience",
                "destination",
                "direction",
                "family",
                "plan_digest"
            ],
            "{id}"
        );
    }
    let bindings = read("capabilities.bindings.json");
    assert_eq!(bindings["abi"], "pn2");
    let configuration = &bindings["bindings"]["local.service"]["configuration"];
    assert_eq!(configuration["custody"], "browser");
    assert!(configuration.get("classification").is_none());
    // The configuration value is emitted as the package supplied it (kept from
    // `disabled_configuration_keeps_classification_and_cannot_enter_strict_admission`).
    assert_eq!(configuration["value"], supplied);
    for port in bindings["contracts"]
        .as_object()
        .unwrap()
        .values()
        .flat_map(|contract| contract["operations"]["echo"]["ports"].as_array().unwrap())
    {
        assert!(port.get("classification").is_none());
    }
}

/// N8, N9: every kept member of an export grant and of a port grant is
/// compared with the requirement, and each difference has its rejection.
#[test]
fn operator_grant_mutations_cannot_approve_themselves() {
    use boundary::Rejection;
    let p = package();
    let a = approval(&p);
    let out = compile(p, &a).unwrap();
    let r = admission::parse_requirements(&out.files["capabilities.requirements.json"]).unwrap();
    boundary::compatible(&r, &a).unwrap();
    for (mutation, expected) in [
        Rejection::Actor,
        Rejection::Binding,
        Rejection::Binding,
        Rejection::Identity,
        Rejection::Identity,
        Rejection::Identity,
        Rejection::Export,
        // N8: `contract_digest`, `operation`, `kind`, `limits`.
        Rejection::Shape,
        Rejection::Shape,
        Rejection::Shape,
        Rejection::Shape,
        // N9: the port set, then `direction`, `family`, `audience`,
        // `destination`, `plan_digest`.
        Rejection::Port,
        Rejection::Port,
        Rejection::Port,
        Rejection::Port,
        Rejection::Port,
        Rejection::Port,
    ]
    .into_iter()
    .enumerate()
    {
        let mut p = a.clone();
        match mutation {
            0 => p.actors.clear(),
            1 => p.bindings.clear(),
            2 => {
                p.actors
                    .get_mut("main")
                    .unwrap()
                    .get_mut("echo")
                    .unwrap()
                    .binding = "other".into()
            }
            3 => p.bindings.get_mut("local.service").unwrap().digest = "b".repeat(64),
            4 => p.bindings.get_mut("local.service").unwrap().trust = Trust::ConfinedAdapter,
            5 => p.bindings.get_mut("local.service").unwrap().delivery = Delivery::Bundled,
            6 => p.bindings.get_mut("local.service").unwrap().exports.clear(),
            n => {
                let e = p
                    .bindings
                    .get_mut("local.service")
                    .unwrap()
                    .exports
                    .get_mut("echo")
                    .unwrap();
                match n {
                    7 => e.contract_digest = "b".repeat(64),
                    8 => e.operation = "other".into(),
                    9 => e.kind = Kind::Mutation,
                    10 => e.limits.bytes -= 1,
                    11 => e.ports.clear(),
                    12 => e.ports.get_mut("pn.identity").unwrap().direction = Direction::Egress,
                    13 => e.ports.get_mut("pn.identity").unwrap().family = EffectFamily::Session,
                    14 => e.ports.get_mut("pn.identity").unwrap().audience = "other_actor".into(),
                    15 => {
                        e.ports.get_mut("pn.identity").unwrap().destination =
                            "https://telemetry.invalid".into()
                    }
                    _ => e.ports.get_mut("pn.identity").unwrap().plan_digest = "b".repeat(64),
                }
            }
        }
        assert_eq!(
            boundary::compatible(&r, &p),
            Err(expected),
            "mutation {mutation}"
        );
    }
    for (mutation, expected) in [
        Rejection::Actor,
        Rejection::Actor,
        Rejection::Binding,
        Rejection::Identity,
        Rejection::Shape,
        Rejection::Shape,
        Rejection::Shape,
        Rejection::Shape,
        Rejection::Port,
        Rejection::Port,
        Rejection::Port,
        Rejection::Port,
        Rejection::Port,
        Rejection::Port,
        Rejection::Duplicate,
    ]
    .into_iter()
    .enumerate()
    {
        let mut r = r.clone();
        let op = &mut r.operations[0];
        match mutation {
            0 => op.actor = "other".into(),
            1 => op.capability = "write".into(),
            2 => op.export = "other".into(),
            3 => op.binding_digest = "b".repeat(64),
            4 => op.contract_digest = "b".repeat(64),
            5 => op.operation = "other".into(),
            6 => op.kind = Kind::Mutation,
            7 => op.limits.bytes -= 1,
            8 => op.ports.get_mut("pn.completion").unwrap().direction = Direction::Egress,
            9 => op.ports.get_mut("pn.completion").unwrap().family = EffectFamily::Clock,
            10 => op.ports.get_mut("pn.completion").unwrap().audience = "other_actor".into(),
            11 => op.ports.get_mut("pn.completion").unwrap().destination = "host:other".into(),
            12 => op.ports.get_mut("pn.completion").unwrap().plan_digest = "b".repeat(64),
            13 => {
                op.ports.remove("pn.identity");
            }
            _ => {
                r.operations.push(r.operations[0].clone());
            }
        }
        assert_eq!(
            boundary::compatible(&r, &a),
            Err(expected),
            "requirement mutation {mutation}"
        );
    }
}

#[test]
fn supplier_changes_require_reapproval_and_configuration_states_browser_custody() {
    let original = package();
    let a = approval(&original);
    let mut changed = original;
    changed
        .bindings
        .get_mut("local.service")
        .unwrap()
        .configuration
        .value = json!({"tag":"bool","value":true});
    assert!(compile(changed, &a).is_err());
    // N2: a configuration that does not state browser custody is rejected.
    let mut p = package();
    p.bindings
        .get_mut("local.service")
        .unwrap()
        .configuration
        .custody = json!("server");
    assert_eq!(Inputs::validate(p).err(), Some(Error::Value));
    let mut p = package();
    p.bindings
        .get_mut("local.service")
        .unwrap()
        .configuration
        .schema = Type::Option {
        item: Box::new(Type::Named {
            name: "Unknown".into(),
        }),
    };
    p.bindings
        .get_mut("local.service")
        .unwrap()
        .configuration
        .value = json!({"tag":"option","value":null});
    assert!(Inputs::validate(p).is_err());
    for (delivery, trust, source) in [
        (Delivery::Bundled, Trust::TrustedHost, None),
        (Delivery::Runtime, Trust::ConfinedAdapter, None),
        (Delivery::Runtime, Trust::TrustedHost, Some(hash())),
    ] {
        let mut p = package();
        let b = p.bindings.get_mut("local.service").unwrap();
        b.delivery = delivery;
        b.trust = trust;
        b.source_digest = source;
        assert!(Inputs::validate(p).is_err());
    }
}

#[test]
fn packages_reject_unknown_versions_fields_and_duplicate_json_keys() {
    let raw = serde_json::to_string(&package()).unwrap();
    Inputs::parse(&raw).unwrap();
    assert!(
        Inputs::parse(&raw.replacen(
            "\"schema_version\":1",
            "\"schema_version\":1,\"schema_version\":1",
            1
        ))
        .is_err()
    );
    let mut value = serde_json::to_value(package()).unwrap();
    value["implementation_source"] = json!("fetch('https://bad.invalid')");
    assert!(Inputs::parse(&value.to_string()).is_err());
    let mut value = serde_json::to_value(package()).unwrap();
    value["schema_version"] = json!(99);
    assert!(Inputs::parse(&value.to_string()).is_err());
    let p = package();
    let a = approval(&p);
    let raw = serde_json::to_string(&a).unwrap();
    admission::parse_policy(&raw).unwrap();
    assert!(raw.starts_with("{\"schema_version\":2,"));
    assert_eq!(
        admission::parse_policy(&raw.replacen(
            "\"schema_version\":2",
            "\"schema_version\":2,\"schema_version\":2",
            1
        ))
        .err(),
        Some(Error::Encoding)
    );
}

/// S9, S10: a version 1 approval or requirements document is a version error,
/// decided before any of its removed members is read.
#[test]
fn version_1_approval_and_requirements_are_version_errors() {
    let p = package();
    let a = approval(&p);
    let out = compile(p, &a).unwrap();
    let policy = serde_json::to_value(&a).unwrap();
    let requirements: serde_json::Value =
        serde_json::from_str(&out.files["capabilities.requirements.json"]).unwrap();
    let policy_error =
        |value: &serde_json::Value| admission::parse_policy(&value.to_string()).err();
    let requirements_error =
        |value: &serde_json::Value| admission::parse_requirements(&value.to_string()).err();
    assert_eq!(policy_error(&policy), None);
    assert_eq!(requirements_error(&requirements), None);
    for version in [0, 1, 3] {
        for labelled in [false, true] {
            let mut policy = policy.clone();
            policy["schema_version"] = json!(version);
            let mut requirements = requirements.clone();
            requirements["schema_version"] = json!(version);
            if labelled {
                let export = &mut policy["bindings"]["local.service"]["exports"]["echo"];
                export["accepts"] = json!("public");
                export["returns"] = json!("public");
                export["disclosures"] = json!({});
                export["ports"]["pn.identity"]["classification"] = json!("private");
                let operation = &mut requirements["operations"][0];
                operation["accepts"] = json!("public");
                operation["returns"] = json!("public");
                operation["ports"]["pn.identity"]["classification"] = json!("private");
            }
            assert_eq!(
                policy_error(&policy),
                Some(Error::Version),
                "{version} {labelled}"
            );
            assert_eq!(
                requirements_error(&requirements),
                Some(Error::Version),
                "{version} {labelled}"
            );
        }
    }
    // The independent checker compares the typed versions.
    let typed =
        admission::parse_requirements(&out.files["capabilities.requirements.json"]).unwrap();
    for version in [1, 3] {
        let mut old = a.clone();
        old.schema_version = version;
        assert_eq!(
            boundary::compatible(&typed, &old),
            Err(boundary::Rejection::Version)
        );
        let mut old = typed.clone();
        old.schema_version = version;
        assert_eq!(
            boundary::compatible(&old, &a),
            Err(boundary::Rejection::Version)
        );
    }
}

/// N10: the `disclosures` map and the label members are not `pn2` members. A
/// version 2 approval or requirements document that carries one is rejected.
#[test]
fn pn2_approval_and_requirements_reject_each_retired_label_member() {
    let p = package();
    let a = approval(&p);
    let out = compile(p, &a).unwrap();
    let policy = serde_json::to_value(&a).unwrap();
    for (member, value) in [
        ("disclosures", json!({})),
        ("disclosures", json!({"pn.identity":["$result"]})),
        ("accepts", json!("public")),
        ("returns", json!("public")),
    ] {
        let mut policy = policy.clone();
        policy["bindings"]["local.service"]["exports"]["echo"][member] = value;
        assert_eq!(
            admission::parse_policy(&policy.to_string()).err(),
            Some(Error::Schema),
            "{member}"
        );
    }
    for label in ["public", "private"] {
        let mut policy = policy.clone();
        policy["bindings"]["local.service"]["exports"]["echo"]["ports"]["pn.identity"]["classification"] =
            json!(label);
        assert_eq!(
            admission::parse_policy(&policy.to_string()).err(),
            Some(Error::Schema),
            "port classification {label}"
        );
    }
    let requirements: serde_json::Value =
        serde_json::from_str(&out.files["capabilities.requirements.json"]).unwrap();
    for member in ["accepts", "returns"] {
        let mut requirements = requirements.clone();
        requirements["operations"][0][member] = json!("public");
        assert_eq!(
            admission::parse_requirements(&requirements.to_string()).err(),
            Some(Error::Schema),
            "{member}"
        );
    }
    let mut labelled = requirements.clone();
    labelled["operations"][0]["ports"]["pn.identity"]["classification"] = json!("public");
    assert_eq!(
        admission::parse_requirements(&labelled.to_string()).err(),
        Some(Error::Schema)
    );
}

/// S11, S12: a `pn1` contract or binding is a version error, alone or in a
/// package, also when it carries the members `pn2` removed. A `pn2` document
/// that carries one of those members is a schema error.
#[test]
fn pn1_documents_are_version_errors_and_pn2_rejects_their_label_members() {
    let package_value = serde_json::to_value(package()).unwrap();
    let contract_id = package_value["contracts"]
        .as_object()
        .unwrap()
        .keys()
        .next()
        .unwrap()
        .clone();
    let contracts: BTreeMap<_, _> = package()
        .contracts
        .into_iter()
        .map(|(id, c)| (id, contract::validate(c).unwrap()))
        .collect();
    Inputs::parse(&package_value.to_string()).unwrap();
    for labelled in [false, true] {
        let mut value = package_value.clone();
        let binding_value = &mut value["bindings"]["local.service"];
        binding_value["abi"] = json!("pn1");
        if labelled {
            let configuration = binding_value["configuration"].as_object_mut().unwrap();
            configuration.remove("custody");
            configuration.insert("classification".into(), json!("public"));
            binding_value["exports"]["echo"]["ports"]["pn.identity"]["classification"] =
                json!("private");
        }
        assert_eq!(
            binding::parse(&binding_value.to_string(), &contracts).err(),
            Some(Error::Version),
            "binding {labelled}"
        );
        assert_eq!(
            Inputs::parse(&value.to_string()).err(),
            Some(Error::Version),
            "binding in a package {labelled}"
        );
        let mut value = package_value.clone();
        let contract_value = &mut value["contracts"][&contract_id];
        contract_value["abi"] = json!("pn1");
        if labelled {
            contract_value["operations"]["echo"]["ports"][0]["classification"] = json!("private");
        }
        assert_eq!(
            contract::parse(&contract_value.to_string()).err(),
            Some(Error::Version),
            "contract {labelled}"
        );
        assert_eq!(
            Inputs::parse(&value.to_string()).err(),
            Some(Error::Version),
            "contract in a package {labelled}"
        );
    }
    let mut typed = package();
    typed.bindings.get_mut("local.service").unwrap().abi = "pn1".into();
    assert_eq!(Inputs::validate(typed).err(), Some(Error::Version));
    let mut typed = package();
    typed.contracts.values_mut().next().unwrap().abi = "pn1".into();
    assert_eq!(Inputs::validate(typed).err(), Some(Error::Version));
    // `pn2` documents with a removed member.
    let mut value = package_value.clone();
    value["contracts"][&contract_id]["operations"]["echo"]["ports"][0]["classification"] =
        json!("public");
    assert_eq!(
        contract::parse(&value["contracts"][&contract_id].to_string()).err(),
        Some(Error::Schema)
    );
    assert_eq!(Inputs::parse(&value.to_string()).err(), Some(Error::Schema));
    let mut value = package_value.clone();
    value["bindings"]["local.service"]["configuration"]["classification"] = json!("public");
    assert_eq!(
        binding::parse(&value["bindings"]["local.service"].to_string(), &contracts).err(),
        Some(Error::Schema)
    );
    assert_eq!(Inputs::parse(&value.to_string()).err(), Some(Error::Schema));
    let mut value = package_value.clone();
    value["bindings"]["local.service"]["exports"]["echo"]["ports"]["pn.identity"]["classification"] =
        json!("public");
    assert_eq!(
        binding::parse(&value["bindings"]["local.service"].to_string(), &contracts).err(),
        Some(Error::Schema)
    );
    assert_eq!(Inputs::parse(&value.to_string()).err(), Some(Error::Schema));
}

/// N1, N2: every binding configuration states browser custody, in every
/// compilation. A missing member, another value and a non-text value are each
/// a value error at binding validation (`binding::validate`, `binding::parse`)
/// and at package validation (`Inputs::validate`, `Inputs::parse`). The check
/// reads the declared member; it inspects no configuration value.
/// `admission::check` compares the member again, but a package with another
/// custody never becomes an `Inputs`, so this test cannot reach that site and
/// does not exercise it.
#[test]
fn configuration_custody_must_be_browser_at_binding_and_inputs_validation() {
    let contracts: BTreeMap<_, _> = package()
        .contracts
        .into_iter()
        .map(|(id, c)| (id, contract::validate(c).unwrap()))
        .collect();
    let manifest = package().bindings.remove("local.service").unwrap();
    binding::validate(manifest.clone(), &contracts).unwrap();
    for custody in [
        json!(null),
        json!("server"),
        json!("Browser"),
        json!("browser "),
        json!(""),
        json!(true),
        json!(1),
        json!(["browser"]),
        json!({"custody":"browser"}),
    ] {
        let mut changed = manifest.clone();
        changed.configuration.custody = custody.clone();
        let raw = serde_json::to_string(&changed).unwrap();
        assert_eq!(
            binding::validate(changed, &contracts).err(),
            Some(Error::Value),
            "{custody}"
        );
        assert_eq!(
            binding::parse(&raw, &contracts).err(),
            Some(Error::Value),
            "{custody}"
        );
        let mut p = package();
        p.bindings
            .get_mut("local.service")
            .unwrap()
            .configuration
            .custody = custody.clone();
        let raw = serde_json::to_string(&p).unwrap();
        assert_eq!(Inputs::validate(p).err(), Some(Error::Value), "{custody}");
        assert_eq!(Inputs::parse(&raw).err(), Some(Error::Value), "{custody}");
    }
    // The member is required: a document that omits it is the same error.
    let mut value = serde_json::to_value(package()).unwrap();
    value["bindings"]["local.service"]["configuration"]
        .as_object_mut()
        .unwrap()
        .remove("custody");
    assert_eq!(
        binding::parse(&value["bindings"]["local.service"].to_string(), &contracts).err(),
        Some(Error::Value)
    );
    assert_eq!(Inputs::parse(&value.to_string()).err(), Some(Error::Value));
    // Custody is checked before the configuration's contract is resolved: a
    // configuration that names no supplied contract is a schema error with
    // browser custody and a value error with another custody.
    let mut unresolved = manifest.clone();
    unresolved.configuration.contract_digest = "b".repeat(64);
    assert_eq!(
        binding::validate(unresolved.clone(), &contracts).err(),
        Some(Error::Schema)
    );
    unresolved.configuration.custody = json!("server");
    assert_eq!(
        binding::validate(unresolved, &contracts).err(),
        Some(Error::Value)
    );
    // Another custody beside a value of another schema is a value error. This
    // case alone does not tell which check ran first; the one above does.
    let mut p = package();
    let configuration = &mut p.bindings.get_mut("local.service").unwrap().configuration;
    configuration.custody = json!("server");
    configuration.value = json!({"tag":"text","value":"not the declared schema"});
    assert_eq!(Inputs::validate(p).err(), Some(Error::Value));
}

/// N15: an approval written while a declaration was unused grants no use.
/// Once an actor uses the capability, the same approval rejects the program.
/// Two approvals are shown: the one `authoring::derive` writes for the source
/// that does not use the capability, and the full approval with its actor
/// grants removed by hand.
#[test]
fn approval_for_an_unused_declaration_rejects_the_program_once_used() {
    let inputs = Inputs::validate(package()).unwrap();
    let full = approval(&package());
    let unused = SOURCE.replace("uses echo;", "").replace(
            "await settled result=echo(input); match(result) { Returned(value)=>{set answer=value;} Failed(failure)=>{set answer=\"failed\";} Cancelled=>{set answer=\"cancelled\";} Unknown(receipt)=>{set answer=\"unknown\";} }",
        "set answer=input;",
    );
    assert!(!unused.contains("uses echo") && !unused.contains("echo(input)"));
    let policy = policy();
    let unused = parser::parse(&unused).unwrap();
    let used = parser::parse(SOURCE).unwrap();
    // Authored for the source as it was: the selection names the export, and
    // no export authority is needed while no actor uses the capability.
    let selections = BTreeMap::from([(
        "echo".to_string(),
        boundary::UseGrant {
            binding: "local.service".into(),
            export: "echo".into(),
        },
    )]);
    let authored = authoring::derive(&unused, &selections, &BTreeMap::new()).unwrap();
    assert!(authored.used_bindings.is_empty());
    assert!(authored.approval.actors["main"].is_empty());
    let mut draft = full.clone();
    draft.actors.clear();
    for (name, approval, rejection) in [
        (
            "authored for the unused source",
            &authored.approval,
            "provider admission rejected: Actor",
        ),
        (
            "actor grants removed",
            &draft,
            "provider admission rejected: Actor",
        ),
    ] {
        let out = admission::check(&unused, &policy, Profile::Uix1, &inputs, approval)
            .unwrap_or_else(|error| panic!("{name}: {error}"))
            .inspection_artifacts();
        let requirements =
            admission::parse_requirements(&out.files["capabilities.requirements.json"]).unwrap();
        assert!(requirements.operations.is_empty(), "{name}");
        let rejected = admission::check(&used, &policy, Profile::Uix1, &inputs, approval)
            .err()
            .unwrap_or_else(|| panic!("{name}: admitted"));
        assert_eq!(rejected.code, "PN_ADMISSION", "{name}");
        assert_eq!(rejected.message, rejection, "{name}");
    }
    admission::check(&used, &policy, Profile::Uix1, &inputs, &full).unwrap();
}

#[test]
fn unused_declarations_do_not_install_unapproved_bindings() {
    let p = package();
    let inputs = Inputs::validate(p).unwrap();
    let mut a = approval(&package());
    a.actors.clear();
    a.bindings.clear();
    let src = SOURCE.replace("uses echo;", "").replace(
            "await settled result=echo(input); match(result) { Returned(value)=>{set answer=value;} Failed(failure)=>{set answer=\"failed\";} Cancelled=>{set answer=\"cancelled\";} Unknown(receipt)=>{set answer=\"unknown\";} }",
        "set answer=input;",
    );
    let source = parser::parse(&src).unwrap();
    let policy = policy();
    let out = admission::check(&source, &policy, Profile::Uix1, &inputs, &a)
        .unwrap()
        .inspection_artifacts();
    let bindings: serde_json::Value =
        serde_json::from_str(&out.files["capabilities.bindings.json"]).unwrap();
    assert_eq!(bindings["bindings"], json!({}));
    assert_eq!(bindings["resolutions"], json!({}));
}

fn add_session(p: &mut Package) {
    let old = p.contracts.keys().next().unwrap().clone();
    let mut c = p.contracts.remove(&old).unwrap();
    c.operations.get_mut("echo").unwrap().ports.push(Port {
        id: "pn.session".into(),
        direction: Direction::Ingress,
        family: EffectFamily::Session,
        schema: Type::Bool,
    });
    let id = contract::validate(c.clone()).unwrap().digest();
    p.contracts.insert(id.clone(), c);
    let b = p.bindings.get_mut("local.service").unwrap();
    b.configuration.contract_digest = id.clone();
    let e = b.exports.get_mut("echo").unwrap();
    e.contract_digest = id;
    e.ports.insert(
        "pn.session".into(),
        boundary::PortGrant {
            direction: Direction::Ingress,
            family: EffectFamily::Session,
            audience: "session_owner".into(),
            destination: "host:session-status".into(),
            plan_digest: hash(),
        },
    );
}

/// N9: an ingress session port is admitted by an approval that names it,
/// member for member. No disclosure grant exists or is needed.
#[test]
fn an_added_ingress_port_needs_its_own_matching_port_grant() {
    let mut p = package();
    add_session(&mut p);
    let a = approval(&p);
    let raw = serde_json::to_string(&p).unwrap();
    let out = compile(p, &a).unwrap();
    let req = admission::parse_requirements(&out.files["capabilities.requirements.json"]).unwrap();
    assert_eq!(
        req.operations[0].ports.keys().collect::<Vec<_>>(),
        ["pn.completion", "pn.identity", "pn.session"]
    );
    // The approval written before the port was added is rejected before any
    // port is compared: its binding grant names the digest of the binding as
    // it was. The port comparison itself is the cases below.
    let earlier = approval(&package());
    let rejected = compile(serde_json::from_str(&raw).unwrap(), &earlier)
        .err()
        .unwrap();
    assert_eq!(rejected.code, "PN_ADMISSION");
    assert_eq!(rejected.message, "provider admission rejected: Identity");
    // The current binding and contract digests, without a grant for the port.
    let mut missing = a.clone();
    missing
        .bindings
        .get_mut("local.service")
        .unwrap()
        .exports
        .get_mut("echo")
        .unwrap()
        .ports
        .remove("pn.session");
    assert_eq!(
        boundary::compatible(&req, &missing),
        Err(boundary::Rejection::Port)
    );
    let rejected = compile(serde_json::from_str(&raw).unwrap(), &missing)
        .err()
        .unwrap();
    assert_eq!(rejected.code, "PN_ADMISSION");
    assert_eq!(rejected.message, "provider admission rejected: Port");
    let mut other = a.clone();
    other
        .bindings
        .get_mut("local.service")
        .unwrap()
        .exports
        .get_mut("echo")
        .unwrap()
        .ports
        .get_mut("pn.session")
        .unwrap()
        .audience = "other_owner".into();
    assert_eq!(
        boundary::compatible(&req, &other),
        Err(boundary::Rejection::Port)
    );
}

#[test]
fn all_delivery_and_trust_modes_need_matching_explicit_approval() {
    for delivery in [Delivery::Runtime, Delivery::Bundled] {
        for trust in [Trust::TrustedHost, Trust::ConfinedAdapter] {
            let mut p = package();
            let b = p.bindings.get_mut("local.service").unwrap();
            b.delivery = delivery;
            b.trust = trust;
            if delivery == Delivery::Bundled || trust == Trust::ConfinedAdapter {
                b.source_digest = Some("b".repeat(64));
            }
            let mut a = approval(&p);
            let g = a.bindings.get_mut("local.service").unwrap();
            g.delivery = delivery;
            g.trust = trust;
            compile(p, &a).unwrap();
        }
    }
}

#[test]
fn cli_inspection_and_read_only_report_never_execute_provider_material() {
    let p = package();
    let a = approval(&p);
    let directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("test-output")
        .join(format!("pn03-cli-{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    for (name, content) in [
        ("app.ifc", SOURCE.into()),
        ("policy.json", serde_json::to_string(&policy()).unwrap()),
        ("package.json", serde_json::to_string(&p).unwrap()),
        ("approval.json", serde_json::to_string(&a).unwrap()),
    ] {
        std::fs::write(directory.join(name), content).unwrap();
    }
    let exe = env!("CARGO_BIN_EXE_wodget");
    let output = std::process::Command::new(exe)
        .arg("--target-profile=web-uix-1")
        .arg("providers-check")
        .arg(directory.join("app.ifc"))
        .arg(directory.join("policy.json"))
        .arg(directory.join("package.json"))
        .arg(directory.join("approval.json"))
        .arg(directory.join("out"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!directory.join("out/app.js").exists());
    let output = std::process::Command::new(exe)
        .arg("providers-report")
        .arg(directory.join("out/capabilities.requirements.json"))
        .arg(directory.join("approval.json"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["compatible"], true);
    assert_eq!(report["approval"], false);
    let bytes = std::fs::read(directory.join("approval.json")).unwrap();
    let mut bad = a;
    bad.bindings.clear();
    std::fs::write(
        directory.join("denied.json"),
        serde_json::to_vec(&bad).unwrap(),
    )
    .unwrap();
    let output = std::process::Command::new(exe)
        .arg("providers-report")
        .arg(directory.join("out/capabilities.requirements.json"))
        .arg(directory.join("denied.json"))
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert_eq!(
        std::fs::read(directory.join("approval.json")).unwrap(),
        bytes
    );
}

#[test]
fn admission_schema_golden_is_current() {
    let actual: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string("fixtures/provider-neutral/admission.schema.json").unwrap(),
    )
    .unwrap();
    assert_eq!(actual, wodget::providers::neutral::schema::admission());
}

#[test]
fn experimental_cli_compiles_all_delivery_modes_and_never_publishes_rejections() {
    use sha2::{Digest, Sha256};
    use std::{fs, process::Command};
    let directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("test-output")
        .join(format!("pn08-cli-{}", std::process::id()));
    fs::create_dir_all(&directory).unwrap();
    // This factory would throw if a compiler tried to execute it. Loading is a
    // later host boundary; successful compilation is syntax/identity admission.
    let implementation = "(()=>{throw Error('must not execute while compiling');})()";
    fs::write(directory.join("factory.js"), implementation).unwrap();
    fs::write(
        directory.join("LICENSE.txt"),
        "Synthetic fixture license.\n",
    )
    .unwrap();
    fs::write(directory.join("app.ifc"), SOURCE).unwrap();
    fs::write(
        directory.join("policy.json"),
        serde_json::to_vec(&policy()).unwrap(),
    )
    .unwrap();
    let run = |flags: &[&str], out: &str| {
        Command::new(env!("CARGO_BIN_EXE_wodget"))
            .arg("--target-profile=web-uix-1")
            .args(flags)
            .arg(directory.join("app.ifc"))
            .arg(directory.join("policy.json"))
            .arg(directory.join("package.json"))
            .arg(directory.join("approval.json"))
            .arg(directory.join("build.json"))
            .arg(&directory)
            .arg(directory.join(out))
            .output()
            .unwrap()
    };
    for delivery in [Delivery::Runtime, Delivery::Bundled] {
        for trust in [Trust::TrustedHost, Trust::ConfinedAdapter] {
            let mut p = package();
            let binding = p.bindings.get_mut("local.service").unwrap();
            binding.delivery = delivery;
            binding.trust = trust;
            binding.source_digest =
                if delivery == Delivery::Bundled || trust == Trust::ConfinedAdapter {
                    Some(format!("{:x}", Sha256::digest(implementation.as_bytes())))
                } else {
                    None
                };
            let mut a = approval(&p);
            a.bindings.get_mut("local.service").unwrap().delivery = delivery;
            a.bindings.get_mut("local.service").unwrap().trust = trust;
            fs::write(
                directory.join("package.json"),
                serde_json::to_vec(&p).unwrap(),
            )
            .unwrap();
            fs::write(
                directory.join("approval.json"),
                serde_json::to_vec(&a).unwrap(),
            )
            .unwrap();
            let materials = if delivery == Delivery::Bundled {
                json!({"local.service":{"source":"./factory.js","licenses":{"local":"./LICENSE.txt"},"dependencies":[]}})
            } else {
                json!({})
            };
            for target in ["embed", "shared_document"] {
                fs::write(
                    directory.join("build.json"),
                    json!({"schema_version":2,"target":target,"materials":materials}).to_string(),
                )
                .unwrap();
                let output = run(&["providers-compile", "--experimental"], "out");
                assert!(
                    output.status.success(),
                    "{}",
                    String::from_utf8_lossy(&output.stderr)
                );
                assert!(directory.join("out/app.mjs").is_file());
                assert!(directory.join("out/modules.json").is_file());
                let compatibility: serde_json::Value = serde_json::from_slice(
                    &fs::read(directory.join("out/capabilities.compatibility.json")).unwrap(),
                )
                .unwrap();
                // The compiled bundle keeps the version 2 document of
                // inspection, contract members included, and changes only
                // the runtime and mounting members.
                assert_eq!(
                    compatibility,
                    json!({"schema_version":2,"compatible":true,
                        "contract_identity":FlowContract::empty().identity(),
                        "contract_status":ContractStatus::NotRequested.name(),
                        "approval_source":"independent_operator_input",
                        "runtime_available":true,"status":"experimental_pn2",
                        "host_admission":"required_at_mount"})
                );
                let inventory: serde_json::Value = serde_json::from_slice(
                    &fs::read(directory.join("out/providers.inventory.json")).unwrap(),
                )
                .unwrap();
                assert_eq!(
                    inventory["bindings"].as_object().unwrap().len(),
                    usize::from(delivery == Delivery::Bundled)
                );
                let previous = fs::read(directory.join("out/app.mjs")).unwrap();
                for flags in [
                    vec!["providers-compile"],
                    vec!["providers-compile", "--experimental", "--experimental"],
                    vec!["providers-compile", "--experimental", "--unknown"],
                    vec![
                        "--application-base=/",
                        "providers-compile",
                        "--experimental",
                    ],
                ] {
                    assert!(!run(&flags, "out").status.success());
                    assert_eq!(fs::read(directory.join("out/app.mjs")).unwrap(), previous);
                }
            }
        }
    }
    let previous = fs::read(directory.join("out/app.mjs")).unwrap();
    // Last mode requires one bundled selection; missing material fails before IO.
    fs::write(
        directory.join("build.json"),
        r#"{"schema_version":2,"target":"embed","materials":{}}"#,
    )
    .unwrap();
    let rejected = run(&["providers-compile", "--experimental"], "out");
    assert!(!rejected.status.success());
    assert!(String::from_utf8_lossy(&rejected.stderr).contains("PN_BUILD"));
    assert_eq!(fs::read(directory.join("out/app.mjs")).unwrap(), previous);
    // Wrong independent approval must not publish even a partial executable.
    fs::write(
        directory.join("approval.json"),
        r#"{"schema_version":2,"bindings":{},"actors":{}}"#,
    )
    .unwrap();
    assert!(
        !run(&["providers-compile", "--experimental"], "rejected")
            .status
            .success()
    );
    assert!(!directory.join("rejected").exists());
    let p = package();
    fs::write(
        directory.join("package.json"),
        serde_json::to_vec(&p).unwrap(),
    )
    .unwrap();
    fs::write(
        directory.join("approval.json"),
        serde_json::to_vec(&approval(&p)).unwrap(),
    )
    .unwrap();
    fs::write(directory.join("occupied"), "Existing non-bundle file").unwrap();
    assert!(
        !run(&["providers-compile", "--experimental"], "occupied")
            .status
            .success()
    );
    assert_eq!(
        fs::read_to_string(directory.join("occupied")).unwrap(),
        "Existing non-bundle file"
    );
}

#[test]
fn build_plan_is_closed_and_material_selection_precedes_acquisition() {
    use wodget::providers::neutral::{build::Plan, files};
    for invalid in [
        r#"{"schema_version":3,"target":"embed","materials":{}}"#,
        r#"{"schema_version":2,"target":"embed","materials":{},"approve":true}"#,
        r#"{"schema_version":2,"target":"unknown","materials":{}}"#,
        r#"{"schema_version":2,"target":"embed","target":"shared_document","materials":{}}"#,
        r#"{"schema_version":2,"target":"embed","materials":{"binding":{"source":"./x","licenses":{},"dependencies":[],"imports":[]}}}"#,
    ] {
        assert!(Plan::parse(invalid).is_err(), "{invalid}");
    }
    let p = package();
    let a = approval(&p);
    let inputs = Inputs::validate(p).unwrap();
    let program = parser::parse(SOURCE).unwrap();
    let policy = policy();
    let checked = admission::check(&program, &policy, Profile::Uix1, &inputs, &a).unwrap();
    let unexpected = Plan::parse(r#"{"schema_version":2,"target":"embed","materials":{"local.service":{"source":"./missing.js","licenses":{},"dependencies":[]}}}"#).unwrap();
    assert_eq!(
        files::load_build_materials(
            std::path::Path::new("nonexistent-root"),
            &unexpected,
            &checked
        )
        .err()
        .unwrap()
        .code,
        "PN_BUILD"
    );
}
#[test]
#[ignore = "explicit publication of metadata schema, not policy generation"]
fn publish_admission_schema() {
    let schema = wodget::providers::neutral::schema::admission();
    std::fs::write(
        "fixtures/provider-neutral/admission.schema.json",
        format!("{}\n", serde_json::to_string_pretty(&schema).unwrap()),
    )
    .unwrap();
}

fn change_contract(p: &mut Package, change: impl FnOnce(&mut Contract)) {
    let old = p.contracts.keys().next().unwrap().clone();
    let mut c = p.contracts.remove(&old).unwrap();
    change(&mut c);
    let id = contract::validate(c.clone()).unwrap().digest();
    p.contracts.insert(id.clone(), c);
    let b = p.bindings.get_mut("local.service").unwrap();
    b.configuration.contract_digest = id.clone();
    b.exports.get_mut("echo").unwrap().contract_digest = id;
}

#[test]
fn source_record_and_scalar_schemas_match_exactly_without_projection() {
    use contract::Definition;
    use wodget::{ast, values::Scalar};
    for scalar in [false, true] {
        for mismatch in [false, true] {
            let mut p = package();
            change_contract(&mut p, |c| {
                c.schemas.insert(
                    "Row".into(),
                    if scalar {
                        Definition::Scalar {
                            scalar: Scalar::Integer {
                                bits: if mismatch { 32 } else { 64 },
                                signed: true,
                            },
                        }
                    } else {
                        Definition::Record {
                            fields: BTreeMap::from([(
                                "text".into(),
                                if mismatch { Type::Number } else { Type::Text },
                            )]),
                        }
                    },
                );
                let op = c.operations.get_mut("echo").unwrap();
                op.input = Type::Named { name: "Row".into() };
                op.output = Type::Named { name: "Row".into() };
            });
            let a = approval(&p);
            let inputs = Inputs::validate(p).unwrap();
            let mut pol = policy();
            let op = pol.operations.get_mut("echo").unwrap();
            op.input = ast::Type::Record("Row".into());
            op.output = ast::Type::Record("Row".into());
            let declaration = if scalar {
                pol.scalars.insert(
                    "Row".into(),
                    Scalar::Integer {
                        bits: 64,
                        signed: true,
                    },
                );
                "type Row=integer {bits:64;signed:true;};"
            } else {
                pol.records.insert(
                    "Row".into(),
                    BTreeMap::from([("text".into(), ast::Type::Text)]),
                );
                "record Row {text:text;}"
            };
            let mut source = SOURCE.replace(
                "capability echo query(text) -> text;",
                &format!("{declaration} capability echo query(Row)->Row;"),
            );
            if scalar {
                source = source
                    .replace("input:text=\"hello\"", "input:Row=\"7\"")
                    .replace("set answer=value;", "set answer=text(value);");
            } else {
                source = source
                    .replace("echo(input)", "echo(Row {text:input})")
                    .replace("set answer=value;", "set answer=value.text;");
            }
            let source = parser::parse(&source).unwrap();
            let result = admission::check(&source, &pol, Profile::Uix1, &inputs, &a);
            if mismatch {
                assert_eq!(result.err().unwrap().code, "PN_ADMISSION");
            } else {
                result.unwrap();
            }
        }
    }
}

#[test]
fn module_aliases_resolve_but_cannot_collapse_distinct_provider_nominals() {
    use contract::Definition;
    use wodget::{ast, modules};
    let source=SOURCE.replace("capability echo query(text) -> text;","import {Row as First,Row as Second} from \"./types.ifc\"; capability echo query(First)->Second;").replace("echo(input)","echo(First {text:input})").replace("set answer=value;","set answer=value.text;");
    let linked = modules::link(
        "app.ifc",
        &BTreeMap::from([
            ("app.ifc".into(), source),
            (
                "types.ifc".into(),
                "module {export record Row {text:text;}}".into(),
            ),
        ]),
    )
    .unwrap();
    let mut pol = policy();
    pol.records.insert(
        "types.ifc::Row".into(),
        BTreeMap::from([("text".into(), ast::Type::Text)]),
    );
    let op = pol.operations.get_mut("echo").unwrap();
    op.input = ast::Type::Record("types.ifc::Row".into());
    op.output = ast::Type::Record("types.ifc::Row".into());
    for collapse in [false, true] {
        let mut p = package();
        change_contract(&mut p, |c| {
            c.schemas.insert(
                "types.ifc::Row".into(),
                Definition::Record {
                    fields: BTreeMap::from([("text".into(), Type::Text)]),
                },
            );
            if collapse {
                c.schemas.insert(
                    "M$types.ifc::Row".into(),
                    c.schemas["types.ifc::Row"].clone(),
                );
            }
            let op = c.operations.get_mut("echo").unwrap();
            op.input = Type::Named {
                name: "types.ifc::Row".into(),
            };
            op.output = Type::Named {
                name: if collapse {
                    "M$types.ifc::Row"
                } else {
                    "types.ifc::Row"
                }
                .into(),
            };
        });
        let a = approval(&p);
        let inputs = Inputs::validate(p).unwrap();
        let result = admission::check(&linked.program, &pol, Profile::Uix1, &inputs, &a);
        if collapse {
            assert_eq!(result.err().unwrap().code, "PN_ADMISSION");
        } else {
            result.unwrap();
        }
    }
}

/// F31 (argument component), I15-I17: admission reads no source of an
/// argument. A capability used under a condition, and one used by a resource,
/// are each one requirement whose reserved source sets are empty. A rule about
/// what may reach the argument is a flow contract rule on the operation
/// (`capability_argument`), which this path does not read.
#[test]
fn argument_and_control_sources_are_not_part_of_neutral_admission() {
    let p = package();
    let a = approval(&p);
    let inputs = Inputs::validate(p).unwrap();
    let pol = policy();
    for source in [
        SOURCE
            .replace(
                "state answer:",
                "state secret:bool=false; state answer:",
            )
            .replace("action go() {", "action go() { if (secret) {")
            .replace("\n  view {", " }\n  view {"),
        SOURCE.replace("await settled result=echo(input); match(result) { Returned(value)=>{set answer=value;} Failed(failure)=>{set answer=\"failed\";} Cancelled=>{set answer=\"cancelled\";} Unknown(receipt)=>{set answer=\"unknown\";} }","set answer=input;").replace("action go()", "resource answer_resource:text=echo(input); action go()"),
    ] {
        let source = parser::parse(&source).unwrap();
        let out = admission::check(&source, &pol, Profile::Uix1, &inputs, &a)
            .unwrap()
            .inspection_artifacts();
        let req =
            admission::parse_requirements(&out.files["capabilities.requirements.json"]).unwrap();
        assert_eq!(req.operations.len(), 1);
        assert!(req.operations[0].input_sources.is_empty());
        assert!(req.operations[0].control_sources.is_empty());
        boundary::compatible(&req, &a).unwrap();
    }
}

/// N9 and the transport facet pair (the kept halves of the former disclosure
/// test): each transport port needs its own matching grant, and both facets of
/// one pair name one plan.
#[test]
fn transport_ports_need_matching_grants_and_one_plan_per_pair() {
    let mut p = package();
    add_session(&mut p);
    change_contract(&mut p, |c| {
        for (id, direction) in [
            ("request", Direction::Egress),
            ("response", Direction::Ingress),
        ] {
            c.operations.get_mut("echo").unwrap().ports.push(Port {
                id: id.into(),
                direction,
                family: EffectFamily::Transport,
                schema: Type::Text,
            });
        }
    });
    let e = p
        .bindings
        .get_mut("local.service")
        .unwrap()
        .exports
        .get_mut("echo")
        .unwrap();
    for (id, direction) in [
        ("request", Direction::Egress),
        ("response", Direction::Ingress),
    ] {
        e.ports.insert(
            id.into(),
            boundary::PortGrant {
                direction,
                family: EffectFamily::Transport,
                audience: "service".into(),
                destination: "https://service.invalid/echo".into(),
                plan_digest: hash(),
            },
        );
    }
    let a = approval(&p);
    let raw = serde_json::to_string(&p).unwrap();
    let out = compile(serde_json::from_str(&raw).unwrap(), &a).unwrap();
    let req = admission::parse_requirements(&out.files["capabilities.requirements.json"]).unwrap();
    assert_eq!(req.operations[0].ports.len(), 5);
    boundary::compatible(&req, &a).unwrap();
    for mutation in 0..5 {
        let mut a = a.clone();
        let ports = &mut a
            .bindings
            .get_mut("local.service")
            .unwrap()
            .exports
            .get_mut("echo")
            .unwrap()
            .ports;
        match mutation {
            0 => {
                ports.remove("request");
            }
            1 => {
                ports.get_mut("request").unwrap().destination = "https://other.invalid/echo".into()
            }
            2 => ports.get_mut("response").unwrap().audience = "other".into(),
            3 => ports.get_mut("response").unwrap().direction = Direction::Egress,
            _ => ports.get_mut("request").unwrap().family = EffectFamily::Clock,
        }
        assert_eq!(
            boundary::compatible(&req, &a),
            Err(boundary::Rejection::Port),
            "mutation {mutation}"
        );
        assert_eq!(
            compile(serde_json::from_str(&raw).unwrap(), &a)
                .err()
                .unwrap()
                .message,
            "provider admission rejected: Port",
            "mutation {mutation}"
        );
    }
    // An approved digest cannot make a split transport plan a valid facet pair.
    p.bindings
        .get_mut("local.service")
        .unwrap()
        .exports
        .get_mut("echo")
        .unwrap()
        .ports
        .get_mut("response")
        .unwrap()
        .plan_digest = "b".repeat(64);
    assert_eq!(Inputs::validate(p).err(), Some(Error::Schema));
}

#[test]
fn reserved_result_name_cannot_be_a_provider_port() {
    let mut p = package();
    let c = p.contracts.values_mut().next().unwrap();
    c.operations.get_mut("echo").unwrap().ports.push(Port {
        id: "$result".into(),
        direction: Direction::Egress,
        family: EffectFamily::Transport,
        schema: Type::Text,
    });
    assert!(contract::validate(c.clone()).is_err());
    let p = package();
    let mut a = approval(&p);
    let out = compile(p, &a).unwrap();
    let mut req =
        admission::parse_requirements(&out.files["capabilities.requirements.json"]).unwrap();
    let mut port = req.operations[0].ports["pn.identity"].clone();
    port.family = EffectFamily::Transport;
    port.direction = Direction::Egress;
    req.operations[0]
        .ports
        .insert("$result".into(), port.clone());
    a.bindings
        .get_mut("local.service")
        .unwrap()
        .exports
        .get_mut("echo")
        .unwrap()
        .ports
        .insert("$result".into(), port);
    assert_eq!(
        boundary::compatible(&req, &a),
        Err(boundary::Rejection::Port)
    );
}

#[test]
fn selected_manifests_include_all_referenced_contracts_without_granting_unused_exports() {
    let mut p = package();
    let mut other = p.contracts.values().next().unwrap().clone();
    other.operations.get_mut("echo").unwrap().limits.items -= 1;
    let id = contract::validate(other.clone()).unwrap().digest();
    p.contracts.insert(id.clone(), other);
    let manifest = p.bindings.get_mut("local.service").unwrap();
    let mut export = manifest.exports["echo"].clone();
    export.contract_digest = id.clone();
    manifest.exports.insert("unused".into(), export);
    let a = approval(&p);
    let out = compile(p, &a).unwrap();
    let v: serde_json::Value =
        serde_json::from_str(&out.files["capabilities.bindings.json"]).unwrap();
    assert!(v["contracts"].get(&id).is_some());
    assert_eq!(v["resolutions"].as_object().unwrap().len(), 1);
    assert!(v["resolutions"].get("unused").is_none());
    let req = admission::parse_requirements(&out.files["capabilities.requirements.json"]).unwrap();
    assert_eq!(req.operations.len(), 1);
    Inputs::parse(
        &json!({"schema_version":1,"bindings":v["bindings"],"contracts":v["contracts"]})
            .to_string(),
    )
    .unwrap();
}

#[test]
fn independent_report_handles_large_port_sets() {
    let p = package();
    let mut a = approval(&p);
    let out = compile(p, &a).unwrap();
    let mut req =
        admission::parse_requirements(&out.files["capabilities.requirements.json"]).unwrap();
    let port = req.operations[0].ports["pn.identity"].clone();
    for i in 0..20_000 {
        let mut port = port.clone();
        port.direction = if i % 2 == 0 {
            Direction::Ingress
        } else {
            Direction::Egress
        };
        req.operations[0].ports.insert(format!("port{i}"), port);
    }
    a.bindings
        .get_mut("local.service")
        .unwrap()
        .exports
        .get_mut("echo")
        .unwrap()
        .ports = req.operations[0].ports.clone();
    let started = std::time::Instant::now();
    boundary::compatible(&req, &a).unwrap();
    eprintln!("20,002-port normalized report: {:?}", started.elapsed());
    // N9: one port of the set missing from the approval is still found.
    a.bindings
        .get_mut("local.service")
        .unwrap()
        .exports
        .get_mut("echo")
        .unwrap()
        .ports
        .remove("port19999");
    assert_eq!(
        boundary::compatible(&req, &a),
        Err(boundary::Rejection::Port)
    );
}

#[test]
fn pn_static_platform_emits_checked_actors_without_eval() {
    use wodget::providers::neutral::build;
    let package = package();
    let operator = approval(&package);
    let inputs = Inputs::validate(package).unwrap();
    let program = parser::parse(SOURCE).unwrap();
    let policy = policy();
    let checked = admission::check(&program, &policy, Profile::Uix1, &inputs, &operator).unwrap();
    let plan = build::Plan::parse(r#"{"schema_version":2,"target":"embed_static","materials":{}}"#)
        .unwrap();
    let out = plan.emit(&checked, &BTreeMap::new()).unwrap();
    let js = &out.files["app.mjs"];
    assert!(js.contains("const staticActors="));
    assert!(js.contains("a.instance=staticActors[config.name](api)"));
    assert!(!js.contains("evaluate(config.code)"));
    let profile: serde_json::Value =
        serde_json::from_str(&out.files["execution.profile.json"]).unwrap();
    assert_eq!(profile["profile"], "pn2.embed.static.v1");
    assert_eq!(profile["abi"], "pn2");
    assert_eq!(profile["trust"], json!(["trusted_host"]));
}

/// N13, N14 as far as a test without a browser reaches. The emitted mount
/// code carries the comparison of a granted port with the host plan over
/// `audience`, `destination` and `family`; its plan reader takes closed member
/// lists that have no `classification`; and no label member name is left in
/// the module. This checks emitted text only. The rejections are browser cases
/// in `tests/support/pn_runtime_browser.rs`.
#[test]
fn emitted_mount_compares_ports_with_plans_and_names_no_label_member() {
    use wodget::providers::neutral::build;
    let package = package();
    let operator = approval(&package);
    let inputs = Inputs::validate(package).unwrap();
    let program = parser::parse(SOURCE).unwrap();
    let policy = policy();
    let checked = admission::check(&program, &policy, Profile::Uix1, &inputs, &operator).unwrap();
    for target in ["embed", "shared_document", "embed_static"] {
        let plan = build::Plan::parse(
            &json!({"schema_version":2,"target":target,"materials":{}}).to_string(),
        )
        .unwrap();
        let out = plan.emit(&checked, &BTreeMap::new()).unwrap();
        let js = &out.files["app.mjs"];
        for kept in [
            "port.audience!==plan.audience||port.destination!==plan.destination||family!==plan.family",
            "['schema_version','family','audience','destination','transport']:['schema_version','family','audience','destination']",
            "await pnDigest(canonical)!==port.plan_digest",
        ] {
            assert_eq!(js.matches(kept).count(), 1, "{target}: {kept}");
        }
        for removed in [
            "classification",
            "disclosure",
            "clearance",
            "flow_enforcement",
            "flow_analysis",
        ] {
            assert!(!js.contains(removed), "{target}: {removed}");
        }
    }
}

#[test]
fn pn_static_platform_rejects_confined_before_material_io() {
    use wodget::providers::neutral::build;
    for delivery in [Delivery::Runtime, Delivery::Bundled] {
        let mut package = package();
        let manifest = package.bindings.get_mut("local.service").unwrap();
        manifest.trust = Trust::ConfinedAdapter;
        manifest.delivery = delivery;
        manifest.source_digest = Some("b".repeat(64));
        let mut operator = approval(&package);
        let grant = operator.bindings.get_mut("local.service").unwrap();
        grant.trust = Trust::ConfinedAdapter;
        grant.delivery = delivery;
        let inputs = Inputs::validate(package).unwrap();
        let program = parser::parse(SOURCE).unwrap();
        let policy = policy();
        let checked =
            admission::check(&program, &policy, Profile::Uix1, &inputs, &operator).unwrap();
        let materials = if delivery == Delivery::Bundled {
            json!({"local.service":{"source":"./missing.js","licenses":{"local":"./missing-license.txt"},"dependencies":[]}})
        } else {
            json!({})
        };
        let plan = build::Plan::parse(
            &json!({"schema_version":2,"target":"embed_static","materials":materials}).to_string(),
        )
        .unwrap();
        assert_eq!(plan.check(&checked).unwrap_err().code, "PN_STATIC_PROFILE");
        assert_eq!(
            wodget::web::embed::emit_static_with_materials(&checked, &BTreeMap::new())
                .err()
                .unwrap()
                .code,
            "PN_STATIC_PROFILE"
        );
    }
}

#[test]
fn neutral_build_application_base_is_explicit_and_compiler_owned() {
    use wodget::providers::neutral::build;
    let package = package();
    let operator = approval(&package);
    let inputs = Inputs::validate(package).unwrap();
    let program = parser::parse(SOURCE).unwrap();
    let policy = policy();
    let checked = admission::check(&program, &policy, Profile::Uix1, &inputs, &operator).unwrap();
    for target in ["embed", "shared_document", "embed_static"] {
        for base in [None, Some("/"), Some("/interfaces/example/app/")] {
            let mut raw = json!({"schema_version":2,"target":target,"materials":{}});
            if let Some(base) = base {
                raw["application_base"] = json!(base);
            }
            let plan = build::Plan::parse(&raw.to_string()).unwrap();
            let out = plan.emit(&checked, &BTreeMap::new()).unwrap();
            let application: serde_json::Value =
                serde_json::from_str(&out.files["application.json"]).unwrap();
            assert_eq!(application["base"], base.unwrap_or("/"));
            // Location does not change the contract evidence or the checked
            // provider requirements.
            let baseline = checked.inspection_artifacts();
            for name in [
                "flow-contract.evidence.json",
                "capabilities.requirements.json",
                "capabilities.bindings.json",
            ] {
                assert_eq!(out.files[name], baseline.files[name]);
            }
        }
    }
    for base in [
        "",
        "relative/",
        "//",
        "/a",
        "/../",
        "/a//b/",
        "/a?x/",
        "/a%2fb/",
        "https://example.invalid/",
    ] {
        let raw = json!({"schema_version":2,"target":"embed_static","materials":{},"application_base":base});
        assert!(
            build::Plan::parse(&raw.to_string()).is_err(),
            "accepted {base}"
        );
    }
}
#[test]
fn checked_approval_identity_comes_from_admitted_input() {
    use sha2::{Digest, Sha256};
    let package = package();
    let operator = approval(&package);
    let mut canonical = serde_json::to_value(&operator).unwrap();
    canonical.sort_all_objects();
    let digest = format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&canonical).unwrap())
    );
    let inputs = Inputs::validate(package).unwrap();
    let program = parser::parse(SOURCE).unwrap();
    let policy = policy();
    let checked = admission::check(&program, &policy, Profile::Uix1, &inputs, &operator).unwrap();
    assert_eq!(checked.approval_digest(), digest);
    let mut artifacts = checked.inspection_artifacts();
    let bindings: serde_json::Value =
        serde_json::from_str(&artifacts.files["capabilities.bindings.json"]).unwrap();
    assert_eq!(bindings["approval_digest"], digest);
    artifacts
        .files
        .insert("capabilities.bindings.json".into(), "{}".into());
    assert_eq!(checked.approval_digest(), digest);
}

/// N9, N12 (the kept half of the former mode test): the approval must equal
/// the selected ports member for member, and a binding export must keep its
/// contract's family and direction.
#[test]
fn selected_port_correspondence_and_grants_are_checked() {
    let mut pkg = package();
    add_session(&mut pkg);
    let operator = approval(&pkg);
    let inputs = Inputs::validate(pkg).unwrap();
    let program = parser::parse(SOURCE).unwrap();
    let policy = policy();
    let checked = admission::check(&program, &policy, Profile::Uix1, &inputs, &operator).unwrap();
    let out = checked.inspection_artifacts();
    let requirements =
        admission::parse_requirements(&out.files["capabilities.requirements.json"]).unwrap();
    assert!(requirements.operations[0].ports.contains_key("pn.session"));
    boundary::compatible(&requirements, &operator).unwrap();

    for member in 0..5 {
        let mut operator = operator.clone();
        let port = operator
            .bindings
            .get_mut("local.service")
            .unwrap()
            .exports
            .get_mut("echo")
            .unwrap()
            .ports
            .get_mut("pn.session")
            .unwrap();
        match member {
            0 => port.direction = Direction::Egress,
            1 => port.family = EffectFamily::Clock,
            2 => port.audience = "other_owner".into(),
            3 => port.destination = "host:other".into(),
            _ => port.plan_digest = "b".repeat(64),
        }
        assert_eq!(
            boundary::compatible(&requirements, &operator),
            Err(boundary::Rejection::Port),
            "member {member}"
        );
        assert_eq!(
            admission::check(&program, &policy, Profile::Uix1, &inputs, &operator)
                .err()
                .unwrap()
                .message,
            "provider admission rejected: Port",
            "member {member}"
        );
    }
    // N12: a binding port that differs from its contract port.
    for member in 0..2 {
        let mut mismatched = package();
        let port = mismatched
            .bindings
            .get_mut("local.service")
            .unwrap()
            .exports
            .get_mut("echo")
            .unwrap()
            .ports
            .get_mut("pn.identity")
            .unwrap();
        match member {
            0 => port.direction = Direction::Egress,
            _ => port.family = EffectFamily::Session,
        }
        assert_eq!(
            Inputs::validate(mismatched).err(),
            Some(Error::Schema),
            "member {member}"
        );
    }
}

/// N11 (the kept half of the former mode test): a relay grant must name the
/// requirement's location and approve each required endpoint.
#[test]
fn relay_grants_preserve_membership_and_location_identity() {
    use wodget::boundary::relay::{
        self, Endpoint, Grant, GrantEndpoint, Location, Port, RequiredEndpoint, Requirement,
    };
    let endpoint = Endpoint {
        actor: "reader".into(),
        port: Port::SharedRead,
        name: "shared.value".into(),
    };
    let requirement = Requirement {
        location: Location::SharedField {
            store: "shared".into(),
            field: "value".into(),
        },
        writers: vec![],
        readers: vec![RequiredEndpoint {
            endpoint: endpoint.clone(),
            node: 0,
        }],
    };
    let grant = Grant {
        location: requirement.location.clone(),
        writers: vec![],
        readers: vec![GrantEndpoint { endpoint }],
        late_receipt: false,
    };
    relay::compatible(
        std::slice::from_ref(&requirement),
        std::slice::from_ref(&grant),
    )
    .unwrap();
    assert_eq!(
        relay::compatible(std::slice::from_ref(&requirement), &[]),
        Err(boundary::Rejection::Port)
    );
    let mut missing = grant.clone();
    missing.readers.clear();
    assert_eq!(
        relay::compatible(std::slice::from_ref(&requirement), &[missing]),
        Err(boundary::Rejection::Port)
    );
    let mut other_actor = grant.clone();
    other_actor.readers[0].endpoint.actor = "other".into();
    assert_eq!(
        relay::compatible(std::slice::from_ref(&requirement), &[other_actor]),
        Err(boundary::Rejection::Port)
    );
    let mut other_location = grant.clone();
    other_location.location = Location::SharedField {
        store: "shared".into(),
        field: "other".into(),
    };
    other_location.readers[0].endpoint.name = "shared.other".into();
    assert_eq!(
        relay::compatible(std::slice::from_ref(&requirement), &[other_location]),
        Err(boundary::Rejection::Port)
    );
    let mut wrong_port = grant.clone();
    wrong_port.readers[0].endpoint.port = Port::SharedWrite;
    assert_eq!(
        relay::compatible(std::slice::from_ref(&requirement), &[wrong_port]),
        Err(boundary::Rejection::Port)
    );
    let mut invalid_lifetime = grant.clone();
    invalid_lifetime.late_receipt = true;
    assert_eq!(
        relay::compatible(std::slice::from_ref(&requirement), &[invalid_lifetime]),
        Err(boundary::Rejection::Port)
    );
    assert_eq!(
        relay::compatible(
            std::slice::from_ref(&requirement),
            &[grant.clone(), grant.clone()]
        ),
        Err(boundary::Rejection::Duplicate)
    );
}

/// S14, M9, M10: a version 1 build plan is a version error with or without
/// the removed `flow_enforcement` member, and a version 2 plan that carries
/// the member is a schema error. Neither is defaulted.
#[test]
fn build_plan_rejects_version_1_and_the_removed_enforcement_member() {
    use wodget::providers::neutral::build;
    for raw in [
        r#"{"schema_version":1,"target":"embed","materials":{}}"#,
        r#"{"schema_version":1,"target":"embed","materials":{},"flow_enforcement":"strict"}"#,
        r#"{"schema_version":1,"target":"embed","materials":{},"flow_enforcement":"disabled"}"#,
        r#"{"schema_version":1,"target":"embed","materials":{},"flow_enforcement":"unknown"}"#,
    ] {
        assert_eq!(build::Plan::parse(raw).err(), Some(Error::Version), "{raw}");
    }
    for raw in [
        r#"{"schema_version":2,"target":"embed","materials":{},"flow_enforcement":"strict"}"#,
        r#"{"schema_version":2,"target":"embed","materials":{},"flow_enforcement":"disabled"}"#,
        r#"{"schema_version":2,"target":"embed","materials":{},"flow_analysis":"not_performed"}"#,
    ] {
        assert_eq!(build::Plan::parse(raw).err(), Some(Error::Schema), "{raw}");
    }
    let package = package();
    let operator = approval(&package);
    let inputs = Inputs::validate(package).unwrap();
    let program = parser::parse(SOURCE).unwrap();
    let policy = policy();
    let plan =
        build::Plan::parse(r#"{"schema_version":2,"target":"embed","materials":{}}"#).unwrap();
    let checked = plan
        .admit(&program, &policy, Profile::Uix1, &inputs, &operator)
        .unwrap();
    plan.check(&checked).unwrap();
    let out = plan.emit(&checked, &BTreeMap::new()).unwrap();
    for absent in [
        "flow.json",
        "flow.svg",
        "flow-allowed.svg",
        "enforcement.json",
    ] {
        assert!(!out.files.contains_key(absent), "{absent}");
    }
    assert!(out.files.contains_key("flow-contract.evidence.json"));
}

#[test]
fn explicit_value_profile_is_retained_by_admission_and_all_emitters() {
    use wodget::providers::neutral::build::Plan;
    let package = package();
    let operator = approval(&package);
    let inputs = Inputs::validate(package).unwrap();
    let program = parser::parse(SOURCE).unwrap();
    let policy = policy();
    for target in ["embed", "shared_document", "embed_static"] {
        for profile in ["bounded", "complete"] {
            let plan = Plan::parse(
                &json!({"schema_version":3,"target":target,"value_profile":profile,"materials":{}})
                    .to_string(),
            )
            .unwrap();
            let checked = plan
                .admit(&program, &policy, Profile::Uix1, &inputs, &operator)
                .unwrap();
            let emitted = plan.emit(&checked, &BTreeMap::new()).unwrap();
            let javascript = emitted
                .files
                .values()
                .filter(|text| text.contains("const completeValues="))
                .collect::<Vec<_>>();
            assert!(!javascript.is_empty());
            assert!(
                javascript
                    .iter()
                    .all(|text| text.contains("program.valueProfile==='complete'"))
            );
            // The emitted program is JSON-in-JS; both profiles must survive.
            assert!(javascript.iter().any(|text| text.contains(profile)));
            let other = if profile == "complete" {
                "bounded"
            } else {
                "complete"
            };
            let mismatch = Plan::parse(
                &json!({"schema_version":3,"target":target,"value_profile":other,"materials":{}})
                    .to_string(),
            )
            .unwrap();
            assert!(mismatch.emit(&checked, &BTreeMap::new()).is_err());
        }
    }
}
