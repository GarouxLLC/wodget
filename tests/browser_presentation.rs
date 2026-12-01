//! IFC-FLOW4: the host contract declaration
//! (`browser host contract trusted_document_observers;`) with the label system
//! removed. The declaration names the host that mounts the document (P1,
//! P5-P7, P16, P17, P22); it classifies nothing, so every veto the removed
//! `browser presentation private;` statement selected is retired by row
//! (P2, P8-P15, P19, P21) or, where an endpoint exists, written as a flow
//! contract fixture (F3, F24, F27). These exercise source-owned policy
//! derivation and neutral admission. Test evidence only.
use serde_json::{Value, json};
use std::collections::BTreeMap;
use wodget::{
    Diagnostic,
    artifacts::Artifacts,
    ast::{HostContract, Program},
    check::{self, ContractOptions, Policy},
    flow_contract::{Contract, RuleStatus, vocabulary::DependencyKind},
    modules, parser,
    providers::neutral::{admission, authoring},
    web::{embed, profile::Profile},
};

#[allow(dead_code)]
#[path = "support/uix_activation.rs"]
mod activation;
#[allow(dead_code)]
#[path = "support/assets.rs"]
mod assets;
#[allow(dead_code)]
#[path = "support/timers.rs"]
mod timers;
#[path = "support/uix_service_policy.rs"]
mod uix_service_policy;

const DECLARATION: &str = "browser host contract trusted_document_observers;";
const OLD_FILES: [&str; 4] = [
    "flow.json",
    "flow.svg",
    "flow-allowed.svg",
    "enforcement.json",
];

