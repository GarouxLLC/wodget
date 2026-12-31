//! Label removal (LAB-043, IFC-FLOW4).
//!
//! The public/private label system is removed from the compiler. Removed
//! means rejected with a diagnostic that names the construct and the
//! migration command; no label is parsed and ignored. These tests state that
//! for each construct, for the formatter and the command line, and they
//! exercise `migrate-labels`, the one command that rewrites label-era input.
//!
//! The label-era fixture pair `ERA` and `ERA_POLICY` was admitted by the
//! compiler at commit 77c95bc under strict enforcement, and `HOST_ERA` by the
//! library of that commit through the provider-neutral path. Both were
//! checked by hand with a build of that commit and are not repeated by this
//! file. A fixture the label-era compiler did not admit is marked where it is
//! used: it states what a rewrite does to a written form, not a migration of
//! an admitted program.
//!
//! Test evidence for these synthetic inputs only. Nothing here is a proof,
//! and a `Passed` or `Violated` result says what the analysis reported for
//! one program, not that a program is safe.
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs, path::PathBuf, process::Command};
use wodget::{
    Diagnostic,
    check::Policy,
    compile,
    flow_contract::{ContractStatus, RuleStatus, vocabulary::DependencyKind},
    language::formatter::format,
    migration::{self, Entry, Gate, Report},
    parser,
    providers::neutral::{admission, authoring},
    removed,
    web::{embed, profile::Profile},
};

#[path = "support/flow_contract.rs"]
mod contracts;
use contracts::{argument, contract, effect, input, passed, result, run, status, violated};

/// Label-era source: every label position, and the `public` presentation
/// statement.
const ERA: &str = r#"app "Label era" {
  browser presentation public;
  layout workspace;
  record Draft { title: text; }
  record Opened {}
  record Preference { value: option<text>; }
  data board public {
    message: text = "Ready";
  }
  data notebook private {
    note: text = "";
  }
  capability post_message writes board.message;
  capability open mutation(text) -> Opened;
  capability remember mutation(text) -> Preference;
  capability fetch query(text) -> text;
  component Counter {
    state count: number public = 0;
    view {
      <p>{count}</p>
    }
  }
  actor main {
    reads board, notebook;
    uses post_message, open, remember, fetch;
    state draft: text private = "";
    form editor: Draft private = {title: ""};
    action post(value: text public) {
      invoke post_message(value);
    }
    view {
      <button type="button" on:click={post("x")}>Go</button>
    }
  }
}
"#;

/// The label-era operator policy of `ERA`, `schema_version` 2.
const ERA_POLICY: &str = r#"{
  "schema_version": 2,
  "data": {
    "board": {"label": "public", "fields": {"message": "text"}},
    "notebook": {"label": "private", "fields": {"note": "text"}}
  },
  "capabilities": {"post_message": {"store": "board", "field": "message"}},
  "actors": {"main": {"clearance": "private", "reads": ["board", "notebook"], "uses": ["post_message", "open", "remember", "fetch"]}},
  "operations": {
    "open": {"kind": "mutation", "input": "text", "output": {"record": "Opened"}, "accepts": "public", "returns": "public", "binding": "open", "invalidates": []},
    "remember": {"kind": "mutation", "input": "text", "output": {"record": "Preference"}, "accepts": "private", "returns": "private", "binding": "remember", "invalidates": []},
    "fetch": {"kind": "query", "input": "text", "output": "text", "accepts": "private", "returns": "private", "binding": "fetch", "invalidates": []}
  },
  "providers": {
    "open": {"transport": "host", "adapter": "external_open", "configuration": {"hosts": ["example.test"]}},
    "remember": {"transport": "host", "adapter": "preference_write", "configuration": {"namespace": "demo", "key": "draft", "session": "local", "version": 1, "disclosure": "private_to_storage", "max_bytes": 1024}},
    "fetch": {"transport": "json", "path": "/fetch"}
  },
  "records": {"Draft": {"title": "text"}, "Opened": {}, "Preference": {"value": {"option": "text"}}}
}
"#;

/// Label-era source with a private presentation, six source-owned host
/// declarations, each of the three disclosure settings and a native route
/// link.
const HOST_ERA: &str = r#"app "Host era" {
  browser presentation private;
  layout workspace;
  record Empty {}
  record RouteResult { route: option<Route>; }
  union Route { Home; }
  record GuardInput { dirty: bool; answer: number; allow: bool; }
  record GuardEvent { id: number; }
  record TimerInput { milliseconds: number; token: text; }
  record Preference { value: option<text>; }
  capability observe stream(Empty) -> RouteResult host history_watch accepts public returns public configuration {routes: {Home: {path: "/"}}, fallback: "Home", disclosure: "public_only"};
  capability go mutation(Route) -> RouteResult host history_push accepts private returns private configuration {routes: {Home: {path: "/"}}, disclosure: "private_to_url", fallback: "Home"};
  capability guard view(GuardInput) -> GuardEvent host navigation_guard accepts public returns public;
  capability open mutation(text) -> Empty host external_open accepts public returns public configuration {hosts: ["example.test"]};
  capability once view(TimerInput) -> Empty host timer_once accepts private returns private;
  capability remember mutation(text) -> Preference host preference_write accepts private returns private configuration {namespace: "demo", disclosure: "private_to_storage", key: "saved", session: "local", version: 1, max_bytes: 1024, scope: "application"};
  actor main {
    uses observe, go, guard, open, once, remember;
    state draft: text private = "";
    view {
      <p>Synthetic</p>
      <a route:go={Route::Home()}>Home</a>
    }
  }
}
"#;

/// A source with a comment inside each construct the migration removes. The
/// label-era compiler was not run on it: it is read by the parser only.
const COMMENTED: &str = r#"app "T" {
  layout shell;
  browser // why the page is private
    presentation // second
    private; // trailing keep
  record Timer {milliseconds:number;token:text;} record Empty {}
  record Route {name:text;} record Location {name:text;}
  data board // c1
     public // c2
  { message: text = "x"; }
  data notes private{ note: text = "x"; }
  capability post writes board.message;
  capability once view(Timer)->Empty host timer_once accepts // c3
     private // c4
     returns // c5
     private // c6
     ;
  capability go mutation(Route)->Location host history_push accepts private returns private configuration { routes:{Home:{path:"/"}}, // c7
     disclosure // c8
       : // c9
       "private_to_url" // c10
     , fallback:"Home" // c11
  };
  actor a {
    reads board;
    uses post;
    state draft: text // c12
       private // c13
       = "d";
    state plain: text public="p";
    action go(v: text public, w: number private) { invoke post(v); }
    view { <p>{draft} public private</p> }
  }
}
"#;

/// What the migration writes for `COMMENTED`.
const COMMENTED_FREE: &str = r#"app "T" {
  layout shell;
   // why the page is private
     // second
    browser host contract trusted_document_observers; // trailing keep
  record Timer {milliseconds:number;token:text;} record Empty {}
  record Route {name:text;} record Location {name:text;}
  data board // c1
      // c2
  { message: text = "x"; }
  data notes{ note: text = "x"; }
  capability post writes board.message;
  capability once view(Timer)->Empty host timer_once // c3
      // c4
      // c5
      // c6
     ;
  capability go mutation(Route)->Location host history_push configuration { routes:{Home:{path:"/"}}, // c7
      // c8
        // c9
        // c10
     fallback:"Home" // c11
  };
  actor a {
    reads board;
    uses post;
    state draft: text // c12
        // c13
       = "d";
    state plain: text="p";
    action go(v: text, w: number) { invoke post(v); }
    view { <p>{draft} public private</p> }
  }
}
"#;

/// `text` with each `(from, to)` applied exactly once.
fn edited(text: &str, edits: &[(&str, &str)]) -> String {
    edits.iter().fold(text.to_owned(), |text, (from, to)| {
        assert_eq!(text.matches(from).count(), 1, "{from}");
        text.replacen(from, to, 1)
    })
}

/// The closed list of source rewrites, written out for `ERA`. The migration
/// must produce exactly this text: every other byte is left as written.
const SOURCE_REWRITES: [(&str, &str); 7] = [
    ("  browser presentation public;\n", ""),
    ("data board public {", "data board {"),
    ("data notebook private {", "data notebook {"),
    ("state count: number public =", "state count: number ="),
    ("state draft: text private =", "state draft: text ="),
    ("form editor: Draft private =", "form editor: Draft ="),
    ("value: text public)", "value: text)"),
];

/// The closed list of policy rewrites, written out for `ERA_POLICY`.
const POLICY_REWRITES: [(&str, &str); 8] = [
    ("\"schema_version\": 2", "\"schema_version\": 3"),
    ("\"board\": {\"label\": \"public\", ", "\"board\": {"),
    ("\"notebook\": {\"label\": \"private\", ", "\"notebook\": {"),
    ("{\"clearance\": \"private\", ", "{"),
    (
        "\"accepts\": \"public\", \"returns\": \"public\", \"binding\": \"open\"",
        "\"binding\": \"open\"",
    ),
    (
        "\"accepts\": \"private\", \"returns\": \"private\", \"binding\": \"remember\"",
        "\"binding\": \"remember\"",
    ),
    (
        "\"accepts\": \"private\", \"returns\": \"private\", \"binding\": \"fetch\"",
        "\"binding\": \"fetch\"",
    ),
    ("\"disclosure\": \"private_to_storage\", ", ""),
];

/// The label-free source the migration produces from `ERA`.
fn free() -> String {
    edited(ERA, &SOURCE_REWRITES)
}

/// The `schema_version` 3 policy the migration produces from `ERA_POLICY`.
fn free_policy_text() -> String {
    edited(ERA_POLICY, &POLICY_REWRITES)
}

fn free_policy() -> Policy {
    Policy::from_json(&free_policy_text()).unwrap()
}

