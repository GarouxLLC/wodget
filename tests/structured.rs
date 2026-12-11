use serde_json::json;
use wodget::{
    check::Policy,
    compile,
    flow_contract::{analysis::Report, vocabulary::DependencyKind},
    parser,
    web::profile::Profile,
};

#[path = "support/flow_contract.rs"]
mod contracts;
use contracts::{argument, contract, input, passed, result, violated};

const SOURCE: &str = include_str!("../examples/crm.wodget");
fn dependency(report: &Report) -> DependencyKind {
    report.rules[0].dependency.expect("a violated rule")
}
fn policy() -> Policy {
    serde_json::from_str(include_str!("../examples/crm-policy.json")).unwrap()
}
fn reject(from: &str, to: &str, code: &str) {
    assert!(SOURCE.contains(from));
    let error = compile(&SOURCE.replace(from, to), &policy())
        .err()
        .expect("must reject");
    assert_eq!(error.code, code, "{error}");
}
#[test]
fn crm_emits_typed_resources_and_statements() {
    let a = compile(SOURCE, &policy()).unwrap();
    let ir: serde_json::Value = serde_json::from_str(&a.files["ir.json"]).unwrap();
    assert_eq!(ir["schema_version"], 56);
    assert_eq!(
        ir["actors"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["name"] == "companies")
            .unwrap()["resources"][1]["name"],
        "results"
    );
    // A2 retired: no flow graph is emitted.
    for name in [
        "flow.json",
        "flow.svg",
        "flow-allowed.svg",
        "enforcement.json",
    ] {
        assert!(!a.files.contains_key(name), "{name}");
    }
    assert!(a.files["index.html"].contains("connect-src 'self'"));
}
#[test]
fn structured_values_are_exact_and_null_is_not_an_empty_list() {
    reject("items: [], total: 0", "items: [null], total: 0", "TYPE");
    reject("items: [], total: 0", "items: [\"bad\"], total: 0", "TYPE");
    reject("owner: null, icp: false", "owner: 12, icp: false", "TYPE");
    reject(
        "search: search, sort: ordering",
        "search: search, search: search, sort: ordering",
        "DUPLICATE",
    );
    reject("derive page: CompanyPage", "derive page: text", "TYPE");
    reject("draft.name}</h2>", "draft}</h2>", "TYPE");
    reject(
        "value_or(draft.owner, \"Unassigned\")",
        "draft.owner.name",
        "TYPE",
    );
}
#[test]
fn authority_includes_independent_record_schemas() {
    let mut p = policy();
    p.records.get_mut("Company").unwrap().remove("owner");
    assert_eq!(compile(SOURCE, &p).err().unwrap().code, "SCHEMA_AUTHORITY");
    let mut p = policy();
    p.actors
        .get_mut("companies")
        .unwrap()
        .uses
        .retain(|s| s != "list_companies");
    assert_eq!(compile(SOURCE, &p).err().unwrap().code, "CAP_DENIED");
    let mut p = policy();
    p.providers.get_mut("list_companies").unwrap().path = "https://example.com/leak".into();
    assert_eq!(compile(SOURCE, &p).err().unwrap().code, "PROVIDER_BINDING");
}
#[test]
fn typed_events_paths_and_view_blocks_are_checked() {
    reject("choose(company)", "choose(company.id)", "COMPONENT");
    reject("choose(company)", "choose()", "COMPONENT");
    reject("key company.id", "key company.icp", "TYPE");
    reject("as company key", "as search key", "DUPLICATE");
    reject(
        "bind:value={draft.name}",
        "bind:value={draft.owner}",
        "TYPE",
    );
    reject("{#if results.pending}", "{#if results.status}", "TYPE");
    reject("{/each}", "{/if}", "PARSE");
    reject("on:click={next_page()}", "on:click={next_page(1)}", "TYPE");
}
#[test]
fn resource_lifecycle_rejects_feedback_and_effect_misuse() {
    reject(
        "icp: only_icp });",
        "icp: only_icp }) watch results.pending;",
        "RESOURCE_CYCLE",
    );
    reject("ready load", "ready save", "TYPE");
    reject(
        "set baseline = company;",
        "set baseline = company; refresh detail;",
        "RESOURCE_FEEDBACK",
    );
    reject(
        "set offset = 0; }",
        "let x = await list_companies(CompanyQuery {search: \"\", sort: \"name\", offset: 0, icp: false}); }",
        "EFFECT",
    );
    reject(
        "update_company(draft)",
        "get_company(CompanyId {id: draft.id})",
        "EFFECT",
    );
}