fn inputs() -> admission::Inputs {
    admission::Inputs::parse(r#"{"schema_version":1,"contracts":{},"bindings":{}}"#).unwrap()
}

/// Neutral mounted `web-uix-1` admission against an operator language policy.
fn check_policy(source: &str, policy: &Policy) -> Result<(), Diagnostic> {
    let program = parser::parse(source)?;
    let approval =
        serde_json::from_str(r#"{"schema_version":2,"bindings":{},"actors":{}}"#).unwrap();
    admission::check(&program, policy, Profile::Uix1, &inputs(), &approval).map(|_| ())
}

fn link(source: &str) -> Result<Program, Diagnostic> {
    Ok(modules::link(
        "app.ifc",
        &BTreeMap::from([("app.ifc".into(), source.into())]),
    )?
    .program)
}

/// Source-owned derivation, neutral mounted admission and embedded emission.
fn compile(source: &str) -> Result<Artifacts, Diagnostic> {
    let program = link(source)?;
    let prepared = authoring::derive(&program, &BTreeMap::new(), &BTreeMap::new())?;
    let checked = admission::check(
        &program,
        &prepared.policy,
        Profile::Uix1,
        &inputs(),
        &prepared.approval,
    )?;
    embed::emit(&checked)
}

fn declared(source: &str) -> String {
    assert!(source.contains("layout workspace;"));
    source.replacen(
        "layout workspace;",
        &format!("{DECLARATION}layout workspace;"),
        1,
    )
}

/// One `forbid` rule from a named input site of actor `main` to a sink.
fn forbid(site: &str, sink: Value) -> Contract {
    Contract::from_boundary(Some(
        &json!({
            "schema_version":1,
            "nodes":[
                {"id":"typed","kind":"source","endpoint":{"kind":"user_input","input":format!("actor:main/{site}"),"field_path":[]}},
                {"id":"sink","kind":"sink","endpoint":sink}
            ],
            "edges":[{"id":"r1","from":"typed","to":"sink","label":"forbid"}]
        })
        .to_string(),
    ))
    .unwrap()
}

/// The status and dependency kind of rule `r1` and, when the compilation is
/// refused, its code.
fn rule(
    program: &Program,
    policy: &Policy,
    contract: &Contract,
) -> (RuleStatus, Option<DependencyKind>, Option<String>) {
    match check::check_profile_with_contract(
        program,
        policy,
        Profile::Uix1,
        ContractOptions::new(contract),
    ) {
        Ok(checked) => {
            let rule = &checked.flow_contract().rules[0];
            (rule.status, rule.dependency, None)
        }
        Err(failure) => {
            let report = failure.report.expect("the analysis ran");
            (
                report.rules[0].status,
                report.rules[0].dependency,
                Some(failure.diagnostic.code),
            )
        }
    }
}

const HOSTED_APP: &str = r#"app "Synthetic CRM" {
    browser host contract trusted_document_observers;
    layout workspace;
    actor main {
        state customer:text="Synthetic customer";
        state section:text="customers";
        action select(){set section="details";}
        view {
            <button on:click={select()}>Details</button>
            <input bind:value={customer}>
            <table><tbody><tr><td>{customer}</td></tr></tbody></table>
            <p>{section}</p>
        }
    }
}"#;

fn config_names_the_profile(artifacts: &Artifacts) -> bool {
    let script = artifacts.files["app.mjs"].replace("\\\"", "\"");
    script.contains(r#""presentation":{"profile":"trusted-document-v1","scope":"document"}"#)
}

/// P5-P7, P16, P17, A2, A6 (was
/// `private_browser_presentation_admits_native_crm_and_retains_private_graph`).
/// The flow graph assertions are retired with `flow.json` (A2, P8-P14).
#[test]
fn the_declaration_adds_the_feature_the_profile_file_and_the_config_member() {
    let artifacts = compile(HOSTED_APP).unwrap();
    let features: Value = serde_json::from_str(&artifacts.files["features.json"]).unwrap();
    let required: Vec<&str> = features["required_features"]
        .as_array()
        .unwrap()
        .iter()
        .map(|feature| feature.as_str().unwrap())
        .collect();
    assert!(required.contains(&"UIX-02.trusted-document-host"));
    assert!(!required.contains(&"UIX-02.private-presentation"));
    let profile: Value =
        serde_json::from_str(&artifacts.files["presentation.profile.json"]).unwrap();
    assert_eq!(
        profile,
        json!({
            "schema_version":2,"profile":"trusted-document-v1","scope":"document",
            "host_contract":"trusted_document_observers","asset_delivery":"files"
        })
    );
    assert!(config_names_the_profile(&artifacts));
    assert!(!artifacts.files["app.mjs"].contains("private-document-v1"));
    for file in OLD_FILES {
        assert!(!artifacts.files.contains_key(file), "{file}");
    }

    // Exactly with the declaration: the same program without it has neither
    // file and no config member, and compiles (the public focus rejection of
    // `browser_presentation_default_retains_public_focus_rejection` is retired
    // with the focus sink labels, P8-P13).
    let plain = compile(&HOSTED_APP.replace(DECLARATION, "")).unwrap();
    assert!(!plain.files.contains_key("features.json"));
    assert!(!plain.files.contains_key("presentation.profile.json"));
    assert!(!config_names_the_profile(&plain));
    for file in OLD_FILES {
        assert!(!plain.files.contains_key(file), "{file}");
    }
}

/// P2, P21, F15 (was
/// `private_browser_presentation_classifies_all_actor_interactions`). No
/// clearance is derived for any actor; the entry holds grants only.
#[test]
fn the_declaration_derives_no_clearance_for_any_actor() {
    let source = r#"app "Sibling" {browser host contract trusted_document_observers;layout workspace;
        actor content {state secret:text="Synthetic";view{<p>{secret}</p>}}
        actor navigation {action idle(){}view{<button on:click={idle()}>Open</button>}}
    }"#;
    let program = link(source).unwrap();
    let prepared = authoring::derive(&program, &BTreeMap::new(), &BTreeMap::new()).unwrap();
    for actor in ["content", "navigation"] {
        assert_eq!(
            serde_json::to_value(&prepared.policy.actors[actor]).unwrap(),
            json!({"reads":[],"uses":[]}),
            "{actor}"
        );
    }
    compile(source).unwrap();
}

/// P8-P13, retired (was
/// `private_browser_presentation_rejects_constant_public_action_write`,
/// `private_browser_presentation_rejects_public_bound_state` and
/// `private_browser_presentation_observer_occurrence_cannot_publish_constants`).
/// An event, binding or observation occurrence is no source and has no
/// endpoint; each formerly rejected program compiles under the declaration.
#[test]
fn occurrences_under_the_declaration_are_not_vetoed() {
    for (case, source) in [
        (
            "constant capability write from a click",
            r#"app "Constant" {browser host contract trusted_document_observers;layout workspace;
                data outbound {value:text="";}
                capability publish writes outbound.value;
                actor main {uses publish;action send(){invoke publish("constant");}
                    view{<button on:click={send()}>Send</button>}}
            }"#,
        ),
        (
            "bound input",
            r#"app "Binding" {browser host contract trusted_document_observers;layout workspace;
                actor main {state text:text="";view{<input bind:value={text}>}}
            }"#,
        ),
        (
            "constant capability write from an observer",
            r#"app "Observer" {browser host contract trusted_document_observers;layout workspace;
                data out {value:text="";} capability publish writes out.value;
                actor main {uses publish; action send(){invoke publish("constant");}
                    view{<p on:observe={send()}>Observed</p>}}
            }"#,
        ),
    ] {
        if let Err(error) = compile(source) {
            panic!("{case}: {error}");
        }
    }
}

