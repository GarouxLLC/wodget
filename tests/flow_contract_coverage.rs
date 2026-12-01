//! IFC-FLOW3 (LAB-042): the coverage reviews of 2026-11-14. Four reviewers
//! asked whether the flow contract analysis follows every source, sink and
//! information-flow path of the programs it checks, and each found programs
//! whose emitted runtime lets a selected source decide a selected sink while
//! `check` reported the rule `passed`. Each test below is one such program,
//! kept small and synthetic, with the rule that is now `violated` and a
//! control case that still passes; the last two close test gaps the
//! reviewers named for constructs that were followed and not tested.
//!
//! Test evidence only. Nothing here is a proof, and `checked` says the
//! contract's rules were checked against these programs by this analysis,
//! not that any program is safe. The runtime behaviour each test stands for
//! was read in the emitted code, not run.
use serde_json::{Value, json};
use wodget::{
    ast,
    check::{self, ContractOptions, Policy},
    flow_contract::{
        Contract, ContractStatus, RuleStatus,
        analysis::{Limits, Report},
        vocabulary::DependencyKind,
    },
    parser,
    web::profile::Profile,
};

#[path = "support/assets.rs"]
#[allow(dead_code)]
mod assets;

/// The binding of each capability these programs declare, by name.
fn binding(name: &str) -> Value {
    let routes = json!({"Home":{"path":"/"},"Item":{"path":"/items/:id"}});
    match name {
        "hot" => {
            json!({"transport":"host","adapter":"shortcut","configuration":{"key":"Enter","ctrl":true}})
        }
        "open_help" => {
            json!({"transport":"host","adapter":"external_open","configuration":{"hosts":["example.test"]}})
        }
        "route_watch" => {
            json!({"transport":"host","adapter":"history_watch","configuration":{"routes":routes}})
        }
        "route_fall" => json!({"transport":"host","adapter":"history_watch",
            "configuration":{"routes":routes,"fallback":"Home"}}),
        "route_go" => {
            json!({"transport":"host","adapter":"history_push","configuration":{"routes":routes}})
        }
        "ticket_feed" => json!({"transport":"ndjson","path":"/demo-api/ticket_feed"}),
        "clock" => json!({"transport":"host","adapter":"relative_clock"}),
        "session_info" => {
            json!({"transport":"host","adapter":"session_info","configuration":{"mode":"synthetic"}})
        }
        "sign_out" => {
            json!({"transport":"host","adapter":"session_end","configuration":{"mode":"synthetic"}})
        }
        "get_theme" | "put_theme" => json!({"transport":"host",
            "adapter":if name == "get_theme" {"preference_read"} else {"preference_write"},
            "configuration":{"namespace":"synthetic","key":"theme","session":"local",
                "version":1,"max_bytes":64,"scope":"application"}}),
        "focus_input" => json!({"transport":"host","adapter":"focus"}),
        "copy_text" => json!({"transport":"host","adapter":"clipboard_write"}),
        "scroll_view" => json!({"transport":"host","adapter":"scroll_to"}),
        "seen" => json!({"transport":"host","adapter":"visibility"}),
        other => json!({"transport":"json","path":format!("/demo-api/{other}")}),
    }
}

/// The policy of a program: everything it declares, as it declares it.
fn policy(program: &ast::Program) -> Policy {
    let mut policy: Policy = serde_json::from_value(json!({
        "schema_version":3,"data":{},"capabilities":{},"actors":{}
    }))
    .unwrap();
    policy.scalars = program.scalars.clone();
    policy.records = program
        .records
        .iter()
        .map(|record| {
            (
                record.name.clone(),
                record
                    .fields
                    .iter()
                    .map(|field| (field.name.clone(), field.ty.clone()))
                    .collect(),
            )
        })
        .collect();
    policy.unions = program
        .unions
        .iter()
        .map(|union| (union.name.clone(), union.variants.iter().cloned().collect()))
        .collect();
    for data in &program.data {
        policy.data.insert(
            data.name.clone(),
            check::DataPolicy {
                fields: data
                    .fields
                    .iter()
                    .map(|field| (field.name.clone(), field.ty.clone()))
                    .collect(),
            },
        );
    }
    for capability in &program.capabilities {
        policy.capabilities.insert(
            capability.name.clone(),
            check::CapPolicy {
                store: capability.store.clone(),
                field: capability.field.clone(),
            },
        );
    }
    for actor in &program.actors {
        policy.actors.insert(
            actor.name.clone(),
            serde_json::from_value(json!({"reads":actor.reads,"uses":actor.uses})).unwrap(),
        );
    }
    for operation in &program.operations {
        let name = operation.name.clone();
        policy.operations.insert(
            name.clone(),
            check::OperationPolicy {
                invalidates: operation.invalidates.clone(),
                kind: operation.kind,
                input: operation.input.clone(),
                output: operation.output.clone(),
                binding: name.clone(),
            },
        );
        policy.providers.insert(
            name.clone(),
            serde_json::from_value(binding(&name)).unwrap(),
        );
    }
    policy
}

fn input(id: &str, site: &str) -> Value {
    json!({"id":id,"kind":"source","endpoint":{"kind":"user_input","input":site,"field_path":[]}})
}
fn result(id: &str, capability: &str, port: Option<&str>, path: Value) -> Value {
    let mut endpoint =
        json!({"kind":"capability_result","capability":capability,"field_path":path});
    if let Some(port) = port {
        endpoint["port"] = json!(port);
    }
    json!({"id":id,"kind":"source","endpoint":endpoint})
}
fn argument(id: &str, capability: &str, path: Value) -> Value {
    json!({"id":id,"kind":"sink","endpoint":{"kind":"capability_argument","capability":capability,"field_path":path}})
}
fn effect(id: &str, effect: &str) -> Value {
    json!({"id":id,"kind":"sink","endpoint":{"kind":"host_effect","effect":effect,"field_path":[]}})
}
fn contract(nodes: Vec<Value>, edges: &[(&str, &str, &str)]) -> String {
    json!({
        "schema_version":1,
        "nodes":nodes,
        "edges":edges.iter().map(|(id,from,to)| json!({"id":id,"from":from,"to":to,"label":"forbid"})).collect::<Vec<_>>()
    })
    .to_string()
}

fn checked(policy: &Policy, profile: Profile, source: &str, contract: &str) -> Report {
    let program = parser::parse(source).unwrap_or_else(|error| panic!("{error}"));
    let contract =
        Contract::from_boundary(Some(contract)).unwrap_or_else(|error| panic!("{error:?}"));
    match check::check_profile_with_contract(
        &program,
        policy,
        profile,
        ContractOptions {
            contract: &contract,
            limits: Limits::default(),
        },
    ) {
        Ok(checked) => checked.flow_contract().clone(),
        Err(failure) => *failure
            .report
            .unwrap_or_else(|| panic!("not a contract failure: {}", failure.diagnostic)),
    }
}

/// A compilation's contract report, whether or not a rule failed it.
fn report(profile: Profile, source: &str, contract: &str) -> Report {
    let program = parser::parse(source).unwrap_or_else(|error| panic!("{error}"));
    checked(&policy(&program), profile, source, contract)
}

/// The status and dependency kind of one rule.
fn rule(report: &Report, id: &str) -> (RuleStatus, Option<DependencyKind>) {
    let rule = report
        .rules
        .iter()
        .find(|item| item.id == id)
        .unwrap_or_else(|| panic!("no rule {id}: {:?}", report.diagnostics));
    (rule.status, rule.dependency)
}

const PASSED: (RuleStatus, Option<DependencyKind>) = (RuleStatus::Passed, None);
const VALUE: (RuleStatus, Option<DependencyKind>) =
    (RuleStatus::Violated, Some(DependencyKind::Value));
const CONTROL: (RuleStatus, Option<DependencyKind>) =
    (RuleStatus::Violated, Some(DependencyKind::Control));

/// Every rule passed and the compilation succeeded.
fn passes(report: &Report) {
    assert_eq!(
        report.status,
        Some(ContractStatus::Checked),
        "{:?}",
        report.diagnostics
    );
}

fn post(id: &str) -> Value {
    argument(id, "post_message", json!([]))
}

/// V-F1. In `web-legacy` an `<option>` may have no `value`, and the browser
/// then reports its text as the value the select holds and sends. The text
/// of an option that has a `value` is not what the select reports; the key
/// of the rows only decides which rows there are.
#[test]
fn a_legacy_option_without_a_value_offers_its_text() {
    let source = r#"app "Option text" {
  layout shell;
  record Empty {}
  record Person { id: text; name: text; }
  record People { rows: list<Person>; }
  data board { message: text = ""; }
  capability list_people query(Empty) -> People;
  capability post_message writes board.message;
  actor a {
    uses list_people, post_message;
    state secret: text = "";
    state other: text = "";
    state choice: text = "";
    resource people: People = list_people(Empty {});
    action publish() { invoke post_message(choice); }
    view {
      <input type="text" input="secret" bind:value={secret}>
      <input type="text" input="other" bind:value={other}>
      <select bind:value={choice}>
        <option value="none">None</option>
        <option>{secret}</option>
        <option value="fixed">{other}</option>
        {#each value_or(people.data, People { rows: [] }).rows as p key p.id}<option>{p.name}</option>{/each}
      </select>
      <button type="button" on:click={publish()}>Publish</button>
    }
  }
}"#;
    let report = report(
        Profile::Legacy,
        source,
        &contract(
            vec![
                input("secret", "actor:a/secret"),
                input("other", "actor:a/other"),
                result(
                    "names",
                    "list_people",
                    None,
                    json!(["rows", {"each":true}, "name"]),
                ),
                result(
                    "ids",
                    "list_people",
                    None,
                    json!(["rows", {"each":true}, "id"]),
                ),
                post("posted"),
            ],
            &[
                ("secret_posted", "secret", "posted"),
                ("other_posted", "other", "posted"),
                ("names_posted", "names", "posted"),
                ("ids_posted", "ids", "posted"),
            ],
        ),
    );
    assert_eq!(rule(&report, "secret_posted"), VALUE);
    assert_eq!(rule(&report, "names_posted"), VALUE);
    assert_eq!(rule(&report, "ids_posted"), CONTROL);
    assert_eq!(rule(&report, "other_posted"), PASSED);
}

const LABEL_FOR: &str = r#"app "Label target" {
  layout workspace;
  data board { message: text = ""; }
  capability post_message writes board.message;
  actor a {
    uses post_message;
    ref box_a: element_ref<labelable>;
    ref box_b: element_ref<labelable>;
    state secret: bool = false;
    state a_on: bool = false;
    state b_on: bool = false;
    action publish() { if (a_on) { invoke post_message("a was toggled"); } }
    view {
      <input type="checkbox" input="secret" bind:checked={secret}>
      <input type="checkbox" ref={box_a} bind:checked={a_on}>
      <input type="checkbox" ref={box_b} bind:checked={b_on}>
      <label for={TARGET}>Toggle</label>
      <button type="button" on:click={publish()}>Publish</button>
    }
  }
}"#;