#[test]
fn dependent_resources_are_ordered_and_cycles_include_derived_reads() {
    let source = SOURCE.replace("  derive valid_draft:", "  resource related_query: Company = get_company(CompanyId { id: if has_value(detail.data) then selected_id else \"\" });\n  derive valid_draft:");
    let out = compile(&source, &policy()).unwrap();
    let ir: serde_json::Value = serde_json::from_str(&out.files["ir.json"]).unwrap();
    let editor = ir["actors"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["name"] == "company_editor")
        .unwrap();
    assert_eq!(
        editor["reactivity"]["resource_order"],
        serde_json::json!([
            "location",
            "detail",
            "activity",
            "related_people",
            "related_query"
        ])
    );
    assert_eq!(
        editor["reactivity"]["data_parents"]["related_query"],
        serde_json::json!(["detail", "location"])
    );
    let cycle = source
        .replace(
            "when selected_id != \"\" ready load",
            "when selected_id != \"\" watch cyclic ready load",
        )
        .replace(
            "  derive valid_draft:",
            "  derive cyclic: text = related_query.status;\n  derive valid_draft:",
        );
    assert_eq!(
        compile(&cycle, &policy()).err().unwrap().code,
        "RESOURCE_CYCLE"
    );
    let action_cycle = source.replace(
        "when selected_id != \"\" ready load",
        "when selected_id != \"\" watch save.pending ready load",
    );
    assert_eq!(
        compile(&action_cycle, &policy()).err().unwrap().code,
        "RESOURCE_CYCLE"
    );
}
#[test]
fn an_input_reaches_a_query_argument_through_assignments_and_view_controls() {
    // F1, resource argument delivery into an operation: converted. Each flow
    // the label vetoed is a rule on the argument of `list_companies`.
    let p = policy();
    let query = || argument("query", "list_companies", json!([]));
    let named = SOURCE.replace(
        "bind:value={search} on:input={reset_page()}",
        "input=\"search\" bind:value={search} on:input={reset_page()}",
    );
    assert_ne!(named, SOURCE);
    compile(&named, &p).unwrap();
    let text = contract(
        vec![input("search", "actor:companies/search"), query()],
        &[("r", "search", "query")],
    );
    let report = violated(&parser::parse(&named).unwrap(), &p, Profile::Legacy, &text);
    assert_eq!(dependency(&report), DependencyKind::Value);
    // An input the query does not read passes, until an assignment branches on
    // it or a control's availability follows it.
    let secret = SOURCE
        .replace(
            "state search: text = \"\";",
            "state search: text = \"\"; state secret: bool = false;",
        )
        .replace(
            "<label class=\"check\"><input type=\"checkbox\" bind:checked={only_icp}",
            "<input type=\"checkbox\" input=\"secret\" bind:checked={secret}><label class=\"check\"><input type=\"checkbox\" bind:checked={only_icp}",
        );
    assert_eq!(secret.matches("input=\"secret\"").count(), 1);
    let text = contract(
        vec![input("secret", "actor:companies/secret"), query()],
        &[("r", "secret", "query")],
    );
    compile(&secret, &p).unwrap();
    passed(&parser::parse(&secret).unwrap(), &p, Profile::Legacy, &text);
    for (from, to) in [
        (
            "action reset_page() { set offset = 0; }",
            "action reset_page() { if (secret) { set offset = 0; } }",
        ),
        ("disabled={offset == 0}", "disabled={secret}"),
    ] {
        let source = secret.replace(from, to);
        assert_ne!(source, secret, "{from}");
        compile(&source, &p).unwrap();
        let report = violated(&parser::parse(&source).unwrap(), &p, Profile::Legacy, &text);
        assert_eq!(dependency(&report), DependencyKind::Control, "{to}");
    }
}
#[test]
fn recursive_schemas_and_deep_initializers_reject() {
    reject(
        "record Company {",
        "record Cycle { child: Cycle; } record Company {",
        "TYPE_CYCLE",
    );
    reject(
        "record Company {",
        "record Bad { field: option<option<text>>; } record Company {",
        "TYPE",
    );
    let nested = format!("{}0{}", "[".repeat(80), "]".repeat(80));
    reject(
        "state offset: number = 0;",
        &format!("state offset: number = {nested};"),
        "PARSE",
    );
}
#[test]
fn fixture_paginates_updates_and_detects_conflicts() {
    let mut f = wodget::fixture::Fixture::default();
    let page = f
        .call(
            "/demo-api/list_companies",
            br#"{"search":"","sort":"name","offset":0,"icp":false}"#,
        )
        .unwrap();
    assert_eq!(page["items"].as_array().unwrap().len(), 5);
    assert_eq!(page["next"], 5);
    let mut company = page["items"][0].clone();
    company["name"] = "Changed".into();
    let body = serde_json::to_vec(&company).unwrap();
    assert_eq!(
        f.call("/demo-api/update_company", &body).unwrap()["version"],
        2
    );
    assert_eq!(f.call("/demo-api/update_company", &body).unwrap_err(), 409);
    let timeline = f
        .call("/demo-api/company_timeline", br#"{"id":"company-01"}"#)
        .unwrap();
    assert_eq!(timeline["events"].as_array().unwrap().len(), 3);
    assert_eq!(
        timeline["events"][0]["event"]["value"]["title"],
        "Follow up with Aster Labs"
    );
    assert_eq!(timeline["events"][1]["event"]["tag"], "Note");
    assert_eq!(timeline["events"][2]["event"]["tag"], "Created");
    assert_eq!(
        f.call("/demo-api/company_timeline", br#"{"id":"missing"}"#)
            .unwrap_err(),
        404
    );
    assert_eq!(
        f.call(
            "/demo-api/list_companies",
            br#"{"search":"","sort":"injected","offset":0,"icp":false}"#
        )
        .unwrap_err(),
        400
    );
}

#[test]
fn async_result_bindings_cannot_alias_across_branches() {
    reject(
        "let result = await update_company(draft);",
        "if (valid_draft) { let same = await update_company(draft); } else { let same = await update_company(draft); } let result = await update_company(draft);",
        "DUPLICATE",
    );
}
#[test]
fn an_awaited_result_controls_what_the_action_sends_afterwards() {
    // F1, await delivery into an operation: converted. The crm `save` action
    // assigns state after its await, a target with no endpoint, so the rule is
    // stated on a program whose action calls a second capability.
    let policy: Policy = serde_json::from_str(r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":["secret","publish"]}},"operations":{"secret":{"kind":"mutation","input":"text","output":"text","binding":"secret","invalidates":[]},"publish":{"kind":"mutation","input":"text","output":"text","binding":"publish","invalidates":[]}},"providers":{"secret":{"transport":"json","path":"/secret"},"publish":{"transport":"json","path":"/publish"}}}"#).unwrap();
    let source = |body: &str| {
        format!(
            r#"app "Flow" {{layout workspace; capability secret mutation(text) -> text; capability publish mutation(text) -> text;
        actor main {{uses secret, publish; action go() {{ {body} }} view {{<button type="button" on:click={{go()}}>Go</button>}} }} }}"#
        )
    };
    let text = contract(
        vec![
            result("secret", "secret", json!([])),
            argument("publish", "publish", json!([])),
        ],
        &[("r", "secret", "publish")],
    );
    for (body, kind) in [
        (
            r#"let value = await secret("id"); await publish(value);"#,
            DependencyKind::Value,
        ),
        (
            r#"await secret("id"); await publish("constant");"#,
            DependencyKind::Control,
        ),
    ] {
        let source = source(body);
        compile(&source, &policy).unwrap();
        let report = violated(
            &parser::parse(&source).unwrap(),
            &policy,
            Profile::Legacy,
            &text,
        );
        assert_eq!(dependency(&report), kind, "{body}");
    }
    let source = source(r#"await publish("constant"); await secret("id");"#);
    compile(&source, &policy).unwrap();
    passed(
        &parser::parse(&source).unwrap(),
        &policy,
        Profile::Legacy,
        &text,
    );
}

#[test]
fn a_query_result_reaches_a_dependent_query_by_value_and_by_control() {
    // F1, resource argument delivery into an operation: converted.
    let policy: Policy = serde_json::from_str(r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":["secret","publish"]}},"operations":{"secret":{"kind":"query","input":"text","output":"text","binding":"secret"},"publish":{"kind":"query","input":"text","output":"text","binding":"publish"}},"providers":{"secret":{"transport":"json","path":"/secret"},"publish":{"transport":"json","path":"/publish"}}}"#).unwrap();
    let source = |input: &str| {
        format!(
            r#"app "Flow" {{layout workspace; capability secret query(text) -> text; capability publish query(text) -> text;
        actor main {{uses secret, publish; resource first: text = secret("id"); resource next: text = {input}; view {{<p>Flow test</p>}} }} }}"#
        )
    };
    let text = contract(
        vec![
            result("secret", "secret", json!([])),
            argument("publish", "publish", json!([])),
        ],
        &[("r", "secret", "publish")],
    );
    for (input, kind) in [
        (r#"publish(value_or(first.data,""))"#, DependencyKind::Value),
        (
            r#"publish("constant") when first.status != "error""#,
            DependencyKind::Control,
        ),
        (
            r#"publish("constant") watch first.pending"#,
            DependencyKind::Control,
        ),
    ] {
        let source = source(input);
        compile(&source, &policy).unwrap();
        let report = violated(
            &parser::parse(&source).unwrap(),
            &policy,
            Profile::Legacy,
            &text,
        );
        assert_eq!(dependency(&report), kind, "{input}");
    }
    let source = source(r#"publish("constant")"#);
    compile(&source, &policy).unwrap();
    passed(
        &parser::parse(&source).unwrap(),
        &policy,
        Profile::Legacy,
        &text,
    );
}