/// P8-P13, retired (was
/// `private_browser_presentation_timer_callback_keeps_occurrence_when_payload_is_empty`).
/// The timer callback that writes actor state compiles under the declaration.
#[test]
fn a_timer_callback_under_the_declaration_is_not_vetoed() {
    check_policy(&declared(timers::SOURCE), &timers::policy()).unwrap();
}

/// Kept (was `private_browser_presentation_preserves_missing_export_denial`).
/// The declaration grants no authority that is independently unavailable.
#[test]
fn the_declaration_preserves_missing_export_denial() {
    let source = r#"app "Authority" {browser host contract trusted_document_observers;layout workspace;
        capability missing query(text)->text;
        actor main {uses missing;view{<button>Unavailable</button>}}
    }"#;
    let error = compile(source)
        .err()
        .expect("missing export must remain unavailable");
    assert_eq!(error.code, "PN_SOURCE_AUTHORITY", "{error}");
}

/// G10, G11 (was `browser_presentation_explicit_public_matches_omitted_behavior`).
/// No default classification exists to compare with: the statement itself is
/// refused, for either label, and nothing is rewritten.
#[test]
fn the_removed_presentation_statement_is_label_removed() {
    for label in ["public", "private"] {
        let source = format!(
            "app \"Removed\" {{browser presentation {label};layout workspace;actor main{{view{{<button>Open</button>}}}}}}"
        );
        let error = compile(&source).err().expect("removed statement");
        assert_eq!(error.code, "LABEL_REMOVED", "{label}: {error}");
        assert_eq!(
            parser::parse(&source).err().unwrap().code,
            "LABEL_REMOVED",
            "{label}"
        );
    }
}

/// P1 (inline half), P3, P15, P19 (was
/// `private_browser_presentation_asset_delivery_is_admitted_and_cannot_be_swapped`).
/// Asset delivery is no part of the declaration: both deliveries are admitted
/// and the profile file states the delivery emitted. The `UIX_PRESENTATION`
/// and `PN_BUILD` delivery checks are retired; no successor delivery check
/// exists (dispositions 9.6), which is recorded for the owner, not asserted.
/// This shows admission and the emitted profile file under each delivery. It
/// checks no contract and does not show that the contract analysis reads the
/// delivery: a build plan takes no contract, and `check_profile_with_contract`
/// analyses with file delivery whatever a plan would select.
#[test]
fn asset_delivery_is_selected_by_the_build_plan_not_by_the_declaration() {
    use wodget::providers::neutral::build::Plan;
    let source = r#"app "Hosted assets" {browser host contract trusted_document_observers;layout workspace;
        asset red:image from "./red.png";asset body:font from "./body.ttf" licenses ["./OFL.txt"];
        font bodyfont{regular:body;weight:400;style:normal;display:swap;}
        style{.sample{font-family:bodyfont;}}
        actor main {state visible:bool=true;action toggle(){set visible=!visible;}
            view{<button on:click={toggle()}>Toggle</button>
                {#if visible}<img src={red} alt="Synthetic" loading="lazy">{/if}
                <p class="sample">Hosted document</p>}}
    }"#;
    let linked = assets::link(source, "module {}").unwrap();
    let prepared = authoring::derive(&linked.program, &BTreeMap::new(), &BTreeMap::new()).unwrap();
    let inputs = inputs();
    for (delivery, plan) in [
        (
            "inline",
            r#"{"schema_version":2,"target":"embed_static","materials":{},"asset_delivery":"inline"}"#,
        ),
        (
            "files",
            r#"{"schema_version":2,"target":"embed_static","materials":{}}"#,
        ),
    ] {
        let plan = Plan::parse(plan).unwrap();
        let checked = plan
            .admit(
                &linked.program,
                &prepared.policy,
                Profile::Uix1,
                &inputs,
                &prepared.approval,
            )
            .unwrap_or_else(|error| panic!("{delivery}: {error}"));
        let out = plan.emit(&checked, &BTreeMap::new()).unwrap();
        // P18, N17: what `pnAdmit` reads at mount is stated once each in the
        // mounted module. The ignored browser case in
        // `support/private_presentation_browser.rs` alters exactly these.
        for stated in [
            r#"{\"profile\":\"trusted-document-v1\",\"scope\":\"document\"}"#,
            r#",\"UIX-02.trusted-document-host\""#,
        ] {
            assert_eq!(
                out.files["app.mjs"].matches(stated).count(),
                1,
                "{delivery}: {stated}"
            );
        }
        assert_eq!(
            out.files["app.mjs"].contains("data:image/png;base64,"),
            delivery == "inline",
            "{delivery}"
        );
        assert_eq!(
            out.files["app.css"].contains("data:font/ttf;base64,"),
            delivery == "inline",
            "{delivery}"
        );
        let profile: Value = serde_json::from_str(&out.files["presentation.profile.json"]).unwrap();
        assert_eq!(
            profile,
            json!({
                "schema_version":2,"profile":"trusted-document-v1","scope":"document",
                "host_contract":"trusted_document_observers","asset_delivery":delivery
            }),
            "{delivery}"
        );
        for file in OLD_FILES {
            assert!(!out.files.contains_key(file), "{delivery}: {file}");
        }
    }
}