const LABEL_NESTED: &str = r#"app "Label first control" {
  layout shell;
  data board { message: text = ""; }
  capability post_message writes board.message;
  actor a {
    uses post_message;
    state secret: bool = false;
    state a_on: bool = false;
    state b_on: bool = false;
    action publish() { if (a_on) { invoke post_message("a was toggled"); } }
    view {
      <input type="checkbox" input="secret" bind:checked={secret}>
      /*BEFORE*/
      <label>
        /*INSIDE*/
        <input type="checkbox" bind:checked={a_on}>
        Toggle
      </label>
      <button type="button" on:click={publish()}>Publish</button>
    }
  }
}"#;

/// V-F2 and V-F3. A click on a label activates the control its `for`
/// reference names, or with no `for` its first labelable descendant. So a
/// label's `for`, and a condition inside the label, decide which bound state
/// the same click changes. Control cases: a fixed `for`, and the condition
/// moved out of the label.
#[test]
fn what_a_label_activates_decides_its_controls() {
    let rules = contract(
        vec![input("secret", "actor:a/secret"), post("posted")],
        &[("r", "secret", "posted")],
    );
    let dynamic = LABEL_FOR.replace("TARGET", "if secret then box_a else box_b");
    assert_eq!(rule(&report(Profile::Uix1, &dynamic, &rules), "r"), CONTROL);
    let fixed = LABEL_FOR.replace("TARGET", "box_a");
    passes(&report(Profile::Uix1, &fixed, &rules));

    let first = r#"{#if secret}<input type="checkbox" bind:checked={b_on}>{/if}"#;
    let inside = LABEL_NESTED
        .replace("/*BEFORE*/", "")
        .replace("/*INSIDE*/", first);
    assert_eq!(
        rule(&report(Profile::Legacy, &inside, &rules), "r"),
        CONTROL
    );
    let before = LABEL_NESTED
        .replace("/*BEFORE*/", first)
        .replace("/*INSIDE*/", "");
    passes(&report(Profile::Legacy, &before, &rules));
}

const DRAG_TYPED: &str = r#"app "Drag source keyboard" {
  layout workspace;
  data board { message: text = ""; other: text = ""; }
  capability post_message writes board.message;
  capability post_other writes board.other;
  actor a {
    uses post_message, post_other;
    state secret: bool = false;
    state moved_to: text = "";
    interaction transfer { source text; target text; placement container; keyboard linear-horizontal; drop moved; }
    action moved(item: text, destination: text) { set moved_to = destination; }
    action publish() { invoke post_message("activated"); }
    action pressed(key: text) { invoke post_message("key"); }
    action beside(key: text) { invoke post_other("key"); }
    view {
      <input type="checkbox" input="secret" bind:checked={secret}>
      <section on:keydown={pressed(event.key)}>
        <div drag:surface={transfer}>
          <button type="button" on:keydown={beside(event.key)}>Beside</button>
          <section drag:target={transfer} drag:key={"t"} drag:value={"t"} drag:label={"Target"}>
            <button type="button" drag:source={transfer} drag:key={"s"} drag:value={"s"} drag:label={"Source"} drag:disabled={DISABLED} on:click={publish()}>Move</button>
          </section>
        </div>
      </section>
    }
  }
}"#;

const DRAG_LEGACY: &str = r#"app "Legacy drag source keyboard" {
  layout shell;
  data board { message: text = ""; }
  capability post_message writes board.message;
  actor a {
    uses post_message;
    state secret: bool = false;
    action moved(source: text, target: text) { }
    action pressed() { invoke post_message("key"); }
    view {
      <input type="checkbox" input="secret" bind:checked={secret}>
      <section on:keydown={pressed()}>
        <div data-drag-scope="true" on:drop={moved(event.source, event.target)}>
          <div data-drop-target="t">
            <button type="button" data-drag-source="s" DISABLED>Move</button>
          </div>
        </div>
      </section>
    }
  }
}"#;

/// V-F4. The drag engine takes a Space or Enter press on a source, and the
/// click after a pointer drag, in the capture phase whenever a drag can
/// begin, so neither reaches the source or anything around it; during a
/// keyboard drag it takes those keys anywhere in the surface. Whether a drag
/// can begin is decided by the source's and the surface's drag attributes.
/// Control cases: the same attribute as a constant.
#[test]
fn what_enables_a_drag_decides_the_key_presses_around_it() {
    let rules = contract(
        vec![
            input("secret", "actor:a/secret"),
            post("posted"),
            argument("other", "post_other", json!([])),
        ],
        &[
            ("around", "secret", "posted"),
            ("beside", "secret", "other"),
        ],
    );
    let gated = DRAG_TYPED.replace("DISABLED", "secret");
    let found = report(Profile::Uix1, &gated, &rules);
    assert_eq!(rule(&found, "around"), CONTROL);
    // A key press elsewhere in the surface is taken during a keyboard drag.
    assert_eq!(rule(&found, "beside"), CONTROL);
    let fixed = DRAG_TYPED.replace("DISABLED", "false");
    passes(&report(Profile::Uix1, &fixed, &rules));

    let rules = contract(
        vec![input("secret", "actor:a/secret"), post("posted")],
        &[("around", "secret", "posted")],
    );
    let gated = DRAG_LEGACY.replace("DISABLED", "data-drag-disabled={secret}");
    assert_eq!(
        rule(&report(Profile::Legacy, &gated, &rules), "around"),
        CONTROL
    );
    let fixed = DRAG_LEGACY.replace("DISABLED", r#"data-drag-disabled="false""#);
    passes(&report(Profile::Legacy, &fixed, &rules));
}

const FOCUS_ON_MOUNT: &str = r#"app "Mount focus" {
  layout workspace;
  record Empty {}
  record Flag { on: bool; }
  data board { message: text = ""; }
  capability read_flag query(Empty) -> Flag;
  capability post_message writes board.message;
  actor a {
    uses read_flag, post_message;
    state note: text = "";
    resource flag: Flag = read_flag(Empty {});
    action left(within: bool) { if (!within) { invoke post_message("left"); } }
    view {
      <section on:focuswithin={left(event.within)}>
        <input type="text" bind:value={note}>
      </section>
      {#if value_or(flag.data, Flag { on: false }).on}<button type="button" FOCUS>Notice</button>{/if}
    }
  }
}"#;

/// V-F5. An element that takes focus when it is mounted moves focus during
/// the commit that mounts it, and the runtime then tells a `focuswithin`
/// element that held focus that focus left it. So what mounts that element
/// decides the `focuswithin` handler of an element elsewhere. Control case:
/// the same element without `focus-on-mount`.
#[test]
fn what_mounts_a_focused_element_decides_where_focus_was_left() {
    let rules = contract(
        vec![
            result("on", "read_flag", None, json!(["on"])),
            post("posted"),
        ],
        &[("r", "on", "posted")],
    );
    let moving = FOCUS_ON_MOUNT.replace("FOCUS", r#"focus-on-mount="true""#);
    assert_eq!(rule(&report(Profile::Uix1, &moving, &rules), "r"), CONTROL);
    let still = FOCUS_ON_MOUNT.replace("FOCUS", "");
    passes(&report(Profile::Uix1, &still, &rules));
}

const SHORTCUT: &str = r#"app "Shortcut prevents link" {
  layout workspace;
  record Enabled { enabled: bool; }
  record Empty {}
  record Opened {}
  data board { message: text = ""; }
  capability hot view(Enabled) -> Empty;
  capability open_help mutation(text) -> Opened;
  capability post_message writes board.message;
  actor a {
    uses hot, open_help, post_message;
    state secret: bool = false;
    action noop(e: Empty) { }
    action publish() { invoke post_message("pressed"); }
    view {
      <input type="checkbox" input="secret" bind:checked={secret}>
      /*SHORTCUT*/
      <a external:open_help={"https://example.test/help"}>Help</a>
      <button type="button" on:click={publish()}>Publish</button>
    }
  }
}"#;

/// V-F6. An enabled shortcut view prevents a key press that matches it,
/// also when the press is on a focused link or button, so the activation
/// the press would have made does not follow. Control case: no shortcut
/// view on the page.
#[test]
fn an_enabled_shortcut_decides_what_a_key_press_activates() {
    let rules = contract(
        vec![
            input("secret", "actor:a/secret"),
            effect("open", "external_open"),
            post("posted"),
        ],
        &[("link", "secret", "open"), ("button", "secret", "posted")],
    );
    let shortcut = SHORTCUT.replace(
        "/*SHORTCUT*/",
        r#"<host capability="hot" value={Enabled { enabled: secret }} on:event={noop(event)}></host>"#,
    );
    let found = report(Profile::Uix1, &shortcut, &rules);
    assert_eq!(rule(&found, "link"), CONTROL);
    assert_eq!(rule(&found, "button"), CONTROL);
    let none = SHORTCUT.replace("/*SHORTCUT*/", "");
    passes(&report(Profile::Uix1, &none, &rules));
}

/// V-F7. The observations of an actor wait in one queue with a ceiling, and
/// an actor that reaches it stops every observer. So what one observer is
/// given decides whether another observer of the same actor is delivered.
/// Control case: the observers in two actors.
#[test]
fn the_observers_of_an_actor_share_one_queue() {
    let rules = contract(
        vec![input("secret", "actor:a/secret"), post("posted")],
        &[("r", "secret", "posted")],
    );
    let one = r#"app "Observers" {
  layout workspace;
  data board { message: text = ""; }
  capability post_message writes board.message;
  actor a {
    uses post_message;
    state secret: text = "";
    action seen_a(v: text) { }
    action seen_b(v: text) { invoke post_message("seen"); }
    view {
      <input type="text" input="secret" bind:value={secret}>
      <p on:observe={seen_a(secret)}>A</p>
      <p on:observe={seen_b("k")}>B</p>
    }
  }
}"#;
    assert_eq!(rule(&report(Profile::Uix1, one, &rules), "r"), CONTROL);
    let two = r#"app "Observers" {
  layout workspace;
  data board { message: text = ""; }
  capability post_message writes board.message;
  actor a {
    state secret: text = "";
    action seen_a(v: text) { }
    view {
      <input type="text" input="secret" bind:value={secret}>
      <p on:observe={seen_a(secret)}>A</p>
    }
  }
  actor b {
    uses post_message;
    action seen_b(v: text) { invoke post_message("seen"); }
    view { <p on:observe={seen_b("k")}>B</p> }
  }
}"#;
    passes(&report(Profile::Uix1, two, &rules));
}

const POPUP: &str = r#"app "Policy stops popup dismissal" {
  layout workspace;
  data board { message: text = ""; }
  capability post_message writes board.message;
  actor a {
    uses post_message;
    state secret: bool = false;
    state open: bool = true;
    action closed(reason: text) { invoke post_message("dismissed"); }
    action noop() { }
    view {
      <input type="checkbox" input="secret" bind:checked={secret}>
      <div id="anchor1"><button type="button" on:click={noop()}>Anchor</button></div>
      <aside popover={open} anchor="anchor1" on:cancel={closed(event.reason)}><p>Popup</p></aside>
      <div event:pointerdown={prevent:false,stop:STOP} on:pointerdown={noop()}>Elsewhere</div>
    }
  }
}"#;

/// V-N1. An open popup closes when the page is pressed outside it, through a
/// listener on the document. An event policy that stops a pointer press
/// anywhere keeps that press from it. Control case: a policy that stops
/// nothing selected.
#[test]
fn an_event_policy_decides_whether_a_popup_is_dismissed() {
    let rules = contract(
        vec![input("secret", "actor:a/secret"), post("posted")],
        &[("r", "secret", "posted")],
    );
    let stopping = POPUP.replace("STOP", "secret");
    assert_eq!(
        rule(&report(Profile::Uix1, &stopping, &rules), "r"),
        CONTROL
    );
    let constant = POPUP.replace("STOP", "false");
    passes(&report(Profile::Uix1, &constant, &rules));
}

