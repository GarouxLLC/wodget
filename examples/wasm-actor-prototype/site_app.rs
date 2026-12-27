//! In-memory compiler setup and live Rust `/site-api/*` compiler endpoints for
//! `wodget.dev` (`site/app/app.wodget` + `libraries/ui/*` + `examples/components/*`
//! + Outfit fonts).
//!
//! Keeps `site/` completely untouched while compiling the real `site/app/app.wodget`
//! program through `wodget::modules::link`, `with_asset_snapshots`, and
//! `compile_profile_at` for BOTH Classic JS+SES (`/classic/wodget-site/`) and
//! Two-WASM-Module Actor (`/apps/wodget-site/`) modes.

use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};
use wodget::{
    Diagnostic,
    ast::OperationKind,
    check::{ContractOptions, Policy as WodgetPolicy},
    flow_contract::{Contract, sites},
    limits::CompilerLimits,
    modules,
    web::{ApplicationBase, profile::Profile},
};

pub const SITE_HOST_CSS: &str = include_str!("../../site/assets/host.css");
pub const SITE_CHROME_CSS: &str = include_str!("../../site/assets/chrome.css");

struct ComponentCatalogEntry {
    key: &'static str,
    name: &'static str,
    module: &'static str,
    summary: &'static str,
}

const COMPONENT_CATALOG: &[ComponentCatalogEntry] = &[
    ComponentCatalogEntry {
        key: "disclosure",
        name: "Disclosure",
        module: "libraries/ui/disclosure.wodget",
        summary: "Shows and hides a panel behind a button. The caller owns the open flag.",
    },
    ComponentCatalogEntry {
        key: "form-field",
        name: "FormField",
        module: "libraries/ui/form-field.wodget",
        summary: "A labelled text input with help text, a validation message, and disabled, read-only and required states.",
    },
    ComponentCatalogEntry {
        key: "tabs",
        name: "Tabs",
        module: "libraries/ui/tabs.wodget",
        summary: "Keyboard-navigable tabs over keyed items, with manual or automatic activation, vertical orientation and right-to-left support.",
    },
    ComponentCatalogEntry {
        key: "listbox",
        name: "Listbox",
        module: "libraries/ui/listbox.wodget",
        summary: "A keyed list for single or multiple selection, with range selection and a revision guard for stale range requests.",
    },
    ComponentCatalogEntry {
        key: "menu-button",
        name: "MenuButton",
        module: "libraries/ui/menu-button.wodget",
        summary: "A button that opens a menu of keyed actions, including checkable items, with keyboard navigation.",
    },
    ComponentCatalogEntry {
        key: "combobox",
        name: "Combobox",
        module: "libraries/ui/combobox.wodget",
        summary: "A text input with a filtered option list. Typing never selects; choosing an option does. Supports loading, error and free-text states.",
    },
    ComponentCatalogEntry {
        key: "notices",
        name: "Notices",
        module: "libraries/ui/notices.wodget",
        summary: "A bounded stack of keyed notices with optional actions and timeouts. Notices beyond the visible limit are reported, not silently dropped.",
    },
    ComponentCatalogEntry {
        key: "selection-toolbar",
        name: "SelectionToolbar",
        module: "libraries/ui/selection-toolbar.wodget",
        summary: "A toolbar of keyed actions for the current selection that keeps the selection while it is clicked.",
    },
    ComponentCatalogEntry {
        key: "document-outline",
        name: "DocumentOutline",
        module: "libraries/ui/document-outline.wodget",
        summary: "A navigable outline of document headings, indented by level, that marks the current heading and reports the chosen node.",
    },
    ComponentCatalogEntry {
        key: "split-pane",
        name: "SplitPane",
        module: "libraries/ui/split-pane.wodget",
        summary: "Two panes with a divider that resizes by pointer or keyboard. The caller owns the width.",
    },
    ComponentCatalogEntry {
        key: "comment-composer",
        name: "CommentComposer",
        module: "libraries/ui/comment-composer.wodget",
        summary: "A comment entry with validation and an explicit reset generation for discarding drafts.",
    },
    ComponentCatalogEntry {
        key: "anchored-popover",
        name: "AnchoredPopover",
        module: "libraries/ui/anchored-popover.wodget",
        summary: "A non-modal popover positioned beside an element or document range. It reports why it closed.",
    },
];

struct PlaygroundExampleSpec {
    key: &'static str,
    name: &'static str,
    summary: &'static str,
    dir: &'static str,
    contract: bool,
    modules: &'static [&'static str],
}