/// One-based line and column of the first `keyword` inside the one `within`.
fn position(text: &str, within: &str, keyword: &str) -> (usize, usize) {
    assert_eq!(text.matches(within).count(), 1, "{within}");
    let at = text.find(within).unwrap() + within.find(keyword).unwrap();
    let line_start = text[..at].rfind('\n').map_or(0, |start| start + 1);
    (
        1 + text[..at].matches('\n').count(),
        1 + text[line_start..at].chars().count(),
    )
}

fn removed_at(error: &Diagnostic, construct: &str, at: (usize, usize)) {
    assert_eq!(error.code, removed::CODE, "{error}");
    assert_eq!(error.message, removed::message(construct), "{error}");
    assert_eq!((error.line, error.column), at, "{error}");
    // The message names the construct and the command, as the spec requires.
    assert!(error.message.contains(removed::MIGRATION_COMMAND));
}

/// Each source construct of the label system: the label-free text it is
/// written into, the text with the construct, the keyword the diagnostic
/// points at and the construct the message names.
fn source_constructs() -> Vec<(&'static str, &'static str, &'static str, String)> {
    let mut cases = vec![];
    // G8, G12, G14, G15, G17: a label after a type or a store name.
    for (from, public, private, position, name) in [
        (
            "value: text)",
            "value: text public)",
            "value: text private)",
            "action parameter",
            "value",
        ),
        (
            "data board {",
            "data board public {",
            "data board private {",
            "data compartment",
            "board",
        ),
        (
            "form editor: Draft =",
            "form editor: Draft public =",
            "form editor: Draft private =",
            "form state",
            "editor",
        ),
        (
            "state count: number =",
            "state count: number public =",
            "state count: number private =",
            "component state",
            "count",
        ),
        (
            "state draft: text =",
            "state draft: text public =",
            "state draft: text private =",
            "actor state",
            "draft",
        ),
    ] {
        for (to, word) in [(public, "public"), (private, "private")] {
            cases.push((
                from,
                to,
                word,
                format!("the `{word}` label of {position} `{name}`"),
            ));
        }
    }
    // G7, P1: the presentation statement, with either label.
    for to in [
        "  browser presentation public;\n  layout workspace;",
        "  browser presentation private;\n  layout workspace;",
    ] {
        cases.push((
            "  layout workspace;",
            to,
            "presentation",
            "the `browser presentation` statement".to_owned(),
        ));
    }
    // G13: the label clause of a source-owned host capability.
    for to in [
        "capability open mutation(text) -> Opened host external_open accepts public returns public configuration {hosts: [\"example.test\"]};",
        "capability open mutation(text) -> Opened host external_open accepts private returns private configuration {hosts: [\"example.test\"]};",
    ] {
        cases.push((
            "capability open mutation(text) -> Opened;",
            to,
            "accepts",
            "the `accepts ... returns ...` clause of host capability `open`".to_owned(),
        ));
    }
    cases
}

#[test]
fn the_label_free_program_compiles_and_its_label_era_form_does_not() {
    // The program every rejection below is an edit of compiles, so each
    // rejection is caused by the one construct written into it.
    let out = compile(&free(), &free_policy()).unwrap();
    let evidence: Value = serde_json::from_str(&out.files["flow-contract.evidence.json"]).unwrap();
    assert_eq!(evidence["status"], "not_requested");
    // The label-era pair is rejected at the first removed construct of the
    // source, and its policy by version.
    let error = parser::parse(ERA).unwrap_err();
    removed_at(
        &error,
        "the `browser presentation` statement",
        position(ERA, "browser presentation public;", "presentation"),
    );
    let error = Policy::from_json(ERA_POLICY).unwrap_err();
    assert_eq!(error.code, "POLICY_VERSION", "{error}");
    assert!(error.message.contains(removed::MIGRATION_COMMAND));
}

#[test]
fn every_source_construct_of_the_label_system_is_rejected_by_name_at_its_keyword() {
    let free = free();
    let cases = source_constructs();
    assert_eq!(cases.len(), 14);
    for (from, to, keyword, construct) in cases {
        let source = edited(&free, &[(from, to)]);
        let error = parser::parse(&source).unwrap_err();
        removed_at(&error, &construct, position(&source, to, keyword));
        // The whole compilation fails the same way; nothing later accepts it.
        assert_eq!(
            compile(&source, &free_policy()).err().unwrap().code,
            removed::CODE
        );
    }
}

#[test]
fn the_formatter_rejects_a_removed_construct_and_rewrites_nothing() {
    // G19: the formatter and the module linker hold no label handling. A
    // source with a removed construct fails through the parser; the
    // formatter never drops the keyword and never writes the file.
    let free = free();
    let formatted = format(&free).unwrap();
    assert!(!formatted.contains("public") && !formatted.contains("private"));
    let root = scratch("fmt");
    for (index, (from, to, keyword, construct)) in source_constructs().into_iter().enumerate() {
        let source = edited(&free, &[(from, to)]);
        let error = format(&source).unwrap_err();
        removed_at(&error, &construct, position(&source, to, keyword));
        let name = format!("case-{index}.ifc");
        fs::write(root.join(&name), &source).unwrap();
        for mode in ["--write", "--check"] {
            let result = cli(&root, &["fmt", mode, &name]);
            assert!(!result.status.success(), "{construct}");
            let stderr = String::from_utf8_lossy(&result.stderr);
            assert!(stderr.contains(&removed::message(&construct)), "{stderr}");
        }
        assert_eq!(fs::read_to_string(root.join(&name)).unwrap(), source);
    }
}

#[test]
fn a_label_member_of_a_policy_is_rejected_by_name() {
    // S2-S4: a `schema_version` 3 policy that still carries a label member.
    let base: Value = serde_json::from_str(&free_policy_text()).unwrap();
    for (map, entry, member) in [
        ("data", "board", "label"),
        ("data", "notebook", "label"),
        ("actors", "main", "clearance"),
        ("operations", "open", "accepts"),
        ("operations", "fetch", "returns"),
    ] {
        for label in ["public", "private"] {
            let mut policy = base.clone();
            policy[map][entry][member] = json!(label);
            let construct = format!("the `{member}` member of policy {map} entry `{entry}`");
            rejected_by_every_policy_reader(&policy, &construct);
        }
    }
    // S18-S20: a `disclosure` member in the configuration of a host binding,
    // with each setting the label system defined. It is rejected when the
    // policy is read, by the name of its providers entry.
    for setting in ["public_only", "private_to_url", "private_to_storage"] {
        let mut policy = base.clone();
        policy["providers"]["remember"]["configuration"]["disclosure"] = json!(setting);
        rejected_by_every_policy_reader(
            &policy,
            "the `disclosure` member of the configuration of policy providers entry `remember`",
        );
    }
    // A member of that name on another transport was never the label
    // system's. The policy is read; what the binding may carry is another
    // rule's to decide.
    let mut policy = base.clone();
    policy["providers"]["fetch"]["configuration"] = json!({"disclosure": "private_to_url"});
    let policy = Policy::from_value(policy).unwrap();
    assert_ne!(compile(&free(), &policy).err().unwrap().code, removed::CODE);
}

/// Each reader of a policy document rejects `policy` for `construct`.
fn rejected_by_every_policy_reader(policy: &Value, construct: &str) {
    for error in [
        Policy::from_value(policy.clone()).unwrap_err(),
        Policy::from_json(&policy.to_string()).unwrap_err(),
    ] {
        assert_eq!(error.code, removed::CODE, "{error}");
        assert_eq!(error.message, removed::message(construct), "{error}");
    }
    // The derived reader has no diagnostic to return: its error text carries
    // the code and the same message.
    let Err(error) = serde_json::from_value::<Policy>(policy.clone()) else {
        panic!("the derived reader rejects the policy");
    };
    assert_eq!(error.to_string(), removed::error_text(construct));
}

#[test]
fn a_disclosure_setting_set_on_a_policy_after_it_was_read_is_rejected_at_the_capability() {
    // S18-S20, the check behind the policy reader: a configuration that did
    // not come through a reader is still refused, by the name of the
    // capability, where the capability is declared.
    let free = free();
    let mut policy = free_policy();
    policy
        .providers
        .get_mut("remember")
        .unwrap()
        .configuration
        .as_mut()
        .unwrap()["disclosure"] = json!("private_to_storage");
    let error = compile(&free, &policy).err().unwrap();
    removed_at(
        &error,
        "the `disclosure` member of the host configuration of capability `remember`",
        position(&free, "capability remember mutation", "capability"),
    );
}

#[test]
fn a_malformed_policy_is_rejected_at_the_line_and_column_of_its_member() {
    // A member no reader knows, outside the label system: the rejection
    // carries the position of the member in the text that was read.
    let text = edited(
        &free_policy_text(),
        &[("\"board\": {", "\"board\": {\"extra\": 1, ")],
    );
    let error = Policy::from_json(&text).unwrap_err();
    assert_eq!(error.code, "POLICY", "{error}");
    assert!(
        error.message.starts_with("unknown field `extra`"),
        "{error}"
    );
    // The typed reader reports the last character of the member's key.
    let (line, column) = position(&text, "\"extra\": 1", "\"extra\"");
    let end = column + "\"extra\"".len() - 1;
    assert!(
        error
            .message
            .ends_with(&format!("at line {line} column {end}")),
        "{error}"
    );
    // A member written twice is refused; it is not read as its second value.
    let text = edited(
        &free_policy_text(),
        &[(
            "\"schema_version\": 3,",
            "\"schema_version\": 3, \"schema_version\": 3,",
        )],
    );
    let error = Policy::from_json(&text).unwrap_err();
    assert_eq!(error.code, "POLICY", "{error}");
    assert!(
        error
            .message
            .starts_with("duplicate field `schema_version`"),
        "{error}"
    );
}