const WATCH: &str = r#"app "Watch fallback" {
  layout workspace;
  record Empty {}
  record Id { id: text; }
  union Route { Home; Item(Id); }
  record Location { route: option<Route>; }
  capability WATCH stream(Empty) -> Location;
  capability route_go mutation(Route) -> Location;
  actor main {
    uses WATCH, route_go;
    state secret: bool = false;
    resource spot: Location = WATCH(Empty {}) when secret;
    action home() { await route_go(Route::Home()); }
    view {
      <input type="checkbox" input="secret" bind:checked={secret}>
      <button on:click={home()}>Home</button>
    }
  }
}"#;

/// S1 and X-1. A history watch whose binding names a `fallback` replaces the
/// page location when it reads one that does not parse, so whether the
/// watch is requested decides whether the page publishes a location.
/// Control case: the same watch without a fallback.
#[test]
fn a_history_watch_with_a_fallback_publishes_a_route() {
    let rules = contract(
        vec![
            input("secret", "actor:main/secret"),
            effect("url", "route_publish"),
        ],
        &[("r", "secret", "url")],
    );
    let falling = WATCH.replace("WATCH", "route_fall");
    assert_eq!(rule(&report(Profile::Uix1, &falling, &rules), "r"), CONTROL);
    let plain = WATCH.replace("WATCH", "route_watch");
    passes(&report(Profile::Uix1, &plain, &rules));
}

/// SRC-1. The runtime numbers each `document_editor` view of the page as it
/// is mounted, with one counter for the page, and an editor's events carry
/// that number. So what mounts an editor in one actor decides what an editor
/// in another actor reports. Control case: the other editor shown always.
#[test]
fn what_mounts_an_editor_decides_what_every_editor_reports() {
    let mut source = include_str!("../examples/uix-document-editor.wodget").to_owned();
    let mut swap = |from: &str, to: &str| {
        assert_eq!(source.matches(from).count(), 1, "{from}");
        source = source.replace(from, to);
    };
    swap(
        "    action changed(output: EditorOutput) lifetime actor {\n",
        "    action changed(output: EditorOutput) lifetime actor {\n      let sent = await open_link(text(output.attachment_generation));\n",
    );
    let end = source.rfind('}').unwrap();
    source.replace_range(
        end..,
        r#"  actor other {
    uses editor;
    ref other_edit: element_ref<editor>;
    state flag: bool = false;
    state docs: list<document_value> = [];
    action other_changed(output: EditorOutput) lifetime actor { }
    view {
      <input type="checkbox" input="flag" bind:checked={flag}>
      /*OPEN*/
        {#each docs as doc key "other"}
          <host
            capability="editor"
            ref={other_edit}
            class="editor-surface"
            aria-label="Other notebook"
            value={EditorInput { session_id: Id::literal("other-draft"), revision: U64::literal("0"), ack_sequence: null, ack_incarnation: null, document: doc, editable: true, reset_epoch: U64::literal("0"), images: [], references: [], style: DocumentStyle { root: "doc-root", paragraph: "doc-paragraph", heading: "doc-heading", list: "doc-list", table: "doc-table", cell: "doc-cell", code: "doc-code", image: "doc-image", reference: "doc-reference", selection: "" } }}
            on:event={other_changed(event)}
          ></host>
        {/each}
      /*CLOSE*/
    }
  }
}
"#,
    );
    let mut policy: Value =
        serde_json::from_str(include_str!("../examples/uix-document-editor-policy.json")).unwrap();
    policy["actors"]["other"] = json!({"reads":[],"uses":["editor"]});
    let policy: Policy = serde_json::from_value(policy).unwrap();
    let rules = contract(
        vec![
            input("flag", "actor:other/flag"),
            argument("opened", "open_link", json!([])),
        ],
        &[("r", "flag", "opened")],
    );
    let gated = source
        .replace("/*OPEN*/", "{#if flag}")
        .replace("/*CLOSE*/", "{/if}");
    assert_eq!(
        rule(&checked(&policy, Profile::Uix1, &gated, &rules), "r"),
        CONTROL
    );
    let always = source.replace("/*OPEN*/", "").replace("/*CLOSE*/", "");
    passes(&checked(&policy, Profile::Uix1, &always, &rules));
}

const FEED: &str = r#"app "Stream budget" {
  layout workspace;
  record Empty {}
  record Ticket { id: text; notes: text; }
  record Note { text: text; }
  capability NAME KIND(Empty) -> Ticket;
  capability save mutation(Note) -> text;
  actor Desk {
    uses NAME, save;
    resource feed: Ticket = NAME(Empty {});
    action report() { let r = await save(Note { text: "failed" }); }
    view {
      {#if feed.status == "error"}
        <button on:click={report()}>Report</button>
      {/if}
    }
  }
}"#;

/// SRC-2. A stream fails once the bytes or the number of the items it
/// delivered pass its budget, so every part of every item decides the
/// stream's status. Control case: a query, whose status a field of its
/// result does not decide.
#[test]
fn what_a_stream_delivers_decides_its_status() {
    let stream = FEED
        .replace("KIND", "stream")
        .replace("NAME", "ticket_feed");
    let rules = contract(
        vec![
            result("notes", "ticket_feed", Some("item"), json!(["notes"])),
            argument("saved", "save", json!([])),
        ],
        &[("r", "notes", "saved")],
    );
    assert_eq!(rule(&report(Profile::Uix1, &stream, &rules), "r"), CONTROL);
    let query = FEED.replace("KIND", "query").replace("NAME", "ticket_get");
    let rules = contract(
        vec![
            result("notes", "ticket_get", None, json!(["notes"])),
            argument("saved", "save", json!([])),
        ],
        &[("r", "notes", "saved")],
    );
    passes(&report(Profile::Uix1, &query, &rules));
}

const DOCUMENTS: &str = r#"app "Document budget" {
  layout workspace;
  record LoadInput { large: bool; }
  record Loaded { document: KIND; }
  capability load_a query(LoadInput) -> Loaded;
  capability load_b query(LoadInput) -> Loaded;
  capability audit mutation(text) -> text;
  actor viewer {
    uses load_a, load_b, audit;
    state kept: list<KIND> = [];
    state shown: option<KIND> = null;
    action collect() { await settled r = load_a(LoadInput { large: true }); match (r) { Returned(v) => { set kept = append(kept, v.document); } Failed(e) => {} Unknown(e) => {} Cancelled => {} } }
    action fetch() {
      await settled r = load_b(LoadInput { large: false });
      match (r) {
        Returned(v) => { set shown = v.document; }
        Failed(e) => { let s = await audit("failed"); }
        Unknown(e) => {}
        Cancelled => {}
      }
    }
    view { <button on:click={collect()}>Collect</button><button on:click={fetch()}>Fetch</button> }
  }
}"#;

/// SRC-3 and A-F5. The page keeps one store of documents and counts what
/// each actor and the page retain; an arriving document that would pass a
/// ceiling fails its call. So the documents one capability returned, and an
/// actor kept, decide how a call to another capability ends. Control case:
/// the same program with text in place of the document.
#[test]
fn the_documents_a_page_holds_decide_how_document_calls_end() {
    let rules = contract(
        vec![
            result("a", "load_a", None, json!([])),
            argument("audited", "audit", json!([])),
        ],
        &[("r", "a", "audited")],
    );
    let documents = DOCUMENTS.replace("KIND", "document");
    assert_eq!(
        rule(&report(Profile::Uix1, &documents, &rules), "r"),
        CONTROL
    );
    let texts = DOCUMENTS.replace("KIND", "text");
    passes(&report(Profile::Uix1, &texts, &rules));
}

const EMIT_COUNT: &str = r#"app "Emit count" {
 layout shell;
 record Empty {}
 record Item { name: text; flag: bool; }
 record Items { items: list<Item>; }
 data board { message: text = "Synthetic"; }
 capability load query(Empty) -> Items;
 capability post_message writes board.message;
 component Scan {
  prop items: list<Item>;
  event flagged: text;
  event done: text;
  action go() {
   emit done("started");
   for item in items limit 100 { if (item.flag) { emit flagged(item.name); } }
  }
  view { <button type="button" on:click={go()}>Scan</button> }
 }
 actor main {
  reads board;
  uses load, post_message;
  state seen: text = "";
  resource list: Items = load(Empty {});
  action note(v: text) { set seen = v; }
  action finish(v: text) { invoke post_message("fixed"); }
  view {
   <Scan items={value_or(list.data, Items { items: [] }).items} on:flagged={note(event)} on:done={finish(event)}></Scan>
   <p>{seen}</p>
  }
 }
}"#;

const EMIT_PENDING: &str = r#"app "Emit pending" {
 layout shell;
 data board { message: text = "Synthetic"; }
 capability post_message writes board.message;
 component Pair {
  prop gate: bool;
  event noted: text;
  event done: text;
  action go_a() { emit done("a"); }
  action go_b() { EMIT }
  view { <button type="button" on:click={go_a()}>A</button><button type="button" on:click={go_b()}>B</button> }
 }
 actor main {
  reads board;
  uses post_message;
  state secret: bool = false;
  state seen: text = "";
  action note(v: text) { set seen = v; }
  action finish(v: text) { invoke post_message("fixed"); }
  view {
   <input type="checkbox" input="secret" bind:checked={secret}>
   <Pair gate={secret} on:noted={note(event)} on:done={finish(event)}></Pair>
  }
 }
}"#;

