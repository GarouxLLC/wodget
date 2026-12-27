use serde_json::{Value, json};
use wodget::{
    ast::{Node, Program, Type},
    check::{Policy, css_property},
    compile,
    flow_contract::{RuleStatus, vocabulary::DependencyKind},
    lexer, parser,
    web::profile::Profile,
};

#[path = "support/flow_contract.rs"]
mod contracts;
#[path = "support/runtime_regressions.rs"]
mod runtime_regressions_fixture;
use contracts::{argument, contract, input, passed, status, violated};

const SOURCE: &str = include_str!("../examples/studio.wodget");
fn policy() -> Policy {
    serde_json::from_str(include_str!("../examples/policy.json")).unwrap()
}
fn rejects(source: &str, code: &str) {
    let error = compile(source, &policy()).err().expect("must reject");
    assert_eq!(error.code, code, "{error}");
}
/// The studio source with the notebook draft and the publisher's announcement
/// named as input sites, so that a flow contract can select them as sources.
fn studio() -> String {
    let source = SOURCE
        .replace("bind:value={draft}", "input=\"draft\" bind:value={draft}")
        .replace(
            "bind:value={announcement}",
            "input=\"announcement\" bind:value={announcement}",
        );
    assert_eq!(source.matches("input=\"").count(), 2);
    source
}
fn parsed(source: &str) -> Program {
    parser::parse(source).unwrap()
}
fn draft() -> Value {
    input("draft", "actor:notebook_editor/draft")
}
fn announcement() -> Value {
    input("announcement", "actor:publisher/announcement")
}
fn board() -> Value {
    argument("board_message", "post_message", json!([]))
}
fn dependency(report: &wodget::flow_contract::analysis::Report) -> DependencyKind {
    report.rules[0].dependency.expect("a violated rule")
}

#[test]
fn parses_compartment_and_dom_asts() {
    let p = parser::parse(SOURCE).unwrap();
    assert_eq!(p.data.len(), 2);
    assert_eq!(p.actors.len(), 3);
    assert_eq!(p.actors[0].state[0].field.ty, Type::Text);
    assert!(matches!(p.actors[0].view[0], Node::Element { .. }));
}
#[test]
fn emits_reproducible_complete_standalone_assets() {
    let a = compile(SOURCE, &policy()).unwrap();
    let b = compile(SOURCE, &policy()).unwrap();
    assert_eq!(a.files, b.files);
    for name in [
        "index.html",
        "app.css",
        "app.js",
        "ses.js",
        "ast.json",
        "ir.json",
        "flow-contract.evidence.json",
    ] {
        assert!(a.files.contains_key(name));
    }
    // A1, A2, A4-A6: the label-era enforcement record and flow graph are not
    // emitted under any name.
    for name in [
        "enforcement.json",
        "flow.json",
        "flow.svg",
        "flow-allowed.svg",
    ] {
        assert!(!a.files.contains_key(name), "{name}");
    }
    assert_eq!(
        serde_json::from_str::<Value>(&a.files["flow-contract.evidence.json"]).unwrap()["status"],
        "not_requested"
    );
    assert!(a.files["app.js"].contains("new Compartment({api})"));
    assert!(a.files["index.html"].contains("connect-src 'none'"));
    assert!(a.warnings.is_empty());
}

/// The second argument of every `fetch(` call in emitted JavaScript, as
/// written: the text of the object literal it is given. Panics on a call
/// whose second argument is not an object literal, which this test cannot
/// read.
fn fetch_options(js: &str) -> Vec<&str> {
    /// One step of a scan that skips string literals and counts brackets.
    /// Returns the byte when it is outside a string.
    fn step(bytes: &[u8], index: &mut usize, quote: &mut Option<u8>) -> Option<u8> {
        let byte = bytes[*index];
        *index += 1;
        match *quote {
            Some(open) => {
                if byte == b'\\' {
                    *index += 1;
                } else if byte == open {
                    *quote = None;
                }
                None
            }
            None if matches!(byte, b'\'' | b'"' | b'`') => {
                *quote = Some(byte);
                None
            }
            None => Some(byte),
        }
    }
    let bytes = js.as_bytes();
    let mut calls = Vec::new();
    for (at, _) in js.match_indices("fetch(") {
        if at > 0 && (bytes[at - 1].is_ascii_alphanumeric() || b"_$.".contains(&bytes[at - 1])) {
            continue;
        }
        let mut index = at + "fetch(".len();
        let mut quote = None;
        let mut depth = 0usize;
        // The first argument, up to the comma at depth zero.
        loop {
            match step(bytes, &mut index, &mut quote) {
                Some(b'(' | b'[' | b'{') => depth += 1,
                Some(b')' | b']' | b'}') => {
                    assert!(depth > 0, "a fetch call with one argument at {at}");
                    depth -= 1;
                }
                Some(b',') if depth == 0 => break,
                _ => (),
            }
        }
        while bytes[index].is_ascii_whitespace() {
            index += 1;
        }
        assert_eq!(
            bytes[index],
            b'{',
            "fetch options that are not an object literal: {}",
            &js[at..(index + 40).min(js.len())]
        );
        // The object literal, to its balanced closing brace.
        let begin = index;
        loop {
            match step(bytes, &mut index, &mut quote) {
                Some(b'(' | b'[' | b'{') => depth += 1,
                Some(b')' | b']' | b'}') => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                _ => (),
            }
        }
        calls.push(&js[begin..index]);
    }
    calls
}