#[test]
fn a_name_from_a_policy_cannot_start_a_line_of_a_diagnostic_or_fill_it() {
    // A policy names its own entries and members. A name is shown escaped
    // and cut, so it cannot write a second diagnostic line or move the
    // cursor where the diagnostic is printed.
    let hostile = "x\u{1b}[31m\nother.json: LABEL_REMOVED fake line";
    let shown = "`x\\u{1b}[31m\\u{a}other.json: LABEL_REMOVED fake line`";
    let plain = |message: &str| {
        assert!(!message.chars().any(char::is_control), "{message:?}");
    };
    let base: Value = serde_json::from_str(&free_policy_text()).unwrap();
    // A removed member of an entry with that name.
    let mut removed_member = base.clone();
    removed_member["data"][hostile] = json!({"label": "private", "fields": {}});
    let error = Policy::from_value(removed_member.clone()).unwrap_err();
    assert_eq!(error.code, removed::CODE, "{error}");
    assert_eq!(
        error.message,
        removed::message(&format!("the `label` member of policy data entry {shown}"))
    );
    plain(&error.message);
    // A member of that name no reader knows: the typed reader's message
    // quotes it.
    let mut unknown = base.clone();
    unknown[hostile] = json!(1);
    for error in [
        Policy::from_json(&unknown.to_string()).unwrap_err(),
        Policy::from_value(unknown.clone()).unwrap_err(),
    ] {
        assert_eq!(error.code, "POLICY", "{error}");
        assert!(
            error
                .message
                .contains("unknown field `x\\u{1b}[31m\\u{a}other.json")
        );
        plain(&error.message);
    }
    // The migration names the entry it cannot rewrite.
    let mut era: Value = serde_json::from_str(ERA_POLICY).unwrap();
    era["data"][hostile] = json!({"fields": {}});
    let error = migration::policy(&era.to_string()).unwrap_err();
    assert_eq!(error.code, migration::CODE, "{error}");
    assert!(error.message.contains(shown), "{error}");
    plain(&error.message);
    // A long name is cut, with the count of what was left out.
    let long = "K".repeat(300_000);
    let mut long_name = base.clone();
    long_name["data"][long.as_str()] = json!({"label": "private", "fields": {}});
    let error = Policy::from_value(long_name).unwrap_err();
    assert_eq!(error.code, removed::CODE);
    assert!(
        error.message.contains(&format!(
            "`{}...({} more characters)`",
            "K".repeat(removed::MAX_NAME_CHARACTERS),
            300_000 - removed::MAX_NAME_CHARACTERS
        )),
        "{}",
        error.message.len()
    );
    assert!(error.message.len() < 1_000, "{}", error.message.len());
    // The command line prints each of them as one line.
    let root = scratch("names");
    fs::write(root.join("app.ifc"), free()).unwrap();
    fs::write(root.join("removed.json"), removed_member.to_string()).unwrap();
    fs::write(root.join("unknown.json"), unknown.to_string()).unwrap();
    fs::write(root.join("era.json"), era.to_string()).unwrap();
    for args in [
        &["check", "app.ifc", "removed.json"][..],
        &["check", "app.ifc", "unknown.json"],
        &["migrate-labels", "era.json"],
        &["migrate-labels", "removed.json"],
    ] {
        let result = cli(&root, args);
        assert!(!result.status.success(), "{args:?}");
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert_eq!(stderr.trim_end().lines().count(), 1, "{args:?}: {stderr:?}");
        plain(stderr.trim_end());
    }
}

#[test]
fn only_policy_schema_version_3_is_read() {
    // S1: versions 1 and 2 carried labels. No version but 3 is read, with or
    // without its label members.
    let base: Value = serde_json::from_str(&free_policy_text()).unwrap();
    assert!(Policy::from_value(base.clone()).is_ok());
    for version in [json!(1), json!(2), json!(4), json!("3"), Value::Null] {
        let mut policy = base.clone();
        policy["schema_version"] = version.clone();
        let error = Policy::from_value(policy).unwrap_err();
        assert_eq!(error.code, "POLICY_VERSION", "{version}: {error}");
        assert!(error.message.contains(removed::MIGRATION_COMMAND));
    }
    let mut policy = base;
    policy.as_object_mut().unwrap().remove("schema_version");
    assert_eq!(
        Policy::from_value(policy).unwrap_err().code,
        "POLICY_VERSION"
    );
    // A label-era policy with its label members is rejected for its version,
    // not for the first member: the version is checked first.
    for version in [1, 2] {
        let mut policy: Value = serde_json::from_str(ERA_POLICY).unwrap();
        policy["schema_version"] = json!(version);
        for error in [
            Policy::from_value(policy.clone()).unwrap_err(),
            Policy::from_json(&policy.to_string()).unwrap_err(),
        ] {
            assert_eq!(error.code, "POLICY_VERSION", "{version}: {error}");
            assert!(error.message.contains(removed::MIGRATION_COMMAND));
        }
    }
}

#[test]
fn the_provider_neutral_policy_reader_keeps_the_label_diagnostics() {
    // The provider-neutral commands read the same policy. A label-era policy
    // and a removed member keep their diagnostic, which names the migration
    // command; any other rejection stays a metadata error.
    use admission::LanguagePolicyError::{Metadata, Removed};
    match admission::read_language_policy(ERA_POLICY) {
        Err(Removed(error)) => {
            assert_eq!(error.code, "POLICY_VERSION", "{error}");
            assert!(error.message.contains(removed::MIGRATION_COMMAND));
        }
        other => panic!("{:?}", other.err()),
    }
    let mut mixed: Value = serde_json::from_str(&free_policy_text()).unwrap();
    mixed["actors"]["main"]["clearance"] = json!("private");
    match admission::read_language_policy(&mixed.to_string()) {
        Err(Removed(error)) => {
            assert_eq!(error.code, removed::CODE, "{error}");
            assert_eq!(
                error.message,
                removed::message("the `clearance` member of policy actors entry `main`")
            );
        }
        other => panic!("{:?}", other.err()),
    }
    assert!(matches!(
        admission::read_language_policy("{"),
        Err(Metadata(_))
    ));
    assert!(admission::read_language_policy(&free_policy_text()).is_ok());
    // Both commands read the policy before any other document and write
    // nothing when it is rejected.
    let root = scratch("neutral");
    fs::write(root.join("app.ifc"), free()).unwrap();
    fs::write(root.join("era.json"), ERA_POLICY).unwrap();
    fs::write(root.join("mixed.json"), mixed.to_string()).unwrap();
    for (policy, code) in [
        ("era.json", "POLICY_VERSION"),
        ("mixed.json", removed::CODE),
    ] {
        for args in [
            &[
                "providers-check",
                "app.ifc",
                policy,
                "package.json",
                "approval.json",
                "out",
            ][..],
            &[
                "providers-compile",
                "--experimental",
                "app.ifc",
                policy,
                "package.json",
                "approval.json",
                "build.json",
                "material",
                "out",
            ],
        ] {
            let result = cli(&root, args);
            assert!(!result.status.success(), "{args:?}");
            assert!(result.stdout.is_empty(), "{args:?}");
            let stderr = String::from_utf8_lossy(&result.stderr);
            assert!(
                stderr.starts_with(&format!("{code}: ")),
                "{args:?}: {stderr}"
            );
            assert!(stderr.contains(removed::MIGRATION_COMMAND), "{stderr}");
        }
    }
    assert!(!root.join("out").exists());
}