const PLAYGROUND_EXAMPLES: &[PlaygroundExampleSpec] = &[
    PlaygroundExampleSpec {
        key: "hello-world",
        name: "Hello World",
        summary: "A greeting, a counter and a board a second actor shows. The flow contract keeps the typed name off the board. Try posting the name from share().",
        dir: "examples/hello-world",
        contract: true,
        modules: &[],
    },
    PlaygroundExampleSpec {
        key: "benefits-intake",
        name: "Benefits intake",
        summary: "An applicant's SSN may reach the system of record. The flow contract forbids it from reaching a public lobby screen. Try posting the SSN from announce().",
        dir: "examples/pii-flow",
        contract: true,
        modules: &[],
    },
    PlaygroundExampleSpec {
        key: "notebook",
        name: "Notebook and noticeboard",
        summary: "The tutorial's editor, notebook and noticeboard, with a shared component. The flow contract keeps the note draft off the board.",
        dir: "examples/developer-guide",
        contract: true,
        modules: &["ui/panel.wodget"],
    },
];

const FONT_FILES: [&str; 4] = [
    "Outfit-Regular.ttf",
    "Outfit-Medium.ttf",
    "Outfit-SemiBold.ttf",
    "OFL.txt",
];

fn json_text(text: &str) -> String {
    serde_json::to_string(text).expect("strings serialize")
}

fn read_lf(path: &Path) -> Result<String, String> {
    fs::read_to_string(path)
        .map(|s| s.replace("\r\n", "\n"))
        .map_err(|e| format!("failed to read {}: {e}", path.display()))
}

fn brace_delta(line: &str) -> i64 {
    let mut delta = 0;
    let mut quoted = false;
    let mut escaped = false;
    for c in line.chars() {
        match c {
            _ if escaped => escaped = false,
            '\\' if quoted => escaped = true,
            '"' => quoted = !quoted,
            '{' if !quoted => delta += 1,
            '}' if !quoted => delta -= 1,
            _ => {}
        }
    }
    delta
}

fn normalize_sig(text: &str) -> String {
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    collapsed
        .replace(" ? :", "?:")
        .replace("< ", "<")
        .replace(" >", ">")
}

