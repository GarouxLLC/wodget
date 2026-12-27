use serde_json::json;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct StagedWorkload {
    pub id: String,
    pub source: PathBuf,
    pub policy: PathBuf,
    pub contract: Option<PathBuf>,
    pub root: Option<PathBuf>,
    pub profile: Option<String>,
    pub expect_failure_code: Option<String>,
}

fn read_lf(path: &Path) -> Result<String, String> {
    fs::read_to_string(path)
        .map(|s| s.replace("\r\n", "\n"))
        .map_err(|e| format!("read {}: {e}", path.display()))
}

fn json_text(s: &str) -> String {
    serde_json::to_string(s).expect("json string")
}

/// Stage `wodget-site` (`site/app/app.wodget`) into `dest_dir`.
pub fn stage_wodget_site(repo_root: &Path, dest_dir: &Path) -> Result<StagedWorkload, String> {
    fs::create_dir_all(dest_dir).map_err(|e| format!("mkdir {}: {e}", dest_dir.display()))?;

    for file in [
        "app.wodget",
        "types.wodget",
        "flow.wodget",
        "contract.wodget",
    ] {
        let src = repo_root.join("site/app").join(file);
        let text = read_lf(&src)?;
        fs::write(dest_dir.join(file), text).map_err(|e| format!("write {file}: {e}"))?;
    }

    let mut lib_modules = BTreeMap::new();
    for dir in ["libraries/ui", "examples/components"] {
        let full_dir = repo_root.join(dir);
        let target_dir = dest_dir.join(dir);
        fs::create_dir_all(&target_dir)
            .map_err(|e| format!("mkdir {}: {e}", target_dir.display()))?;
        for entry in fs::read_dir(&full_dir)
            .map_err(|e| format!("read_dir {}: {e}", full_dir.display()))?
            .flatten()
        {
            let path = entry.path();
            if path.is_file()
                && let Some(name) = path.file_name().and_then(|n| n.to_str())
                && (name.ends_with(".ifc") || name.ends_with(".wodget"))
            {
                let text = read_lf(&path)?;
                fs::write(target_dir.join(name), &text)
                    .map_err(|e| format!("write {dir}/{name}: {e}"))?;
                lib_modules.insert(format!("{dir}/{name}"), text);
            }
        }
    }

    let asset_target = dest_dir.join("examples/components/assets");
    fs::create_dir_all(&asset_target)
        .map_err(|e| format!("mkdir {}: {e}", asset_target.display()))?;
    for font in [
        "Outfit-Regular.ttf",
        "Outfit-Medium.ttf",
        "Outfit-SemiBold.ttf",
        "OFL.txt",
    ] {
        let bytes = fs::read(repo_root.join("examples/components/assets").join(font))
            .map_err(|e| format!("read font {font}: {e}"))?;
        fs::write(asset_target.join(font), bytes).map_err(|e| format!("write font {font}: {e}"))?;
    }

    let hello_source = read_lf(&repo_root.join("examples/hello-world/app.wodget"))?;
    let hello_policy = read_lf(&repo_root.join("examples/hello-world/policy.json"))?;
    let hello_contract = read_lf(&repo_root.join("examples/hello-world/flow.contract.json"))?;
    let pii_source = read_lf(&repo_root.join("examples/pii-flow/app.wodget"))?;
    let pii_policy = read_lf(&repo_root.join("examples/pii-flow/policy.json"))?;
    let pii_contract = read_lf(&repo_root.join("examples/pii-flow/flow.contract.json"))?;
    let dev_source = read_lf(&repo_root.join("examples/developer-guide/app.wodget"))?;
    let dev_policy = read_lf(&repo_root.join("examples/developer-guide/policy.json"))?;
    let dev_contract = read_lf(&repo_root.join("examples/developer-guide/flow.contract.json"))?;
    let dev_panel = read_lf(&repo_root.join("examples/developer-guide/ui/panel.wodget"))?;

    let examples_code = [
        format!(
            "PlaygroundExample {{ key: \"hello-world\", name: \"Hello World\", summary: \"Hello\", source: {}, policy: {}, contract: {}, modules: [] }}",
            json_text(&hello_source),
            json_text(&hello_policy),
            json_text(&hello_contract),
        ),
        format!(
            "PlaygroundExample {{ key: \"benefits-intake\", name: \"Benefits intake\", summary: \"PII\", source: {}, policy: {}, contract: {}, modules: [] }}",
            json_text(&pii_source),
            json_text(&pii_policy),
            json_text(&pii_contract),
        ),
        format!(
            "PlaygroundExample {{ key: \"notebook\", name: \"Notebook\", summary: \"Notebook\", source: {}, policy: {}, contract: {}, modules: [SourceFile {{ path: \"ui/panel.wodget\", text: {} }}] }}",
            json_text(&dev_source),
            json_text(&dev_policy),
            json_text(&dev_contract),
            json_text(&dev_panel),
        ),
    ];

    let components = [
        ("disclosure", "Disclosure", "libraries/ui/disclosure.ifc"),
        ("form-field", "FormField", "libraries/ui/form-field.ifc"),
        ("tabs", "Tabs", "libraries/ui/tabs.ifc"),
        ("listbox", "Listbox", "libraries/ui/listbox.ifc"),
        ("menu-button", "MenuButton", "libraries/ui/menu-button.ifc"),
        ("combobox", "Combobox", "libraries/ui/combobox.ifc"),
        ("notices", "Notices", "libraries/ui/notices.ifc"),
        (
            "selection-toolbar",
            "SelectionToolbar",
            "libraries/ui/selection-toolbar.ifc",
        ),
        (
            "document-outline",
            "DocumentOutline",
            "libraries/ui/document-outline.ifc",
        ),
        ("split-pane", "SplitPane", "libraries/ui/split-pane.ifc"),
        (
            "comment-composer",
            "CommentComposer",
            "libraries/ui/comment-composer.ifc",
        ),
        (
            "anchored-popover",
            "AnchoredPopover",
            "libraries/ui/anchored-popover.ifc",
        ),
    ];
    let mut docs_code = Vec::new();
    for (key, name, module) in components {
        let demo_file = format!("examples/components/{key}.wodget");
        let demo_src = lib_modules.get(&demo_file).cloned().unwrap_or_default();
        docs_code.push(format!(
            "ComponentDoc {{ key: {}, name: {}, generics: \"\", module: {}, summary: \"Component\", source_url: \"\", demo_file: {}, usage: {}, usage_url: \"\", members: [] }}",
            json_text(key),
            json_text(name),
            json_text(module),
            json_text(&demo_file),
            json_text(demo_src.trim_end()),
        ));
    }

    let content = format!(
        "module {{\n  import {{\n    ComponentDoc,\n    ComponentMember,\n    FlowChecks,\n    PlaygroundExample,\n    SourceFile\n  }} from \"./types.wodget\";\n  export fn version() -> text = \"0.1.0\";\n  export fn hello_source() -> text = {};\n  export fn hello_policy() -> text = {};\n  export fn hello_contract() -> text = {};\n  export fn hello_check() -> text = \"Admitted; flow contract checked.\";\n  export fn flow_checks() -> FlowChecks = FlowChecks {{ written: \"checked\", value: \"rejected\", control: \"rejected\" }};\n  export fn has_repository() -> bool = false;\n  export fn hello_source_url() -> text = \"\";\n  export fn browser_compiler_url() -> text = \"\";\n  export fn component_docs() -> list<ComponentDoc> = [{}];\n  export fn playground_examples() -> list<PlaygroundExample> = [{}];\n  export fn default_example() -> PlaygroundExample = value_or(item_at(playground_examples(), 0), PlaygroundExample {{ key: \"\", name: \"\", summary: \"\", source: \"\", policy: \"\", contract: \"\", modules: [] }});\n  export fn error_codes() -> list<text> = [];\n}}\n",
        json_text(&hello_source),
        json_text(&hello_policy),
        json_text(&hello_contract),
        docs_code.join(", "),
        examples_code.join(", "),
    );
    fs::write(dest_dir.join("content.wodget"), content)
        .map_err(|e| format!("write content.wodget: {e}"))?;

    let record = |name: &str| json!({ "record": format!("M$types.wodget::{name}") });
    let focus = |name: &str| json!({ "record": format!("M$libraries/ui/focus.ifc::{name}") });
    let routes = json!({
        "Home": { "path": "/" },
        "Playground": { "path": "/playground", "query": { "example": "example" } },
        "Components": { "path": "/components" },
        "Component": { "path": "/component/:name" },
        "Guide": { "path": "/docs" },
        "GetStarted": { "path": "/docs/setup" },
        "Why": { "path": "/why" },
        "Errors": { "path": "/errors" },
        "ErrorCode": { "path": "/errors/:code" }
    });
    let policy_val = json!({
        "schema_version": 3,
        "data": {},
        "capabilities": {},
        "scalars": {
            "M$libraries/ui/focus.ifc::FocusStatus": { "kind": "enum", "values": ["focused", "not_mounted", "not_focusable", "blocked_by_modal"] },
            "M$libraries/ui/focus.ifc::FocusError": { "kind": "enum", "values": ["denied", "unsupported", "invalid_input", "stale_owner", "stale_handle", "limit_exceeded", "busy", "io_failure", "activation_required", "unknown_completion"] },
            "M$libraries/ui/focus.ifc::FocusRetry": { "kind": "enum", "values": ["never", "explicit", "reconcile"] },
            "M$libraries/ui/focus.ifc::FocusMessage": { "kind": "text", "max_utf8_bytes": 512 }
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
            "M$libraries/ui/focus.ifc::FocusProblem": { "code": focus("FocusError"), "retry": focus("FocusRetry"), "message": focus("FocusMessage") },
            "M$libraries/ui/focus.ifc::FocusInput": { "target": { "elementref": "focusable" }, "prevent_scroll": "bool" }
        },
        "unions": {
            "M$types.wodget::Route": {
                "Home": null,
                "Playground": record("PlaygroundQuery"),
                "Components": null,
                "Component": record("ComponentName"),
                "Guide": null,
                "GetStarted": null,
                "Why": null,
                "Errors": null,
                "ErrorCode": record("ErrorName")
            },
            "M$libraries/ui/focus.ifc::FocusReply": { "Ok": focus("FocusStatus"), "Error": focus("FocusProblem") }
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
    fs::write(
        dest_dir.join("policy.json"),
        serde_json::to_string_pretty(&policy_val).unwrap(),
    )
    .map_err(|e| format!("write site policy.json: {e}"))?;

    Ok(StagedWorkload {
        id: "wodget-site".to_owned(),
        source: dest_dir.join("app.wodget"),
        policy: dest_dir.join("policy.json"),
        contract: None,
        root: Some(dest_dir.to_path_buf()),
        profile: Some("web-uix-1".to_owned()),
        expect_failure_code: None,
    })
}

/// Parametric actor-count scaling sweep: N actors in a sparse ring (N stores, N relays).
pub fn generate_actor_sweep_sparse(
    dest_dir: &Path,
    actors: usize,
) -> Result<StagedWorkload, String> {
    fs::create_dir_all(dest_dir).map_err(|e| e.to_string())?;
    let mut src = format!("app \"Actor Sweep Sparse {actors}\" {{\n  layout workspace;\n");
    let mut data_pol = serde_json::Map::new();
    let mut caps_pol = serde_json::Map::new();
    let mut actors_pol = serde_json::Map::new();

    for i in 0..actors {
        src.push_str(&format!("  data s{i} {{ v: number = 0; }}\n"));
        src.push_str(&format!("  capability set_{i} writes s{i}.v;\n"));
        data_pol.insert(format!("s{i}"), json!({ "fields": { "v": "number" } }));
        caps_pol.insert(
            format!("set_{i}"),
            json!({ "store": format!("s{i}"), "field": "v" }),
        );
    }
    for i in 0..actors {
        let next = (i + 1) % actors;
        src.push_str(&format!(
            "  actor a{i} {{\n    reads s{next};\n    uses set_{i};\n    state clicks: number = 0;\n    action bump() {{ set clicks = clicks + 1; invoke set_{i}(s{next}.v + 1); }}\n    view {{ <div class=\"actor-a{i}\"><span class=\"val\">{{s{next}.v}}</span><button id=\"btn_{i}\" on:click={{bump()}}>+</button></div> }}\n  }}\n"
        ));
        actors_pol.insert(
            format!("a{i}"),
            json!({ "reads": [format!("s{next}")], "uses": [format!("set_{i}")] }),
        );
    }
    src.push_str("}\n");

    let policy = json!({
        "schema_version": 3,
        "data": data_pol,
        "capabilities": caps_pol,
        "records": {},
        "providers": {},
        "operations": {},
        "actors": actors_pol,
    });
    fs::write(dest_dir.join("app.wodget"), src).map_err(|e| e.to_string())?;
    fs::write(
        dest_dir.join("policy.json"),
        serde_json::to_string_pretty(&policy).unwrap(),
    )
    .map_err(|e| e.to_string())?;

    Ok(StagedWorkload {
        id: format!("sweep_sparse_{actors}a"),
        source: dest_dir.join("app.wodget"),
        policy: dest_dir.join("policy.json"),
        contract: None,
        root: None,
        profile: None,
        expect_failure_code: None,
    })
}

/// Parametric actor-count dense relay workload: 1 writer + (N-1) readers (or N writers x N readers when N <= 32).
pub fn generate_actor_sweep_dense(
    dest_dir: &Path,
    actors: usize,
) -> Result<StagedWorkload, String> {
    fs::create_dir_all(dest_dir).map_err(|e| e.to_string())?;
    let mut src = format!("app \"Actor Sweep Dense {actors}\" {{\n  layout workspace;\n");
    src.push_str("  data shared { v: number = 0; }\n");
    src.push_str("  capability set_v writes shared.v;\n");
    let mut actors_pol = serde_json::Map::new();
    for i in 0..actors {
        src.push_str(&format!(
            "  actor a{i} {{\n    reads shared;\n    uses set_v;\n    action bump() {{ invoke set_v(shared.v + 1); }}\n    view {{ <div><span>{{shared.v}}</span><button id=\"btn_{i}\" on:click={{bump()}}>+</button></div> }}\n  }}\n"
        ));
        actors_pol.insert(
            format!("a{i}"),
            json!({ "reads": ["shared"], "uses": ["set_v"] }),
        );
    }
    src.push_str("}\n");

    let policy = json!({
        "schema_version": 3,
        "data": { "shared": { "fields": { "v": "number" } } },
        "capabilities": { "set_v": { "store": "shared", "field": "v" } },
        "records": {},
        "providers": {},
        "operations": {},
        "actors": actors_pol,
    });
    fs::write(dest_dir.join("app.wodget"), src).map_err(|e| e.to_string())?;
    fs::write(
        dest_dir.join("policy.json"),
        serde_json::to_string_pretty(&policy).unwrap(),
    )
    .map_err(|e| e.to_string())?;

    Ok(StagedWorkload {
        id: format!("sweep_dense_{actors}a"),
        source: dest_dir.join("app.wodget"),
        policy: dest_dir.join("policy.json"),
        contract: None,
        root: None,
        profile: None,
        expect_failure_code: None,
    })
}

/// Mixed core/document profile: 1 document actor + (actors - 1) core actors.
pub fn generate_mixed_doc_core(dest_dir: &Path, actors: usize) -> Result<StagedWorkload, String> {
    fs::create_dir_all(dest_dir).map_err(|e| e.to_string())?;
    let mut src = format!(
        "app \"Mixed Doc Core {actors}\" {{\n  layout workspace;\n  data shared {{ v: number = 0; }}\n  capability set_v writes shared.v;\n  actor doc_actor {{\n    reads shared;\n    uses set_v;\n    state note: option<document> = null;\n    action bump() {{ invoke set_v(shared.v + 1); }}\n    view {{ <div><span>{{shared.v}}</span><button on:click={{bump()}}>+</button></div> }}\n  }}\n"
    );
    let mut actors_pol = serde_json::Map::new();
    actors_pol.insert(
        "doc_actor".to_owned(),
        json!({ "reads": ["shared"], "uses": ["set_v"] }),
    );
    for i in 1..actors {
        src.push_str(&format!(
            "  actor core_{i} {{\n    reads shared;\n    view {{ <div><span>{{shared.v}}</span></div> }}\n  }}\n"
        ));
        actors_pol.insert(
            format!("core_{i}"),
            json!({ "reads": ["shared"], "uses": [] }),
        );
    }
    src.push_str("}\n");

    let policy = json!({
        "schema_version": 3,
        "data": { "shared": { "fields": { "v": "number" } } },
        "capabilities": { "set_v": { "store": "shared", "field": "v" } },
        "records": {},
        "providers": {},
        "operations": {},
        "actors": actors_pol,
    });
    fs::write(dest_dir.join("app.wodget"), src).map_err(|e| e.to_string())?;
    fs::write(
        dest_dir.join("policy.json"),
        serde_json::to_string_pretty(&policy).unwrap(),
    )
    .map_err(|e| e.to_string())?;

    Ok(StagedWorkload {
        id: format!("mixed_doc_core_{actors}a"),
        source: dest_dir.join("app.wodget"),
        policy: dest_dir.join("policy.json"),
        contract: None,
        root: None,
        profile: Some("web-uix-1".to_owned()),
        expect_failure_code: None,
    })
}

/// Interactive multi-actor SSR + Browser app (writer + reader + bystander) for real Chromium benchmarks.
pub fn generate_browser_interactive_app(dest_dir: &Path) -> Result<StagedWorkload, String> {
    fs::create_dir_all(dest_dir).map_err(|e| e.to_string())?;
    let src = r#"app "Phase 4.5 Interactive Bench" {
  layout workspace {
    <main class="bench-shell">
      <section class="writer-pane"><actor-slot name="writer_slot" /></section>
      <section class="reader-pane"><actor-slot name="reader_slot" /></section>
      <section class="bystander-pane"><actor-slot name="bystander_slot" /></section>
    </main>
  }

  record Empty {}
  record BootPayload { theme: text; count: number; }
  record NoteList { items: list<text>; version: number; }
  record SaveNoteReq { label: text; }
  record SaveNoteRes { ok: bool; }

  data shared {
    theme: text = "light";
    count: number = 0;
  }

  capability set_theme writes shared.theme;
  capability set_count writes shared.count;
  capability load_boot query(Empty) -> BootPayload;
  capability list_notes query(Empty) -> NoteList;
  capability save_note mutation(SaveNoteReq) -> SaveNoteRes invalidates list_notes;

  actor writer {
    uses load_boot, save_note, set_theme, set_count;
    reads shared;
    state saved_clicks: number = 0;
    resource boot: BootPayload = load_boot(Empty {});

    action bump_shared() {
      invoke set_theme("dark");
      invoke set_count(shared.count + 1);
      set saved_clicks = saved_clicks + 1;
    }

    action add_note() {
      await save_note(SaveNoteReq { label: "bench" });
    }

    view in writer_slot {
      <div id="writer-root">
        <span id="writer-count">{shared.count}</span>
        <span id="writer-clicks">{saved_clicks}</span>
        <span id="writer-boot">{#if has_value(boot.data)}{value_or(boot.data, BootPayload { theme: "none", count: 0 }).theme}{:else}loading{/if}</span>
        <button id="btn-bump" on:click={bump_shared()}>Bump</button>
        <button id="btn-save" on:click={add_note()}>Save</button>
      </div>
    }
  }

  actor reader {
    uses list_notes;
    reads shared;
    resource notes: NoteList = list_notes(Empty {});

    view in reader_slot {
      <div id="reader-root">
        <span id="reader-theme">{shared.theme}</span>
        <span id="reader-count">{shared.count}</span>
        <span id="reader-notes-ver">{#if has_value(notes.data)}{value_or(notes.data, NoteList { items: [], version: 0 }).version}{:else}0{/if}</span>
      </div>
    }
  }

  actor bystander {
    state local_n: number = 0;
    action inc() { set local_n = local_n + 1; }
    view in bystander_slot {
      <div id="bystander-root">
        <span id="bystander-val">{local_n}</span>
        <button id="btn-bystander" on:click={inc()}>Local</button>
      </div>
    }
  }
}
"#;

    let policy = json!({
        "schema_version": 3,
        "data": { "shared": { "fields": { "theme": "text", "count": "number" } } },
        "capabilities": {
            "set_theme": { "store": "shared", "field": "theme" },
            "set_count": { "store": "shared", "field": "count" }
        },
        "records": {
            "Empty": {},
            "BootPayload": { "theme": "text", "count": "number" },
            "NoteList": { "items": { "list": "text" }, "version": "number" },
            "SaveNoteReq": { "label": "text" },
            "SaveNoteRes": { "ok": "bool" }
        },
        "providers": {
            "p_boot": { "transport": "json", "path": "/api/load_boot" },
            "p_notes": { "transport": "json", "path": "/api/list_notes" },
            "p_save": { "transport": "json", "path": "/api/save_note" }
        },
        "operations": {
            "load_boot": { "kind": "query", "input": { "record": "Empty" }, "output": { "record": "BootPayload" }, "binding": "p_boot" },
            "list_notes": { "kind": "query", "input": { "record": "Empty" }, "output": { "record": "NoteList" }, "binding": "p_notes" },
            "save_note": { "kind": "mutation", "input": { "record": "SaveNoteReq" }, "output": { "record": "SaveNoteRes" }, "binding": "p_save", "invalidates": [{ "queries": ["list_notes"] }] }
        },
        "actors": {
            "writer": { "reads": ["shared"], "uses": ["load_boot", "save_note", "set_theme", "set_count"] },
            "reader": { "reads": ["shared"], "uses": ["list_notes"] },
            "bystander": { "reads": [], "uses": [] }
        }
    });

    fs::write(dest_dir.join("app.wodget"), src).map_err(|e| e.to_string())?;
    fs::write(
        dest_dir.join("policy.json"),
        serde_json::to_string_pretty(&policy).unwrap(),
    )
    .map_err(|e| e.to_string())?;

    Ok(StagedWorkload {
        id: "browser_interactive_3a".to_owned(),
        source: dest_dir.join("app.wodget"),
        policy: dest_dir.join("policy.json"),
        contract: None,
        root: None,
        profile: None,
        expect_failure_code: None,
    })
}

/// Parametric list workload (N rendered list items + all-row tick + unrelated-field tick)
/// for Recovery Plan §3.4 (20 / 200 / 1,000 rows).
pub fn generate_list_scaling_app(
    dest_dir: &Path,
    row_count: usize,
) -> Result<StagedWorkload, String> {
    fs::create_dir_all(dest_dir).map_err(|e| e.to_string())?;
    let mut rows = Vec::with_capacity(row_count);
    for i in 0..row_count {
        rows.push(format!("\"row_{i}\""));
    }
    let src = format!(
        r#"app "List Scaling {row_count}" {{
  layout workspace;
  actor list_actor {{
    state tick: number = 0;
    state unrelated: number = 0;
    state rows: list<text> = [{items}];
    action bump() {{ set tick = tick + 1; }}
    action bump_unrelated() {{ set unrelated = unrelated + 1; }}
    view {{
      <div id="list-root">
        <span id="list-tick">{{tick}}</span>
        <span id="unrelated-tick">{{unrelated}}</span>
        <button id="btn-list-tick" on:click={{bump()}}>Tick</button>
        <button id="btn-unrelated-tick" on:click={{bump_unrelated()}}>Unrelated</button>
        <ul>
          {{#each rows as item key item}}
            <li><span>{{item}}</span><span>{{tick}}</span></li>
          {{/each}}
        </ul>
      </div>
    }}
  }}
}}
"#,
        items = rows.join(", ")
    );
    let policy = json!({
        "schema_version": 3,
        "data": {},
        "capabilities": {},
        "records": {},
        "providers": {},
        "operations": {},
        "actors": { "list_actor": { "reads": [], "uses": [] } }
    });
    fs::write(dest_dir.join("app.wodget"), src).map_err(|e| e.to_string())?;
    fs::write(
        dest_dir.join("policy.json"),
        serde_json::to_string_pretty(&policy).unwrap(),
    )
    .map_err(|e| e.to_string())?;
    Ok(StagedWorkload {
        id: format!("list_scale_{row_count}"),
        source: dest_dir.join("app.wodget"),
        policy: dest_dir.join("policy.json"),
        contract: None,
        root: None,
        profile: None,
        expect_failure_code: None,
    })
}

/// Long list workload (200 rendered list items + interactive toggle) for Chromium & compiler benchmarks.
pub fn generate_long_list_app(dest_dir: &Path) -> Result<StagedWorkload, String> {
    fs::create_dir_all(dest_dir).map_err(|e| e.to_string())?;
    let mut rows = Vec::new();
    for i in 0..200 {
        rows.push(format!("\"row_{i}\""));
    }
    let src = format!(
        r#"app "Long List Bench" {{
  layout workspace;
  actor list_actor {{
    state tick: number = 0;
    state rows: list<text> = [{items}];
    action bump() {{ set tick = tick + 1; }}
    view {{
      <div id="list-root">
        <span id="list-tick">{{tick}}</span>
        <button id="btn-list-tick" on:click={{bump()}}>Tick</button>
        <ul>
          {{#each rows as item key item}}
            <li><span>{{item}}</span><span>{{tick}}</span></li>
          {{/each}}
        </ul>
      </div>
    }}
  }}
}}
"#,
        items = rows.join(", ")
    );
    let policy = json!({
        "schema_version": 3,
        "data": {},
        "capabilities": {},
        "records": {},
        "providers": {},
        "operations": {},
        "actors": { "list_actor": { "reads": [], "uses": [] } }
    });
    fs::write(dest_dir.join("app.wodget"), src).map_err(|e| e.to_string())?;
    fs::write(
        dest_dir.join("policy.json"),
        serde_json::to_string_pretty(&policy).unwrap(),
    )
    .map_err(|e| e.to_string())?;
    Ok(StagedWorkload {
        id: "long_list_200".to_owned(),
        source: dest_dir.join("app.wodget"),
        policy: dest_dir.join("policy.json"),
        contract: None,
        root: None,
        profile: None,
        expect_failure_code: None,
    })
}

/// Cancellation storm workload: rapidly updating query param triggers superseding query cancellation.
pub fn generate_cancellation_storm_app(dest_dir: &Path) -> Result<StagedWorkload, String> {
    fs::create_dir_all(dest_dir).map_err(|e| e.to_string())?;
    let src = r#"app "Cancellation Storm Bench" {
  layout workspace;
  record SearchReq { q: number; }
  record SearchRes { seq: number; }
  capability search query(SearchReq) -> SearchRes;
  actor searcher {
    uses search;
    state q: number = 0;
    resource res: SearchRes = search(SearchReq { q: q });
    action next_q() { set q = q + 1; }
    view {
      <div id="cancel-root">
        <span id="cancel-q">{q}</span>
        <span id="cancel-res">{#if has_value(res.data)}{value_or(res.data, SearchRes { seq: 0 }).seq}{:else}0{/if}</span>
        <button id="btn-next-q" on:click={next_q()}>Next</button>
      </div>
    }
  }
}
"#;
    let policy = json!({
        "schema_version": 3,
        "data": {},
        "capabilities": {},
        "records": {
            "SearchReq": { "q": "number" },
            "SearchRes": { "seq": "number" }
        },
        "providers": {
            "p_search": { "transport": "json", "path": "/api/search" }
        },
        "operations": {
            "search": { "kind": "query", "input": { "record": "SearchReq" }, "output": { "record": "SearchRes" }, "binding": "p_search" }
        },
        "actors": { "searcher": { "reads": [], "uses": ["search"] } }
    });
    fs::write(dest_dir.join("app.wodget"), src).map_err(|e| e.to_string())?;
    fs::write(
        dest_dir.join("policy.json"),
        serde_json::to_string_pretty(&policy).unwrap(),
    )
    .map_err(|e| e.to_string())?;
    Ok(StagedWorkload {
        id: "cancellation_storm".to_owned(),
        source: dest_dir.join("app.wodget"),
        policy: dest_dir.join("policy.json"),
        contract: None,
        root: None,
        profile: None,
        expect_failure_code: None,
    })
}

/// Synthetic C1 large schema (120 records, 10 actors, 60 flow-contract endpoints).
pub fn generate_c1_large_schema(dest_dir: &Path) -> Result<StagedWorkload, String> {
    fs::create_dir_all(dest_dir).map_err(|e| e.to_string())?;
    const REC_COUNT: usize = 120;
    const ACTOR_COUNT: usize = 10;

    let mut src = String::from("app \"Synthetic C1 Large Schema\" {\n  layout workspace;\n");
    src.push_str("  record Empty {}\n  record Ack { ok: bool; }\n");

    let mut records_pol = serde_json::Map::new();
    records_pol.insert("Empty".to_owned(), json!({}));
    records_pol.insert("Ack".to_owned(), json!({ "ok": "bool" }));

    for i in (0..REC_COUNT).rev() {
        if i >= 80 {
            src.push_str(&format!(
                "  record Rec{i} {{ f0: text; f1: text; f2: text; f3: text; f4: number; f5: bool; }}\n"
            ));
            records_pol.insert(
                format!("Rec{i}"),
                json!({ "f0": "text", "f1": "text", "f2": "text", "f3": "text", "f4": "number", "f5": "bool" }),
            );
        } else {
            let child = i + 40;
            src.push_str(&format!(
                "  record Rec{i} {{ f0: text; f1: text; f2: text; f3: number; child: option<Rec{child}>; tag: text; }}\n"
            ));
            records_pol.insert(
                format!("Rec{i}"),
                json!({
                    "f0": "text", "f1": "text", "f2": "text", "f3": "number",
                    "child": { "option": { "record": format!("Rec{child}") } },
                    "tag": "text"
                }),
            );
        }
    }

    let mut ops_pol = serde_json::Map::new();
    let mut provs_pol = serde_json::Map::new();
    let mut actors_pol = serde_json::Map::new();

    for a in 0..ACTOR_COUNT {
        let r_idx = a * 3;
        src.push_str(&format!(
            "  capability fetch_{a} query(Empty) -> Rec{r_idx};\n"
        ));
        src.push_str(&format!(
            "  capability send_{a} mutation(Rec{r_idx}) -> Ack;\n"
        ));
        provs_pol.insert(
            format!("p_fetch_{a}"),
            json!({ "transport": "json", "path": format!("/api/fetch/{a}") }),
        );
        provs_pol.insert(
            format!("p_send_{a}"),
            json!({ "transport": "json", "path": format!("/api/send/{a}") }),
        );
        ops_pol.insert(
            format!("fetch_{a}"),
            json!({ "kind": "query", "input": { "record": "Empty" }, "output": { "record": format!("Rec{r_idx}") }, "binding": format!("p_fetch_{a}") }),
        );
        ops_pol.insert(
            format!("send_{a}"),
            json!({ "kind": "mutation", "input": { "record": format!("Rec{r_idx}") }, "output": { "record": "Ack" }, "binding": format!("p_send_{a}") }),
        );
    }

    for a in 0..ACTOR_COUNT {
        let r_idx = a * 3;
        src.push_str(&format!(
            "  actor worker_{a} {{\n    uses fetch_{a}, send_{a};\n    state pub_msg: text = \"ok\";\n    state secret_{a}: text = \"\";\n    resource data_{a}: Rec{r_idx} = fetch_{a}(Empty {{}});\n    action submit_{a}() {{\n      await send_{a}(Rec{r_idx} {{ f0: pub_msg, f1: \"a\", f2: \"b\", f3: 1, child: null, tag: \"t\" }});\n    }}\n    view {{\n      <div>\n        <input type=\"text\" input=\"sec_{a}\" bind:value={{secret_{a}}}>\n        <button on:click={{submit_{a}()}}>Send</button>\n      </div>\n    }}\n  }}\n"
        ));
        actors_pol.insert(
            format!("worker_{a}"),
            json!({ "reads": [], "uses": [format!("fetch_{a}"), format!("send_{a}")] }),
        );
    }
    src.push_str("}\n");

    let policy = json!({
        "schema_version": 3,
        "data": {},
        "capabilities": {},
        "records": records_pol,
        "providers": provs_pol,
        "operations": ops_pol,
        "actors": actors_pol,
    });

    let mut nodes = Vec::new();
    let mut edges = Vec::new();
    for a in 0..ACTOR_COUNT {
        nodes.push(json!({
            "id": format!("src_in_{a}"),
            "kind": "source",
            "endpoint": { "kind": "user_input", "input": format!("actor:worker_{a}/sec_{a}"), "field_path": [] }
        }));
        nodes.push(json!({
            "id": format!("src_d2_{a}"),
            "kind": "source",
            "endpoint": { "kind": "capability_result", "capability": format!("fetch_{a}"), "field_path": ["child", {"variant": "some"}, "f0"] }
        }));
        nodes.push(json!({
            "id": format!("src_d3_{a}"),
            "kind": "source",
            "endpoint": { "kind": "capability_result", "capability": format!("fetch_{a}"), "field_path": ["child", {"variant": "some"}, "child", {"variant": "some"}, "f1"] }
        }));
        nodes.push(json!({
            "id": format!("sink_d0_{a}"),
            "kind": "sink",
            "endpoint": { "kind": "capability_argument", "capability": format!("send_{a}"), "field_path": ["f0"] }
        }));
        nodes.push(json!({
            "id": format!("sink_d2_{a}"),
            "kind": "sink",
            "endpoint": { "kind": "capability_argument", "capability": format!("send_{a}"), "field_path": ["child", {"variant": "some"}, "f1"] }
        }));
        nodes.push(json!({
            "id": format!("sink_d3_{a}"),
            "kind": "sink",
            "endpoint": { "kind": "capability_argument", "capability": format!("send_{a}"), "field_path": ["child", {"variant": "some"}, "child", {"variant": "some"}, "f2"] }
        }));

        edges.push(json!({ "id": format!("r_in_{a}"), "from": format!("src_in_{a}"), "to": format!("sink_d0_{a}"), "label": "forbid" }));
        edges.push(json!({ "id": format!("r_d2_{a}"), "from": format!("src_d2_{a}"), "to": format!("sink_d2_{a}"), "label": "forbid" }));
        edges.push(json!({ "id": format!("r_d3_{a}"), "from": format!("src_d3_{a}"), "to": format!("sink_d3_{a}"), "label": "forbid" }));
    }
    let contract = json!({
        "schema_version": 1,
        "nodes": nodes,
        "edges": edges,
    });

    fs::write(dest_dir.join("app.wodget"), src).map_err(|e| e.to_string())?;
    fs::write(
        dest_dir.join("policy.json"),
        serde_json::to_string_pretty(&policy).unwrap(),
    )
    .map_err(|e| e.to_string())?;
    fs::write(
        dest_dir.join("flow.contract.json"),
        serde_json::to_string_pretty(&contract).unwrap(),
    )
    .map_err(|e| e.to_string())?;

    Ok(StagedWorkload {
        id: "synthetic_c1_large_schema".to_owned(),
        source: dest_dir.join("app.wodget"),
        policy: dest_dir.join("policy.json"),
        contract: Some(dest_dir.join("flow.contract.json")),
        root: None,
        profile: None,
        expect_failure_code: None,
    })
}

/// Synthetic many-endpoints workload: 200 records, 20 actors, 160 flow-contract endpoints, 80 rules.
pub fn generate_c2_many_endpoints(dest_dir: &Path) -> Result<StagedWorkload, String> {
    fs::create_dir_all(dest_dir).map_err(|e| e.to_string())?;
    const ACTOR_COUNT: usize = 20;
    const AUX_RECORDS: usize = 190;

    let mut src = String::from("app \"Synthetic Many Endpoints\" {\n  layout workspace;\n");
    src.push_str("  record Empty {}\n  record Ack { ok: bool; }\n");
    src.push_str("  record Leaf { code: text; note: text; count: number; }\n");
    src.push_str("  record Mid { label: text; leaf: option<Leaf>; items: list<Leaf>; }\n");
    src.push_str("  union Branch { Direct(Leaf); Nested(Mid); EmptyBranch; }\n");
    src.push_str(
        "  record Envelope { id: text; mid: option<Mid>; branch: Branch; tags: list<text>; }\n",
    );

    let mut records_pol = serde_json::Map::new();
    let mut unions_pol = serde_json::Map::new();
    records_pol.insert("Empty".to_owned(), json!({}));
    records_pol.insert("Ack".to_owned(), json!({ "ok": "bool" }));
    records_pol.insert(
        "Leaf".to_owned(),
        json!({ "code": "text", "note": "text", "count": "number" }),
    );
    records_pol.insert(
        "Mid".to_owned(),
        json!({
            "label": "text",
            "leaf": { "option": { "record": "Leaf" } },
            "items": { "list": { "record": "Leaf" } }
        }),
    );
    unions_pol.insert(
        "Branch".to_owned(),
        json!({
            "Direct": { "record": "Leaf" },
            "Nested": { "record": "Mid" },
            "EmptyBranch": null
        }),
    );
    records_pol.insert(
        "Envelope".to_owned(),
        json!({
            "id": "text",
            "mid": { "option": { "record": "Mid" } },
            "branch": { "record": "Branch" },
            "tags": { "list": "text" }
        }),
    );

    for i in 0..AUX_RECORDS {
        src.push_str(&format!(
            "  record Aux{i} {{ f0: text; f1: text; f2: number; f3: bool; m: option<Mid>; e: option<Envelope>; }}\n"
        ));
        records_pol.insert(
            format!("Aux{i}"),
            json!({
                "f0": "text", "f1": "text", "f2": "number", "f3": "bool",
                "m": { "option": { "record": "Mid" } },
                "e": { "option": { "record": "Envelope" } }
            }),
        );
    }

    let mut ops_pol = serde_json::Map::new();
    let mut provs_pol = serde_json::Map::new();
    let mut shared_uses = Vec::new();
    for g in 0..4 {
        let q = format!("fetch_env_{g}");
        let m = format!("send_env_{g}");
        src.push_str(&format!("  capability {q} query(Empty) -> Envelope;\n"));
        src.push_str(&format!("  capability {m} mutation(Envelope) -> Ack;\n"));
        provs_pol.insert(
            format!("p_{q}"),
            json!({ "transport": "json", "path": format!("/api/env/get/{g}") }),
        );
        provs_pol.insert(
            format!("p_{m}"),
            json!({ "transport": "json", "path": format!("/api/env/put/{g}") }),
        );
        ops_pol.insert(
            q.clone(),
            json!({ "kind": "query", "input": { "record": "Empty" }, "output": { "record": "Envelope" }, "binding": format!("p_{q}") }),
        );
        ops_pol.insert(
            m.clone(),
            json!({ "kind": "mutation", "input": { "record": "Envelope" }, "output": { "record": "Ack" }, "binding": format!("p_{m}") }),
        );
        shared_uses.push(q);
        shared_uses.push(m);
    }

    let mut actors_pol = serde_json::Map::new();
    let uses_csv = shared_uses.join(", ");
    for a in 0..ACTOR_COUNT {
        src.push_str(&format!(
            "  actor shard_{a} {{\n    uses {uses_csv};\n    state pub_id: text = \"ok\";\n    resource r0: Envelope = fetch_env_0(Empty {{}});\n    resource r1: Envelope = fetch_env_1(Empty {{}});\n    resource r2: Envelope = fetch_env_2(Empty {{}});\n    resource r3: Envelope = fetch_env_3(Empty {{}});\n    action push_{a}() {{\n      await send_env_0(Envelope {{ id: pub_id, mid: null, branch: Branch::EmptyBranch(), tags: [] }});\n      await send_env_1(Envelope {{ id: pub_id, mid: null, branch: Branch::EmptyBranch(), tags: [] }});\n      await send_env_2(Envelope {{ id: pub_id, mid: null, branch: Branch::EmptyBranch(), tags: [] }});\n      await send_env_3(Envelope {{ id: pub_id, mid: null, branch: Branch::EmptyBranch(), tags: [] }});\n    }}\n    view {{ <div><button on:click={{push_{a}()}}>Push</button></div> }}\n  }}\n"
        ));
        actors_pol.insert(
            format!("shard_{a}"),
            json!({ "reads": [], "uses": shared_uses }),
        );
    }
    src.push_str("}\n");

    let policy = json!({
        "schema_version": 3,
        "data": {},
        "capabilities": {},
        "records": records_pol,
        "unions": unions_pol,
        "providers": provs_pol,
        "operations": ops_pol,
        "actors": actors_pol,
    });

    let paths: Vec<serde_json::Value> = vec![
        json!(["id"]),
        json!(["mid", {"variant": "some"}, "label"]),
        json!(["mid", {"variant": "some"}, "leaf", {"variant": "some"}, "code"]),
        json!(["mid", {"variant": "some"}, "leaf", {"variant": "some"}, "note"]),
        json!(["mid", {"variant": "some"}, "items", {"each": true}, "code"]),
        json!(["mid", {"variant": "some"}, "items", {"each": true}, "note"]),
        json!(["branch", {"variant": "Direct"}, "code"]),
        json!(["branch", {"variant": "Direct"}, "note"]),
        json!(["branch", {"variant": "Nested"}, "label"]),
        json!(["branch", {"variant": "Nested"}, "leaf", {"variant": "some"}, "code"]),
        json!(["branch", {"variant": "Nested"}, "leaf", {"variant": "some"}, "note"]),
        json!(["branch", {"variant": "Nested"}, "items", {"each": true}, "code"]),
        json!(["branch", {"variant": "Nested"}, "items", {"each": true}, "note"]),
        json!(["tags", {"each": true}]),
        json!(["mid", {"variant": "some"}, "leaf", {"variant": "some"}, "count"]),
        json!(["branch", {"variant": "Direct"}, "count"]),
        json!(["branch", {"variant": "Nested"}, "leaf", {"variant": "some"}, "count"]),
        json!(["branch", {"variant": "Nested"}, "items", {"each": true}, "count"]),
        json!(["mid", {"variant": "some"}, "items", {"each": true}, "count"]),
        json!([]),
    ];

    let mut nodes = Vec::new();
    let mut edges = Vec::new();
    let mut rule_idx = 0usize;
    for g in 0..4 {
        for (pi, path) in paths.iter().enumerate() {
            let sid = format!("src_{g}_{pi}");
            let kid = format!("sink_{g}_{pi}");
            nodes.push(json!({
                "id": sid,
                "kind": "source",
                "endpoint": { "kind": "capability_result", "capability": format!("fetch_env_{g}"), "field_path": path }
            }));
            nodes.push(json!({
                "id": kid,
                "kind": "sink",
                "endpoint": { "kind": "capability_argument", "capability": format!("send_env_{g}"), "field_path": path }
            }));
            edges.push(json!({
                "id": format!("r_{rule_idx}"),
                "from": sid,
                "to": kid,
                "label": "forbid"
            }));
            rule_idx += 1;
        }
    }
    let contract = json!({
        "schema_version": 1,
        "nodes": nodes,
        "edges": edges,
    });

    fs::write(dest_dir.join("app.wodget"), src).map_err(|e| e.to_string())?;
    fs::write(
        dest_dir.join("policy.json"),
        serde_json::to_string_pretty(&policy).unwrap(),
    )
    .map_err(|e| e.to_string())?;
    fs::write(
        dest_dir.join("flow.contract.json"),
        serde_json::to_string_pretty(&contract).unwrap(),
    )
    .map_err(|e| e.to_string())?;

    Ok(StagedWorkload {
        id: "synthetic_many_endpoints_200rec_160ep".to_owned(),
        source: dest_dir.join("app.wodget"),
        policy: dest_dir.join("policy.json"),
        contract: Some(dest_dir.join("flow.contract.json")),
        root: None,
        profile: None,
        expect_failure_code: None,
    })
}

/// Synthetic B3 exact 4,096 boundary (passes MAX_RELAY_TABLE_LEN = 4,096).
pub fn generate_b3_dense_4096(dest_dir: &Path) -> Result<StagedWorkload, String> {
    fs::create_dir_all(dest_dir).map_err(|e| e.to_string())?;
    const FIELDS: usize = 64;
    const READERS: usize = 64;

    let mut src = String::from("app \"Synthetic B3 Boundary 4096\" {\n  layout workspace;\n");
    src.push_str("  data shared {\n");
    let mut fields_pol = serde_json::Map::new();
    let mut caps_pol = serde_json::Map::new();
    for f in 0..FIELDS {
        src.push_str(&format!("    f{f}: number = 0;\n"));
        fields_pol.insert(format!("f{f}"), json!("number"));
        caps_pol.insert(
            format!("set_f{f}"),
            json!({ "store": "shared", "field": format!("f{f}") }),
        );
    }
    src.push_str("  }\n");
    for f in 0..FIELDS {
        src.push_str(&format!("  capability set_f{f} writes shared.f{f};\n"));
    }

    let writer_uses: Vec<String> = (0..FIELDS).map(|f| format!("set_f{f}")).collect();
    src.push_str(&format!(
        "  actor writer {{\n    uses {};\n    action write_all() {{\n",
        writer_uses.join(", ")
    ));
    for f in 0..FIELDS {
        src.push_str(&format!("      invoke set_f{f}(1);\n"));
    }
    src.push_str(
        "    }\n    view { <div><button on:click={write_all()}>Write</button></div> }\n  }\n",
    );

    let mut actors_pol = serde_json::Map::new();
    actors_pol.insert(
        "writer".to_owned(),
        json!({ "reads": [], "uses": writer_uses }),
    );

    for r in 0..READERS {
        src.push_str(&format!(
            "  actor r{r} {{\n    reads shared;\n    view {{ <div><span>{{shared.f0}}</span></div> }}\n  }}\n"
        ));
        actors_pol.insert(format!("r{r}"), json!({ "reads": ["shared"], "uses": [] }));
    }
    src.push_str("}\n");

    let policy = json!({
        "schema_version": 3,
        "data": { "shared": { "fields": fields_pol } },
        "capabilities": caps_pol,
        "records": {},
        "providers": {},
        "operations": {},
        "actors": actors_pol,
    });
    fs::write(dest_dir.join("app.wodget"), src).map_err(|e| e.to_string())?;
    fs::write(
        dest_dir.join("policy.json"),
        serde_json::to_string_pretty(&policy).unwrap(),
    )
    .map_err(|e| e.to_string())?;

    Ok(StagedWorkload {
        id: "synthetic_b3_dense_4096_boundary".to_owned(),
        source: dest_dir.join("app.wodget"),
        policy: dest_dir.join("policy.json"),
        contract: None,
        root: None,
        profile: None,
        expect_failure_code: None,
    })
}

/// Synthetic B3 over-budget 65x64 = 4,160 (> 4,096) — fails closed with WASM_RELAY_BUDGET.
pub fn generate_b3_dense_65x64(dest_dir: &Path) -> Result<StagedWorkload, String> {
    fs::create_dir_all(dest_dir).map_err(|e| e.to_string())?;
    const ACTORS: usize = 65;

    let mut src = String::from("app \"Synthetic B3 Dense 65x64\" {\n  layout workspace;\n");
    src.push_str("  data shared { v: number = 0; }\n");
    src.push_str("  capability set_v writes shared.v;\n");
    let mut actors_pol = serde_json::Map::new();
    for i in 0..ACTORS {
        src.push_str(&format!(
            "  actor a{i} {{\n    reads shared;\n    uses set_v;\n    action bump() {{ invoke set_v(shared.v + 1); }}\n    view {{ <div><span>{{shared.v}}</span><button on:click={{bump()}}>+</button></div> }}\n  }}\n"
        ));
        actors_pol.insert(
            format!("a{i}"),
            json!({ "reads": ["shared"], "uses": ["set_v"] }),
        );
    }
    src.push_str("}\n");

    let policy = json!({
        "schema_version": 3,
        "data": { "shared": { "fields": { "v": "number" } } },
        "capabilities": { "set_v": { "store": "shared", "field": "v" } },
        "records": {},
        "providers": {},
        "operations": {},
        "actors": actors_pol,
    });
    fs::write(dest_dir.join("app.wodget"), src).map_err(|e| e.to_string())?;
    fs::write(
        dest_dir.join("policy.json"),
        serde_json::to_string_pretty(&policy).unwrap(),
    )
    .map_err(|e| e.to_string())?;

    Ok(StagedWorkload {
        id: "synthetic_b3_dense_65x64_4160".to_owned(),
        source: dest_dir.join("app.wodget"),
        policy: dest_dir.join("policy.json"),
        contract: None,
        root: None,
        profile: None,
        expect_failure_code: Some("WASM_RELAY_BUDGET".to_owned()),
    })
}