/// P1 (target half), P2 (was
/// `private_browser_presentation_requires_explicit_consumer_clearance_and_native_target`).
/// The declaration needs neutral mounted `web-uix-1`; the `LABEL_AUTHORITY`
/// half (an actor without private clearance) is retired with F15.
#[test]
fn the_declaration_requires_the_neutral_mounted_uix_target() {
    let program = link(HOSTED_APP).unwrap();
    let prepared = authoring::derive(&program, &BTreeMap::new(), &BTreeMap::new()).unwrap();
    let inputs = inputs();
    let legacy = admission::check(
        &program,
        &prepared.policy,
        Profile::Legacy,
        &inputs,
        &prepared.approval,
    )
    .err()
    .expect("legacy profile");
    assert_eq!(legacy.code, "UIX_PROFILE", "{legacy}");
    // Not mounted: the same profile without neutral admission.
    let unmounted = check::check_profile(&program, &prepared.policy, Profile::Uix1)
        .err()
        .expect("not a neutral mounted admission");
    assert_eq!(unmounted.code, "UIX_PROFILE", "{unmounted}");
    admission::check(
        &program,
        &prepared.policy,
        Profile::Uix1,
        &inputs,
        &prepared.approval,
    )
    .unwrap();
}

/// P22, G19 (was
/// `private_browser_presentation_preserves_formatter_and_module_composition`).
#[test]
fn the_declaration_survives_formatting_and_module_composition() {
    let source = r#"app "Components" {browser host contract trusted_document_observers;layout workspace;
        import {Card} from "./card.ifc";
        actor main {state value:text="Synthetic";view{<Card value={value}></Card><button>Open</button>}}
    }"#;
    let module = r#"module {export component Card {prop value:text;view{<p>{value}</p>}}}"#;
    let formatted = wodget::language::formatter::format(source).unwrap();
    assert!(formatted.contains(DECLARATION), "{formatted}");
    let program = modules::link(
        "app.ifc",
        &BTreeMap::from([
            ("app.ifc".into(), formatted),
            ("card.ifc".into(), module.into()),
        ]),
    )
    .unwrap()
    .program;
    assert_eq!(
        program.host_contract,
        Some(HostContract::TrustedDocumentObservers)
    );
    let ast = serde_json::to_value(&program).unwrap();
    assert_eq!(ast["host_contract"], "trusted_document_observers");
    assert!(ast.get("browser_presentation").is_none());
    let prepared = authoring::derive(&program, &BTreeMap::new(), &BTreeMap::new()).unwrap();
    admission::check(
        &program,
        &prepared.policy,
        Profile::Uix1,
        &inputs(),
        &prepared.approval,
    )
    .unwrap();
}

const EXTERNAL: &str = r#"app "External" {layout workspace;
    record Opened {} capability open mutation(text)->Opened;
    actor main {uses open;state target:text="https://example.invalid/";
        view{<input type="text" input="target_text" bind:value={target}>/*LINK*/}}
}"#;

fn external_policy() -> Policy {
    serde_json::from_value(json!({
        "schema_version":3,"data":{},"capabilities":{},"records":{"Opened":{}},
        "actors":{"main":{"reads":[],"uses":["open"]}},
        "operations":{"open":{"kind":"mutation","input":"text","output":{"record":"Opened"},"binding":"open"}},
        "providers":{"open":{"transport":"host","adapter":"external_open","configuration":{"hosts":["example.invalid"]}}}
    }))
    .unwrap()
}