fn parse_component_api(source: &str, component: &str) -> (String, Vec<(&'static str, String)>) {
    const KINDS: [&str; 4] = ["prop", "ref", "event", "slot"];
    let lines: Vec<&str> = source.lines().collect();
    let prefix = format!("export component {component}");
    let Some(start) = lines.iter().position(|line| {
        line.trim_start()
            .strip_prefix(&prefix)
            .is_some_and(|rest| rest.starts_with(['<', ' ', '{']))
    }) else {
        return (String::new(), Vec::new());
    };
    let mut header = String::new();
    let mut index = start;
    while let Some(line) = lines.get(index) {
        header.push_str(line.trim());
        header.push(' ');
        index += 1;
        if line.trim_end().ends_with('{') {
            break;
        }
    }
    let generics = header
        .find('<')
        .zip(header.rfind('>'))
        .filter(|(open, close)| open < close && *close < header.find('{').unwrap_or(header.len()))
        .map(|(open, close)| normalize_sig(&header[open + 1..close]))
        .unwrap_or_default();
    let mut depth = 1i64;
    let mut members = Vec::new();
    let mut pending: Option<(&'static str, String)> = None;
    for line in &lines[index..] {
        if depth <= 0 {
            break;
        }
        let trimmed = line.trim();
        if let Some((kind, mut text)) = pending.take() {
            text.push(' ');
            text.push_str(trimmed);
            if trimmed.ends_with(';') {
                members.push((kind, normalize_sig(text.trim_end_matches(';'))));
            } else {
                pending = Some((kind, text));
            }
        } else if depth == 1
            && let Some(&kind) = KINDS.iter().find(|kind| {
                trimmed
                    .strip_prefix(**kind)
                    .is_some_and(|r| r.starts_with(' '))
            })
        {
            let text = trimmed[kind.len() + 1..].to_owned();
            if trimmed.ends_with(';') {
                members.push((kind, normalize_sig(text.trim_end_matches(';'))));
            } else {
                pending = Some((kind, text));
            }
        }
        depth += brace_delta(line);
    }
    (generics, members)
}

fn check_flow_edit(source: &str, policy_text: &str, contract_text: &str) -> String {
    let Ok(policy) = WodgetPolicy::from_json(policy_text) else {
        return "POLICY_ERROR".to_owned();
    };
    let Ok(contract) = Contract::from_boundary(Some(contract_text)) else {
        return "CONTRACT_ERROR".to_owned();
    };
    let sources = BTreeMap::from([("app.wodget".to_owned(), source.to_owned())]);
    let Ok(linked) = modules::link("app.wodget", &sources) else {
        return "LINK_ERROR".to_owned();
    };
    match linked.check_profile_with_contract(
        &policy,
        Profile::Legacy,
        ContractOptions::new(&contract),
    ) {
        Ok(checked) => format!(
            "Admitted; flow contract {}: {} ({} rules).",
            checked.flow_contract_identity(),
            checked
                .flow_contract()
                .status
                .map_or("failed", |s| s.name()),
            checked.flow_contract().rules.len()
        ),
        Err(failure) => {
            if let Some(report) = failure.report {
                report
                    .diagnostics
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join("\n")
            } else {
                failure.diagnostic.to_string()
            }
        }
    }
}

fn generate_content_wodget(
    repo_root: &Path,
    lib_modules: &BTreeMap<String, String>,
) -> Result<String, String> {
    let hello_source = read_lf(&repo_root.join("examples/hello-world/app.wodget"))?;
    let hello_policy = read_lf(&repo_root.join("examples/hello-world/policy.json"))?;
    let hello_contract = read_lf(&repo_root.join("examples/hello-world/flow.contract.json"))?;
    let hello_check = check_flow_edit(&hello_source, &hello_policy, &hello_contract);

    let pii_source = read_lf(&repo_root.join("examples/pii-flow/app.wodget"))?;
    let pii_policy = read_lf(&repo_root.join("examples/pii-flow/policy.json"))?;
    let pii_contract = read_lf(&repo_root.join("examples/pii-flow/flow.contract.json"))?;
    let orig_announce = "    action announce() {\n      invoke post_status(status);\n    }";
    let val_announce =
        "    action announce() {\n      invoke post_status(\"Case received for \" + ssn);\n    }";
    let ctrl_announce = "    action announce() {\n      if (substring(ssn, 0, 1) == \"9\") {\n        invoke post_status(\"An ITIN case was received.\");\n      }\n    }";
    let flow_written = check_flow_edit(&pii_source, &pii_policy, &pii_contract);
    let flow_value = check_flow_edit(
        &pii_source.replace(orig_announce, val_announce),
        &pii_policy,
        &pii_contract,
    );
    let flow_control = check_flow_edit(
        &pii_source.replace(orig_announce, ctrl_announce),
        &pii_policy,
        &pii_contract,
    );

    let mut examples_code = Vec::new();
    for ex in PLAYGROUND_EXAMPLES {
        let dir = repo_root.join(ex.dir);
        let source = read_lf(&dir.join("app.wodget"))?;
        let policy = read_lf(&dir.join("policy.json"))?;
        let contract = if ex.contract {
            read_lf(&dir.join("flow.contract.json"))?
        } else {
            String::new()
        };
        let mut mod_items = Vec::new();
        for m in ex.modules {
            let m_text = read_lf(&dir.join(m))?;
            mod_items.push(format!(
                "SourceFile {{ path: {}, text: {} }}",
                json_text(m),
                json_text(&m_text)
            ));
        }
        examples_code.push(format!(
            "PlaygroundExample {{ key: {}, name: {}, summary: {}, source: {}, policy: {}, contract: {}, modules: [{}] }}",
            json_text(ex.key),
            json_text(ex.name),
            json_text(ex.summary),
            json_text(&source),
            json_text(&policy),
            json_text(&contract),
            mod_items.join(", ")
        ));
    }

    let mut docs_code = Vec::new();
    for entry in COMPONENT_CATALOG {
        let demo_file = format!("examples/components/{}.wodget", entry.key);
        let lib_src = lib_modules
            .get(entry.module)
            .ok_or_else(|| format!("missing library module {}", entry.module))?;
        let demo_src = lib_modules
            .get(&demo_file)
            .ok_or_else(|| format!("missing demo file {demo_file}"))?;
        let (generics, members) = parse_component_api(lib_src, entry.name);
        let members_code: Vec<String> = members
            .iter()
            .enumerate()
            .map(|(i, (kind, sig))| {
                format!(
                    "ComponentMember {{ key: \"m{i}\", kind: {}, signature: {} }}",
                    json_text(kind),
                    json_text(sig)
                )
            })
            .collect();
        docs_code.push(format!(
            "ComponentDoc {{ key: {}, name: {}, generics: {}, module: {}, summary: {}, source_url: \"\", demo_file: {}, usage: {}, usage_url: \"\", members: [{}] }}",
            json_text(entry.key),
            json_text(entry.name),
            json_text(&generics),
            json_text(entry.module),
            json_text(entry.summary),
            json_text(&demo_file),
            json_text(demo_src.trim_end()),
            members_code.join(", ")
        ));
    }

    Ok(format!(
        "module {{\n  import {{\n    ComponentDoc,\n    ComponentMember,\n    FlowChecks,\n    PlaygroundExample,\n    SourceFile\n  }} from \"./types.wodget\";\n  export fn version() -> text = \"0.1.0\";\n  export fn hello_source() -> text = {};\n  export fn hello_policy() -> text = {};\n  export fn hello_contract() -> text = {};\n  export fn hello_check() -> text = {};\n  export fn flow_checks() -> FlowChecks = FlowChecks {{ written: {}, value: {}, control: {} }};\n  export fn has_repository() -> bool = false;\n  export fn hello_source_url() -> text = \"\";\n  export fn browser_compiler_url() -> text = \"\";\n  export fn component_docs() -> list<ComponentDoc> = [{}];\n  export fn playground_examples() -> list<PlaygroundExample> = [{}];\n  export fn default_example() -> PlaygroundExample = value_or(item_at(playground_examples(), 0), PlaygroundExample {{ key: \"\", name: \"\", summary: \"\", source: \"\", policy: \"\", contract: \"\", modules: [] }});\n  export fn error_codes() -> list<text> = [];\n}}\n",
        json_text(&hello_source),
        json_text(&hello_policy),
        json_text(&hello_contract),
        json_text(&hello_check),
        json_text(&flow_written),
        json_text(&flow_value),
        json_text(&flow_control),
        docs_code.join(", "),
        examples_code.join(", "),
    ))
}

fn build_site_policy() -> Result<WodgetPolicy, String> {
    let record = |name: &str| json!({ "record": format!("M$types.wodget::{name}") });
    let focus = |name: &str| json!({ "record": format!("M$libraries/ui/focus.wodget::{name}") });
    let routes = json!({
        "Home": { "path": "/" },
        "Playground": { "path": "/playground", "query": { "example": "example" } },
        "Components": { "path": "/components" },
        "Component": { "path": "/component/:name" },
        "Guide": { "path": "/docs" },
        "GetStarted": { "path": "/docs/setup" },
        "Gallery": { "path": "/gallery" },
        "Why": { "path": "/why" },
        "Errors": { "path": "/errors" },
        "ErrorCode": { "path": "/errors/:code" }
    });
    let val = json!({
        "schema_version": 3,
        "data": {},
        "capabilities": {},
        "scalars": {
            "M$libraries/ui/focus.wodget::FocusStatus": { "kind": "enum", "values": ["focused", "not_mounted", "not_focusable", "blocked_by_modal"] },
            "M$libraries/ui/focus.wodget::FocusError": { "kind": "enum", "values": ["denied", "unsupported", "invalid_input", "stale_owner", "stale_handle", "limit_exceeded", "busy", "io_failure", "activation_required", "unknown_completion"] },
            "M$libraries/ui/focus.wodget::FocusRetry": { "kind": "enum", "values": ["never", "explicit", "reconcile"] },
            "M$libraries/ui/focus.wodget::FocusMessage": { "kind": "text", "max_utf8_bytes": 512 }
        },
        "records": {
            "M$types.wodget::Empty": {},
            "M$types.wodget::Location": { "route": { "option": record("Route") } },
            "M$types.wodget::SourceFile": { "path": "text", "text": "text" },
            "M$types.wodget::Program": { "source": "text", "policy": "text", "contract": "text", "modules": { "list": record("SourceFile") } },
            "M$types.wodget::Problem": { "id": "number", "code": "text", "message": "text", "file": "text", "line": "number", "column": "number" },
            "M$types.wodget::RuleResult": { "id": "text", "status": "text" },
            "M$types.wodget::Compiled": { "ok": "bool", "problems": { "list": record("Problem") }, "outputs": { "list": "text" }, "flow_status": "text", "rules": { "list": record("RuleResult") } },
            "M$types.wodget::ContractRequest": { "source": "text", "contract": "text", "modules": { "list": record("SourceFile") } },
            "M$types.wodget::ContractEndpoint": { "id": "text", "role": "text", "kind": "text", "name": "text", "detail": "text", "json": "text", "known": "bool" },
            "M$types.wodget::ContractRule": { "key": "text", "id": "text", "source": "text", "sink": "text" },
            "M$types.wodget::ContractView": { "ok": "bool", "problems": { "list": record("Problem") }, "sources": { "list": record("ContractEndpoint") }, "sinks": { "list": record("ContractEndpoint") }, "rules": { "list": record("ContractRule") } },
            "M$types.wodget::ComponentName": { "name": "text" },
            "M$types.wodget::PlaygroundQuery": { "example": { "option": "text" } },
            "M$types.wodget::ErrorName": { "code": "text" },
            "M$libraries/ui/focus.wodget::FocusProblem": { "code": focus("FocusError"), "retry": focus("FocusRetry"), "message": focus("FocusMessage") },
            "M$libraries/ui/focus.wodget::FocusInput": { "target": { "elementref": "focusable" }, "prevent_scroll": "bool" }
        },
        "unions": {
            "M$types.wodget::Route": {
                "Home": null,
                "Playground": record("PlaygroundQuery"),
                "Components": null,
                "Component": record("ComponentName"),
                "Guide": null,
                "GetStarted": null,
                "Gallery": null,
                "Why": null,
                "Errors": null,
                "ErrorCode": record("ErrorName")
            },
            "M$libraries/ui/focus.wodget::FocusReply": { "Ok": focus("FocusStatus"), "Error": focus("FocusProblem") }
        },
        "actors": {
            "site": {
                "reads": [],
                "uses": ["location", "navigate", "compile_program", "run_program", "describe_contract", "open_repository", "focus_input"]
            }
        },
        "operations": {
            "location": { "binding": "location", "kind": "stream", "input": record("Empty"), "output": record("Location") },
            "navigate": { "binding": "navigate", "kind": "mutation", "input": record("Route"), "output": record("Location") },
            "compile_program": { "binding": "compile_program", "kind": "mutation", "input": record("Program"), "output": record("Compiled") },
            "run_program": { "binding": "run_program", "kind": "mutation", "input": record("Program"), "output": record("Compiled") },
            "describe_contract": { "binding": "describe_contract", "kind": "mutation", "input": record("ContractRequest"), "output": record("ContractView") },
            "open_repository": { "binding": "open_repository", "kind": "mutation", "input": "text", "output": record("Empty") },
            "focus_input": { "binding": "focus_input", "kind": "mutation", "input": focus("FocusInput"), "output": focus("FocusReply") }
        },
        "providers": {
            "location": { "transport": "host", "adapter": "history_watch", "configuration": { "routes": routes } },
            "navigate": { "transport": "host", "adapter": "history_push", "configuration": { "routes": routes } },
            "compile_program": { "transport": "json", "path": "/site-api/compile_program" },
            "run_program": { "transport": "json", "path": "/site-api/run_program" },
            "describe_contract": { "transport": "json", "path": "/site-api/describe_contract" },
            "open_repository": { "transport": "host", "adapter": "external_open", "configuration": { "hosts": ["github.com"] } },
            "focus_input": { "transport": "host", "adapter": "focus" }
        }
    });
    serde_json::from_value(val).map_err(|e| format!("failed to construct site policy: {e}"))
}

/// Loads and links `site/app/app.wodget` + `libraries/ui/*` + `examples/components/*`
/// + Outfit font assets completely in memory, along with its checked policy.
pub fn load_site_app(repo_root: &Path) -> Result<(modules::LinkedProgram, WodgetPolicy), String> {
    let mut lib_modules = BTreeMap::new();
    for dir in ["libraries/ui", "examples/components"] {
        let full_dir = repo_root.join(dir);
        let entries = fs::read_dir(&full_dir)
            .map_err(|e| format!("failed to read {}: {e}", full_dir.display()))?;
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file()
                && let Some(name) = path.file_name().and_then(|n| n.to_str())
                && (name.ends_with(".ifc") || name.ends_with(".wodget"))
            {
                lib_modules.insert(format!("{dir}/{name}"), read_lf(&path)?);
            }
        }
    }

    let content = generate_content_wodget(repo_root, &lib_modules)?;
    let mut sources = BTreeMap::new();
    for file in [
        "app.wodget",
        "types.wodget",
        "flow.wodget",
        "contract.wodget",
    ] {
        sources.insert(
            file.to_owned(),
            read_lf(&repo_root.join("site/app").join(file))?,
        );
    }
    sources.insert("content.wodget".to_owned(), content);
    for (k, v) in lib_modules {
        sources.insert(k, v);
    }

    let mut asset_snapshots = BTreeMap::new();
    for name in FONT_FILES {
        let rel = format!("examples/components/assets/{name}");
        let bytes = fs::read(repo_root.join(&rel))
            .map_err(|e| format!("failed to read asset {rel}: {e}"))?;
        asset_snapshots.insert(rel, bytes);
    }

    let linked = modules::link("app.wodget", &sources)
        .map_err(|e| format!("failed to link site/app/app.wodget: {e}"))?
        .with_asset_snapshots(&asset_snapshots)
        .map_err(|e| format!("failed to attach site font assets: {e}"))?;

    let policy = build_site_policy()?;
    Ok((linked, policy))
}

/// Builds the authentic `wodget.dev` header chrome HTML so the site app renders
/// its top navigation bar cleanly in both WASM-Actor and Classic JS+SES modes.
pub fn site_header_html(base_path: &str) -> String {
    let mark = "<svg class=\"mark\" viewBox=\"0 0 32 32\" aria-hidden=\"true\" focusable=\"false\"><path class=\"mark-frame\" d=\"M28 12V9a5 5 0 0 0-5-5H9a5 5 0 0 0-5 5v14a5 5 0 0 0 5 5h14a5 5 0 0 0 5-5v-3\"/><circle class=\"mark-grant\" cx=\"23\" cy=\"16\" r=\"3.4\"/></svg>";
    format!(
        "<header class=\"site-header\"><div class=\"header-inner\"><a class=\"brand\" href=\"{base_path}\">{mark}<span>Wodget</span></a><span class=\"version\">v0.1.0</span><nav class=\"site-nav\" aria-label=\"Primary\"><a href=\"{base_path}\">Home</a><a href=\"{base_path}components\">Components</a><a href=\"{base_path}playground\">Playground</a></nav></div></header>"
    )
}

// =============================================================================
// Live Rust `/site-api/*` compiler endpoints (`compile_program`, `run_program`,
// `describe_contract`) using the real `wodget` compiler APIs.
// =============================================================================

fn diag_to_problem(diag: &Diagnostic, index: usize) -> Value {
    json!({
        "id": index,
        "code": diag.code,
        "message": diag.message,
        "file": diag.source.as_deref().unwrap_or("app.wodget"),
        "line": diag.line,
        "column": diag.column,
    })
}

fn extract_sources(val: &Value) -> Result<BTreeMap<String, String>, String> {
    let source = val
        .get("source")
        .and_then(Value::as_str)
        .ok_or_else(|| "missing source field".to_owned())?;
    let mut map = BTreeMap::new();
    map.insert("app.wodget".to_owned(), source.to_owned());
    if let Some(mods) = val.get("modules").and_then(Value::as_array) {
        for m in mods {
            let p = m
                .get("path")
                .and_then(Value::as_str)
                .ok_or_else(|| "module missing path".to_owned())?;
            let t = m
                .get("text")
                .and_then(Value::as_str)
                .ok_or_else(|| "module missing text".to_owned())?;
            let resolved = modules::resolve_path("", &format!("./{p}"))
                .map_err(|e| format!("invalid module path {p}: {e}"))?;
            map.insert(resolved, t.to_owned());
        }
    }
    Ok(map)
}

pub fn handle_compile_program(body: &[u8]) -> Value {
    let Ok(req) = serde_json::from_slice::<Value>(body) else {
        return json!({
            "ok": false,
            "problems": [{ "id": 0, "code": "REQUEST_FORMAT", "message": "Invalid JSON body", "file": "app.wodget", "line": 0, "column": 0 }],
            "outputs": [],
            "flow_status": "not_reached",
            "rules": []
        });
    };
    let sources = match extract_sources(&req) {
        Ok(s) => s,
        Err(msg) => {
            return json!({
                "ok": false,
                "problems": [{ "id": 0, "code": "REQUEST_FORMAT", "message": msg, "file": "app.wodget", "line": 0, "column": 0 }],
                "outputs": [],
                "flow_status": "not_reached",
                "rules": []
            });
        }
    };
    let policy_str = req.get("policy").and_then(Value::as_str).unwrap_or("");
    let contract_str = req
        .get("contract")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();

    CompilerLimits::default().run(|| {
        let policy = match WodgetPolicy::from_json(policy_str) {
            Ok(p) => p,
            Err(d) => {
                return json!({
                    "ok": false,
                    "problems": [diag_to_problem(&d, 0)],
                    "outputs": [],
                    "flow_status": "not_reached",
                    "rules": []
                });
            }
        };
        let contract = if contract_str.is_empty() {
            None
        } else {
            match Contract::from_boundary(Some(contract_str)) {
                Ok(c) => Some(c),
                Err(e) => {
                    return json!({
                        "ok": false,
                        "problems": [{ "id": 0, "code": e.code.name(), "message": e.to_string(), "file": "flow.contract.json", "line": 0, "column": 0 }],
                        "outputs": [],
                        "flow_status": "not_reached",
                        "rules": []
                    });
                }
            }
        };
        let linked = match modules::link("app.wodget", &sources)
            .and_then(|l| l.with_asset_snapshots(&BTreeMap::new()))
        {
            Ok(l) => l,
            Err(d) => {
                return json!({
                    "ok": false,
                    "problems": [diag_to_problem(&d, 0)],
                    "outputs": [],
                    "flow_status": "not_reached",
                    "rules": []
                });
            }
        };

        let (flow_status, rules): (String, Vec<Value>) = match &contract {
            None => ("not_requested".to_owned(), Vec::new()),
            Some(c) => match linked.check_profile_with_contract(
                &policy,
                Profile::Legacy,
                ContractOptions::new(c),
            ) {
                Ok(checked) => (
                    checked
                        .flow_contract()
                        .status
                        .map_or("failed", |s| s.name())
                        .to_owned(),
                    checked
                        .flow_contract()
                        .rules
                        .iter()
                        .map(|r| json!({ "id": r.id, "status": r.status.name() }))
                        .collect(),
                ),
                Err(failure) => {
                    let (probs, f_status, f_rules) = match failure.report {
                        Some(report) => (
                            report
                                .diagnostics
                                .iter()
                                .enumerate()
                                .map(|(i, d)| diag_to_problem(d, i))
                                .collect::<Vec<_>>(),
                            report.status.map_or("failed", |s| s.name()).to_owned(),
                            report
                                .rules
                                .iter()
                                .map(|r| json!({ "id": r.id, "status": r.status.name() }))
                                .collect::<Vec<_>>(),
                        ),
                        None => (
                            vec![diag_to_problem(&failure.diagnostic, 0)],
                            "not_reached".to_owned(),
                            Vec::new(),
                        ),
                    };
                    return json!({
                        "ok": false,
                        "problems": probs,
                        "outputs": [],
                        "flow_status": f_status,
                        "rules": f_rules
                    });
                }
            },
        };

        match linked.compile_profile_at(
            &policy,
            false,
            Profile::Legacy,
            &ApplicationBase::default(),
        ) {
            Ok(artifacts) => {
                let outputs: Vec<String> = artifacts.files.keys().cloned().collect();
                json!({
                    "ok": true,
                    "problems": [],
                    "outputs": outputs,
                    "flow_status": flow_status,
                    "rules": rules
                })
            }
            Err(d) => json!({
                "ok": false,
                "problems": [diag_to_problem(&d, 0)],
                "outputs": [],
                "flow_status": "not_reached",
                "rules": []
            }),
        }
    })
}

fn canonical_json(val: &Value) -> String {
    match val {
        Value::Array(items) => format!(
            "[{}]",
            items
                .iter()
                .map(canonical_json)
                .collect::<Vec<_>>()
                .join(",")
        ),
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            format!(
                "{{{}}}",
                keys.into_iter()
                    .map(|k| format!("{}:{}", json_text(k), canonical_json(&map[k])))
                    .collect::<Vec<_>>()
                    .join(",")
            )
        }
        other => serde_json::to_string(other).unwrap_or_default(),
    }
}