#[test]
fn the_enforcement_option_and_the_flow_command_are_rejected_and_do_nothing() {
    // M3, M4, M6, A2: neither value of the option is accepted and ignored,
    // and the `flow` command with its exhaustive flow report is gone. The
    // option is refused before the command line is dispatched to a command,
    // so its position and the command named do not matter. This test gives
    // it before and after the arguments of `check`, and before `ast`,
    // `compile-web`, `compile`, `ir`, `schema-policy`, `fmt --check`,
    // `fmt --write`, `migrate-labels`, `migrate-labels --write`,
    // `registry-check` and `providers-report`; the other commands are not
    // run here.
    let root = scratch("cli");
    fs::write(root.join("app.ifc"), free()).unwrap();
    fs::write(root.join("era.ifc"), ERA).unwrap();
    fs::write(root.join("policy.json"), free_policy_text()).unwrap();
    let before = files(&root);
    let option = removed::error_text("the `--flow-enforcement` option");
    for args in [
        &[
            "--flow-enforcement=strict",
            "check",
            "app.ifc",
            "policy.json",
        ][..],
        &[
            "--flow-enforcement=disabled",
            "check",
            "app.ifc",
            "policy.json",
        ],
        &[
            "check",
            "app.ifc",
            "policy.json",
            "--flow-enforcement=disabled",
        ],
        &["--flow-enforcement", "check", "app.ifc", "policy.json"],
        &["--flow-enforcement=strict", "ast", "app.ifc"],
        &[
            "--flow-enforcement=disabled",
            "compile-web",
            "app.ifc",
            "policy.json",
            "out",
        ],
        &[
            "--flow-enforcement=strict",
            "compile",
            "app.ifc",
            "policy.json",
            "out",
        ],
        &["--flow-enforcement=strict", "ir", "app.ifc", "policy.json"],
        &["--flow-enforcement=disabled", "schema-policy", "app.ifc"],
        &["--flow-enforcement=strict", "fmt", "--check", "app.ifc"],
        &["--flow-enforcement=strict", "fmt", "--write", "app.ifc"],
        &["--flow-enforcement=disabled", "migrate-labels", "app.ifc"],
        &[
            "--flow-enforcement=strict",
            "migrate-labels",
            "--write",
            "era.ifc",
        ],
        &["--flow-enforcement=strict", "registry-check"],
        &[
            "--flow-enforcement=disabled",
            "providers-report",
            "requirements.json",
            "approval.json",
        ],
    ] {
        let result = cli(&root, args);
        assert!(!result.status.success(), "{args:?}");
        assert!(result.stdout.is_empty(), "{args:?}");
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert!(stderr.contains(&option), "{args:?}: {stderr}");
    }
    // No command ran: nothing was written and nothing was rewritten.
    assert_eq!(files(&root), before);
    assert_eq!(fs::read_to_string(root.join("app.ifc")).unwrap(), free());
    assert_eq!(fs::read_to_string(root.join("era.ifc")).unwrap(), ERA);
    let result = cli(&root, &["flow", "app.ifc", "policy.json"]);
    assert!(!result.status.success());
    assert!(result.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(
        stderr.contains(&removed::error_text(
            "the `flow` command, with its exhaustive flow report,"
        )),
        "{stderr}"
    );
    assert!(stderr.contains("check --flow-contract=FILE"), "{stderr}");
    // The same inputs without the option are admitted, and the status line
    // says that no flow rule was checked.
    let result = cli(&root, &["check", "app.ifc", "policy.json"]);
    assert!(result.status.success());
    let stdout = String::from_utf8_lossy(&result.stdout);
    assert!(stdout.contains("not_requested (0 rules)"), "{stdout}");
    assert!(stdout.contains("No flow rule was checked"), "{stdout}");
}

#[test]
fn checks_that_shared_a_condition_with_a_label_still_reject() {
    let free = free();
    let policy = free_policy();
    let code = |source: &str| compile(source, &policy).err().unwrap().code;
    let link = |destination: &str| {
        edited(
            &free,
            &[(
                "<button type=\"button\" on:click={post(\"x\")}>Go</button>",
                &format!("<a external:open={{{destination}}}>Open</a>"),
            )],
        )
    };
    // N5: a native link destination must have the link operation's input
    // type. The code was `FLOW_DENIED`; it is `REFERENCE_TYPE`.
    compile(&link("\"https://example.test/\""), &policy).unwrap();
    let error = compile(&link("12"), &policy).err().unwrap();
    assert_eq!(error.code, "REFERENCE_TYPE", "{error}");
    assert_eq!(
        error.message,
        "native link requires a destination of its declared type"
    );
    // N16: the operator policy approves each store and each field. No label
    // is compared.
    assert_eq!(
        code(&edited(
            &free,
            &[(
                "  capability post_message",
                "  data extra { value: text = \"\"; }\n  capability post_message"
            )]
        )),
        "DATA_AUTHORITY"
    );
    assert_eq!(
        code(&edited(
            &free,
            &[("note: text = \"\";", "note: number = 0;")]
        )),
        "DATA_AUTHORITY"
    );
    // N4: a read the policy does not grant.
    let mut ungranted: Value = serde_json::from_str(&free_policy_text()).unwrap();
    ungranted["actors"]["main"]["reads"] = json!(["board"]);
    assert_eq!(
        compile(&free, &Policy::from_value(ungranted).unwrap())
            .err()
            .unwrap()
            .code,
        "READ_DENIED"
    );
}

fn entries(list: &[Entry]) -> Vec<(usize, usize, &'static str, &str)> {
    list.iter()
        .map(|entry| {
            (
                entry.line,
                entry.column,
                entry.construct,
                entry.name.as_str(),
            )
        })
        .collect()
}

fn gates(list: &[Gate]) -> Vec<(&str, &'static str, Option<&'static str>)> {
    list.iter()
        .map(|gate| (gate.name.as_str(), gate.endpoint, gate.effect))
        .collect()
}

/// Each gate with its position.
type Located<'a> = (usize, usize, &'a str, &'static str, Option<&'static str>);
fn located(list: &[Gate]) -> Vec<Located<'_>> {
    list.iter()
        .map(|gate| {
            (
                gate.line,
                gate.column,
                gate.name.as_str(),
                gate.endpoint,
                gate.effect,
            )
        })
        .collect()
}

#[test]
fn migrating_a_source_applies_the_closed_rewrites_and_reports_what_they_removed() {
    let outcome = migration::source(ERA).unwrap();
    // Exactly the listed rewrites: every other byte is as written.
    assert_eq!(outcome.text, free());
    let at = |within: &str, keyword: &str| position(ERA, within, keyword);
    let report = &outcome.report;
    assert!(report.declarations_written.is_empty());
    let (line, column) = at("browser presentation public;", "browser");
    let named = |within: &str, keyword: &str, construct: &'static str, name: &'static str| {
        let (line, column) = at(within, keyword);
        (line, column, construct, name)
    };
    assert_eq!(
        entries(&report.removed),
        [
            (line, column, "browser_presentation", ""),
            named("data board public {", "public", "data_label", "board"),
            named(
                "data notebook private {",
                "private",
                "data_label",
                "notebook"
            ),
            named(
                "state count: number public =",
                "public",
                "component_state_label",
                "count"
            ),
            named(
                "state draft: text private =",
                "private",
                "actor_state_label",
                "draft"
            ),
            named(
                "form editor: Draft private =",
                "private",
                "form_state_label",
                "editor"
            ),
            named(
                "value: text public)",
                "public",
                "action_parameter_label",
                "value"
            ),
        ]
    );
    // Each declaration that was `private`. No rule now protects it.
    assert_eq!(
        entries(&report.private_sources),
        [
            named(
                "data notebook private {",
                "private",
                "data_label",
                "notebook"
            ),
            named(
                "state draft: text private =",
                "private",
                "actor_state_label",
                "draft"
            ),
            named(
                "form editor: Draft private =",
                "private",
                "form_state_label",
                "editor"
            ),
        ]
    );
    // The capability that writes the store labeled `public` was closed to
    // private data. The report names the endpoint a contract rule would use.
    assert_eq!(
        gates(&report.former_gates),
        [("post_message", "capability_argument", None)]
    );
    assert!(report.disclosure_settings.is_empty());
}

#[test]
fn migrating_a_private_presentation_and_host_declarations_writes_only_the_host_contract() {
    // Rewrites 2-4 on source-owned host declarations.
    assert_eq!(parser::parse(HOST_ERA).unwrap_err().code, removed::CODE);
    let outcome = migration::source(HOST_ERA).unwrap();
    let expected = edited(
        HOST_ERA,
        &[
            (
                "browser presentation private;",
                migration::HOST_CONTRACT_DECLARATION,
            ),
            (
                "host history_watch accepts public returns public configuration",
                "host history_watch configuration",
            ),
            (", disclosure: \"public_only\"}", "}"),
            (
                "host history_push accepts private returns private configuration",
                "host history_push configuration",
            ),
            ("disclosure: \"private_to_url\", ", ""),
            (
                "host navigation_guard accepts public returns public;",
                "host navigation_guard;",
            ),
            (
                "host external_open accepts public returns public configuration",
                "host external_open configuration",
            ),
            (
                "host timer_once accepts private returns private;",
                "host timer_once;",
            ),
            (
                "host preference_write accepts private returns private configuration",
                "host preference_write configuration",
            ),
            ("disclosure: \"private_to_storage\", ", ""),
            ("state draft: text private =", "state draft: text ="),
        ],
    );
    assert_eq!(outcome.text, expected);

    let at = |within: &str, keyword: &str| position(HOST_ERA, within, keyword);
    let presentation = at("browser presentation private;", "browser");
    let labels = |adapter: &str| at(&format!("host {adapter} accepts"), "accepts");
    let setting = |value: &str| at(&format!("disclosure: \"{value}\""), "disclosure");
    let draft = at("state draft: text private =", "private");
    let entry = |(line, column): (usize, usize), construct: &'static str, name: &'static str| {
        (line, column, construct, name)
    };
    let report = &outcome.report;
    assert_eq!(
        entries(&report.declarations_written),
        [entry(presentation, "browser_host_contract", "")]
    );
    assert_eq!(
        entries(&report.removed),
        [
            entry(presentation, "browser_presentation", ""),
            entry(labels("history_watch"), "host_capability_labels", "observe"),
            entry(setting("public_only"), "host_disclosure", "observe"),
            entry(labels("history_push"), "host_capability_labels", "go"),
            entry(setting("private_to_url"), "host_disclosure", "go"),
            entry(
                labels("navigation_guard"),
                "host_capability_labels",
                "guard"
            ),
            entry(labels("external_open"), "host_capability_labels", "open"),
            entry(labels("timer_once"), "host_capability_labels", "once"),
            entry(
                labels("preference_write"),
                "host_capability_labels",
                "remember"
            ),
            entry(setting("private_to_storage"), "host_disclosure", "remember"),
            entry(draft, "actor_state_label", "draft"),
        ]
    );
    // What was `private`: the presentation, the result of each capability
    // that returned private, and the state.
    assert_eq!(
        entries(&report.private_sources),
        [
            entry(presentation, "browser_presentation", ""),
            entry(labels("history_push"), "host_capability_result", "go"),
            entry(labels("timer_once"), "host_capability_result", "once"),
            entry(
                labels("preference_write"),
                "host_capability_result",
                "remember"
            ),
            entry(draft, "actor_state_label", "draft"),
        ]
    );
    // What rejected private data: each capability that accepted only public
    // data, by its selectable effect when its adapter has one, and the route
    // link, whose destination had to be public although `go` accepted
    // private. `go`, `once` and `remember` accepted private and were no gate.
    let (line, column) = at("<a route:go={Route::Home()}>", "route:go");
    let gate = |(line, column): (usize, usize), name: &'static str| {
        (line, column, name, "capability_argument", None)
    };
    let (open_line, open_column) = labels("external_open");
    assert_eq!(
        located(&report.former_gates),
        [
            gate(labels("history_watch"), "observe"),
            gate(labels("navigation_guard"), "guard"),
            (
                open_line,
                open_column,
                "open",
                "host_effect",
                Some("external_open")
            ),
            (line, column, "go", "host_effect", Some("route_publish")),
        ]
    );
    // `public_only` approved nothing and is not listed.
    assert_eq!(
        entries(&report.disclosure_settings),
        [
            entry(setting("private_to_url"), "private_to_url", "go"),
            entry(
                setting("private_to_storage"),
                "private_to_storage",
                "remember"
            ),
        ]
    );

    // The migrated source is admitted through the provider-neutral path, and
    // migrating it again changes nothing.
    let program = parser::parse(&outcome.text).unwrap();
    let prepared = authoring::derive(&program, &BTreeMap::new(), &BTreeMap::new()).unwrap();
    let inputs = admission::Inputs::validate(admission::Package {
        schema_version: 1,
        contracts: BTreeMap::new(),
        bindings: BTreeMap::new(),
    })
    .unwrap();
    let checked = admission::check(
        &program,
        &prepared.policy,
        Profile::Uix1,
        &inputs,
        &prepared.approval,
    )
    .unwrap();
    embed::emit(&checked).unwrap();
    let again = migration::source(&outcome.text).unwrap();
    assert_eq!(again.text, outcome.text);
    assert!(again.report.is_empty());

    // Each reported gate is an endpoint a contract rule can name, against a
    // source the report listed as private. The migration wrote none of these
    // rules. The provider-neutral path takes no contract, so the rules are
    // checked against the same program without its host contract
    // declaration. It sends that result nowhere, so each rule passes.
    let undeclared = edited(
        &outcome.text,
        &[(&format!("  {}\n", migration::HOST_CONTRACT_DECLARATION), "")],
    );
    let program = parser::parse(&undeclared).unwrap();
    let prepared = authoring::derive(&program, &BTreeMap::new(), &BTreeMap::new()).unwrap();
    let mut nodes = vec![result("saved", "remember", json!([]))];
    let ids: Vec<_> = report
        .former_gates
        .iter()
        .map(|gate| format!("{}-{}", gate.name, gate.effect.unwrap_or("argument")))
        .collect();
    for (id, gate) in ids.iter().zip(&report.former_gates) {
        nodes.push(match (gate.endpoint, gate.effect) {
            ("host_effect", Some(name)) => effect(id, name),
            ("capability_argument", None) => argument(id, &gate.name, json!([])),
            other => panic!("{other:?}"),
        });
    }
    let edges: Vec<_> = ids
        .iter()
        .map(|id| (id.as_str(), "saved", id.as_str()))
        .collect();
    let checked = passed(
        &program,
        &prepared.policy,
        Profile::Uix1,
        &contract(nodes, &edges),
    );
    assert_eq!(checked.rules.len(), 4);
    for id in &ids {
        assert_eq!(status(&checked, id), RuleStatus::Passed, "{id}");
    }
}