/// F3, F24, P8-P13 (was
/// `private_browser_presentation_native_link_occurrence_is_an_external_effect`).
/// The occurrence veto is retired: a constant external link compiles under the
/// declaration. What a value may reach is a contract rule on `external_open`:
/// a typed destination is violated by value, and the constant destination,
/// with the input still named and bound, passes. A contract is checked without
/// the declaration, because only neutral admission admits the declaration and
/// that path takes no contract.
#[test]
fn a_constant_native_link_compiles_and_a_typed_destination_violates_an_external_open_rule() {
    let policy = external_policy();
    let constant = EXTERNAL.replace(
        "/*LINK*/",
        r#"<a external:open={"https://example.invalid/"}>Open</a>"#,
    );
    check_policy(&declared(&constant), &policy).unwrap();

    let sink = json!({"kind":"host_effect","effect":"external_open","field_path":[]});
    let contract = forbid("target_text", sink);
    let typed =
        parser::parse(&EXTERNAL.replace("/*LINK*/", "<a external:open={target}>Open</a>")).unwrap();
    check::check_profile(&typed, &policy, Profile::Uix1).expect("no contract: compiles");
    assert_eq!(
        rule(&typed, &policy, &contract),
        (
            RuleStatus::Violated,
            Some(DependencyKind::Value),
            Some("FLOW_CONTRACT_VIOLATION".into())
        )
    );
    let constant = parser::parse(&constant).unwrap();
    assert_eq!(
        rule(&constant, &policy, &contract),
        (RuleStatus::Passed, None, None)
    );
}

fn activation_source(argument: &str) -> String {
    let declarations = activation::SOURCE.split(" actor main").next().unwrap();
    format!(
        r#"{declarations} actor main{{uses copy;state content:ClipboardText="Synthetic";action copied(){{}}
        view{{<input type="text" input="content_text" bind:value={{content}}>
        <button activate:click={{copy(CopyInput{{text:{argument}}})}} on:activation={{copied()}}>Copy</button>}}
    }}}}"#
    )
}

/// F27 clipboard half, P8-P13 (was
/// `private_browser_presentation_direct_activation_cannot_disclose_a_constant`).
/// The occurrence veto is retired: copying a constant compiles under the
/// declaration. What a value may reach is a contract rule on `clipboard_write`:
/// copying the typed content is violated by value, and copying the constant,
/// with the input still named and bound, passes.
#[test]
fn a_constant_copy_compiles_and_typed_content_violates_a_clipboard_write_rule() {
    let constant = activation_source(r#"ClipboardText::literal("constant")"#);
    let program = parser::parse(&constant).unwrap();
    let policy = activation::policy(&program);
    check_policy(&declared(&constant), &policy).unwrap();

    let sink = json!({"kind":"host_effect","effect":"clipboard_write","field_path":[]});
    let contract = forbid("content_text", sink);
    assert_eq!(
        rule(&program, &policy, &contract),
        (RuleStatus::Passed, None, None)
    );
    let typed = parser::parse(&activation_source("content")).unwrap();
    check::check_profile(&typed, &policy, Profile::Uix1).expect("no contract: compiles");
    assert_eq!(
        rule(&typed, &policy, &contract),
        (
            RuleStatus::Violated,
            Some(DependencyKind::Value),
            Some("FLOW_CONTRACT_VIOLATION".into())
        )
    );
}

/// Kept (was `browser_presentation_rejects_duplicate_and_module_declarations`).
/// One root declaration names the host; a module cannot declare it and an
/// unknown contract name is refused.
#[test]
fn the_declaration_is_single_root_only_and_closed() {
    let twice = HOSTED_APP.replace(
        "layout workspace;",
        &format!("{DECLARATION}layout workspace;"),
    );
    let error = compile(&twice).err().expect("declared twice");
    assert!(error.message.contains("only once"), "{error}");
    let unknown = HOSTED_APP.replace("trusted_document_observers", "any_host");
    let error = compile(&unknown).err().expect("unknown host contract");
    assert!(
        error.message.contains("unknown browser host contract"),
        "{error}"
    );
    assert!(modules::link("app.ifc", &BTreeMap::from([
        ("app.ifc".into(), "app \"Root\" {import \"./feature.ifc\";layout workspace;actor main{view{<p>Root</p>}}}".into()),
        ("feature.ifc".into(), "module {browser host contract trusted_document_observers;}".into()),
    ])).is_err());
}