fn make_node_id(base: &str, taken: &mut BTreeSet<String>) -> String {
    let mut id: String = base
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    while !id.is_empty() && !id.as_bytes()[0].is_ascii_alphabetic() {
        id.remove(0);
    }
    if id.is_empty() {
        id = "node".to_owned();
    }
    if id.len() > 120 {
        id.truncate(120);
    }
    let mut candidate = id.clone();
    let mut n = 2usize;
    while !taken.insert(candidate.clone()) {
        candidate = format!("{id}_{n}");
        n += 1;
    }
    candidate
}

fn describe_endpoint(endpoint: &Value) -> (String, String) {
    let kind = endpoint
        .get("kind")
        .and_then(Value::as_str)
        .unwrap_or("unknown");
    match kind {
        "user_input" => {
            let input = endpoint.get("input").and_then(Value::as_str).unwrap_or("");
            let name = input.rsplit('/').next().unwrap_or(input).to_owned();
            (name, format!("typed at {input}"))
        }
        "capability_result" => {
            let cap = endpoint
                .get("capability")
                .and_then(Value::as_str)
                .unwrap_or("");
            (cap.to_owned(), format!("result of {cap}"))
        }
        "capability_argument" => {
            let cap = endpoint
                .get("capability")
                .and_then(Value::as_str)
                .unwrap_or("");
            (cap.to_owned(), format!("argument of {cap}"))
        }
        "host_effect" => {
            let ef = endpoint.get("effect").and_then(Value::as_str).unwrap_or("");
            (ef.to_owned(), format!("host effect {ef}"))
        }
        other => (other.to_owned(), "unknown endpoint".to_owned()),
    }
}