/// A-F1. An `emit` fails the run when the run has emitted 64 outputs or the
/// actor holds 256 undelivered ones, and a failed run drops every output it
/// emitted. So the condition of an `emit` decides whether the run's other
/// outputs are delivered, and an `emit` of one action decides the outputs
/// of another action of the same actor. Control cases: what an output
/// carries, which decides no `emit`; and an `emit` no condition decides.
#[test]
fn an_emit_can_stop_its_run_and_decides_the_outputs_of_the_actor() {
    let rules = contract(
        vec![
            result(
                "flag",
                "load",
                None,
                json!(["items", {"each":true}, "flag"]),
            ),
            result(
                "name",
                "load",
                None,
                json!(["items", {"each":true}, "name"]),
            ),
            post("posted"),
        ],
        &[("flag", "flag", "posted"), ("name", "name", "posted")],
    );
    let found = report(Profile::Uix1, EMIT_COUNT, &rules);
    assert_eq!(rule(&found, "flag"), CONTROL);
    assert_eq!(rule(&found, "name"), PASSED);

    let rules = contract(
        vec![input("secret", "actor:main/secret"), post("posted")],
        &[("r", "secret", "posted")],
    );
    let gated = EMIT_PENDING.replace("EMIT", r#"if (gate) { emit noted("b"); }"#);
    assert_eq!(rule(&report(Profile::Uix1, &gated, &rules), "r"), CONTROL);
    let plain = EMIT_PENDING.replace("EMIT", r#"emit noted("b");"#);
    passes(&report(Profile::Uix1, &plain, &rules));
}

/// A-F3. A resource is requested again whenever its argument changes, so one
/// field of the argument decides how many times every field is sent. This
/// is the precision limit 38 states. Control case: a field of the same
/// result that the argument is not built from.
#[test]
fn a_changed_argument_field_decides_the_whole_request() {
    let source = r#"app "Re-request on a changed field" {
 layout shell;
 record Empty {}
 record Msg { text: text; other: text; }
 record Query { q: text; page: number; }
 record Hits { count: number; }
 capability load query(Empty) -> Msg;
 capability search query(Query) -> Hits;
 actor main {
  uses load, search;
  state term: text = "";
  resource cfg: Msg = load(Empty {});
  resource hits: Hits = search(Query { q: term, page: 1 });
  action adopt() { set term = value_or(cfg.data, Msg { text: "", other: "" }).text; }
  view {
   <button type="button" on:click={adopt()}>Adopt</button>
   <p>{value_or(cfg.data, Msg { text: "", other: "" }).other}</p>
   <p>{value_or(hits.data, Hits { count: 0 }).count}</p>
  }
 }
}"#;
    let found = report(
        Profile::Legacy,
        source,
        &contract(
            vec![
                result("text", "load", None, json!(["text"])),
                result("other", "load", None, json!(["other"])),
                argument("q", "search", json!(["q"])),
                argument("page", "search", json!(["page"])),
            ],
            &[
                ("text_q", "text", "q"),
                ("text_page", "text", "page"),
                ("other_page", "other", "page"),
            ],
        ),
    );
    assert_eq!(rule(&found, "text_q"), VALUE);
    assert_eq!(rule(&found, "text_page"), CONTROL);
    assert_eq!(rule(&found, "other_page"), PASSED);
}

/// A-F2. `find` over a list of options returns an absent value both when no
/// element is found and when the element found is absent, so an element
/// decides whether the result is present. Control case: a list of texts.
#[test]
fn an_absent_element_decides_whether_find_finds_it() {
    let source = r#"app "Nested option" {
 layout shell;
 record Empty {}
 record Tags { tags: list<ELEMENT>; }
 data board { message: text = "Synthetic"; }
 capability load query(Empty) -> Tags;
 capability post_message writes board.message;
 actor main {
  reads board;
  uses load, post_message;
  resource list: Tags = load(Empty {});
  action go() { if (has_value(find(value_or(list.data, Tags { tags: [] }).tags, t => true))) { invoke post_message("fixed"); } }
  view { <button type="button" on:click={go()}>Go</button> }
 }
}"#;
    let rules = contract(
        vec![
            result("element", "load", None, json!(["tags", {"each":true}])),
            post("posted"),
        ],
        &[("r", "element", "posted")],
    );
    let options = source.replace("ELEMENT", "option<text>");
    assert_eq!(
        rule(&report(Profile::Legacy, &options, &rules), "r"),
        CONTROL
    );
    let texts = source.replace("ELEMENT", "text");
    passes(&report(Profile::Legacy, &texts, &rules));
}

/// SRC-6. Input sites on control kinds no other test names, a named
/// `relative_clock` view, a `session_info` result and a resource's
/// `settled` member. Each was followed before these reviews; these tests pin
/// it. Control cases: a site and a result field that reach none of the
/// sinks.
#[test]
fn every_kind_of_input_site_is_followed() {
    let source = r#"app "Controls" {
  layout workspace;
  record Note { text: text; }
  record Tick { interval_ms: number; }
  record Now { now: number; }
  record Empty {}
  record Customer { name: text; notes: text; }
  capability save mutation(Note) -> text;
  capability save_n mutation(number) -> text;
  capability save_b mutation(bool) -> text;
  capability save_l mutation(list<text>) -> text;
  capability clock view(Tick) -> Now;
  capability read_customer query(Empty) -> Customer;
  actor Desk {
    uses save, save_n, save_b, save_l, clock, read_customer;
    state agree: bool = false;
    state amount: number = 0;
    state level: number = 0;
    state secret: text = "";
    state picks: list<text> = [];
    state opened: bool = false;
    state unused: text = "";
    resource customer: Customer = read_customer(Empty {});
    derive picked: text = match (customer.settled) { Ready(c) => c.name; Pending => ""; Failed(e) => ""; Cancelled => ""; };
    action send_b() { let r = await save_b(agree); }
    action send_n() { let r = await save_n(amount); }
    action send_r() { let r = await save_n(level); }
    action send_p() { let r = await save(Note { text: secret }); }
    action send_l() { let r = await save_l(picks); }
    action send_c() { let r = await save(Note { text: picked }); }
    action toggled(e: ToggleEvent) { let r = await save_b(e.open); }
    action stamp(e: Now) { let r = await save_n(e.now); }
    view {
      <input type="checkbox" input="agree" bind:checked={agree}>
      <input type="number" input="amount" bind:value={amount}>
      <input type="range" input="level" min="0" max="10" step="1" bind:value={level}>
      <input type="password" input="secret" bind:value={secret}>
      <select multiple="true" input="picks" bind:value={picks}><option value="a">A</option><option value="b">B</option></select>
      <details input="panel" open={opened} on:toggle={toggled(event)}><summary>More</summary></details>
      <host capability="clock" input="tick" value={Tick { interval_ms: 1000 }} on:event={stamp(event)}></host>
      <input type="text" input="unused" bind:value={unused}>
      <p>{value_or(customer.data, Customer { name: "", notes: "" }).notes}</p>
      <button on:click={send_b()}>B</button>
      <button on:click={send_n()}>N</button>
      <button on:click={send_r()}>R</button>
      <button on:click={send_p()}>P</button>
      <button on:click={send_l()}>L</button>
      <button on:click={send_c()}>C</button>
    }
  }
}"#;
    let sites = [
        ("agree", "save_b"),
        ("amount", "save_n"),
        ("level", "save_n"),
        ("secret", "save"),
        ("picks", "save_l"),
        ("panel", "save_b"),
        ("tick", "save_n"),
    ];
    let mut nodes = vec![
        result("name", "read_customer", None, json!(["name"])),
        input("unused", "actor:Desk/unused"),
    ];
    for sink in ["save", "save_n", "save_b", "save_l"] {
        nodes.push(argument(&format!("k_{sink}"), sink, json!([])));
    }
    let mut edges: Vec<(String, String, String)> = Vec::new();
    for (site, sink) in sites {
        nodes.push(input(site, &format!("actor:Desk/{site}")));
        edges.push((format!("r_{site}"), site.to_owned(), format!("k_{sink}")));
    }
    edges.push(("r_settled".into(), "name".into(), "k_save".into()));
    for sink in ["save", "save_n", "save_b", "save_l"] {
        edges.push((
            format!("unused_{sink}"),
            "unused".into(),
            format!("k_{sink}"),
        ));
    }
    let edges: Vec<(&str, &str, &str)> = edges
        .iter()
        .map(|(id, from, to)| (id.as_str(), from.as_str(), to.as_str()))
        .collect();
    let found = report(Profile::Uix1, source, &contract(nodes, &edges));
    for (site, _) in sites {
        assert_eq!(rule(&found, &format!("r_{site}")), VALUE, "{site}");
    }
    assert_eq!(rule(&found, "r_settled"), VALUE);
    for sink in ["save", "save_n", "save_b", "save_l"] {
        assert_eq!(rule(&found, &format!("unused_{sink}")), PASSED, "{sink}");
    }

    let session = r#"app "Session" {
  layout shell;
  record Empty {}
  record Session { available: bool; principal: text; name: text; }
  data board { message: text = ""; }
  capability session_info query(Empty) -> Session;
  capability post_message writes board.message;
  actor a {
    uses session_info, post_message;
    resource identity: Session = session_info(Empty {});
    action greet() { invoke post_message(value_or(identity.data, Session { available: false, principal: "", name: "" }).name); }
    view {
      <p>{value_or(identity.data, Session { available: false, principal: "", name: "" }).principal}</p>
      <button type="button" on:click={greet()}>Greet</button>
    }
  }
}"#;
    let found = report(
        Profile::Legacy,
        session,
        &contract(
            vec![
                result("name", "session_info", None, json!(["name"])),
                result("principal", "session_info", None, json!(["principal"])),
                post("posted"),
            ],
            &[
                ("name", "name", "posted"),
                ("principal", "principal", "posted"),
            ],
        ),
    );
    assert_eq!(rule(&found, "name"), VALUE);
    assert_eq!(rule(&found, "principal"), PASSED);
}

/// A-F7. Expression and statement forms the section 4 table follows and no
/// earlier test named: `sort_by`, `distinct_by`, `take_while`, `any`,
/// `length` of a `filter`, an option `match` expression and statement, a
/// `for` over a `filter`, an `if` expression, `find`, `cancel action` and an
/// `invalidate` predicate. Each rule from the site is `violated`; the same
/// rules from a second site, which the program shows and uses nowhere else,
/// pass.
#[test]
fn each_expression_form_carries_what_it_reads() {
    let source = r#"app "Construct probes" {
 layout shell;
 record Empty {}
 record Msg { text: text; }
 data board { s1: text = "x"; s2: text = "x"; s3: text = "x"; s4: text = "x"; s5: text = "x"; s6: text = "x"; s7: text = "x"; s8: text = "x"; s9: text = "x"; s10: text = "x"; s11: text = "x"; }
 capability w1 writes board.s1; capability w2 writes board.s2; capability w3 writes board.s3; capability w4 writes board.s4; capability w5 writes board.s5; capability w6 writes board.s6; capability w7 writes board.s7; capability w8 writes board.s8; capability w9 writes board.s9; capability w10 writes board.s10; capability w11 writes board.s11;
 capability load query(Empty) -> Msg;
 capability echo mutation(Msg) -> text;
 querydef Named(input:Empty)->Msg {requires fetch:query(Empty)->Msg; request fetch(input);}
 actor main {
  reads board;
  uses load, echo, w1, w2, w3, w4, w5, w6, w7, w8, w9, w10, w11;
  state note: text = "";
  state other: text = "";
  derive sorted: list<text> = sort_by(["a","b"], t => if (t == note) then 0 else 1);
  derive dist: list<text> = distinct_by(["a","b"], t => if (t == note) then "k" else t);
  derive taken: list<text> = take_while(["a","b"], t => t != note);
  derive m: text = match(find(["a"], t => t == note)) { Some(v) => "y"; None => "n"; };
  resource named: Msg = use Named(Empty {}){bind fetch=load;};
  action p1() { invoke w1(value_or(find(sorted, t => true), "")); }
  action p2() { invoke w2(value_or(find(dist, t => true), "")); }
  action p3() { invoke w3(value_or(find(taken, t => true), "")); }
  action p4() { if (any(["a"], t => t == note)) { invoke w4("k"); } }
  action p5() { if (length(filter(["a","b"], t => t == note)) > 0) { invoke w5("k"); } }
  action p6() { invoke w6(m); }
  action p7() { match (find(["a"], t => t == note)) { Some(v) => { invoke w7("k"); } None => { } } }
  action slow() { let r = await echo(Msg {text: "a"}); invoke w8("k"); }
  action stop() { if (note == "x") { cancel action slow; } }
  action again() { invalidate Named where (input,result)=>note=="x"; }
  action p9() { for t in filter(["a","b"], t => t == note) limit 5 { } invoke w9("k"); }
  action p10() { invoke w10(if (note == "x") then "a" else "b"); }
  action p11() { invoke w11(value_or(find(["a","b"], t => t == note), "z")); }
  view {
   <input type="text" input="note" bind:value={note}>
   <input type="text" input="other" bind:value={other}>
   <p>{other}</p>
   <button type="button" on:click={p1()}>1</button><button type="button" on:click={p2()}>2</button>
   <button type="button" on:click={p3()}>3</button><button type="button" on:click={p4()}>4</button>
   <button type="button" on:click={p5()}>5</button><button type="button" on:click={p6()}>6</button>
   <button type="button" on:click={p7()}>7</button><button type="button" on:click={slow()}>8</button>
   <button type="button" on:click={stop()}>s</button><button type="button" on:click={again()}>a</button>
   <button type="button" on:click={p9()}>9</button><button type="button" on:click={p10()}>10</button>
   <button type="button" on:click={p11()}>11</button>
   <p>{value_or(named.data, Msg {text: ""}).text}</p>
  }
 }
}"#;
    let sinks = [
        "w1", "w2", "w3", "w4", "w5", "w6", "w7", "w8", "w9", "w10", "w11", "load",
    ];
    let mut nodes = vec![
        input("note", "actor:main/note"),
        input("other", "actor:main/other"),
    ];
    nodes.extend(sinks.iter().map(|sink| argument(sink, sink, json!([]))));
    let mut edges: Vec<(String, String, String)> = Vec::new();
    for site in ["note", "other"] {
        for sink in sinks {
            edges.push((format!("{site}_{sink}"), site.to_owned(), sink.to_owned()));
        }
    }
    let edges: Vec<(&str, &str, &str)> = edges
        .iter()
        .map(|(id, from, to)| (id.as_str(), from.as_str(), to.as_str()))
        .collect();
    let found = report(Profile::Legacy, source, &contract(nodes, &edges));
    // Every value these forms produce is a literal, so the site decides each
    // sink and is carried by none.
    for sink in sinks {
        assert_eq!(rule(&found, &format!("note_{sink}")), CONTROL, "{sink}");
        assert_eq!(rule(&found, &format!("other_{sink}")), PASSED, "{sink}");
    }
}