#[test]
fn a_configuration_that_held_only_a_disclosure_setting_is_removed_whole() {
    // Parser only: the label-era compiler did not admit this declaration (an
    // `external_open` configuration needs `hosts`).
    let declared = "capability open mutation(text) -> Opened;";
    let era = edited(
        ERA,
        &[(
            declared,
            "capability open mutation(text) -> Opened host external_open accepts public returns public configuration {disclosure: \"public_only\"};",
        )],
    );
    let outcome = migration::source(&era).unwrap();
    assert_eq!(
        outcome.text,
        edited(
            &free(),
            &[(
                declared,
                "capability open mutation(text) -> Opened host external_open;"
            )]
        )
    );
    let removed: Vec<_> = outcome
        .report
        .removed
        .iter()
        .filter(|entry| entry.name == "open")
        .map(|entry| entry.construct)
        .collect();
    assert_eq!(
        removed,
        [
            "host_capability_labels",
            "host_configuration",
            "host_disclosure"
        ]
    );
    assert!(outcome.report.disclosure_settings.is_empty());
}

#[test]
fn a_native_link_is_reported_as_a_gate_a_contract_rule_can_name() {
    // F3: a native link took only a public destination, whatever its
    // capability accepted. The label-era form of this source, with the
    // constant destination, was admitted by the compiler at 77c95bc and its
    // form with `draft` as the destination was `FLOW_DENIED` there (checked
    // by hand, not repeated here).
    let button = "<button type=\"button\" on:click={post(\"x\")}>Go</button>";
    let link = "<a external:open={\"https://example.test/\"}>Open</a>";
    let era = edited(ERA, &[(button, &format!("{button}\n      {link}"))]);
    let outcome = migration::source(&era).unwrap();
    let (store_line, store_column) = position(&era, "capability post_message writes", "capability");
    let (line, column) = position(&era, link, "external:open");
    assert_eq!(
        located(&outcome.report.former_gates),
        [
            (
                store_line,
                store_column,
                "post_message",
                "capability_argument",
                None
            ),
            (line, column, "open", "host_effect", Some("external_open")),
        ]
    );
    // The migrated program compiles, and so does the form the label system
    // rejected: no rule guards the link until a contract states one.
    let policy = free_policy();
    compile(&outcome.text, &policy).unwrap();
    let typed = edited(
        &outcome.text,
        &[(
            link,
            "<input type=\"text\" input=\"draft\" bind:value={draft}>\n      <a external:open={draft}>Open</a>",
        )],
    );
    compile(&typed, &policy).unwrap();
    // The rule a person would write from the report: what is typed into
    // `draft` must not reach the effect the report names, nor the argument
    // of the capability the link names.
    let text = contract(
        vec![
            input("draft", "actor:main/draft"),
            effect("effect", "external_open"),
            argument("argument", "open", json!([])),
        ],
        &[
            ("effect", "draft", "effect"),
            ("argument", "draft", "argument"),
        ],
    );
    let report = violated(
        &parser::parse(&typed).unwrap(),
        &policy,
        Profile::Legacy,
        &text,
    );
    for rule in ["effect", "argument"] {
        assert_eq!(status(&report, rule), RuleStatus::Violated, "{rule}");
        // The destination is the typed value itself.
        assert_eq!(
            report
                .rules
                .iter()
                .find(|item| item.id == rule)
                .unwrap()
                .dependency,
            Some(DependencyKind::Value),
            "{rule}"
        );
    }
    // With the constant destination the same rules are checked and pass: a
    // rule reports the flow, not the presence of the link.
    let constant = edited(&typed, &[("<a external:open={draft}>Open</a>", link)]);
    let report = passed(
        &parser::parse(&constant).unwrap(),
        &policy,
        Profile::Legacy,
        &text,
    );
    for rule in ["effect", "argument"] {
        assert_eq!(status(&report, rule), RuleStatus::Passed, "{rule}");
    }
}

#[test]
fn a_comment_inside_a_removed_construct_is_kept_where_it_was_written() {
    // The freeze leaves everything outside the closed rewrites as written. A
    // comment between the words of a removed construct is not part of the
    // construct: each one stays, in order, and the result is source.
    let comments = |text: &str| -> Vec<String> {
        text.lines()
            .filter_map(|line| line.find("//").map(|at| line[at..].to_owned()))
            .collect()
    };
    assert_eq!(comments(COMMENTED).len(), 16);
    assert_eq!(parser::parse(COMMENTED).unwrap_err().code, removed::CODE);
    let outcome = migration::source(COMMENTED).unwrap();
    assert_eq!(comments(&outcome.text), comments(COMMENTED));
    assert_eq!(outcome.text, COMMENTED_FREE);
    parser::parse(&outcome.text).unwrap();
    // The words `public private` of the view text are not labels and stay.
    assert!(outcome.text.contains("<p>{draft} public private</p>"));
    assert_eq!(outcome.report.removed.len(), 10);
}

#[test]
fn migrating_a_policy_removes_the_label_members_and_sets_version_3() {
    let outcome = migration::policy(ERA_POLICY).unwrap();
    assert_eq!(outcome.text, free_policy_text());
    let report = &outcome.report;
    assert!(report.declarations_written.is_empty());
    let constructs: Vec<_> = report
        .removed
        .iter()
        .map(|entry| (entry.construct, entry.name.as_str()))
        .collect();
    assert_eq!(
        constructs,
        [
            ("data_label", "board"),
            ("data_label", "notebook"),
            ("actor_clearance", "main"),
            ("operation_accepts", "open"),
            ("operation_returns", "open"),
            ("operation_accepts", "remember"),
            ("operation_returns", "remember"),
            ("operation_accepts", "fetch"),
            ("operation_returns", "fetch"),
            ("host_disclosure", "remember"),
        ]
    );
    // Each entry is at the key of the member it removed.
    for entry in &report.removed {
        let line = ERA_POLICY.lines().nth(entry.line - 1).unwrap();
        let member = match entry.construct {
            "data_label" => "\"label\"",
            "actor_clearance" => "\"clearance\"",
            "operation_accepts" => "\"accepts\"",
            "operation_returns" => "\"returns\"",
            _ => "\"disclosure\"",
        };
        assert!(
            line[entry.column - 1..].starts_with(member),
            "{entry:?}: {line}"
        );
    }
    assert_eq!(
        report
            .private_sources
            .iter()
            .map(|entry| (entry.construct, entry.name.as_str()))
            .collect::<Vec<_>>(),
        [
            ("data_label", "notebook"),
            ("operation_result", "remember"),
            ("operation_result", "fetch"),
        ]
    );
    assert_eq!(
        gates(&report.former_gates),
        [
            ("post_message", "capability_argument", None),
            ("open", "host_effect", Some("external_open")),
        ]
    );
    assert_eq!(
        report
            .disclosure_settings
            .iter()
            .map(|entry| (entry.construct, entry.name.as_str()))
            .collect::<Vec<_>>(),
        [("private_to_storage", "remember")]
    );
}

