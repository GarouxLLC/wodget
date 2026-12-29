//! Standalone integration tests and latency checks for the embeddable `wodget-ide` crate.

use std::time::Instant;
use wodget_ide::{
    CompileTarget, DomVocabContext, FlowEndpointFilter, IdeEngine, SymbolQuery, WorkspaceSnapshot,
    list_resources, read_resource,
};

fn synthetic_workspace(actor_count: usize) -> WorkspaceSnapshot {
    let mut snap = WorkspaceSnapshot::new();
    let mut app = String::from("app \"Synthetic\" {\n  layout workspace;\n");
    app.push_str("  data shared {\n    status: text = \"ok\";\n  }\n");
    app.push_str("  capability set_status writes shared.status;\n");

    let mut actor_policies = Vec::new();
    for i in 0..actor_count {
        if i == 0 {
            app.push_str(
                "  actor actor_0 {\n\
                 \x20   uses set_status;\n\
                 \x20   state draft: text = \"hello\";\n\
                 \x20   action send() { invoke set_status(draft); }\n\
                 \x20   view { <section><input input=\"draft\" bind:value={draft}><button on:click={send()}>Send</button></section> }\n\
                 \x20 }\n",
            );
            actor_policies
                .push("\"actor_0\": {\"reads\": [], \"uses\": [\"set_status\"]}".to_owned());
        } else {
            app.push_str(&format!(
                "  actor actor_{i} {{\n\
                 \x20   reads shared;\n\
                 \x20   state count_{i}: number = {i};\n\
                 \x20   view {{ <section><p>{{shared.status}}</p><span>{{count_{i}}}</span></section> }}\n\
                 \x20 }}\n"
            ));
            actor_policies.push(format!(
                "\"actor_{i}\": {{\"reads\": [\"shared\"], \"uses\": []}}"
            ));
        }
    }
    app.push_str("}\n");

    let policy = format!(
        "{{\n\
         \x20 \"schema_version\": 3,\n\
         \x20 \"data\": {{ \"shared\": {{ \"fields\": {{ \"status\": \"text\" }} }} }},\n\
         \x20 \"capabilities\": {{ \"set_status\": {{ \"store\": \"shared\", \"field\": \"status\" }} }},\n\
         \x20 \"actors\": {{ {} }}\n\
         }}",
        actor_policies.join(", ")
    );

    snap.set_file("app.wodget", app).unwrap();
    snap.set_policy(Some("policy.json"), policy).unwrap();
    snap.set_entry("app.wodget").unwrap();
    snap
}

#[test]
fn standalone_crate_end_to_end_pipeline() {
    let snap = synthetic_workspace(4);
    let mut engine = IdeEngine::new(snap);

    let diag = engine.diagnose(true);
    assert!(diag.valid, "diagnostics: {:?}", diag.diagnostics);

    let summary = engine.workspace_summary();
    assert_eq!(summary.actors.len(), 4);
    assert_eq!(summary.stores, vec!["shared"]);

    let endpoints = engine
        .list_flow_endpoints(FlowEndpointFilter::All)
        .expect("list endpoints");
    assert!(!endpoints.endpoints.is_empty());

    let compile = engine
        .compile_summary(CompileTarget::Wasm, true)
        .expect("compile_summary");
    assert_eq!(compile.actors.len(), 4);
    assert!(compile.relay_edge_count >= 3);
    assert_eq!(compile.fetch_profile.status, "applicable_conditional");

    // Re-exported wodget_dom_vocab works directly alongside IdeEngine.
    assert!(wodget_ide::wodget_dom_vocab::is_allowed_html_tag("section"));
    let vocab = engine.query_dom_vocab(Some("div"), None, None, DomVocabContext::Template);
    assert_eq!(vocab.allowed, Some(true));

    // Compiler-generated resources are accessible from standalone crate.
    assert!(!list_resources().is_empty());
    assert!(read_resource("wodget://docs/overview").is_ok());
}

#[test]
fn warm_cache_queries_meet_interactive_latency_bounds() {
    let snap = synthetic_workspace(4);
    let mut engine = IdeEngine::new(snap);

    // Warm up caches.
    assert!(engine.diagnose(true).valid);
    let _ = engine.workspace_summary();

    // Warm hover / inspect_symbol latency.
    let t_inspect = Instant::now();
    let sym = engine
        .inspect_symbol(&SymbolQuery::Name {
            symbol: "actor_0.draft".into(),
        })
        .expect("actor_0.draft");
    let inspect_elapsed = t_inspect.elapsed();
    assert_eq!(sym.ty.as_deref(), Some("text"));
    assert!(
        inspect_elapsed.as_millis() < 250,
        "warm inspect_symbol took {}ms",
        inspect_elapsed.as_millis()
    );

    // DOM vocab + policy description latency.
    let t_meta = Instant::now();
    let _ = engine.query_dom_vocab(
        Some("input"),
        Some("value"),
        Some("ok"),
        DomVocabContext::Wfrm,
    );
    let _ = engine.describe_policy(None, None, None).unwrap();
    let meta_elapsed = t_meta.elapsed();
    assert!(
        meta_elapsed.as_millis() < 250,
        "query_dom_vocab + describe_policy took {}ms",
        meta_elapsed.as_millis()
    );

    // Warm diagnose cache hit latency.
    let t_diag = Instant::now();
    assert!(engine.diagnose(true).valid);
    let diag_elapsed = t_diag.elapsed();
    assert!(
        diag_elapsed.as_millis() < 250,
        "cached diagnose took {}ms",
        diag_elapsed.as_millis()
    );
}