// Round 2 of the coverage reviews of 2026-11-14. Each test is one program
// shape a second set of reviewers found, with the rule that is now
// `violated` and a control case that is `checked`.

const SYNC_READY: &str = r#"app "Synchronous ready" {
 layout shell;
 record Query { q: text; }
 record Hits { flag: bool; count: number; }
 data board { message: text = "Synthetic"; }
 capability search query(Query) -> Hits;
 capability other_search query(Query) -> Hits;
 capability post_message writes board.message;
 querydef Q(input: Query) -> Hits { requires read: query(Query) -> Hits; request read(input); }
 actor main {
  reads board;
  uses search, other_search, post_message;
  state term: text = "a";
  state seen: text = "";
  resource hits: Hits = use Q(Query { q: term }){bind read=search;cache{entries:4;max_bytes:131072;stale_ms:300000;}} ready noted;
  resource other: Hits = use Q(Query { q: "fixed" }){bind read=other_search;};
  action noted(h: Hits) { if (h.flag) { set seen = "hit"; } }
  action go() { set seen = ""; set term = "b"; COMMAND invoke post_message("fixed"); }
  action back() { set term = "a"; }
  view {
   <p>{seen}</p>
   <p>{value_or(hits.data, Hits { flag: false, count: 0 }).count}</p>
   <p>{value_or(other.data, Hits { flag: false, count: 0 }).count}</p>
   <button type="button" on:click={go()}>Go</button>
   <button type="button" on:click={back()}>Back</button>
  }
 }
}"#;

/// N3. A resource command flushes the actor's resources at once; a cached
/// result delivered then runs a `ready` handler inside the commanding run,
/// and that handler's write to a field the run captured stops it. Control
/// case: the same action without the command.
#[test]
fn a_resource_command_can_run_a_ready_handler_that_stops_the_run() {
    let rules = contract(
        vec![
            result("flag", "search", None, json!(["flag"])),
            post("posted"),
        ],
        &[("r", "flag", "posted")],
    );
    let refreshing = SYNC_READY.replace("COMMAND", "refresh other;");
    assert_eq!(
        rule(&report(Profile::Legacy, &refreshing, &rules), "r"),
        CONTROL
    );
    let plain = SYNC_READY.replace("COMMAND", "");
    passes(&report(Profile::Legacy, &plain, &rules));
}

/// N2. An actor's reference budget counts every reference value it creates
/// and is released only with the actor, so the row keys the view has shown
/// decide whether a keyed reference read in an action ends the run. Control
/// cases: the rows' labels, which are no key, and the action without the
/// read.
#[test]
fn a_keyed_reference_read_can_spend_the_reference_budget() {
    let source = r#"app "Reference budget" {
 layout shell;
 record Empty {}
 record Row { id: text; label: text; }
 record Rows { items: list<Row>; }
 data board { message: text = "Synthetic"; }
 capability load query(Empty) -> Rows;
 capability post_message writes board.message;
 actor main {
  reads board;
  uses load, post_message;
  refs rows: element_ref<element> keyed text;
  state picked: option<element_ref<element>> = null;
  resource list: Rows = load(Empty {});
  action go() { set picked = PICK; invoke post_message("fixed"); }
  view {
   {#each value_or(list.data, Rows { items: [] }).items as row key row.id}<div ref={rows[row.id]}>{row.label}</div>{/each}
   <button type="button" on:click={go()}>Go</button>
  }
 }
}"#;
    let rules = contract(
        vec![
            result("ids", "load", None, json!(["items", {"each":true}, "id"])),
            result(
                "labels",
                "load",
                None,
                json!(["items", {"each":true}, "label"]),
            ),
            post("posted"),
        ],
        &[("ids", "ids", "posted"), ("labels", "labels", "posted")],
    );
    let reading = source.replace("PICK", r#"rows["fresh"]"#);
    let found = report(Profile::Uix1, &reading, &rules);
    assert_eq!(rule(&found, "ids"), CONTROL);
    assert_eq!(rule(&found, "labels"), PASSED);
    let plain = source.replace("PICK", "null");
    passes(&report(Profile::Uix1, &plain, &rules));
}

const LABEL_UNMOUNTED: &str = r#"app "Label target unmounted" {
  layout workspace;
  data board { message: text = ""; }
  capability post_message writes board.message;
  actor a {
    uses post_message;
    ref box_a: element_ref<labelable>;
    state secret: bool = false;
    state b_on: bool = false;
    state c_on: bool = false;
    action publish() { if (c_on) { invoke post_message("c was toggled"); } }
    view {
      <input type="checkbox" input="secret" bind:checked={secret}>
      OPEN<input type="checkbox" ref={box_a} bind:checked={b_on}>CLOSE
      <label for={box_a}>Toggle <input type="checkbox" bind:checked={c_on}></label>
      <button type="button" on:click={publish()}>Publish</button>
    }
  }
}"#;

/// V2-F1. A label whose `for` names an element that is not mounted loses its
/// `for` and activates its first labelable descendant, so what mounts the
/// named element decides which control a click on the label toggles.
/// Control case: the named element always mounted.
#[test]
fn a_label_for_an_unmounted_element_activates_its_own_control() {
    let rules = contract(
        vec![input("secret", "actor:a/secret"), post("posted")],
        &[("r", "secret", "posted")],
    );
    let gated = LABEL_UNMOUNTED
        .replace("OPEN", "{#if secret}")
        .replace("CLOSE", "{/if}");
    assert_eq!(rule(&report(Profile::Uix1, &gated, &rules), "r"), CONTROL);
    let mounted = LABEL_UNMOUNTED.replace("OPEN", "").replace("CLOSE", "");
    passes(&report(Profile::Uix1, &mounted, &rules));
}

const FOCUS_TYPES: &str = r#"type FocusStatus = enum { values: ["focused", "not_mounted", "not_focusable", "blocked_by_modal"]; };
  type ErrorCode = enum { values: ["denied", "unsupported", "invalid_input", "stale_owner", "stale_handle", "limit_exceeded", "busy", "io_failure", "activation_required", "unknown_completion"]; };
  type Retry = enum { values: ["never", "explicit", "reconcile"]; };
  type Message = text { max_utf8_bytes: 512; };
  record Problem { code: ErrorCode; retry: Retry; message: Message; }
  record FocusInput { target: element_ref<focusable>; prevent_scroll: bool; }
  union FocusReply { Ok(FocusStatus); Error(Problem); }
  capability focus_input mutation(FocusInput) -> FocusReply;"#;

/// V2-F2. The runtime evaluates a component instance's `ref:` alias on
/// every render, and it decides which element a reference of the actor
/// names, so what a `focus` call on that reference replies. Control case: a
/// fixed alias.
#[test]
fn an_alias_on_a_component_instance_decides_what_a_reference_names() {
    let source = format!(
        r#"app "Alias focus" {{
  layout workspace;
  {FOCUS_TYPES}
  data board {{ message: text = ""; }}
  capability post_message writes board.message;
  component Field {{
    ref entry: element_ref<text_input>;
    export ref entry;
    state value: text = "";
    action edit(next: text) {{ set value = next; }}
    view {{ <input type="text" ref={{entry}} value={{value}} on:input={{edit(event.value)}}> }}
  }}
  actor main {{
    uses focus_input, post_message;
    ref field_a: element_ref<text_input>;
    ref field_b: element_ref<text_input>;
    state secret: bool = false;
    action go() {{
      let r = await focus_input(FocusInput {{ target: field_a, prevent_scroll: true }});
      match (r) {{ Ok(s) => {{ if (text(s) == "focused") {{ invoke post_message("focused"); }} }} Error(e) => {{ }} }}
    }}
    view {{
      <input type="checkbox" input="secret" bind:checked={{secret}}>
      <Field ref:entry={{ALIAS}}></Field>
      <button type="button" on:click={{go()}}>Go</button>
    }}
  }}
}}"#
    );
    let rules = contract(
        vec![input("secret", "actor:main/secret"), post("posted")],
        &[("r", "secret", "posted")],
    );
    let chosen = source.replace("ALIAS", "if secret then field_a else field_b");
    assert_eq!(rule(&report(Profile::Uix1, &chosen, &rules), "r"), CONTROL);
    let fixed = source.replace("ALIAS", "field_a");
    passes(&report(Profile::Uix1, &fixed, &rules));
}

const SEEN_TYPES: &str = r#"record Watch { enabled: bool; threshold: number; }
  record Visible { visible: bool; }
  capability seen view(Watch) -> Visible;"#;