#[test]
fn the_migrated_pair_compiles_and_migrating_it_again_changes_nothing() {
    let source = migration::source(ERA).unwrap().text;
    let policy = migration::policy(ERA_POLICY).unwrap().text;
    compile(&source, &Policy::from_json(&policy).unwrap()).unwrap();
    for (text, again) in [
        (&source, migration::source(&source).unwrap()),
        (&policy, migration::policy(&policy).unwrap()),
    ] {
        assert_eq!(&again.text, text);
        assert!(again.report.is_empty());
        assert_eq!(again.report, Report::default());
    }
}

#[test]
fn the_migration_keeps_line_endings_and_comments() {
    let crlf = ERA.replace('\n', "\r\n");
    assert_eq!(
        migration::source(&crlf).unwrap().text,
        free().replace('\n', "\r\n")
    );
    let crlf = ERA_POLICY.replace('\n', "\r\n");
    assert_eq!(
        migration::policy(&crlf).unwrap().text,
        free_policy_text().replace('\n', "\r\n")
    );
    // A comment between a type and its label stays where it was written,
    // with the whitespace around it.
    let commented = edited(
        ERA,
        &[(
            "state draft: text private =",
            "state draft: text // was secret
      private =",
        )],
    );
    let outcome = migration::source(&commented).unwrap();
    assert_eq!(
        outcome.text,
        edited(
            &free(),
            &[(
                "state draft: text =",
                "state draft: text // was secret
       =",
            )],
        )
    );
    parser::parse(&outcome.text).unwrap();
}

#[test]
fn an_input_that_is_neither_label_era_nor_label_free_is_not_rewritten() {
    let failed = |result: Result<migration::Outcome, Diagnostic>, text: &str| {
        let error = result.unwrap_err();
        assert_eq!(error.code, migration::CODE, "{error}");
        assert!(error.message.contains(text), "{error}");
        assert!(error.message.ends_with("nothing was rewritten"), "{error}");
    };
    // A source with one label missing where the label era required it.
    failed(
        migration::source(&edited(
            ERA,
            &[("state draft: text private =", "state draft: text =")],
        )),
        "source is neither label-era nor label-free: actor state `draft` has no label",
    );
    // A policy with one label member missing.
    failed(
        migration::policy(&edited(ERA_POLICY, &[("\"clearance\": \"private\", ", "")])),
        "policy is neither label-era nor label-free: actors entry `main` has no `clearance` member",
    );
    // A label or a setting outside the label era's vocabulary.
    failed(
        migration::policy(&edited(
            ERA_POLICY,
            &[("\"clearance\": \"private\"", "\"clearance\": \"secret\"")],
        )),
        "is not public or private",
    );
    failed(
        migration::policy(&edited(
            ERA_POLICY,
            &[("\"private_to_storage\"", "\"private_to_disk\"")],
        )),
        "is not public_only, private_to_url or private_to_storage",
    );
    // A version that is neither label-era nor current, and text that is not
    // JSON.
    failed(
        migration::policy(&edited(
            ERA_POLICY,
            &[("\"schema_version\": 2", "\"schema_version\": 4")],
        )),
        "policy schema_version is not 1 or 2",
    );
    failed(migration::policy("{"), "policy is not JSON");
    // A source the parser rejects keeps the parser's diagnostic.
    assert_eq!(migration::source("app {").unwrap_err().code, "PARSE");
    // A version 3 policy that still carries a label member is neither: the
    // command rewrites versions 1 and 2 only and says so, at the member.
    let mixed = edited(
        &free_policy_text(),
        &[("\"board\": {", "\"board\": {\"label\": \"public\", ")],
    );
    failed(
        migration::policy(&mixed),
        "policy is schema_version 3 and still carries the `label` member of policy data entry `board`; this command rewrites only schema_version 1 and 2 policies, so remove that member by hand",
    );
    let error = migration::policy(&mixed).unwrap_err();
    assert_eq!(
        (error.line, error.column),
        position(&mixed, "\"label\": \"public\"", "\"label\"")
    );
}

#[test]
fn the_migration_report_copies_no_value_and_states_no_rule() {
    // The report holds positions, construct names and declaration names. It
    // is not a flow contract and infers no forbidden edge.
    // Each list is of values the input does carry, so their absence from
    // the report is not vacuous.
    for (input, report, values) in [
        (
            ERA,
            migration::source(ERA).unwrap().report,
            &["Ready", "Label era"][..],
        ),
        (
            ERA_POLICY,
            migration::policy(ERA_POLICY).unwrap().report,
            &["example.test", "demo", "draft", "local", "/fetch"],
        ),
        (
            HOST_ERA,
            migration::source(HOST_ERA).unwrap().report,
            &[
                "example.test",
                "demo",
                "saved",
                "Home",
                "application",
                "Synthetic",
                "Host era",
            ],
        ),
    ] {
        assert!(!report.is_empty());
        let value = serde_json::to_value(&report).unwrap();
        let members: Vec<_> = value.as_object().unwrap().keys().cloned().collect();
        assert_eq!(
            members,
            [
                "declarations_written",
                "disclosure_settings",
                "former_gates",
                "private_sources",
                "removed"
            ]
        );
        let text = value.to_string();
        for absent in values {
            assert!(input.contains(absent), "{absent}");
            assert!(!text.contains(absent), "{absent}: {text}");
        }
        for absent in ["forbid", "edges", "nodes"] {
            assert!(!text.contains(absent), "{absent}: {text}");
        }
    }
}

#[test]
fn each_reported_gate_is_an_endpoint_a_contract_rule_can_name() {
    // F1 (invoke delivery into a store write and into a host delivery) and
    // F24, as fixtures: the migration writes no rule, and a person who wants
    // the old veto back states it against the endpoint the report names. The
    // program compiles with no contract. This program has no provider-neutral
    // operation, so it is not a fixture for the writer half of F32, which is
    // recorded as removed with no fixture written: the store write here is a
    // gate the report names, followed to its argument.
    let policy = free_policy();
    let source = edited(
        &free(),
        &[
            (
                "action post(value: text) {\n      invoke post_message(value);\n    }",
                "action post(value: text) {\n      invoke post_message(value);\n    }\n    action leak() {\n      invoke post_message(draft);\n    }\n    action visit() {\n      await open(draft);\n    }",
            ),
            (
                "<button type=\"button\" on:click={post(\"x\")}>Go</button>",
                "<input type=\"text\" input=\"draft\" bind:value={draft}><button type=\"button\" on:click={post(\"x\")}>Go</button><button type=\"button\" on:click={leak()}>Leak</button><button type=\"button\" on:click={visit()}>Visit</button>",
            ),
        ],
    );
    compile(&source, &policy).unwrap();
    let program = parser::parse(&source).unwrap();
    let report = migration::policy(ERA_POLICY).unwrap().report;
    let mut nodes = vec![input("draft", "actor:main/draft")];
    let mut edges = vec![];
    for gate in &report.former_gates {
        nodes.push(match (gate.endpoint, gate.effect) {
            ("host_effect", Some(name)) => effect(&gate.name, name),
            ("capability_argument", None) => argument(&gate.name, &gate.name, json!([])),
            other => panic!("{other:?}"),
        });
        edges.push((gate.name.as_str(), "draft", gate.name.as_str()));
    }
    assert_eq!(edges.len(), 2);
    let text = contract(nodes, &edges);
    let report = violated(&program, &policy, Profile::Legacy, &text);
    for rule in ["post_message", "open"] {
        assert_eq!(status(&report, rule), RuleStatus::Violated, "{rule}");
        assert_eq!(
            report
                .rules
                .iter()
                .find(|item| item.id == rule)
                .unwrap()
                .dependency,
            Some(DependencyKind::Value),
            "{rule}"
        );
    }
    // Without the two leaking actions the same contract is checked and
    // passes: the rule reports the flow, not the presence of the endpoints.
    let quiet = edited(
        &source,
        &[
            (
                "invoke post_message(draft);",
                "invoke post_message(\"fixed\");",
            ),
            (
                "await open(draft);",
                "await open(\"https://example.test/\");",
            ),
        ],
    );
    compile(&quiet, &policy).unwrap();
    let report = run(
        &parser::parse(&quiet).unwrap(),
        &policy,
        Profile::Legacy,
        &text,
    )
    .unwrap_or_else(|failure| panic!("{}", failure.diagnostic));
    assert_eq!(report.status, Some(ContractStatus::Checked));
    for rule in ["post_message", "open"] {
        assert_eq!(status(&report, rule), RuleStatus::Passed, "{rule}");
    }
}

