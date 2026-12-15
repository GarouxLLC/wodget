//! Actual source-policy preparation + IFC admission, no backend authority claim.
use serde_json::{Value, json};
use std::collections::BTreeMap;
use wodget::providers::neutral::authoring as policy;
use wodget::{
    boundary::admission as grants,
    modules,
    providers::neutral::{abi, admission, binding, contract},
};

fn keys(value: &Value) -> Vec<&str> {
    value
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect()
}

/// Members of the removed label system, as they were spelled in a policy, an
/// approval and a relay grant.
const REMOVED: [&str; 7] = [
    "classification",
    "disclosures",
    "\"accepts\"",
    "\"returns\"",
    "\"clearance\"",
    "\"label\"",
    "flow_enforcement",
];

fn source() -> wodget::ast::Program {
    modules::link("app.ifc", &BTreeMap::from([("app.ifc".into(), r#"app "Private supplier" {layout workspace;
      capability read query(text) -> text;
      actor main {uses read; state result:text="";
        action run(){await settled r=read("request");match(r){Returned(v)=>{set result=v;} Failed(f)=>{} Cancelled=>{} Unknown(u)=>{}}}
        view{<p>{result}</p>}}
    }"#.into())])).unwrap().program
}

fn fixture() -> (
    admission::Package,
    BTreeMap<String, grants::BindingGrant>,
    BTreeMap<String, grants::UseGrant>,
) {
    let c:contract::Contract=serde_json::from_value(json!({"schema_version":1,"abi":"pn2","codec":"pn_value1","schemas":{},"operations":{"read":{"kind":"query","input":{"kind":"text"},"output":{"kind":"text"},"ports":[
      {"id":"pn.identity","direction":"ingress","family":"identity","schema":{"kind":"text"}},
      {"id":"pn.completion","direction":"ingress","family":"completion","schema":{"kind":"bool"}}],"limits":{"bytes":1048576,"nodes":10000,"depth":32,"items":10000},"errors":"host_failure1","retry":"no_automatic_retry"}}})).unwrap();
    let c = contract::validate(c).unwrap();
    let ports: BTreeMap<_, _> = c.contract().operations["read"]
        .ports
        .iter()
        .map(|p| {
            (
                p.id.clone(),
                grants::PortGrant {
                    direction: p.direction,
                    family: p.family,
                    audience: "current_invocation".into(),
                    destination: "host:invocation".into(),
                    plan_digest: "b".repeat(64),
                },
            )
        })
        .collect();
    let manifest = binding::Manifest {
        schema_version: 1,
        id: "local.service".into(),
        abi: "pn2".into(),
        codec: "pn_value1".into(),
        implementation_digest: "a".repeat(64),
        source_digest: None,
        allowed_imports: vec![],
        delivery: abi::Delivery::Runtime,
        trust: abi::Trust::TrustedHost,
        instance_scope: abi::InstanceScope::Invocation,
        configuration: binding::Configuration {
            contract_digest: c.digest(),
            schema: contract::Type::Text,
            custody: json!("browser"),
            value: json!({"tag":"text","value":""}),
        },
        exports: BTreeMap::from([(
            "read".into(),
            binding::Export {
                contract_digest: c.digest(),
                operation: "read".into(),
                ports: ports.clone(),
            },
        )]),
    };
    let checked =
        binding::validate(manifest.clone(), &BTreeMap::from([(c.digest(), c.clone())])).unwrap();
    let grants = BTreeMap::from([(
        "local.service".into(),
        grants::BindingGrant {
            digest: checked.digest().into(),
            delivery: manifest.delivery,
            trust: manifest.trust,
            exports: BTreeMap::from([(
                "read".into(),
                grants::ExportGrant {
                    contract_digest: c.digest(),
                    operation: "read".into(),
                    kind: contract::Kind::Query,
                    limits: c.contract().operations["read"].limits,
                    ports,
                },
            )]),
        },
    )]);
    let package = admission::Package {
        schema_version: 1,
        contracts: BTreeMap::from([(c.digest(), c.contract().clone())]),
        bindings: BTreeMap::from([("local.service".into(), manifest)]),
    };
    (
        package,
        grants,
        BTreeMap::from([(
            "read".into(),
            grants::UseGrant {
                binding: "local.service".into(),
                export: "read".into(),
            },
        )]),
    )
}
/// A13, S17, P21: authoring emits a language policy of schema version 3 and
/// an approval of schema version 2. Neither has a member of the removed label
/// system, and the approval is a document the `pn2` approval reader accepts.
#[test]
fn authored_policy_and_approval_are_label_free_and_pass_admission() {
    let (package, grants, selections) = fixture();
    let program = source();
    let prepared = policy::derive(&program, &selections, &grants).unwrap();
    let authored = serde_json::to_value(&prepared.policy).unwrap();
    assert_eq!(authored["schema_version"], 3);
    assert_eq!(
        keys(&authored["operations"]["read"]),
        ["binding", "input", "invalidates", "kind", "output"]
    );
    assert_eq!(keys(&authored["actors"]["main"]), ["reads", "uses"]);
    let approval = serde_json::to_value(&prepared.approval).unwrap();
    assert_eq!(approval["schema_version"], 2);
    let export = &approval["bindings"]["local.service"]["exports"]["read"];
    assert_eq!(
        keys(export),
        ["contract_digest", "kind", "limits", "operation", "ports"]
    );
    for port in export["ports"].as_object().unwrap().values() {
        assert_eq!(
            keys(port),
            [
                "audience",
                "destination",
                "direction",
                "family",
                "plan_digest"
            ]
        );
    }
    for text in [authored.to_string(), approval.to_string()] {
        for removed in REMOVED {
            assert!(!text.contains(removed), "{removed}: {text}");
        }
    }
    admission::parse_policy(&approval.to_string()).unwrap();
    assert_eq!(prepared.used_bindings, ["local.service".into()].into());
    admission::check(
        &program,
        &prepared.policy,
        wodget::web::profile::Profile::Uix1,
        &admission::Inputs::validate(package).unwrap(),
        &prepared.approval,
    )
    .unwrap();
}

#[test]
fn authored_host_and_selected_provider_keep_independent_external_authority() {
    let (package, grants, selections) = fixture();
    let mut program = source();
    let host = wodget::parser::parse(
        r#"app "Host" {layout workspace;
        record Timer {milliseconds:number;token:text;} record Empty {}
        capability once view(Timer)->Empty host timer_once;
        actor unused {view{<p>Host</p>}}}"#,
    )
    .unwrap();
    program.operations.extend(host.operations);
    program.records.extend(host.records);
    program.actors[0].uses.push("once".into());
    let prepared = policy::derive(&program, &selections, &grants).unwrap();
    assert_eq!(prepared.used_bindings, ["local.service".into()].into());
    assert_eq!(prepared.approval.actors["main"].len(), 1);
    assert!(prepared.approval.actors["main"].contains_key("read"));
    assert_eq!(
        serde_json::to_value(&prepared.approval.bindings).unwrap(),
        serde_json::to_value(&grants).unwrap()
    );
    admission::check(
        &program,
        &prepared.policy,
        wodget::web::profile::Profile::Uix1,
        &admission::Inputs::validate(package).unwrap(),
        &prepared.approval,
    )
    .unwrap();
    let error = policy::derive(&program, &selections, &BTreeMap::new())
        .err()
        .unwrap();
    assert_eq!(error.code, "PN_SOURCE_AUTHORITY");
}

/// A7, I15-I17: a program that declares the host contract keeps the selected
/// provider ports as authorized, and admission writes no flow graph for it.
#[test]
fn host_contract_program_keeps_provider_authority_and_writes_no_flow_graph() {
    let (package, grants, selections) = fixture();
    let program = modules::link("app.ifc", &BTreeMap::from([("app.ifc".into(), r#"app "Synthetic CRM provider" {
        browser host contract trusted_document_observers;layout workspace;capability read query(text)->text;
        actor main {uses read;state result:text="";
            action run(){await settled r=read("request");match(r){Returned(v)=>{set result=v;}Failed(f)=>{}Cancelled=>{}Unknown(u)=>{}}}
            view{<button on:click={run()}>Load</button><input bind:value={result}><table><tbody><tr><td>{result}</td></tr></tbody></table>}}
    }"#.into())])).unwrap().program;
    let prepared = policy::derive(&program, &selections, &grants).unwrap();
    assert_eq!(
        prepared.approval.bindings["local.service"].exports["read"].ports,
        grants["local.service"].exports["read"].ports
    );
    let inputs = admission::Inputs::validate(package).unwrap();
    let checked = admission::check(
        &program,
        &prepared.policy,
        wodget::web::profile::Profile::Uix1,
        &inputs,
        &prepared.approval,
    )
    .unwrap();
    let artifacts = checked.inspection_artifacts();
    for absent in [
        "flow.json",
        "flow.svg",
        "flow-allowed.svg",
        "enforcement.json",
    ] {
        assert!(!artifacts.files.contains_key(absent), "{absent}");
    }
    assert!(artifacts.files.contains_key("flow-contract.evidence.json"));
}

#[test]
fn actor_owned_resource_admits_and_emits() {
    let (package, authorized, selections) = fixture();
    let program = modules::link(
        "app.ifc",
        &BTreeMap::from([(
            "app.ifc".into(),
            r#"app "Resource" {layout workspace;
        capability read query(text)->text;
        actor main {uses read;resource result:text=read("constant");view{<p>Resource</p>}}
    }"#
            .into(),
        )]),
    )
    .unwrap()
    .program;
    let prepared = policy::derive(&program, &selections, &authorized).unwrap();
    let inputs = admission::Inputs::validate(package).unwrap();
    let checked = admission::check(
        &program,
        &prepared.policy,
        wodget::web::profile::Profile::Uix1,
        &inputs,
        &prepared.approval,
    )
    .unwrap();
    wodget::web::embed::emit(&checked).unwrap();
}

#[test]
fn source_cannot_authorize_missing_exports() {
    let (_, mut grants, selections) = fixture();
    grants.get_mut("local.service").unwrap().exports.clear();
    let error = policy::derive(&source(), &selections, &grants)
        .err()
        .unwrap();
    assert_eq!(error.code, "PN_SOURCE_AUTHORITY");
    assert!(error.message.contains("main") && error.message.contains("read"));
}

#[test]
fn unused_declarations_do_not_need_export_authority_or_materials() {
    let (package, _, selections) = fixture();
    let program=modules::link("app.ifc",&BTreeMap::from([("app.ifc".into(),r#"app "Unused" {layout workspace; capability read query(text)->text; actor main {view{<p>Static</p>}}}"#.into())])).unwrap().program;
    let prepared = policy::derive(&program, &selections, &BTreeMap::new()).unwrap();
    assert!(prepared.used_bindings.is_empty());
    assert!(prepared.approval.actors["main"].is_empty());
    admission::check(
        &program,
        &prepared.policy,
        wodget::web::profile::Profile::Uix1,
        &admission::Inputs::validate(package).unwrap(),
        &prepared.approval,
    )
    .unwrap();
}
/// The source signature is still compared with the selected export: an
/// authored approval does not admit a declaration whose output differs.
#[test]
fn source_schemas_are_still_checked_by_admission() {
    let (package, grants, selections) = fixture();
    let inputs = admission::Inputs::validate(package).unwrap();
    let mut program = source();
    program.operations[0].output = wodget::ast::Type::Bool;
    let prepared = policy::derive(&program, &selections, &grants).unwrap();
    let error = admission::check(
        &program,
        &prepared.policy,
        wodget::web::profile::Profile::Uix1,
        &inputs,
        &prepared.approval,
    )
    .err()
    .unwrap();
    assert_eq!(error.code, "TYPE", "{error}");
    // A declaration that is consistent in the source and differs from the
    // selected export only in its output schema.
    let program = modules::link(
        "app.ifc",
        &BTreeMap::from([(
            "app.ifc".into(),
            r#"app "Other output" {layout workspace;
      capability read query(text) -> bool;
      actor main {uses read; state result:bool=false;
        action run(){await settled r=read("request");match(r){Returned(v)=>{set result=v;} Failed(f)=>{} Cancelled=>{} Unknown(u)=>{}}}
        view{<p>{if result then "yes" else "no"}</p>}}
    }"#
            .into(),
        )]),
    )
    .unwrap()
    .program;
    let prepared = policy::derive(&program, &selections, &grants).unwrap();
    let error = admission::check(
        &program,
        &prepared.policy,
        wodget::web::profile::Profile::Uix1,
        &inputs,
        &prepared.approval,
    )
    .err()
    .unwrap();
    assert_eq!(error.code, "PN_ADMISSION", "{error}");
    assert_eq!(error.message, "provider admission rejected: Schema");
    let program = source();
    let prepared = policy::derive(&program, &selections, &grants).unwrap();
    admission::check(
        &program,
        &prepared.policy,
        wodget::web::profile::Profile::Uix1,
        &inputs,
        &prepared.approval,
    )
    .unwrap();
}

#[test]
fn local_writes_and_reads_are_defined_by_source_without_provider_grants() {
    let source = r#"app "Local flow" {layout workspace;
      data notebook {note:text="";}
      capability save writes notebook.note;
      actor writer {uses save; state draft:text="hello";
        action run(){invoke save(draft);} view{<p>{draft}</p>}}
      actor reader {reads notebook;view{<p>{notebook.note}</p>}}
    }"#;
    let program = modules::link(
        "local.ifc",
        &BTreeMap::from([("local.ifc".into(), source.into())]),
    )
    .unwrap()
    .program;
    let prepared = policy::derive(&program, &BTreeMap::new(), &BTreeMap::new()).unwrap();
    assert!(prepared.used_bindings.is_empty());
    assert!(prepared.approval.actors.values().all(BTreeMap::is_empty));
    assert_eq!(prepared.approval.relays.len(), 1);
    let authored = serde_json::to_value(&prepared.policy).unwrap();
    assert_eq!(keys(&authored["data"]["notebook"]), ["fields"]);
    let relay = serde_json::to_value(&prepared.approval.relays[0]).unwrap();
    assert_eq!(
        keys(&relay),
        ["late_receipt", "location", "readers", "writers"]
    );
    assert_eq!(keys(&relay["writers"][0]), ["endpoint"]);
    assert_eq!(keys(&relay["readers"][0]), ["endpoint"]);
    for text in [authored.to_string(), relay.to_string()] {
        for removed in REMOVED {
            assert!(!text.contains(removed), "{removed}: {text}");
        }
    }
    assert_eq!(
        prepared.approval.relays[0].writers[0].endpoint.actor,
        "writer"
    );
    assert_eq!(
        prepared.approval.relays[0].readers[0].endpoint.actor,
        "reader"
    );
    let inputs = admission::Inputs::validate(admission::Package {
        schema_version: 1,
        contracts: BTreeMap::new(),
        bindings: BTreeMap::new(),
    })
    .unwrap();
    admission::check(
        &program,
        &prepared.policy,
        wodget::web::profile::Profile::Uix1,
        &inputs,
        &prepared.approval,
    )
    .unwrap();
}

fn local_check(text: &str) -> Result<(), wodget::Diagnostic> {
    let program = modules::link(
        "app.ifc",
        &BTreeMap::from([("app.ifc".into(), text.into())]),
    )?
    .program;
    let prepared = policy::derive(&program, &BTreeMap::new(), &BTreeMap::new())?;
    let inputs = admission::Inputs::validate(admission::Package {
        schema_version: 1,
        contracts: BTreeMap::new(),
        bindings: BTreeMap::new(),
    })
    .unwrap();
    admission::check(
        &program,
        &prepared.policy,
        wodget::web::profile::Profile::Uix1,
        &inputs,
        &prepared.approval,
    )?;
    Ok(())
}
#[test]
fn source_authoring_preserves_input_semantics() {
    local_check(r#"app "Input" {layout workspace;actor main {state value:text="";action edit(v:text){set value=v;} view{<input aria-label="Value" bind:value={value} on:input={edit(event.value)}><p>{value}</p>}}}"#).unwrap();
}
#[test]
fn source_authoring_preserves_generic_data_schemas() {
    local_check(r#"app "Generic" {layout workspace;record Boxed<T:Wire>{value:T;}data store{value:Boxed<number>={value:1};} actor main{reads store;view{<p>{text(store.value.value)}</p>}}}"#).unwrap();
}
#[test]
fn source_authoring_preserves_generic_behavior_invalidation_recipients() {
    let (mut package, mut grants, mut selections) = fixture();
    let mut contract = package.contracts.pop_first().unwrap().1;
    let mut change = contract.operations["read"].clone();
    change.kind = contract::Kind::Mutation;
    contract.operations.insert("change".into(), change);
    let checked = contract::validate(contract.clone()).unwrap();
    let digest = checked.digest();
    package.contracts.insert(digest.clone(), contract);
    let manifest = package.bindings.get_mut("local.service").unwrap();
    manifest.configuration.contract_digest = digest.clone();
    manifest.exports.get_mut("read").unwrap().contract_digest = digest.clone();
    let mut change = manifest.exports["read"].clone();
    change.operation = "change".into();
    manifest.exports.insert("change".into(), change);
    let binding = binding::validate(
        manifest.clone(),
        &BTreeMap::from([(digest.clone(), checked)]),
    )
    .unwrap();
    let grant = grants.get_mut("local.service").unwrap();
    grant.digest = binding.digest().into();
    grant.exports.get_mut("read").unwrap().contract_digest = digest;
    let mut change = grant.exports["read"].clone();
    change.operation = "change".into();
    change.kind = contract::Kind::Mutation;
    grant.exports.insert("change".into(), change);
    selections.insert(
        "change".into(),
        grants::UseGrant {
            binding: "local.service".into(),
            export: "change".into(),
        },
    );
    let text = r#"app "Generic reader" {layout workspace;
      behavior Fetch<T:Wire>(){requires read:query(text)->T;resource result:T=read("");output value:option<T>=result.data;}
      capability read query(text)->text;capability change mutation(text)->text invalidates read;
      actor writer{uses change;action run(){await change("");}view{<p>Writer</p>}}
      actor reader{uses read;use fetch=Fetch<text>() lifetime actor{bind read=read;output value=value;}view{<p>{value_or(value,"pending")}</p>}}
    }"#;
    let program = modules::link(
        "app.ifc",
        &BTreeMap::from([("app.ifc".into(), text.into())]),
    )
    .unwrap()
    .program;
    let prepared = policy::derive(&program, &selections, &grants).unwrap();
    assert_eq!(
        prepared.approval.relays.len(),
        1,
        "source-defined invalidation recipient missing"
    );
    assert_eq!(
        prepared.approval.relays[0].readers[0].endpoint.actor,
        "reader"
    );
    admission::check(
        &program,
        &prepared.policy,
        wodget::web::profile::Profile::Uix1,
        &admission::Inputs::validate(package).unwrap(),
        &prepared.approval,
    )
    .unwrap();
}

#[test]
fn source_authoring_admits_parameters_and_nested_component_state() {
    local_check(r#"app "Parameter"{layout workspace;actor main{action take(v:text){}view{<button on:click={take("x")}>Go</button>}}}"#).unwrap();
    local_check(r#"app "Component"{layout workspace;component Secret{state value:text="x";view{<p>{value}</p>}}component Nested{view{<Secret></Secret>}}actor main{view{<Nested></Nested>}}}"#).unwrap();
}
#[test]
fn unused_components_and_replaced_fallback_admit_with_inputs() {
    local_check(r#"app "Inputs"{layout workspace;
      component Secret{state value:text="x";view{<p>{value}</p>}}
      component Shell{slot children;view{<slot><Secret></Secret></slot>}}
      actor main{state value:text="";action edit(v:text){set value=v;}
      view{<Shell><p>Replacement</p></Shell><input aria-label="Value" bind:value={value} on:input={edit(event.value)}>}}}"#).unwrap();
}

#[test]
fn mappings_for_local_writes_do_not_add_external_authority() {
    let (package, grants, _) = fixture();
    let program=modules::link("app.ifc",&BTreeMap::from([("app.ifc".into(),r#"app "Local"{layout workspace;data out{value:text="";}capability save writes out.value;actor main{uses save;action run(v:text){invoke save(v);}view{<button on:click={run("x")}>Save</button>}}}"#.into())])).unwrap().program;
    let selections = BTreeMap::from([(
        "save".into(),
        grants::UseGrant {
            binding: "local.service".into(),
            export: "read".into(),
        },
    )]);
    let prepared = policy::derive(&program, &selections, &grants).unwrap();
    assert_eq!(
        keys(&serde_json::to_value(&prepared.policy).unwrap()["actors"]["main"]),
        ["reads", "uses"]
    );
    assert!(prepared.used_bindings.is_empty());
    assert!(prepared.approval.actors["main"].is_empty());
    admission::check(
        &program,
        &prepared.policy,
        wodget::web::profile::Profile::Uix1,
        &admission::Inputs::validate(package).unwrap(),
        &prepared.approval,
    )
    .unwrap();
}