/// V2-F3. A host view inside a `<label>` can render the label's first
/// labelable descendant: (a) what the view is given decides which control a
/// click on the label activates, and (b) what decides the label decides
/// whether the view reports. Control cases: the view, or the condition,
/// outside the label.
#[test]
fn a_host_view_inside_a_label_decides_and_reports_what_the_label_activates() {
    let program = |view: &str| {
        format!(
            r#"app "Host in label" {{
  layout workspace;
  {SEEN_TYPES}
  data board {{ message: text = ""; other: text = ""; }}
  capability post_message writes board.message;
  capability post_other writes board.other;
  actor a {{
    uses seen, post_message, post_other;
    state secret: bool = false;
    state b_on: bool = false;
    state c_on: bool = false;
    action noop(e: Visible) {{ }}
    action reported(e: Visible) {{ invoke post_other("reported"); }}
    action publish() {{ if (c_on) {{ invoke post_message("c was toggled"); }} }}
    view {{
      <input type="checkbox" input="secret" bind:checked={{secret}}>
      {view}
      <button type="button" on:click={{publish()}}>Publish</button>
    }}
  }}
}}"#
        )
    };
    let rules = contract(
        vec![input("secret", "actor:a/secret"), post("posted")],
        &[("r", "secret", "posted")],
    );
    let given = r#"<host capability="seen" value={Watch { enabled: secret, threshold: 0 }} on:event={noop(event)}></host>"#;
    let control = r#"<input type="checkbox" bind:checked={c_on}>"#;
    let inside = program(&format!("<label>Open {given}{control}</label>"));
    assert_eq!(rule(&report(Profile::Uix1, &inside, &rules), "r"), CONTROL);
    let beside = program(&format!("{given}<label>Open {control}</label>"));
    passes(&report(Profile::Uix1, &beside, &rules));

    // The view's own handler sends to a sink nothing else reaches.
    let rules = contract(
        vec![
            input("secret", "actor:a/secret"),
            argument("other", "post_other", json!([])),
        ],
        &[("r", "secret", "other")],
    );
    let condition = r#"{#if secret}<input type="checkbox" bind:checked={b_on}>{/if}"#;
    let view = r#"<host capability="seen" value={Watch { enabled: true, threshold: 0 }} on:event={reported(event)}></host>"#;
    let inside = program(&format!("<label>{condition}{view}</label>"));
    assert_eq!(rule(&report(Profile::Uix1, &inside, &rules), "r"), CONTROL);
    let beside = program(&format!("{condition}<label>{view}</label>"));
    passes(&report(Profile::Uix1, &beside, &rules));
}

/// V2-F4 and R2-S2. An enabled shortcut view prevents a matching press on a
/// focused link of a document reader, as on a native link, and on what any
/// host view renders. Control case: a shortcut no program value enables.
#[test]
fn an_enabled_shortcut_decides_document_links_and_host_view_reports() {
    // The declarations of the repository's document reader example, with an
    // actor that holds only the reader, a shortcut view and a named site, so
    // that nothing else the actor does changes what the reader shows.
    let example = include_str!("../examples/uix-document-reader.wodget");
    let declarations = &example[..example.find("  actor main {").unwrap()];
    let source = format!(
        r#"{declarations}  record Enabled {{ enabled: bool; }}
  record Hot {{}}
  record Opened {{}}
  capability hot view(Enabled) -> Hot;
  capability open_link mutation(text) -> Opened;
  actor main {{
    uses load, reader, hot, open_link;
    state secret: bool = false;
    state current: option<document> = null;
    state empty_documents: list<document> = [];
    derive snapshots: list<document> = match (current) {{
      Some(value) => [value];
      None => empty_documents;
    }};
    resource initial: Loaded = load(LoadInput {{ large: false }}) ready loaded;
    action loaded(value: Loaded) {{ set current = value.document; }}
    action pressed(e: Hot) {{ }}
    action reader_event(value: ReaderEvent) {{ }}
    view {{
      <input type="checkbox" input="secret" bind:checked={{secret}}>
      <host capability="hot" value={{Enabled {{ enabled: ENABLED }}}} on:event={{pressed(event)}}></host>
      {{#each snapshots as snapshot key "current"}}
        <host
          capability="reader"
          value={{ReaderInput {{ document: snapshot, images: [], references: [], interactive: true, style: DocumentStyle {{ root: "doc-root", paragraph: "doc-paragraph", heading: "doc-heading", list: "doc-list", table: "doc-table", cell: "doc-cell", code: "doc-code", image: "doc-image", reference: "doc-reference", selection: "doc-selection" }} }}}}
          on:event={{reader_event(event)}}
          aria-label="Project document"
        ></host>
      {{/each}}
    }}
  }}
}}
"#
    );
    let mut policy: Value =
        serde_json::from_str(include_str!("../examples/uix-document-reader-policy.json")).unwrap();
    policy["records"]["Enabled"] = json!({"enabled":"bool"});
    policy["records"]["Hot"] = json!({});
    policy["records"]["Opened"] = json!({});
    policy["operations"]["hot"] = json!({"kind":"view","input":{"record":"Enabled"},
        "output":{"record":"Hot"},"binding":"hot"});
    policy["operations"]["open_link"] = json!({"kind":"mutation","input":"text",
        "output":{"record":"Opened"},"binding":"open_link"});
    policy["providers"]["hot"] = binding("hot");
    policy["providers"]["open_link"] = binding("open_help");
    policy["actors"]["main"]["uses"] = json!(["load", "reader", "hot", "open_link"]);
    let policy: Policy = serde_json::from_value(policy).unwrap();
    let rules = contract(
        vec![
            input("secret", "actor:main/secret"),
            effect("open", "external_open"),
            argument("link", "open_link", json!([])),
        ],
        &[("open", "secret", "open"), ("link", "secret", "link")],
    );
    let enabled = source.replace("ENABLED", "secret");
    let found = checked(&policy, Profile::Uix1, &enabled, &rules);
    assert_eq!(rule(&found, "open"), CONTROL);
    assert_eq!(rule(&found, "link"), CONTROL);
    let fixed = source.replace("ENABLED", "false");
    passes(&checked(&policy, Profile::Uix1, &fixed, &rules));

    // What a host view reports, here a visibility view.
    let view = |enabled: &str| {
        format!(
            r#"app "Shortcut and host view" {{
  layout workspace;
  {SEEN_TYPES}
  record Enabled {{ enabled: bool; }}
  record Empty {{}}
  data board {{ message: text = ""; }}
  capability hot view(Enabled) -> Empty;
  capability post_message writes board.message;
  actor a {{
    uses hot, seen, post_message;
    state secret: bool = false;
    action noop(e: Empty) {{ }}
    action reported(e: Visible) {{ invoke post_message("reported"); }}
    view {{
      <input type="checkbox" input="secret" bind:checked={{secret}}>
      <host capability="hot" value={{Enabled {{ enabled: {enabled} }}}} on:event={{noop(event)}}></host>
      <host capability="seen" value={{Watch {{ enabled: true, threshold: 0 }}}} on:event={{reported(event)}}></host>
    }}
  }}
}}"#
        )
    };
    let rules = contract(
        vec![input("secret", "actor:a/secret"), post("posted")],
        &[("r", "secret", "posted")],
    );
    assert_eq!(
        rule(&report(Profile::Uix1, &view("secret"), &rules), "r"),
        CONTROL
    );
    passes(&report(Profile::Uix1, &view("false"), &rules));
}

/// V2-F5 and X2-1. Focus the program moves decides which element the
/// person's next key presses reach, and whether a shortcut view sees them:
/// an element that takes focus when it is mounted, and a `focus` call.
/// Control cases: the element without `focus-on-mount`, and a fixed target.
#[test]
fn program_directed_focus_decides_where_key_presses_go() {
    let mounted = |focus: &str| {
        format!(
            r#"app "Mount focus takes later key presses" {{
  layout workspace;
  record Empty {{}}
  record Flag {{ on: bool; }}
  data board {{ message: text = ""; }}
  capability read_flag query(Empty) -> Flag;
  capability post_message writes board.message;
  actor a {{
    uses read_flag, post_message;
    state note: text = "";
    resource flag: Flag = read_flag(Empty {{}});
    action typed(key: text) {{ invoke post_message("typed"); }}
    action noop() {{ }}
    view {{
      <input type="text" bind:value={{note}} on:keydown={{typed(event.key)}}>
      {{#if value_or(flag.data, Flag {{ on: false }}).on}}<button type="button" {focus} on:click={{noop()}}>Notice</button>{{/if}}
    }}
  }}
}}"#
        )
    };
    let rules = contract(
        vec![
            result("on", "read_flag", None, json!(["on"])),
            post("posted"),
        ],
        &[("r", "on", "posted")],
    );
    for profile in [Profile::Uix1, Profile::Legacy] {
        let moving = mounted(r#"focus-on-mount="true""#);
        assert_eq!(rule(&report(profile, &moving, &rules), "r"), CONTROL);
        passes(&report(profile, &mounted(""), &rules));
    }

    // A shortcut view does not report a press that lands in a text field
    // the page focused.
    let shortcut = r#"app "Mount focus hides a shortcut" {
  layout workspace;
  record Empty {}
  record Flag { on: bool; }
  record Enabled { enabled: bool; }
  data board { message: text = ""; }
  capability read_flag query(Empty) -> Flag;
  capability hot view(Enabled) -> Empty;
  capability post_message writes board.message;
  actor a {
    uses read_flag, hot, post_message;
    state note: text = "";
    resource flag: Flag = read_flag(Empty {});
    action pressed(e: Empty) { invoke post_message("pressed"); }
    view {
      <host capability="hot" value={Enabled { enabled: true }} on:event={pressed(event)}></host>
      {#if value_or(flag.data, Flag { on: false }).on}<input type="text" FOCUS bind:value={note}>{/if}
    }
  }
}"#;
    assert_eq!(
        rule(
            &report(
                Profile::Uix1,
                &shortcut.replace("FOCUS", r#"focus-on-mount="true""#),
                &rules
            ),
            "r"
        ),
        CONTROL
    );
    passes(&report(
        Profile::Uix1,
        &shortcut.replace("FOCUS", ""),
        &rules,
    ));

    let call = format!(
        r#"app "Directed focus" {{
  layout workspace;
  {FOCUS_TYPES}
  record Note {{ text: text; }}
  capability save mutation(Note) -> text;
  actor main {{
    uses focus_input, save;
    state flag: bool = false;
    state a_text: text = "";
    state b_text: text = "";
    ref field_a: element_ref<text_input>;
    ref field_b: element_ref<text_input>;
    action go() {{ let r = await focus_input(FocusInput {{ target: TARGET, prevent_scroll: true }}); }}
    action hit() {{ let s = await save(Note {{ text: "fixed" }}); }}
    view {{
      <input type="checkbox" input="flag" bind:checked={{flag}}>
      <button type="button" on:click={{go()}}>Go</button>
      <input type="text" bind:value={{a_text}} ref={{field_a}} on:keydown={{hit()}}>
      <input type="text" bind:value={{b_text}} ref={{field_b}}>
    }}
  }}
}}"#
    );
    let rules = contract(
        vec![
            input("flag", "actor:main/flag"),
            argument("saved", "save", json!([])),
        ],
        &[("r", "flag", "saved")],
    );
    let chosen = call.replace("TARGET", "if (flag) then field_a else field_b");
    assert_eq!(rule(&report(Profile::Uix1, &chosen, &rules), "r"), CONTROL);
    let fixed = call.replace("TARGET", "field_a");
    passes(&report(Profile::Uix1, &fixed, &rules));
}