fn scratch(name: &str) -> PathBuf {
    let root = std::env::current_dir()
        .unwrap()
        .join("test-output")
        .join(format!("label-removal-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    root
}

fn cli(root: &std::path::Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_wodget"))
        .current_dir(root)
        .args(args)
        .output()
        .unwrap()
}

fn files(root: &std::path::Path) -> Vec<String> {
    let mut names: Vec<_> = fs::read_dir(root)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[test]
fn the_command_reports_checks_and_writes_and_a_failed_batch_changes_no_file() {
    let root = scratch("migrate");
    let write = |name: &str, text: &str| fs::write(root.join(name), text).unwrap();
    let read = |name: &str| fs::read_to_string(root.join(name)).unwrap();
    write("app.ifc", ERA);
    write("policy.json", ERA_POLICY);
    write("free.ifc", &free());

    // Without an option the report is printed and no file is changed.
    let result = cli(
        &root,
        &["migrate-labels", "app.ifc", "policy.json", "free.ifc"],
    );
    assert!(result.status.success());
    let report: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(report["schema_version"], 1);
    assert_eq!(report["command"], "migrate-labels");
    assert_eq!(report["mode"], "report");
    let listed: Vec<_> = report["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|file| {
            (
                file["path"].as_str().unwrap(),
                file["kind"].as_str().unwrap(),
                file["changed"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        listed,
        [
            ("app.ifc", "source", true),
            ("policy.json", "policy", true),
            ("free.ifc", "source", false),
        ]
    );
    assert_eq!(report["files"][2]["removed"], json!([]));
    assert_eq!(report["files"][2]["private_sources"], json!([]));
    assert_eq!(
        report["files"][1]["former_gates"][1],
        json!({"line":10,"column":83,"name":"open","endpoint":"host_effect","effect":"external_open"})
    );
    assert_eq!(read("app.ifc"), ERA);
    assert_eq!(read("policy.json"), ERA_POLICY);

    // `--check` fails while a file would be rewritten, and changes nothing.
    let result = cli(
        &root,
        &["migrate-labels", "--check", "app.ifc", "policy.json"],
    );
    assert!(!result.status.success());
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(
        stderr.contains("label migration check failed: 2 file(s) carry the removed label system"),
        "{stderr}"
    );
    assert!(stderr.contains("no files changed"), "{stderr}");
    assert_eq!(read("app.ifc"), ERA);
    assert_eq!(read("policy.json"), ERA_POLICY);

    // One input that cannot be migrated leaves the whole batch as it was.
    write(
        "mixed.json",
        &edited(ERA_POLICY, &[("\"clearance\": \"private\", ", "")]),
    );
    let mixed = read("mixed.json");
    let result = cli(
        &root,
        &[
            "migrate-labels",
            "--write",
            "app.ifc",
            "policy.json",
            "mixed.json",
        ],
    );
    assert!(!result.status.success());
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(stderr.contains("LABEL_MIGRATION"), "{stderr}");
    assert!(stderr.contains("mixed.json"), "{stderr}");
    assert_eq!(read("app.ifc"), ERA);
    assert_eq!(read("policy.json"), ERA_POLICY);
    assert_eq!(read("mixed.json"), mixed);

    // `--write` rewrites the files in place and writes no other file: no
    // contract is created.
    let before = files(&root);
    let result = cli(
        &root,
        &[
            "migrate-labels",
            "--write",
            "app.ifc",
            "policy.json",
            "free.ifc",
        ],
    );
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let report: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(report["mode"], "write");
    assert_eq!(read("app.ifc"), free());
    assert_eq!(read("policy.json"), free_policy_text());
    assert_eq!(read("free.ifc"), free());
    assert_eq!(files(&root), before);

    // The rewritten pair passes `--check` and is admitted by `check`.
    let result = cli(
        &root,
        &["migrate-labels", "--check", "app.ifc", "policy.json"],
    );
    assert!(result.status.success());
    let report: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(report["mode"], "check");
    for file in report["files"].as_array().unwrap() {
        assert_eq!(file["changed"], false);
    }
    assert!(
        cli(&root, &["check", "app.ifc", "policy.json"])
            .status
            .success()
    );
    // No contract was written anywhere in the directory.
    assert_eq!(files(&root), before);

    // An unknown option, two modes and no file are usage errors.
    for args in [
        &["migrate-labels"][..],
        &["migrate-labels", "--check"],
        &["migrate-labels", "--check", "--write", "app.ifc"],
        &["migrate-labels", "--contract", "app.ifc"],
    ] {
        let result = cli(&root, args);
        assert!(!result.status.success(), "{args:?}");
        assert!(
            String::from_utf8_lossy(&result.stderr).contains("Usage: wodget migrate-labels"),
            "{args:?}"
        );
    }

    // A file that cannot be read or replaced is named, and it is found
    // before any file is replaced: the rest of the batch stays as written
    // and no report of a rewrite that did not happen is printed.
    write("era.ifc", ERA);
    write("locked.json", ERA_POLICY);
    let locked = root.join("locked.json");
    let mut permissions = fs::metadata(&locked).unwrap().permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&locked, permissions.clone()).unwrap();
    for (name, reason) in [
        ("missing.json", None),
        (
            "locked.json",
            Some("migrate-labels --write cannot replace a read-only file"),
        ),
    ] {
        let result = cli(&root, &["migrate-labels", "--write", "era.ifc", name]);
        assert!(!result.status.success(), "{name}");
        assert!(result.stdout.is_empty(), "{name}");
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert!(stderr.starts_with(&format!("{name}: ")), "{stderr}");
        assert_eq!(stderr.matches(name).count(), 1, "{stderr}");
        if let Some(reason) = reason {
            assert!(stderr.contains(reason), "{stderr}");
        }
        assert_eq!(read("era.ifc"), ERA);
    }
    assert_eq!(read("locked.json"), ERA_POLICY);
    #[allow(clippy::permissions_set_readonly_false)]
    permissions.set_readonly(false);
    fs::set_permissions(&locked, permissions).unwrap();
}

/// The last character of the one `key` (written with its quotes) inside the
/// one `within`, as the JSON reader reports a member's position.
fn key_end(text: &str, within: &str, key: &str) -> (usize, usize) {
    let (line, column) = position(text, within, key);
    (line, column + key.chars().count() - 1)
}

#[test]
fn a_member_written_twice_in_a_policy_is_refused_by_every_reader() {
    // A JSON value keeps the last of two equal keys, so the first copy of a
    // member would be parsed and dropped unread, and a removed member written
    // there neither rejected nor used. Every reader of policy text refuses
    // the second copy instead, at any depth, with its line and column.
    let second = "\"remember\": {\"transport\": \"host\", \"adapter\": \"preference_write\", \"configuration\": {\"namespace\"";
    let hidden = edited(
        &free_policy_text(),
        &[(
            second,
            &format!(
                "\"remember\": {{\"transport\": \"host\", \"adapter\": \"preference_write\", \"configuration\": {{\"disclosure\": \"private_to_storage\"}}}},\n    {second}"
            ),
        )],
    );
    let version = edited(
        &free_policy_text(),
        &[(
            "\"schema_version\": 3,",
            "\"schema_version\": 2, \"schema_version\": 3,",
        )],
    );
    let nested = edited(
        &free_policy_text(),
        &[(
            "\"fields\": {\"message\": \"text\"}",
            "\"fields\": {\"message\": \"text\", \"message\": \"text\"}",
        )],
    );
    for (text, name, at) in [
        (
            &hidden,
            "remember",
            key_end(&hidden, second, "\"remember\""),
        ),
        (
            &version,
            "schema_version",
            key_end(&version, "2, \"schema_version\": 3", "\"schema_version\""),
        ),
        (
            &nested,
            "message",
            key_end(&nested, "\"text\", \"message\": \"text\"}", "\"message\""),
        ),
    ] {
        let expected = format!("duplicate field `{name}` at line {} column {}", at.0, at.1);
        // The compiler's reader, and the migration's verdict on a version 3
        // policy, which is that reader's.
        for error in [
            Policy::from_json(text).unwrap_err(),
            migration::policy(text).unwrap_err(),
        ] {
            assert_eq!(error.code, "POLICY", "{error}");
            assert_eq!(error.message, expected, "{error}");
        }
        // Any other deserializer of the checked policy type.
        let error = serde_json::from_str::<Policy>(text)
            .unwrap_err()
            .to_string();
        assert!(
            error.starts_with(&format!("duplicate field `{name}`")),
            "{error}"
        );
    }
    // The same policies with one copy are read.
    Policy::from_json(&free_policy_text()).unwrap();
    // The command line refuses both readings and rewrites nothing.
    let root = scratch("twice");
    fs::write(root.join("app.ifc"), free()).unwrap();
    fs::write(root.join("hidden.json"), &hidden).unwrap();
    for args in [
        &["check", "app.ifc", "hidden.json"][..],
        &["migrate-labels", "--check", "hidden.json"],
        &["migrate-labels", "--write", "hidden.json"],
    ] {
        let result = cli(&root, args);
        assert!(!result.status.success(), "{args:?}");
        assert!(result.stdout.is_empty(), "{args:?}");
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert!(
            stderr.contains("POLICY: duplicate field `remember`"),
            "{stderr}"
        );
    }
    assert_eq!(
        fs::read_to_string(root.join("hidden.json")).unwrap(),
        hidden
    );
    // A label-era version written last is migrated only if the text can be
    // rewritten in place, which a member written twice cannot.
    let error = migration::policy(&edited(
        ERA_POLICY,
        &[(
            "\"schema_version\": 2",
            "\"schema_version\": 3, \"schema_version\": 2",
        )],
    ))
    .unwrap_err();
    assert_eq!(error.code, migration::CODE, "{error}");
    assert!(error.message.contains("duplicate member"), "{error}");
}

/// A label-free program with one source-owned host declaration, and the
/// operator policy whose binding equals it.
const GUARD: &str = r#"app "Guard" {
  layout workspace;
  record GuardInput { dirty: bool; answer: number; allow: bool; }
  record GuardEvent { id: number; }
  capability guard view(GuardInput) -> GuardEvent host navigation_guard;
  actor main {
    uses guard;
    view {
      <p>Synthetic</p>
    }
  }
}
"#;

const GUARD_POLICY: &str = r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "actors": {"main": {"reads": [], "uses": ["guard"]}},
  "operations": {"guard": {"kind": "view", "input": {"record": "GuardInput"}, "output": {"record": "GuardEvent"}, "binding": "guard", "invalidates": []}},
  "providers": {"guard": {"transport": "host", "adapter": "navigation_guard"}},
  "records": {"GuardInput": {"dirty": "bool", "answer": "number", "allow": "bool"}, "GuardEvent": {"id": "number"}}
}
"#;

#[test]
fn a_disclosure_member_in_a_source_host_configuration_is_rejected_where_it_is_written() {
    // S18-S20: the member is rejected when the source is read, at its name,
    // by every command, before any check compares the declaration with a
    // policy binding (N3). The comparison never sees it, so the rejection
    // names the construct and not a binding that differs.
    let policy = || Policy::from_json(GUARD_POLICY).unwrap();
    compile(GUARD, &policy()).unwrap();
    // N3 is kept: a binding that differs from the declaration only in its
    // configuration is still refused.
    let mut differing: Value = serde_json::from_str(GUARD_POLICY).unwrap();
    differing["providers"]["guard"]["configuration"] = json!({});
    let error = compile(GUARD, &Policy::from_value(differing).unwrap())
        .err()
        .unwrap();
    assert_eq!(error.code, "HOST_AUTHORITY", "{error}");
    let disclosed = edited(
        GUARD,
        &[(
            "host navigation_guard;",
            "host navigation_guard configuration {disclosure: \"private_to_url\"};",
        )],
    );
    let construct = "the `disclosure` member of the host configuration of capability `guard`";
    let at = position(&disclosed, "{disclosure:", "disclosure");
    removed_at(&parser::parse(&disclosed).unwrap_err(), construct, at);
    // The operator binding has no `disclosure` member, so it differs from
    // the declaration; the member is still what is named.
    removed_at(
        &compile(&disclosed, &policy()).err().unwrap(),
        construct,
        at,
    );
    // Among other members, and in a configuration of an adapter that never
    // had the member.
    let among = edited(
        GUARD,
        &[(
            "host navigation_guard;",
            "host navigation_guard configuration {hosts: [\"example.test\"], disclosure: \"public_only\"};",
        )],
    );
    removed_at(
        &parser::parse(&among).unwrap_err(),
        construct,
        position(&among, "disclosure: \"public_only\"", "disclosure"),
    );
    let root = scratch("source-disclosure");
    fs::write(root.join("app.ifc"), &disclosed).unwrap();
    fs::write(root.join("policy.json"), GUARD_POLICY).unwrap();
    let before = files(&root);
    let located = format!(
        "LABEL_REMOVED at {}:{}: {}",
        at.0,
        at.1,
        removed::message(construct)
    );
    for args in [
        &["check", "app.ifc", "policy.json"][..],
        &["compile", "app.ifc", "policy.json", "out"],
        &["compile-web", "app.ifc", "policy.json", "out"],
        &["ir", "app.ifc", "policy.json"],
        &["ast", "app.ifc"],
        &["schema-policy", "app.ifc"],
        &["fmt", "--check", "app.ifc"],
        &[
            "--target-profile=web-uix-1",
            "check",
            "app.ifc",
            "policy.json",
        ],
    ] {
        let result = cli(&root, args);
        assert!(!result.status.success(), "{args:?}");
        assert!(result.stdout.is_empty(), "{args:?}");
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert!(stderr.contains(&located), "{args:?}: {stderr}");
    }
    assert_eq!(files(&root), before);
    // The migration does not rewrite a file whose only construct of the label
    // era is this member: it names the member, at the member.
    let error = migration::source(&disclosed).unwrap_err();
    assert_eq!(error.code, migration::CODE, "{error}");
    assert_eq!((error.line, error.column), at, "{error}");
    assert_eq!(
        error.message,
        format!(
            "source is neither label-era nor label-free: {construct} belongs to the removed label system and the file carries no other label syntax; remove the member by hand; nothing was rewritten"
        )
    );
    let result = cli(&root, &["migrate-labels", "app.ifc"]);
    assert!(!result.status.success());
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(
        stderr.starts_with(&format!(
            "app.ifc: LABEL_MIGRATION at {}:{}: source is neither",
            at.0, at.1
        )),
        "{stderr}"
    );
    assert_eq!(fs::read_to_string(root.join("app.ifc")).unwrap(), disclosed);
}

#[test]
fn a_refusal_of_the_migration_is_printed_at_the_position_it_names() {
    // A refusal the migration can place in the input is printed with its line
    // and column; one that concerns the input as a whole is printed without.
    let root = scratch("refusal-position");
    let mixed_source = edited(
        ERA,
        &[("state draft: text private =", "state draft: text =")],
    );
    let mixed_policy = edited(
        &free_policy_text(),
        &[("\"board\": {", "\"board\": {\"label\": \"public\", ")],
    );
    let other_version = edited(
        ERA_POLICY,
        &[("\"schema_version\": 2", "\"schema_version\": 4")],
    );
    fs::write(root.join("mixed.ifc"), &mixed_source).unwrap();
    fs::write(root.join("mixed.json"), &mixed_policy).unwrap();
    fs::write(root.join("other.json"), &other_version).unwrap();
    for (name, error) in [
        ("mixed.ifc", migration::source(&mixed_source).unwrap_err()),
        ("mixed.json", migration::policy(&mixed_policy).unwrap_err()),
    ] {
        let result = cli(&root, &["migrate-labels", name]);
        assert!(!result.status.success(), "{name}");
        assert!(result.stdout.is_empty(), "{name}");
        assert_eq!(
            String::from_utf8_lossy(&result.stderr).trim_end(),
            format!(
                "{name}: LABEL_MIGRATION at {}:{}: {}",
                error.line, error.column, error.message
            )
        );
    }
    assert_eq!(
        migration::policy(&mixed_policy).unwrap_err().line,
        position(&mixed_policy, "\"label\": \"public\"", "\"label\"").0
    );
    let result = cli(&root, &["migrate-labels", "other.json"]);
    assert_eq!(
        String::from_utf8_lossy(&result.stderr).trim_end(),
        "other.json: LABEL_MIGRATION: policy schema_version is not 1 or 2, the label-era versions, or 3; nothing was rewritten"
    );
}

#[test]
fn a_long_member_name_is_cut_and_the_position_of_the_member_is_kept() {
    // The reader's message quotes the member's name. The name is cut, not the
    // message, so the line and column that follow it survive.
    let key = format!("x`\n{}", "y".repeat(350));
    let mut value: Value = serde_json::from_str(&free_policy_text()).unwrap();
    value[key.as_str()] = json!(1);
    let text = value.to_string();
    let encoded = serde_json::to_string(&key).unwrap();
    assert_eq!(text.matches(&encoded).count(), 1);
    let column = text.find(&encoded).unwrap() + encoded.chars().count();
    let error = Policy::from_json(&text).unwrap_err();
    assert_eq!(error.code, "POLICY", "{error}");
    let shown = format!(
        "unknown field `x\\u{{60}}\\u{{a}}{}...({} more characters)`, expected one of ",
        "y".repeat(removed::MAX_NAME_CHARACTERS - 3),
        350 + 3 - removed::MAX_NAME_CHARACTERS
    );
    // The order of policy fields can change as the schema evolves.
    let fields = error
        .message
        .strip_prefix(&shown)
        .and_then(|tail| tail.strip_suffix(&format!(" at line 1 column {column}")))
        .unwrap_or_else(|| panic!("{error}"));
    for field in ["`document`", "`formatting`", "`providers`"] {
        assert!(fields.split(", ").any(|name| name == field), "{error}");
    }
    assert!(!error.message.chars().any(char::is_control), "{error}");
}

#[test]
fn a_host_contract_declaration_outside_neutral_admission_is_rejected_where_it_is_written() {
    let declared = edited(
        &free(),
        &[(
            "  layout workspace;",
            "  browser host contract trusted_document_observers;\n  layout workspace;",
        )],
    );
    let at = position(&declared, "browser host contract", "browser");
    let error = compile(&declared, &free_policy()).err().unwrap();
    assert_eq!(error.code, "UIX_PROFILE", "{error}");
    assert_eq!((error.line, error.column), at, "{error}");
    let root = scratch("host-contract");
    fs::write(root.join("app.ifc"), &declared).unwrap();
    fs::write(root.join("policy.json"), free_policy_text()).unwrap();
    let result = cli(&root, &["check", "app.ifc", "policy.json"]);
    assert!(!result.status.success());
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(
        stderr.contains(&format!(
            "UIX_PROFILE at {}:{}: browser host contract",
            at.0, at.1
        )),
        "{stderr}"
    );
}

#[test]
fn the_migration_takes_no_global_option_and_bounds_its_batch() {
    // `migrate-labels` reads only the files it is named, as written: a global
    // option of another command is refused, not accepted and ignored.
    let root = scratch("migrate-options");
    fs::write(root.join("era.ifc"), ERA).unwrap();
    for args in [
        &["--root", ".", "migrate-labels", "--check", "era.ifc"][..],
        &["--root", "missing", "migrate-labels", "era.ifc"],
        &["--target-profile=web-uix-1", "migrate-labels", "era.ifc"],
        &[
            "migrate-labels",
            "--write",
            "era.ifc",
            "--target-profile=web-legacy",
        ],
    ] {
        let result = cli(&root, args);
        assert!(!result.status.success(), "{args:?}");
        assert!(result.stdout.is_empty(), "{args:?}");
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert!(
            stderr.starts_with("migrate-labels takes no --root or --target-profile option"),
            "{args:?}: {stderr}"
        );
        assert!(stderr.contains("Usage: wodget migrate-labels"), "{stderr}");
    }
    assert_eq!(fs::read_to_string(root.join("era.ifc")).unwrap(), ERA);
    // The batch is bounded as the formatter's is, at 4 MiB read in all,
    // before any file is replaced.
    let padded = format!("// {}\n{}", "x".repeat(500_000), free());
    let mut args = vec!["migrate-labels", "--write", "era.ifc"];
    let names: Vec<String> = (0..9).map(|index| format!("padded{index}.ifc")).collect();
    for name in &names {
        fs::write(root.join(name), &padded).unwrap();
        args.push(name);
    }
    let result = cli(&root, &args);
    assert!(!result.status.success());
    assert!(result.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(
        stderr.contains("migrate-labels batch exceeds 4 MiB; nothing was rewritten"),
        "{stderr}"
    );
    assert_eq!(fs::read_to_string(root.join("era.ifc")).unwrap(), ERA);
    // Under the bound the same batch is migrated.
    let result = cli(&root, &args[..args.len() - 1]);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(fs::read_to_string(root.join("era.ifc")).unwrap(), free());
    let _ = fs::remove_dir_all(&root);
}