pub fn handle_describe_contract(body: &[u8]) -> Value {
    let Ok(req) = serde_json::from_slice::<Value>(body) else {
        return json!({
            "ok": false,
            "problems": [{ "id": 0, "code": "REQUEST_FORMAT", "message": "Invalid JSON body", "file": "flow.contract.json", "line": 0, "column": 0 }],
            "sources": [],
            "sinks": [],
            "rules": []
        });
    };
    let sources = match extract_sources(&req) {
        Ok(s) => s,
        Err(msg) => {
            return json!({
                "ok": false,
                "problems": [{ "id": 0, "code": "REQUEST_FORMAT", "message": msg, "file": "flow.contract.json", "line": 0, "column": 0 }],
                "sources": [],
                "sinks": [],
                "rules": []
            });
        }
    };
    let contract_text = req.get("contract").and_then(Value::as_str).unwrap_or("");

    CompilerLimits::default().run(|| {
        let mut program = match modules::link("app.wodget", &sources) {
            Ok(linked) => linked.program,
            Err(d) => {
                return json!({
                    "ok": false,
                    "problems": [diag_to_problem(&d, 0)],
                    "sources": [],
                    "sinks": [],
                    "rules": []
                });
            }
        };
        let declared = match sites::collect(&mut program) {
            Ok(d) => d,
            Err(d) => {
                return json!({
                    "ok": false,
                    "problems": [diag_to_problem(&d, 0)],
                    "sources": [],
                    "sinks": [],
                    "rules": []
                });
            }
        };

        let mut cand_sources = Vec::new();
        let mut cand_sinks = Vec::new();
        for input in declared.declared().keys() {
            cand_sources.push(json!({ "kind": "user_input", "input": input, "field_path": [] }));
        }
        let mut caps: Vec<(String, &str)> = program
            .capabilities
            .iter()
            .map(|c| (c.name.clone(), "write"))
            .collect();
        caps.extend(program.operations.iter().map(|op| {
            let k = match op.kind {
                OperationKind::View => "view",
                OperationKind::Query => "query",
                OperationKind::Mutation => "mutation",
                OperationKind::Stream => "stream",
            };
            (op.name.clone(), k)
        }));
        caps.sort_by(|a, b| a.0.cmp(&b.0));
        for (name, kind) in caps {
            if kind == "view" {
                continue;
            }
            if kind != "write" {
                cand_sources.push(
                    json!({ "kind": "capability_result", "capability": name, "field_path": [] }),
                );
            }
            cand_sinks.push(
                json!({ "kind": "capability_argument", "capability": name, "field_path": [] }),
            );
        }

        let contract_val = if contract_text.trim().is_empty() {
            json!({ "nodes": [], "edges": [] })
        } else {
            match serde_json::from_str::<Value>(contract_text) {
                Ok(v) if v.get("nodes").is_some_and(Value::is_array)
                    && v.get("edges").is_some_and(Value::is_array) =>
                {
                    v
                }
                Ok(_) => {
                    return json!({
                        "ok": false,
                        "problems": [{ "id": 0, "code": "FLOW_CONTRACT_INVALID", "message": "The contract needs a nodes list and an edges list.", "file": "flow.contract.json", "line": 0, "column": 0 }],
                        "sources": [],
                        "sinks": [],
                        "rules": []
                    });
                }
                Err(e) => {
                    return json!({
                        "ok": false,
                        "problems": [{ "id": 0, "code": "JSON", "message": format!("Invalid JSON: {e}"), "file": "flow.contract.json", "line": 0, "column": 0 }],
                        "sources": [],
                        "sinks": [],
                        "rules": []
                    });
                }
            }
        };

        let mut taken = BTreeSet::new();
        let mut seen_keys = BTreeSet::new();
        let mut out_sources = Vec::new();
        let mut out_sinks = Vec::new();

        if let Some(nodes) = contract_val.get("nodes").and_then(Value::as_array) {
            for node in nodes {
                let Some(role) = node.get("kind").and_then(Value::as_str) else {
                    continue;
                };
                if role != "source" && role != "sink" {
                    continue;
                }
                let Some(id) = node.get("id").and_then(Value::as_str) else {
                    continue;
                };
                let Some(ep) = node.get("endpoint") else {
                    continue;
                };
                let c_ep = canonical_json(ep);
                let key = format!("{role} {c_ep}");
                if !seen_keys.insert(key) || !taken.insert(id.to_owned()) {
                    continue;
                }
                let pool = if role == "source" {
                    &cand_sources
                } else {
                    &cand_sinks
                };
                let known = pool.iter().any(|c| canonical_json(c) == c_ep);
                let (name, detail) = describe_endpoint(ep);
                let rec = json!({
                    "id": id,
                    "role": role,
                    "kind": ep.get("kind").and_then(Value::as_str).unwrap_or(""),
                    "name": name,
                    "detail": detail,
                    "json": serde_json::to_string(ep).unwrap_or_default(),
                    "known": known
                });
                if role == "source" {
                    out_sources.push(rec);
                } else {
                    out_sinks.push(rec);
                }
            }
        }

        for (role, pool, out) in [
            ("source", &cand_sources, &mut out_sources),
            ("sink", &cand_sinks, &mut out_sinks),
        ] {
            for ep in pool {
                let c_ep = canonical_json(ep);
                let key = format!("{role} {c_ep}");
                if !seen_keys.insert(key) {
                    continue;
                }
                let (name, detail) = describe_endpoint(ep);
                let ep_kind = ep.get("kind").and_then(Value::as_str).unwrap_or("");
                let suffix = if ep_kind == "user_input" {
                    ""
                } else if role == "source" {
                    "_result"
                } else {
                    "_argument"
                };
                let id = make_node_id(&format!("{name}{suffix}"), &mut taken);
                out.push(json!({
                    "id": id,
                    "role": role,
                    "kind": ep_kind,
                    "name": name,
                    "detail": detail,
                    "json": serde_json::to_string(ep).unwrap_or_default(),
                    "known": true
                }));
            }
        }

        let rules: Vec<Value> = contract_val
            .get("edges")
            .and_then(Value::as_array)
            .map(|edges| {
                edges
                    .iter()
                    .enumerate()
                    .map(|(i, edge)| {
                        json!({
                            "key": format!("r{i}"),
                            "id": edge.get("id").and_then(Value::as_str).unwrap_or(""),
                            "source": edge.get("from").and_then(Value::as_str).unwrap_or(""),
                            "sink": edge.get("to").and_then(Value::as_str).unwrap_or(""),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();

        json!({
            "ok": true,
            "problems": [],
            "sources": out_sources,
            "sinks": out_sinks,
            "rules": rules
        })
    })
}