/// V2-F6. A submission that does not validate moves focus to the first
/// invalid control, so what the form's controls require decides how a
/// `focuswithin` element reports later. Control case: a fixed `required`.
#[test]
fn what_decides_validation_decides_where_focus_goes() {
    let source = r#"app "Validation focus" {
  layout workspace;
  data board { message: text = ""; }
  capability post_message writes board.message;
  actor a {
    uses post_message;
    state secret: bool = false;
    state name: text = "";
    action entered(within: bool) { if (within) { invoke post_message("entered"); } }
    action sent() { }
    view {
      <input type="checkbox" input="secret" bind:checked={secret}>
      <form on:submit={sent()}>
        <input type="text" required={REQUIRED} bind:value={name}>
        <section on:focuswithin={entered(event.within)}>
          <button type="submit">Send</button>
        </section>
      </form>
    }
  }
}"#;
    let rules = contract(
        vec![input("secret", "actor:a/secret"), post("posted")],
        &[("r", "secret", "posted")],
    );
    let required = source.replace("REQUIRED", "secret");
    assert_eq!(
        rule(&report(Profile::Uix1, &required, &rules), "r"),
        CONTROL
    );
    let fixed = source.replace("REQUIRED", "true");
    passes(&report(Profile::Uix1, &fixed, &rules));

    // In `web-legacy` the browser validates, and only a control with a
    // constraint can be invalid; the only constraints that profile admits
    // are input types that check their text, such as `email`. The focus it
    // moves decides where the next key press goes. A form whose controls
    // carry no constraint moves no focus there, while the runtime of
    // `web-uix-1` validates every control.
    let legacy = |kind: &str| {
        format!(
            r#"app "Validation focus, legacy" {{
  layout shell;
  data board {{ message: text = ""; }}
  capability post_message writes board.message;
  actor a {{
    uses post_message;
    state secret: bool = false;
    state name: text = "";
    state other: text = "";
    action typed(key: text) {{ invoke post_message("typed"); }}
    action sent() {{ }}
    view {{
      <input type="checkbox" input="secret" bind:checked={{secret}}>
      <form on:submit={{sent()}}>
        {{#if secret}}<input type="{kind}" bind:value={{name}}>{{/if}}
        <button type="submit">Send</button>
      </form>
      <input type="text" bind:value={{other}} on:keydown={{typed(event.key)}}>
    }}
  }}
}}"#
        )
    };
    let constrained = legacy("email");
    assert_eq!(
        rule(&report(Profile::Legacy, &constrained, &rules), "r"),
        CONTROL
    );
    let plain = legacy("text");
    passes(&report(Profile::Legacy, &plain, &rules));
    assert_eq!(rule(&report(Profile::Uix1, &plain, &rules), "r"), CONTROL);
}

/// V2-F7. A delivered `on:pointerdown` captures the pointer for its
/// element, so what decides that delivery (here a gate) decides which
/// element the release reaches. Control case: a fixed gate.
#[test]
fn a_captured_pointer_decides_which_element_a_release_reaches() {
    let source = r#"app "Pointer capture" {
  layout workspace;
  data board { message: text = ""; }
  capability post_message writes board.message;
  actor a {
    uses post_message;
    state secret: bool = false;
    action pressed() { }
    action released() { invoke post_message("released here"); }
    view {
      <input type="checkbox" input="secret" bind:checked={secret}>
      <button type="button" disabled={GATE} on:pointerdown={pressed()}>Press here</button>
      <div on:pointerup={released()}>Release here</div>
    }
  }
}"#;
    let rules = contract(
        vec![input("secret", "actor:a/secret"), post("posted")],
        &[("r", "secret", "posted")],
    );
    for profile in [Profile::Uix1, Profile::Legacy] {
        let gated = source.replace("GATE", "secret");
        assert_eq!(rule(&report(profile, &gated, &rules), "r"), CONTROL);
        passes(&report(profile, &source.replace("GATE", "false"), &rules));
    }
}

/// SRC2-1. Typed text into a control bound to a document text is imported
/// into the page's document store, which refuses it past its ceilings, and
/// then the control's state keeps its earlier value. So the documents the
/// page holds decide what reaches the sink. Control case: the control bound
/// to plain text.
#[test]
fn the_document_ledger_decides_whether_typed_text_is_stored() {
    let source = r#"app "Typed text against the ledger" {
  layout workspace;
  record LoadInput { large: bool; }
  record Loaded { document: document; }
  record Draft { body: KIND; }
  capability load_a query(LoadInput) -> Loaded;
  capability save mutation(Draft) -> text;
  actor writer {
    uses load_a, save;
    state kept: list<document> = [];
    state draft: KIND = INITIAL;
    action collect() { await settled r = load_a(LoadInput { large: true }); match (r) { Returned(v) => { set kept = append(kept, v.document); } Failed(e) => {} Unknown(e) => {} Cancelled => {} } }
    action send() { let s = await save(Draft { body: draft }); }
    view {
      <button type="button" on:click={collect()}>Collect</button>
      <textarea input="body" bind:value={draft}></textarea>
      <button type="button" on:click={send()}>Send</button>
    }
  }
}"#;
    let rules = contract(
        vec![
            result("a", "load_a", None, json!([])),
            argument("saved", "save", json!([])),
        ],
        &[("r", "a", "saved")],
    );
    let documents = source
        .replace("KIND", "option<doc_text>")
        .replace("INITIAL", "null");
    assert_eq!(
        rule(&report(Profile::Uix1, &documents, &rules), "r"),
        CONTROL
    );
    let texts = source.replace("KIND", "text").replace("INITIAL", r#""""#);
    passes(&report(Profile::Uix1, &texts, &rules));
}

/// R2-S1. Retiring the page deletes every preference key the page wrote or
/// read, so what decides a sign-out, or a preference read, decides what the
/// page leaves in preference storage. Control cases: an unconditional
/// sign-out, and a read no program value decides.
#[test]
fn retiring_the_page_decides_what_it_leaves_in_preference_storage() {
    let program = |actions: &str, resource: &str| {
        format!(
            r#"app "Preference wipe" {{
  layout workspace;
  record Empty {{}}
  record ThemePreference {{ value: option<text>; }}
  capability put_theme mutation(text) -> ThemePreference;
  capability get_theme query(Empty) -> ThemePreference;
  capability sign_out mutation(Empty) -> Empty;
  actor main {{
    uses put_theme, get_theme, sign_out;
    state secret: bool = false;
    {resource}
    action save() {{ await put_theme("dark"); }}
    {actions}
    view {{
      <input type="checkbox" input="secret" bind:checked={{secret}}>
      <button on:click={{save()}}>Save</button>
      <button on:click={{leave()}}>Leave</button>
    }}
  }}
}}"#
        )
    };
    let rules = contract(
        vec![
            input("secret", "actor:main/secret"),
            effect("stored", "preference_store"),
        ],
        &[("r", "secret", "stored")],
    );
    let read = "resource theme: ThemePreference = get_theme(Empty {});";
    let gated_out = program(
        "action leave() { if (secret) { await sign_out(Empty {}); } }",
        read,
    );
    assert_eq!(
        rule(&report(Profile::Uix1, &gated_out, &rules), "r"),
        CONTROL
    );
    let leave = "action leave() { await sign_out(Empty {}); }";
    let gated_read = program(
        leave,
        "resource theme: ThemePreference = get_theme(Empty {}) when secret;",
    );
    assert_eq!(
        rule(&report(Profile::Uix1, &gated_read, &rules), "r"),
        CONTROL
    );
    passes(&report(Profile::Uix1, &program(leave, read), &rules));
}

const SCROLL_TYPES: &str = r#"type ScrollBlock = enum { values: ["start", "center", "end", "nearest"]; };
  type ScrollBehavior = enum { values: ["instant", "smooth"]; };
  type ScrollStatus = enum { values: ["applied", "not_mounted"]; };
  type ErrorCode = enum { values: ["denied", "unsupported", "invalid_input", "stale_owner", "stale_handle", "limit_exceeded", "busy", "io_failure", "activation_required", "unknown_completion"]; };
  type Retry = enum { values: ["never", "explicit", "reconcile"]; };
  type Message = text { max_utf8_bytes: 512; };
  record Problem { code: ErrorCode; retry: Retry; message: Message; }
  record ScrollInput { target: element_ref<element>; block: ScrollBlock; behavior: ScrollBehavior; }
  union ScrollReply { Ok(ScrollStatus); Error(Problem); }
  capability scroll_view mutation(ScrollInput) -> ScrollReply;"#;

/// Owner decision of 2026-11-15: the effect is that an asset can be
/// requested at all, so an image that loads lazily is taken to be requested
/// whenever it is shown, as one that loads at once is. What shows it reaches
/// `asset_request`; where the program scrolls does not, whether or not the
/// scroll would bring the image into view. Each case gives the same verdict
/// with and without `loading="lazy"`.
#[test]
fn a_lazy_image_is_requested_whenever_it_is_shown() {
    let lazy = |target: &str, open: &str, close: &str, loading: &str| {
        format!(
            r#"app "Lazy scroll" {{
  layout workspace;
  asset pic:image from "./pic.png";
  style{{.pane{{height:300px;overflow:auto;}}.tall{{height:2000px;}}}}
  {SCROLL_TYPES}
  actor main {{
    uses scroll_view;
    state secret: bool = false;
    ref box: element_ref<scroll_container>;
    ref low: element_ref<element>;
    ref high: element_ref<element>;
    action jump() {{ let r = await scroll_view(ScrollInput {{ target: {target}, block: ScrollBlock::literal("start"), behavior: ScrollBehavior::literal("instant") }}); }}
    view {{
      <input type="checkbox" input="secret" bind:checked={{secret}}>
      <button on:click={{jump()}}>Jump</button>
      <div ref={{box}} scroll-root="true" class="pane">
        <div ref={{high}} class="tall"><p>Top</p></div><div class="tall"></div>
        <div ref={{low}}>{open}<img src={{pic}} alt="Synthetic" {loading}>{close}</div>
      </div>
    }}
  }}
}}"#
        )
    };
    let rules = contract(
        vec![
            input("secret", "actor:main/secret"),
            effect("assets", "asset_request"),
        ],
        &[("r", "secret", "assets")],
    );
    let check_linked = |app: &str| {
        let linked = wodget::modules::link(
            "app.ifc",
            &std::collections::BTreeMap::from([("app.ifc".to_owned(), app.to_owned())]),
        )
        .unwrap_or_else(|error| panic!("{error}"))
        .with_asset_snapshots(&std::collections::BTreeMap::from([(
            "pic.png".to_owned(),
            assets::png([255, 0, 0]),
        )]))
        .unwrap_or_else(|error| panic!("{error}"));
        let policy = policy(&linked.program);
        let contract =
            Contract::from_boundary(Some(&rules)).unwrap_or_else(|error| panic!("{error:?}"));
        match linked.check_profile_with_contract(
            &policy,
            Profile::Uix1,
            ContractOptions::new(&contract),
        ) {
            Ok(checked) => checked.flow_contract().clone(),
            Err(failure) => *failure
                .report
                .unwrap_or_else(|| panic!("not a contract failure: {}", failure.diagnostic)),
        }
    };
    for loading in [r#"loading="lazy""#, ""] {
        // The secret chooses where the program scrolls; the image is shown
        // either way.
        passes(&check_linked(&lazy(
            "if secret then low else high",
            "",
            "",
            loading,
        )));
        // The secret decides whether the image is shown.
        assert_eq!(
            rule(
                &check_linked(&lazy("high", "{#if secret}", "{/if}", loading)),
                "r"
            ),
            CONTROL,
            "{loading:?}"
        );
    }
}