/// Coverage review S3 of 2026-11-14, and R2-S6: the standalone page and the
/// static page carry a referrer policy of `no-referrer` before any element
/// that makes a request, and every `fetch` of the emitted runtime asks for
/// no referrer, so no request carries the page location that published
/// routes write. Mounted targets rely on the host's header instead (limit
/// 41 of docs/flow-contract-analysis.md), which this test does not cover.
#[test]
fn standalone_and_static_pages_send_no_referrer() {
    use wodget::{check, web};
    let standalone = compile(SOURCE, &policy()).unwrap();
    let program = parser::parse(SOURCE).unwrap();
    let configuration = policy();
    let checked = check::check(&program, &configuration).unwrap();
    let static_page = web::static_execution::emit(&checked, None).unwrap();
    for (target, files) in [
        ("compile", &standalone.files),
        ("compile-web-static", &static_page.files),
    ] {
        let html = &files["index.html"];
        let meta = html
            .find(r#"<meta name="referrer" content="no-referrer">"#)
            .unwrap_or_else(|| panic!("{target}: no referrer policy"));
        for element in ["<script", "<link", "<img", "<style", "<iframe", "<object"] {
            if let Some(at) = html.find(element) {
                assert!(meta < at, "{target}: {element} before the referrer policy");
            }
        }
        let calls = fetch_options(&files["app.js"]);
        assert!(!calls.is_empty(), "{target}: no fetch call found");
        for options in calls {
            assert!(
                options.contains("referrerPolicy:'no-referrer'"),
                "{target}: {options}"
            );
        }
    }
}

#[test]
fn web_backend_is_independent_of_demo_presentation() {
    use wodget::{check, demo, web};
    let source = SOURCE.replacen("app \"", "app \"<Title>& ", 1);
    let program = parser::parse(&source).unwrap();
    let policy = policy();
    let checked = check::check(&program, &policy).unwrap();
    let bare = web::emit(&checked);
    let demo = demo::emit(&checked);
    assert_eq!(bare.files, web::emit(&checked).files);
    for name in [
        "app.js",
        "ses.js",
        "ast.json",
        "ir.json",
        "flow-contract.evidence.json",
    ] {
        assert_eq!(bare.files[name], demo.files[name], "shell changed {name}");
    }
    assert!(bare.files["index.html"].contains("&lt;Title&gt;&amp;"));
    assert!(demo.files["index.html"].contains("&lt;Title&gt;&amp;"));
    for marker in ["Wodget", "lab-status", "<header", "<footer"] {
        assert!(!bare.files["index.html"].contains(marker));
        assert!(demo.files["index.html"].contains(marker));
    }
    // M8, A11: the demonstration shell has no flow inspector.
    for files in [&bare.files, &demo.files] {
        assert!(!files["index.html"].contains("flow-inspector"));
        assert!(!files["app.css"].contains("flow-inspector"));
    }
    assert!(demo.files["app.css"].starts_with(&bare.files["app.css"]));

    let chrome = web::Chrome {
        before_app: "<header>Custom host</header>".into(),
        after_app: "<footer>Custom footer</footer>".into(),
        css: "header{color:blue}".into(),
    };
    let custom = web::emit_with_chrome(&checked, &chrome);
    assert!(custom.files["index.html"].contains("<header>Custom host</header>\n<main"));
    assert!(custom.files["index.html"].contains(
        "</main><p data-session-status hidden role=\"status\"></p><footer>Custom footer</footer>"
    ));
    assert!(custom.files["app.css"].ends_with(&chrome.css));
    assert_eq!(custom.files["app.js"], bare.files["app.js"]);
}

#[test]
fn lexes_unicode_escapes_comments_and_locations() {
    let t = lexer::lex("// comment\n\"café \\u263a\"\nvalue").unwrap();
    assert_eq!(t[0].kind, lexer::Kind::String("café ☺".into()));
    assert_eq!((t[1].line, t[1].column), (3, 1));
}
#[test]
fn rejects_bad_tokens_and_unterminated_strings() {
    assert_eq!(lexer::lex("@").unwrap_err().code, "LEX_CHARACTER");
    assert_eq!(lexer::lex("\"unfinished").unwrap_err().code, "LEX_STRING");
    assert_eq!(lexer::lex("\"\\q\"").unwrap_err().code, "LEX_STRING");
}
#[test]
fn rejects_a_read_the_policy_does_not_grant() {
    // N4: the actor's policy `reads` list is the whole check.
    rejects(
        &SOURCE.replacen("reads board;", "reads board, notebook;", 1),
        "READ_DENIED",
    );
}
#[test]
fn source_cannot_grant_itself_new_capabilities() {
    rejects(
        &SOURCE.replace("\r\n", "\n").replace(
            "actor reader {\n    reads board;",
            "actor reader {\n    reads board; uses post_message;",
        ),
        "CAP_DENIED",
    );
}
#[test]
fn capability_target_cannot_be_rebound() {
    rejects(
        &SOURCE.replace(
            "capability post_message writes board.message;",
            "capability post_message writes notebook.note;",
        ),
        "CAP_AUTHORITY",
    );
}
#[test]
fn a_data_label_is_removed_syntax_and_not_an_authority_question() {
    // F15, F16 retired: no source label is compared with the policy. G5: the
    // label itself is rejected.
    for label in ["public", "private"] {
        rejects(
            &SOURCE.replace("data notebook {", &format!("data notebook {label} {{")),
            "LABEL_REMOVED",
        );
    }
}
#[test]
fn rejects_type_mismatch_unknown_references_and_missing_use() {
    rejects(
        &SOURCE.replace("invoke save_note(draft)", "invoke save_note(12)"),
        "TYPE",
    );
    rejects(
        &SOURCE.replace("invoke save_note(draft)", "invoke save_note(missing)"),
        "UNKNOWN_STATE",
    );
    rejects(
        &SOURCE.replace("uses save_note, post_message;", "uses post_message;"),
        "CAP_DENIED",
    );
}
#[test]
fn rejects_duplicate_names_and_unsafe_identifiers() {
    rejects(
        &SOURCE.replace(
            "state draft: text =",
            "state draft: text = \"x\"; state draft: text =",
        ),
        "DUPLICATE",
    );
    rejects(&SOURCE.replace("actor reader", "actor __proto__"), "PARSE");
}
#[test]
fn rejects_css_network_and_html_escape_hatches() {
    assert!(css_property("background", "url(https://evil.invalid/x)").is_err());
    assert!(css_property("color", "#fff; background:red").is_err());
    assert!(css_property("content", "attr(data-secret)").is_err());
    assert!(css_property("background", "\\75rl(x)").is_err());
    rejects(
        &SOURCE.replace(
            "<p class=\"status\" role=\"status\" data-runtime-status=\"true\"></p>",
            "<script>alert(1)</script>",
        ),
        "DOM_TAG",
    );
}
#[test]
fn escapes_html_title_and_serializes_code_literals() {
    let source = SOURCE.replacen(
        "Small interfaces, explicit boundaries.",
        "<img src=x onerror=alert(1)>",
        1,
    );
    let a = compile(&source, &policy()).unwrap();
    assert!(!a.files["index.html"].contains("<img src=x"));
    assert!(a.files["index.html"].contains("&lt;img"));
}
#[test]
fn rejects_trailing_and_excessively_nested_input() {
    rejects(&(SOURCE.to_owned() + "surprise"), "PARSE");
    let nested = format!("{}draft{}", "(".repeat(40), ")".repeat(40));
    rejects(
        &SOURCE.replace(
            "invoke save_note(draft)",
            &format!("invoke save_note({nested})"),
        ),
        "PARSE",
    );
}
#[test]
fn policy_schema_rejects_unknown_fields_and_versions() {
    assert!(serde_json::from_str::<Policy>(r#"{"schema_version":3,"data":{},"actors":{},"capabilities":{},"allow_everything":true}"#).is_err());
    // S1: a label-era version is refused when a policy is read, and a version
    // set on a built policy is refused when it is used.
    for version in [1, 2, 4] {
        let text = format!(
            r#"{{"schema_version":{version},"data":{{}},"actors":{{}},"capabilities":{{}}}}"#
        );
        assert_eq!(
            Policy::from_json(&text).err().unwrap().code,
            "POLICY_VERSION",
            "{version}"
        );
        let mut p = policy();
        p.schema_version = version;
        assert_eq!(compile(SOURCE, &p).err().unwrap().code, "POLICY_VERSION");
    }
}
#[test]
fn malformed_and_nested_forms_reject() {
    rejects(
        &SOURCE.replace(
            "<p class=\"status\" role=\"status\" data-runtime-status=\"true\"></p>",
            "<button type=\"submit\">Invalid</button>",
        ),
        "DOM_FORM",
    );
    rejects(
        &SOURCE.replace(
            "<form on:submit={save}>",
            "<form on:submit={save}><form on:submit={save}></form>",
        ),
        "DOM_FORM",
    );
}

#[test]
fn native_markup_mixed_text_and_standard_css() {
    let a = compile(
        &SOURCE.replace(
            "<h2>Your notebook</h2>",
            "<h2>Your <em>notebook</em> &amp; notes &#x1f44b;</h2>",
        ),
        &policy(),
    )
    .unwrap();
    assert!(a.files["app.css"].contains(".panel.private-panel{"));
    assert!(
        a.files["app.css"]
            .contains("grid-template-columns:repeat(auto-fit, minmax(min(100%, 320px), 1fr))")
    );
    assert!(a.files["app.css"].contains("gap:0.75rem"));
    assert!(a.files["app.js"].contains("& notes 👋"));
    assert!(css_property("columns", "auto").is_err());
    assert!(css_property("font-family", "system").is_ok());
}

#[test]
fn typed_bindings_reject_wrong_types_properties_and_nonlocal_targets() {
    for (from, to, code) in [
        ("bind:value={visits}", "bind:value={announcement}", "TYPE"),
        (
            "bind:checked={acknowledged}",
            "bind:checked={visits}",
            "TYPE",
        ),
        (
            "bind:checked={acknowledged}",
            "bind:value={acknowledged}",
            "TYPE",
        ),
        ("bind:value={draft}", "bind:value={visits}", "UNKNOWN_STATE"),
        (
            "bind:value={draft}",
            "bind:value={board.message}",
            "UNKNOWN_STATE",
        ),
        ("bind:value={draft}", "bind:value={length(draft)}", "PARSE"),
        ("bind:value={draft}", "", "TYPE"),
        ("on:submit={save}", "on:submit={missing}", "UNKNOWN_ACTION"),
        ("on:click={visit}", "on:input={visit}", "DOM_EVENT"),
    ] {
        assert!(SOURCE.contains(from));
        rejects(&SOURCE.replace(from, to), code);
    }
}

#[test]
fn attributes_ids_and_references_are_checked() {
    for (from, to, code) in [
        ("id=\"draft\"", "id=\"draft\" id=\"other\"", "DUPLICATE"),
        ("id=\"visits\"", "id=\"draft\"", "DUPLICATE"),
        ("for=\"visits\"", "for=\"missing\"", "DOM_REFERENCE"),
        (
            "<h2>Shared view</h2>",
            "<label for=\"draft\">Cross actor</label>",
            "DOM_REFERENCE",
        ),
        (
            "<h2>Your notebook</h2>",
            "<h2 onclick=\"alert(1)\">Your notebook</h2>",
            "DOM_ATTRIBUTE",
        ),
        (
            "<h2>Your notebook</h2>",
            "<h2 style=\"color:red\">Your notebook</h2>",
            "DOM_ATTRIBUTE",
        ),
        // img is parsed as a void element: in web-uix-1 it requires a declared asset src
        // (DOM_ATTRIBUTE), while web-legacy rejects the tag itself (DOM_TAG, checked below).
        ("<h2>Your notebook</h2>", "<img src=\"x\">", "DOM_ATTRIBUTE"),
        (
            "on:submit={save}",
            "on:submit={save} action=\"https://evil.invalid\"",
            "DOM_ATTRIBUTE",
        ),
        (
            "<h2>Your notebook</h2>",
            "<h2 id=\"title\">Your notebook</h2><label for=\"title\">Wrong</label>",
            "DOM_REFERENCE",
        ),
    ] {
        rejects(&SOURCE.replace(from, to), code);
    }
    assert_eq!(
        wodget::check::check_profile(
            &parsed(&SOURCE.replace("<h2>Your notebook</h2>", "<img src=\"x\">")),
            &policy(),
            Profile::Legacy,
        )
        .err()
        .unwrap()
        .code,
        "DOM_TAG"
    );
}

#[test]
fn templates_are_strict_bounded_and_report_source_locations() {
    for replacement in [
        "<h2>Bad</h3>",
        "<h2>Unclosed",
        "<h2>&unknown;</h2>",
        "<h2 title=\"x\"class=\"panel\">Bad</h2>",
    ] {
        rejects(
            &SOURCE.replace("<h2>Your notebook</h2>", replacement),
            "PARSE",
        );
    }
    let nested = format!("{}deep{}", "<div>".repeat(40), "</div>".repeat(40));
    rejects(&SOURCE.replace("<h2>Your notebook</h2>", &nested), "PARSE");
    let source = SOURCE.replace("<h2>Your notebook</h2>", "<h2>{draft + }</h2>");
    let error = parser::parse(&source).unwrap_err();
    assert!(error.line > 30 && error.column > 1, "{error}");
    // HTML attributes use entity escaping, not JSON/backslash escaping.
    compile(
        &SOURCE.replace(
            "<h2>Your notebook</h2>",
            r#"<h2 title="C:\">Your notebook</h2>"#,
        ),
        &policy(),
    )
    .unwrap();
    let named_view = SOURCE.replace("actor reader", "actor view");
    let mut p = policy();
    let actor = p.actors.remove("reader").unwrap();
    p.actors.insert("view".into(), actor);
    compile(&named_view, &p).unwrap();
}

#[test]
fn css_rejects_escape_hatches_and_preserves_cascade_order() {
    for css in [
        "@import url(x);",
        ".panel { background: url(x); }",
        ".panel { --value: url(x); }",
        ".panel { color: attr(data-secret); }",
        ".panel { color: #fff !important; }",
        ".panel { font-family: url(x); }",
        ".panel { grid-template-columns: repeat(999999, 1fr); }",
    ] {
        assert!(wodget::css::parse(css, 1, 1).is_err(), "{css}");
    }
    // Host selectors now parse for legacy migration. UIX rejects their use at
    // profile admission (covered by uix_styles), rather than in the CSS parser.
    assert!(wodget::css::parse("[data-secret] { color:red; }", 1, 1).is_ok());
    let source = SOURCE.replace(
        "style {",
        "style { /* native cascade */ .panel { color: red; color: blue; } .panel { color: green; }",
    );
    let a = compile(&source, &policy()).unwrap();
    assert!(a.files["app.css"].contains(".panel{color:red;color:blue;}\n.panel{color:green;}"));
}

#[test]
fn a_contract_rule_on_a_capability_argument_fails_compilation_with_the_path() {
    // F1, invoke delivery into an operation: converted. The flow the label
    // vetoed is a contract rule on the capability's argument; without a
    // contract the same program compiles.
    let source = include_str!("../examples/invalid-private-flow.wodget");
    compile(source, &policy()).unwrap();
    let failure = contracts::run(
        &parsed(source),
        &policy(),
        Profile::Legacy,
        include_str!("../examples/invalid-private-flow.contract.json"),
    )
    .err()
    .unwrap();
    let error = &failure.diagnostic;
    assert_eq!(error.code, "FLOW_CONTRACT_VIOLATION");
    assert_eq!((error.line, error.column), (11, 28), "{error}");
    for text in [
        "draft_stays_off_the_board",
        "actor:notebook_editor/draft",
        "post_message",
        "value dependency",
    ] {
        assert!(error.message.contains(text), "{error}");
    }
    assert_eq!(dependency(&failure.report.unwrap()), DependencyKind::Value);
    // Counter-case: the same input site, bound to the same state, and a
    // literal argument. The published contract passes.
    let fixed = source.replace(
        "invoke post_message(draft)",
        "invoke post_message(\"Synthetic literal\")",
    );
    assert_ne!(fixed, source);
    compile(&fixed, &policy()).unwrap();
    passed(
        &parsed(&fixed),
        &policy(),
        Profile::Legacy,
        include_str!("../examples/invalid-private-flow.contract.json"),
    );
    let rule = contract(vec![draft(), board()], &[("r", "draft", "board_message")]);
    // The unedited studio program passes the rule its edit violates.
    passed(&parsed(&studio()), &policy(), Profile::Legacy, &rule);
    let leaked = studio().replace(
        "invoke post_message(board.message)",
        "invoke post_message(draft)",
    );
    compile(&leaked, &policy()).unwrap();
    let report = violated(&parsed(&leaked), &policy(), Profile::Legacy, &rule);
    assert_eq!(status(&report, "r"), RuleStatus::Violated);
    assert_eq!(dependency(&report), DependencyKind::Value);
    // Deriving a number from the draft does not take the draft out of it.
    let source = studio()
        .replace(
            "uses save_note, post_message;",
            "uses save_note, post_message, count_visit;",
        )
        .replace(
            "invoke post_message(board.message)",
            "invoke count_visit(length(draft))",
        );
    let mut p = policy();
    p.actors
        .get_mut("notebook_editor")
        .unwrap()
        .uses
        .push("count_visit".into());
    compile(&source, &p).unwrap();
    let counted = contract(
        vec![draft(), argument("count", "count_visit", json!([]))],
        &[("r", "draft", "count")],
    );
    let report = violated(&parsed(&source), &p, Profile::Legacy, &counted);
    assert_eq!(dependency(&report), DependencyKind::Value);
    // Counter-case: the same capability is called with a number that is not
    // derived from the draft.
    let constant = source.replace("invoke count_visit(length(draft))", "invoke count_visit(1)");
    assert_ne!(constant, source);
    compile(&constant, &p).unwrap();
    passed(&parsed(&constant), &p, Profile::Legacy, &counted);
}

#[test]
fn a_contract_tells_the_capability_the_draft_reaches_from_the_one_it_does_not() {
    // A2 retired: there is no flow graph to read edges from. What the graph
    // showed for the studio program is asked as two contract rules.
    let text = contract(
        vec![draft(), board(), argument("note", "save_note", json!([]))],
        &[
            ("board", "draft", "board_message"),
            ("note", "draft", "note"),
        ],
    );
    let report = violated(&parsed(&studio()), &policy(), Profile::Legacy, &text);
    assert_eq!(status(&report, "board"), RuleStatus::Passed);
    assert_eq!(status(&report, "note"), RuleStatus::Violated);
    let only = contract(
        vec![draft(), board()],
        &[("board", "draft", "board_message")],
    );
    passed(&parsed(&studio()), &policy(), Profile::Legacy, &only);
    let a = compile(SOURCE, &policy()).unwrap();
    for forbidden in [
        "FORGED_VALUE",
        "FLOW_DENIED",
        "createProvenance",
        "api.literal",
        "api.add",
        "api.length",
    ] {
        assert!(
            !a.files["app.js"].contains(forbidden),
            "runtime still has {forbidden}"
        );
    }
}

#[test]
fn a_store_another_actor_reads_carries_the_draft_to_the_board() {
    // F32, writer half: removed, fixture not written (record row F32). This
    // program has no provider-neutral operations, so it never reached the
    // relay writer veto that row names. What it shows: the draft saved to the
    // notebook store by one actor and posted to the board by another actor
    // that reads the store is a value dependency of the board argument.
    let source = studio()
        .replace("\r\n", "\n")
        .replace(
            "actor publisher {\n    reads board;",
            "actor publisher {\n    reads board, notebook;",
        )
        .replace(
            "invoke post_message(message)",
            "invoke post_message(notebook.note)",
        );
    let mut p = policy();
    let actor = p.actors.get_mut("publisher").unwrap();
    actor.reads.push("notebook".into());
    compile(&source, &p).unwrap();
    let text = contract(vec![draft(), board()], &[("r", "draft", "board_message")]);
    let report = violated(&parsed(&source), &p, Profile::Legacy, &text);
    assert_eq!(status(&report, "r"), RuleStatus::Violated);
    assert_eq!(dependency(&report), DependencyKind::Value);
    // Counter-case removing only the dependency: the second actor keeps its
    // read of the store, in the source and in the policy, and posts its own
    // message again.
    let kept = source.replace(
        "invoke post_message(notebook.note)",
        "invoke post_message(message)",
    );
    assert_ne!(kept, source);
    compile(&kept, &p).unwrap();
    passed(&parsed(&kept), &p, Profile::Legacy, &text);
    // The unedited program: the read is removed from the source and from the
    // policy, and the posted argument is the actor's own message.
    passed(&parsed(&studio()), &policy(), Profile::Legacy, &text);
}

#[test]
fn a_literal_argument_carries_only_the_control_dependency_of_its_form() {
    // A2 retired: the graph's per-action source list is gone. The same
    // distinction is a rule the unchanged program violates through the value,
    // the program posting a literal violates only through the validated form
    // that gates its submission, and a literal posted from a plain button
    // passes.
    let text = contract(
        vec![announcement(), board()],
        &[("r", "announcement", "board_message")],
    );
    let report = violated(&parsed(&studio()), &policy(), Profile::Legacy, &text);
    assert_eq!(dependency(&report), DependencyKind::Value);
    let literal = studio().replace(
        "invoke post_message(message)",
        "invoke post_message(\"Fixed literal\")",
    );
    compile(&literal, &policy()).unwrap();
    let report = violated(&parsed(&literal), &policy(), Profile::Legacy, &text);
    assert_eq!(dependency(&report), DependencyKind::Control);
    let mut ungated = literal
        .replace("<form on:submit={publish}>", "<div>")
        .replace(
            "<button type=\"submit\">Publish announcement</button>",
            "<button type=\"button\" on:click={publish}>Publish announcement</button>",
        );
    let close = ungated.rfind("</form>").unwrap();
    ungated.replace_range(close..close + "</form>".len(), "</div>");
    assert_eq!(ungated.matches("on:click={publish}").count(), 1);
    assert!(!ungated.contains("on:submit={publish}"));
    compile(&ungated, &policy()).unwrap();
    passed(&parsed(&ungated), &policy(), Profile::Legacy, &text);
}

fn computed_app(declarations: &str, view: &str) -> String {
    format!(
        "app \"Computed\" {{ layout shell; actor publisher {{ {declarations} view {{ {view} }} }} }}"
    )
}

#[test]
fn computed_fields_resolve_forward_references_types_sources_and_locations() {
    let source = r#"app "Typed" {
  layout shell;
  data board { message: text = "shared"; }
  capability post_message writes board.message;
  actor publisher {
    reads board;
    uses post_message;
    state draft: text = "Hello";
    derive chosen: text = if ready then draft else board.message;
    derive ready: bool = length(draft) > 0;
    action send { invoke post_message(chosen); }
    view { <p>{chosen}</p> }
  }
}"#;
    let artifacts = compile(source, &policy()).unwrap();
    let ir: serde_json::Value = serde_json::from_str(&artifacts.files["ir.json"]).unwrap();
    let actor = &ir["actors"][0];
    let chosen = &actor["derived"][0]["value"];
    assert_eq!(chosen["ty"], "text");
    // I-rows: the typed IR carries no label.
    assert!(chosen.get("label").is_none());
    assert!(!artifacts.files["ir.json"].contains("\"label\""));
    let expression = "if ready then draft else board.message";
    let start = source.find(expression).unwrap();
    assert_eq!(
        chosen["span"],
        serde_json::json!({
            "line":9,"column":27,"file":0,"generated":false,
            "range":{"start":start,"end":start+expression.len()}
        })
    );
    assert_eq!(chosen["kind"]["If"][0]["kind"]["Derived"]["index"], 1);
    assert_eq!(
        chosen["dependencies"]["state:draft"]["source"]["State"]["index"],
        0
    );
    assert_eq!(chosen["dependencies"]["state:draft"]["control"], true);
    assert_eq!(
        chosen["dependencies"]["board.message"]["source"]["Data"]["field_index"],
        0
    );
    assert_eq!(chosen["dependencies"].as_object().unwrap().len(), 2);
    // A2 retired: no flow graph is emitted. Actor metadata and typed IR are
    // not shipped inside executable code.
    assert!(!artifacts.files.contains_key("flow.json"));
    assert!(!artifacts.files["app.js"].contains("control_sources"));
}

#[test]
fn a_condition_is_a_control_dependency_of_what_its_branches_send() {
    // F1, invoke delivery under a control dependency: converted. Literals
    // sent to the capability still tell which branch the input chose.
    let source = include_str!("../examples/invalid-control-flow.wodget");
    let text = include_str!("../examples/invalid-control-flow.contract.json");
    compile(source, &policy()).unwrap();
    let failure = contracts::run(&parsed(source), &policy(), Profile::Legacy, text)
        .err()
        .unwrap();
    let error = &failure.diagnostic;
    assert_eq!(error.code, "FLOW_CONTRACT_VIOLATION");
    assert_eq!((error.line, error.column), (12, 22), "{error}");
    for text in [
        "flag_stays_off_the_board",
        "actor:notebook_editor/flag",
        "post_message",
        "control dependency",
    ] {
        assert!(error.message.contains(text), "{error}");
    }
    assert_eq!(
        dependency(&failure.report.unwrap()),
        DependencyKind::Control
    );
    // A dependency in a branch a constant never selects is still one, and
    // Boolean short-circuiting does not remove an operand.
    for changed in [
        source.replace(
            "if flag then \"yes\" else \"no\"",
            "if true then \"yes\" else if flag then \"yes\" else \"no\"",
        ),
        source.replace("if flag then", "if false && flag then"),
    ] {
        assert_ne!(changed, source);
        let report = violated(&parsed(&changed), &policy(), Profile::Legacy, text);
        assert_eq!(
            status(&report, "flag_stays_off_the_board"),
            RuleStatus::Violated
        );
        assert_eq!(dependency(&report), DependencyKind::Control);
    }
    // Counter-case: the checkbox stays named and bound to `flag`, and what is
    // sent no longer branches on it. The published contract passes.
    let constant = source.replace("if flag then \"yes\" else \"no\"", "\"yes\"");
    assert_ne!(constant, source);
    compile(&constant, &policy()).unwrap();
    passed(&parsed(&constant), &policy(), Profile::Legacy, text);
}

#[test]
fn computed_declarations_are_read_only_and_all_are_checked() {
    for (declarations, code) in [
        ("derive x: number = \"bad\";", "TYPE"),
        ("derive x: text = if 1 then \"a\" else \"b\";", "TYPE"),
        ("derive x: text = if true then \"a\" else 1;", "TYPE"),
        ("derive x: bool = true && 1;", "TYPE"),
        ("derive x: bool = 1 == \"1\";", "TYPE"),
        ("derive x: bool = \"a\" < \"b\";", "TYPE"),
        ("derive x: number = \"a\" - \"b\";", "TYPE"),
        ("derive x: bool = !1;", "TYPE"),
        ("derive x: number = -true;", "TYPE"),
        ("derive x: number = missing;", "UNKNOWN_STATE"),
        ("derive x: text = board.message;", "READ_DENIED"),
        ("derive x: number = 1; derive x: number = 2;", "DUPLICATE"),
        ("state x: number = 0; derive x: number = 1;", "DUPLICATE"),
        ("derive x: number = x + 1;", "DERIVE_CYCLE"),
        (
            "derive x: number = y; derive y: number = x;",
            "DERIVE_CYCLE",
        ),
        ("derive x: number = if true then 1;", "PARSE"),
    ] {
        rejects(
            &computed_app(declarations, "<p>Unused definitions are checked</p>"),
            code,
        );
    }
    rejects(
        &computed_app("derive x: text = \"read only\";", "<input bind:value={x}>"),
        "DERIVED_READ_ONLY",
    );
}

#[test]
fn expression_precedence_spans_and_template_comparisons_are_preserved() {
    use wodget::ast::{BinaryOp as B, ExprKind as E};
    let source = computed_app(
        "derive x: bool = 5-2 + 1 >= 4 && !false || false;",
        "<p>{x}</p>",
    );
    let p = parser::parse(&source).unwrap();
    let E::Binary(B::Or, left, _) = &p.actors[0].derived[0].value.kind else {
        panic!("expected outer or")
    };
    let E::Binary(B::And, comparison, _) = &left.kind else {
        panic!("expected and")
    };
    let E::Binary(B::GreaterEqual, sum, _) = &comparison.kind else {
        panic!("expected comparison")
    };
    let E::Binary(B::Add, subtraction, _) = &sum.kind else {
        panic!("expected sum")
    };
    assert!(matches!(subtraction.kind, E::Binary(B::Subtract, _, _)));
    compile(&source, &policy()).unwrap();
    // A comparison inside interpolation must not start an HTML tag in the lexer.
    compile(
        &computed_app("", "<p>{1 < 2} a lone \" is text</p>"),
        &policy(),
    )
    .unwrap();
    let source = "app \"Span\" {\n layout shell;\n actor publisher {\n view {\n <p>{if 1 then \"a\" else \"b\"}</p>\n }\n }\n}";
    let error = compile(source, &policy()).err().unwrap();
    assert_eq!(error.code, "TYPE");
    assert_eq!((error.line, error.column), (5, 9));
    let negatives = computed_app(
        "state n: number = -2; derive x: number = -n - -3;",
        "<p>{x}</p>",
    );
    compile(&negatives, &policy()).unwrap();
}

#[test]
fn computed_chains_are_bounded_without_expanding_shared_subexpressions() {
    let chain: Vec<_> = (0..33)
        .map(|i| {
            if i == 0 {
                "derive n0: number = 1;".into()
            } else {
                format!("derive n{i}: number = n{} + n{};", i - 1, i - 1)
            }
        })
        .collect();
    let accepted = computed_app(&chain[..32].join("\n"), "<p>{n31}</p>");
    let artifacts = compile(&accepted, &policy()).unwrap();
    let config: serde_json::Value = serde_json::from_str(
        artifacts.files["app.js"]
            .split("const program = ")
            .nth(1)
            .unwrap()
            .split(";\n")
            .next()
            .unwrap(),
    )
    .unwrap();
    assert!(
        config["actors"][0]["code"].as_str().unwrap().len() < 5_000,
        "computed definitions expanded exponentially"
    );
    for declarations in [
        chain.join("\n"),
        chain.iter().rev().cloned().collect::<Vec<_>>().join("\n"),
    ] {
        rejects(&computed_app(&declarations, "<p>bounded</p>"), "IR_SIZE");
    }
    let many = (0..129)
        .map(|i| format!("derive n{i}: number = {i};"))
        .collect::<Vec<_>>()
        .join("\n");
    compile(&computed_app(&many, "<p>{n128}</p>"), &policy()).unwrap();
    // Bound the combined resolver stack, not just each expression or alias chain.
    let nested: Vec<_> = (0..20)
        .map(|i| {
            let operand = if i == 0 {
                "1".into()
            } else {
                format!("n{}", i - 1)
            };
            format!("derive n{i}: number = -(-(-(-({operand}))));")
        })
        .collect();
    for declarations in [
        nested.join("\n"),
        nested.iter().rev().cloned().collect::<Vec<_>>().join("\n"),
    ] {
        rejects(&computed_app(&declarations, "<p>bounded</p>"), "IR_SIZE");
    }
    // Constant-derived references compile.
    let source = r#"app "Constants" { layout shell;
      data board { message: text = ""; }
      capability post_message writes board.message;
      actor publisher { uses post_message;
        derive a: text = b; derive b: text = "literal";
        action send { invoke post_message(a); } view { <p>{a}</p> }
      }
    }"#;
    // A2 retired: the computation metadata was part of the flow graph.
    compile(source, &policy()).unwrap();
}

#[test]
fn emitted_runtime_recomputes_derives_after_resource_commands_and_owns_its_type_tables() {
    let artifacts = compile(
        runtime_regressions_fixture::SOURCE,
        &runtime_regressions_fixture::policy(),
    )
    .unwrap();
    let (config, rest) = artifacts.files["app.js"]
        .split_once("const program = ")
        .unwrap()
        .1
        .split_once(";\n")
        .unwrap();
    assert!(
        rest.starts_with("for(const table of ['records','scalars','unions'])"),
        "type tables drop inherited names before any runtime lookup"
    );
    let config: serde_json::Value = serde_json::from_str(config).unwrap();
    let code = config["actors"][0]["code"].as_str().unwrap();
    for command in ["cancel", "refresh"] {
        assert!(
            code.contains(&format!("api.{command}(token,\"base\");d=computed(token);")),
            "{command} changes resource state that a later derive read observes"
        );
    }
}
#[test]
fn rust_wire_codec_answers_the_shared_runtime_regression_cases() {
    use wodget::values::wire;
    let p = parser::parse(runtime_regressions_fixture::SOURCE).unwrap();
    for (name, raw, canonical) in runtime_regressions_fixture::wire_accepted() {
        let t = Type::Record(name.into());
        let value = wire::decode(&p, &t, &raw).unwrap_or_else(|e| panic!("{raw}: {e}"));
        assert_eq!(wire::encode(&p, &t, &value).unwrap(), canonical, "{raw}");
    }
    let shape = Type::Record("Shape".into());
    for raw in runtime_regressions_fixture::SHAPE_REJECTED {
        assert!(wire::decode(&p, &shape, raw).is_err(), "{raw}");
    }
}