/// R2-S3 and V2-N1(c). What the program scrolls into view decides what a
/// visibility view reports. Control case: a fixed scroll target.
#[test]
fn program_directed_scrolling_decides_what_a_visibility_view_reports() {
    let visible = |target: &str| {
        format!(
            r#"app "Scroll and visibility" {{
  layout workspace;
  {SCROLL_TYPES}
  {SEEN_TYPES}
  data board {{ message: text = ""; }}
  capability post_message writes board.message;
  actor main {{
    uses scroll_view, seen, post_message;
    state secret: bool = false;
    ref low: element_ref<element>;
    ref high: element_ref<element>;
    action jump() {{ let r = await scroll_view(ScrollInput {{ target: {target}, block: ScrollBlock::literal("start"), behavior: ScrollBehavior::literal("instant") }}); }}
    action shown(e: Visible) {{ invoke post_message("shown"); }}
    view {{
      <input type="checkbox" input="secret" bind:checked={{secret}}>
      <button on:click={{jump()}}>Jump</button>
      <div ref={{high}}><p>Top</p></div>
      <div ref={{low}}><host capability="seen" value={{Watch {{ enabled: true, threshold: 0 }}}} on:event={{shown(event)}}></host></div>
    }}
  }}
}}"#
        )
    };
    let rules = contract(
        vec![input("secret", "actor:main/secret"), post("posted")],
        &[("r", "secret", "posted")],
    );
    assert_eq!(
        rule(
            &report(
                Profile::Uix1,
                &visible("if secret then low else high"),
                &rules
            ),
            "r"
        ),
        CONTROL
    );
    passes(&report(Profile::Uix1, &visible("low"), &rules));
}

#[test]
fn directed_focus_controls_button_activation_and_native_links() {
    let source = |target: &str, view: &str, extra: &str| {
        format!(
            r#"app "Focus activation" {{
      layout workspace; {FOCUS_TYPES} {extra}
      data board {{ message: text = ""; }} capability post_message writes board.message;
      actor main {{ uses focus_input, post_message{uses}; state secret: bool = false; state empty: text = "";
        ref a: element_ref<focusable>; ref b: element_ref<focusable>;
        action go() {{ let r = await focus_input(FocusInput {{ target: {target}, prevent_scroll: true }}); }}
        action hit() {{ invoke post_message("fixed"); }}
        action noop() {{ }}
        view {{ <input type="checkbox" input="secret" bind:checked={{secret}}>
          <button on:click={{go()}}>Go</button>{view}<button ref={{b}}>Other</button>
        }}
      }}
    }}"#,
            uses = if extra.is_empty() { "" } else { ", open_help" }
        )
    };
    for (view, extra, sink) in [
        (
            r#"<button ref={a} on:click={hit()}>Send</button>"#,
            "",
            post("sink"),
        ),
        (
            r#"<form on:submit={hit()}><button ref={a} type="submit">Send</button></form>"#,
            "",
            post("sink"),
        ),
        (
            r#"<form on:submit={noop()} on:invalid={hit()}><input required="true" bind:value={empty}><button ref={a} type="submit">Send</button></form>"#,
            "",
            post("sink"),
        ),
        (
            r#"<details open={false} on:toggle={hit()}><summary ref={a}>Show</summary><p>Details</p></details>"#,
            "",
            post("sink"),
        ),
        (
            r#"<a ref={a} external:open_help={"https://example.test/help"}>Help</a>"#,
            "record Opened {} capability open_help mutation(text) -> Opened;",
            effect("sink", "external_open"),
        ),
    ] {
        let rules = contract(
            vec![input("secret", "actor:main/secret"), sink],
            &[("r", "secret", "sink")],
        );
        assert_eq!(
            rule(
                &report(
                    Profile::Uix1,
                    &source("if secret then a else b", view, extra),
                    &rules
                ),
                "r"
            ),
            CONTROL
        );
        passes(&report(Profile::Uix1, &source("a", view, extra), &rules));
    }
}

#[test]
fn target_mounting_controls_effects_even_when_the_adapter_reply_is_ignored() {
    let rules = contract(
        vec![input("secret", "actor:main/secret"), post("posted")],
        &[("r", "secret", "posted")],
    );
    let focus = format!(
        r#"app "Focus eligibility" {{ layout workspace; {FOCUS_TYPES}
      data board {{ message: text = ""; }} capability post_message writes board.message;
      actor main {{ uses focus_input, post_message; state secret: bool = false;
        ref target: element_ref<focusable>;
        action go() {{ let r = await focus_input(FocusInput {{ target: target, prevent_scroll: true }}); }}
        action hit() {{ invoke post_message("fixed"); }}
        view {{ <input type="checkbox" input="secret" bind:checked={{secret}}>
          <button on:click={{go()}}>Go</button>
          OPEN<button ref={{target}}>Other</button>CLOSE
          <button on:keydown={{hit()}}>Send</button>
        }}
      }}
    }}"#
    );
    let scroll = format!(
        r#"app "Scroll eligibility" {{ layout workspace; {SCROLL_TYPES} {SEEN_TYPES}
      data board {{ message: text = ""; }} capability post_message writes board.message;
      actor main {{ uses scroll_view, seen, post_message; state secret: bool = false;
        ref target: element_ref<element>;
        action go() {{ let r = await scroll_view(ScrollInput {{ target: target, block: ScrollBlock::literal("start"), behavior: ScrollBehavior::literal("instant") }}); }}
        action shown(e: Visible) {{ invoke post_message("fixed"); }}
        view {{ <input type="checkbox" input="secret" bind:checked={{secret}}>
          <button on:click={{go()}}>Go</button>OPEN<div ref={{target}}>Target</div>CLOSE
          <host capability="seen" value={{Watch {{ enabled: true, threshold: 0 }}}} on:event={{shown(event)}}></host>
        }}
      }}
    }}"#
    );
    for source in [focus, scroll] {
        assert_eq!(
            rule(
                &report(
                    Profile::Uix1,
                    &source
                        .replace("OPEN", "{#if secret}")
                        .replace("CLOSE", "{/if}"),
                    &rules
                ),
                "r"
            ),
            CONTROL
        );
        passes(&report(
            Profile::Uix1,
            &source.replace("OPEN", "").replace("CLOSE", ""),
            &rules,
        ));
    }
}

#[test]
fn directed_focus_controls_activation_effect_and_outcome_handler() {
    let source = format!(
        r#"app "Focus and clipboard" {{ layout workspace; {FOCUS_TYPES}
      type ClipboardText = text {{ max_utf8_bytes: 400000; }};
      type CopyStatus = enum {{ values: ["copied"]; }};
      record CopyInput {{ text: ClipboardText; }}
      union CopyReply {{ Ok(CopyStatus); Error(Problem); }}
      capability copy_text mutation(CopyInput) -> CopyReply;
      data board {{ message: text = ""; }} capability post_message writes board.message;
      actor main {{ uses focus_input, copy_text, post_message; state secret: bool = false;
        ref a: element_ref<focusable>; ref b: element_ref<focusable>;
        action go() {{ let r = await focus_input(FocusInput {{ target: TARGET, prevent_scroll: true }}); }}
        action done(result: outcome<CopyReply>) {{ invoke post_message("fixed"); }}
        view {{ <input type="checkbox" input="secret" bind:checked={{secret}}>
          <button on:click={{go()}}>Go</button>
          <button ref={{a}} activate:click={{copy_text(CopyInput {{ text: ClipboardText::literal("fixed") }})}} on:activation={{done(event)}}>Copy</button>
          <button ref={{b}}>Other</button>
        }}
      }}
    }}"#
    );
    let rules = contract(
        vec![
            input("secret", "actor:main/secret"),
            argument("copy", "copy_text", json!([])),
            post("posted"),
        ],
        &[
            ("request", "secret", "copy"),
            ("handler", "secret", "posted"),
        ],
    );
    let changed = report(
        Profile::Uix1,
        &source.replace("TARGET", "if secret then a else b"),
        &rules,
    );
    assert_eq!(rule(&changed, "request"), CONTROL);
    assert_eq!(rule(&changed, "handler"), CONTROL);
    passes(&report(
        Profile::Uix1,
        &source.replace("TARGET", "a"),
        &rules,
    ));
}

#[test]
fn css_touch_policy_selectors_propagate_control_without_tainting_plain_text() {
    let template = r#"app "Touch flow" {layout workspace;
      style{.policy{touch-action:manipulation;}}
      data board{message:text="";}
      capability post_message writes board.message;
      actor a{
        uses post_message;
        state secret:text="";state shown:text="";
        action publish(){invoke post_message("constant");}
        view{
          <input input="secret" bind:value={secret}><input input="shown" bind:value={shown}>
          <p>{shown}</p>
          TARGET
          <button on:click={publish()}>Send</button>
        }
      }}"#;
    let contract = contract(
        vec![
            input("secret", "actor:a/secret"),
            input("shown", "actor:a/shown"),
            post("post"),
        ],
        &[
            ("secret-post", "secret", "post"),
            ("shown-post", "shown", "post"),
        ],
    );
    for profile in [Profile::Legacy, Profile::Uix1] {
        for target in [
            r#"<div class={secret}>Play</div>"#,
            r#"{#if secret == "yes"}<div class="policy">Play</div>{/if}"#,
        ] {
            let actual = report(profile, &template.replace("TARGET", target), &contract);
            assert_eq!(rule(&actual, "secret-post"), CONTROL);
            assert_eq!(rule(&actual, "shown-post"), PASSED);
        }
        let actual = report(
            profile,
            &template.replace("TARGET", r#"<div class="policy">{secret}</div>"#),
            &contract,
        );
        passes(&actual);
        let source = template
            .replace(
                "touch-action:manipulation",
                "background:linear-gradient(red,blue)",
            )
            .replace("TARGET", r#"<div class={secret}>Play</div>"#);
        passes(&report(profile, &source, &contract));
    }
}

#[test]
fn css_touch_tag_selectors_follow_opaque_host_inputs() {
    let source = r#"app "Touch host" {layout workspace;
      style{button{touch-action:manipulation;}}
      record CanvasPoint{id:text;label:text;x:number;y:number;}
      record CanvasScene{points:list<CanvasPoint>;selected:text;}
      record CanvasPick{id:text;}
      capability plot view(CanvasScene)->CanvasPick;
      data board{message:text="";}
      capability post_message writes board.message;
      actor a{
        uses plot,post_message;
        state secret:text="";
        action publish(){invoke post_message("constant");}
        action picked(value:CanvasPick){}
        view{
          <input input="secret" bind:value={secret}>
          <host capability="plot" value={CanvasScene{points:[],selected:secret}} on:event={picked(event)}></host>
          <button on:click={publish()}>Send</button>
        }
      }}"#;
    let rules = contract(
        vec![input("secret", "actor:a/secret"), post("post")],
        &[("secret-post", "secret", "post")],
    );
    let mut policy = policy(&parser::parse(source).unwrap());
    policy.providers.insert(
        "plot".into(),
        serde_json::from_value(json!({"transport":"host","adapter":"canvas_points"})).unwrap(),
    );
    for profile in [Profile::Legacy, Profile::Uix1] {
        assert_eq!(
            rule(&checked(&policy, profile, source, &rules), "secret-post"),
            CONTROL
        );
        let plain = source.replace("touch-action:manipulation;", "color:red;");
        passes(&checked(&policy, profile, &plain, &rules));
    }
}
