//! The site application's provider package and operator approval.
//!
//! The site app (`site/app/`) declares three capabilities that the browser
//! compiler implements: `compile_program`, `run_program` and
//! `describe_contract`. This module is the operator's decision for exactly
//! that app: one actor (`site`), those three operations from one trusted,
//! runtime-injected binding, history navigation between the app's routes and
//! the static pages it links to, one external host, and the browser focus
//! service the component library demos request. Nothing here approves
//! arbitrary programs or network access; the compiler binding has no
//! transport port at all.
//!
//! The functions are pure: they return file contents. The command-line
//! driver writes them, runs `--target=wasm --embed providers-compile`, and
//! passes the compiled WASM bundle back into [`crate::site::build`].

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use wodget::{
    boundary::admission as boundary,
    check::Policy,
    providers::neutral::{
        abi::{Delivery, Trust},
        admission::Package,
        binding::{self, Manifest},
        contract::{self, Contract, Limits},
    },
};

pub const APP: &str = include_str!("../app/app.wodget");
pub const TYPES: &str = include_str!("../app/types.wodget");
/// The front page's flow example, a module of the site app.
pub const FLOW: &str = include_str!("../app/flow.wodget");
/// The playground's visual flow-contract editor, a module of the site app.
pub const CONTRACT: &str = include_str!("../app/contract.wodget");
/// Directories whose modules are compiled with the site app at the same
/// relative paths: the reusable components and their demos.
pub const MODULE_DIRS: [&str; 2] = ["libraries/ui", "examples/components"];
/// Binary assets the demo modules declare (the Outfit faces and their OFL
/// notice), copied beside them so the compiler bundles and licenses them.
pub const ASSET_DIR: &str = "examples/components/assets";
/// The brand faces the static pages declare with `@font-face`, from
/// [`ASSET_DIR`], published under `assets/fonts/`.
pub const FONT_FILES: [&str; 4] = [
    "Outfit-Regular.ttf",
    "Outfit-Medium.ttf",
    "Outfit-SemiBold.ttf",
    "OFL.txt",
];
/// The trusted provider injected by the host page. Its digest is the binding's
/// implementation identity.
pub const PROVIDER: &str = include_str!("../host/provider.mjs");
pub const BINDING: &str = "wodget.compiler";
pub const ACTOR: &str = "site";
/// The compiler binding's operations with their input and output records.
const OPERATIONS: [(&str, &str, &str); 3] = [
    ("compile_program", "Program", "Compiled"),
    ("run_program", "Program", "Compiled"),
    ("describe_contract", "ContractRequest", "ContractView"),
];

/// A program the playground offers, read from the repository at build time.
pub struct Example {
    pub key: &'static str,
    pub name: &'static str,
    pub summary: &'static str,
    /// Holds `app.wodget`, `policy.json` and, when [`Example::contract`] is
    /// set, `flow.contract.json`.
    pub dir: &'static str,
    pub contract: bool,
    /// Other modules the entry imports, relative to `dir`. The playground
    /// compiles them but does not edit them.
    pub modules: &'static [&'static str],
}

/// The playground's examples, in the order it lists them. The first is shown
/// when the address names none. A guide snippet marked `example=KEY` must be
/// an excerpt of that example's `app.wodget`.
pub const EXAMPLES: &[Example] = &[
    Example {
        key: "hello-world",
        name: "Hello World",
        summary: "A greeting, a counter and a board a second actor shows. The flow contract keeps the typed name off the board. Try posting the name from share().",
        dir: "examples/hello-world",
        contract: true,
        modules: &[],
    },
    Example {
        key: "benefits-intake",
        name: "Benefits intake",
        summary: "An applicant's SSN may reach the system of record. The flow contract forbids it from reaching a public lobby screen. Try posting the SSN from announce().",
        dir: "examples/pii-flow",
        contract: true,
        modules: &[],
    },
    Example {
        key: "notebook",
        name: "Notebook and noticeboard",
        summary: "The tutorial's editor, notebook and noticeboard, with a shared component. The flow contract keeps the note draft off the board.",
        dir: "examples/developer-guide",
        contract: true,
        modules: &["ui/panel.wodget"],
    },
    Example {
        key: "layout-slots",
        name: "Layout slots workspace",
        summary: "A static layout shell with named actor slots, one multi-surface actor rendering into both the header and sidebar, an isolated public status screen, and a zero-DOM headless actor. Try posting internal_note from publish().",
        dir: "examples/layout-slots",
        contract: true,
        modules: &[],
    },
];

/// An example's files, as text with LF line endings.
pub struct ExampleFiles {
    pub source: String,
    pub policy: String,
    /// Empty when the example has no flow contract.
    pub contract: String,
    /// Paths relative to the example directory, with their text.
    pub modules: Vec<(String, String)>,
}

/// Read the files of every entry of [`EXAMPLES`] with `read`, which takes a
/// repository path.
pub fn read_examples(
    read: impl Fn(&str) -> Result<String, String>,
) -> Result<Vec<ExampleFiles>, String> {
    EXAMPLES
        .iter()
        .map(|example| {
            let file = |name: &str| {
                read(&format!("{}/{name}", example.dir)).map(|text| text.replace("\r\n", "\n"))
            };
            Ok(ExampleFiles {
                source: file("app.wodget")?,
                policy: file("policy.json")?,
                contract: if example.contract {
                    file("flow.contract.json")?
                } else {
                    String::new()
                },
                modules: example
                    .modules
                    .iter()
                    .map(|path| Ok(((*path).to_owned(), file(path)?)))
                    .collect::<Result<_, String>>()?,
            })
        })
        .collect()
}

fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn json_text(text: &str) -> String {
    serde_json::to_string(text).expect("strings serialize")
}

/// A route's query key and the route payload field it binds.
pub type Query = (&'static str, &'static str);

/// Route paths, relative to the application base, with their query keys. The
/// app's own paths are also real files in the site, so a reload or a shared
/// link loads the same app. The playground's `?example=KEY` names an entry of
/// [`EXAMPLES`].
pub const ROUTES: [(&str, &str, Option<Query>); 4] = [
    ("Home", "/", None),
    ("Playground", "/playground", Some(("example", "example"))),
    ("Components", "/components", None),
    ("Component", "/component/:name", None),
];

/// Routes to the site's static pages. The app links to them like its own
/// routes; the host page serves none of these paths, so when the app moves to
/// one, the host loads that page (see `site.rs`).
pub const PAGE_ROUTES: [(&str, &str); 6] = [
    ("Guide", "/docs"),
    ("GetStarted", "/docs/setup"),
    ("Gallery", "/gallery"),
    ("Why", "/why"),
    ("Errors", "/errors"),
    ("ErrorCode", "/errors/:code"),
];

/// Everything `providers-compile` reads, plus the environment the host page
/// presents at mount.
pub struct Inputs {
    pub files: BTreeMap<String, String>,
    pub environment: Value,
}

/// Host granted to `open_repository` when no repository URL is configured.
/// The app then renders no repository links; GitHub is the release
/// destination recorded in the release ledger.
pub const DEFAULT_REPOSITORY_HOST: &str = "github.com";

/// The source repository the site links to through `open_repository`.
pub struct Repository {
    url: String,
    revision: String,
    host: String,
}

impl Repository {
    /// `url` such as `https://github.com/OWNER/REPO`. The host must satisfy
    /// the `external_open` rules: lowercase, no port and no credentials.
    pub fn new(url: &str, revision: &str) -> Result<Self, String> {
        let rest = url
            .strip_prefix("https://")
            .ok_or_else(|| format!("repository URL must use https: {url}"))?;
        let host = rest.split('/').next().unwrap_or_default();
        let valid = !host.is_empty()
            && host
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b".-".contains(&b))
            && !host.starts_with('.')
            && !host.ends_with('.')
            && !host.contains("..");
        if !valid || url.ends_with('/') || url.len() > 1024 {
            return Err(format!(
                "repository URL needs a lowercase host without port or credentials and no trailing slash: {url}"
            ));
        }
        Ok(Self {
            url: url.to_owned(),
            revision: revision.to_owned(),
            host: host.to_owned(),
        })
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    fn blob(&self, path: &str) -> String {
        format!("{}/blob/{}/{path}", self.url, self.revision)
    }

    fn tree(&self, path: &str) -> String {
        format!("{}/tree/{}/{path}", self.url, self.revision)
    }
}

/// Sample text the app shows, generated from the repository so the home page
/// and playground always use the current Hello World.
pub struct Samples<'a> {
    pub hello_source: &'a str,
    pub hello_policy: &'a str,
    pub hello_contract: &'a str,
    pub hello_check: &'a str,
    /// The compiler's output for each edit of the front page's flow example.
    pub flow: &'a crate::flow::Outputs,
    /// The compiler's version, from the repository's `Cargo.toml`.
    pub version: &'a str,
    /// The files of each entry of [`EXAMPLES`], in order.
    pub examples: &'a [ExampleFiles],
    /// Diagnostic codes that have a page under `errors/`.
    pub error_codes: &'a [String],
}

/// The `playground_examples()` list.
fn playground_examples(examples: &[ExampleFiles]) -> Result<String, String> {
    if examples.len() != EXAMPLES.len() {
        return Err("expected the files of every playground example".into());
    }
    let items: Vec<String> = EXAMPLES
        .iter()
        .zip(examples)
        .map(|(example, files)| {
            let modules: Vec<String> = files
                .modules
                .iter()
                .map(|(path, text)| {
                    format!(
                        "SourceFile {{ path: {}, text: {} }}",
                        json_text(path),
                        json_text(text)
                    )
                })
                .collect();
            format!(
                "PlaygroundExample {{ key: {}, name: {}, summary: {}, source: {}, policy: {}, contract: {}, modules: [{}] }}",
                json_text(example.key),
                json_text(example.name),
                json_text(example.summary),
                json_text(&files.source),
                json_text(&files.policy),
                json_text(&files.contract),
                modules.join(", ")
            )
        })
        .collect();
    Ok(format!("[{}]", items.join(", ")))
}

/// The `component_docs()` list: catalog entries with their API read from the
/// library sources, plus each demo's source as its usage example (`modules`
/// maps repository paths to text).
fn component_docs(
    modules: &BTreeMap<String, String>,
    repository: Option<&Repository>,
) -> Result<String, String> {
    let mut docs = Vec::new();
    for entry in crate::components::ENTRIES {
        let source = modules
            .get(entry.module)
            .ok_or_else(|| format!("{} is missing", entry.module))?;
        let api = crate::components::api(source, entry.name)
            .map_err(|e| format!("{}: {e}", entry.module))?;
        let members: Vec<String> = api
            .members
            .iter()
            .enumerate()
            .map(|(index, member)| {
                format!(
                    "ComponentMember {{ key: \"m{index}\", kind: {}, signature: {} }}",
                    json_text(member.kind),
                    json_text(&member.signature)
                )
            })
            .collect();
        let demo_file = entry.demo_file();
        let usage = modules
            .get(&demo_file)
            .ok_or_else(|| format!("{demo_file} is missing"))?;
        docs.push(format!(
            "ComponentDoc {{ key: {}, name: {}, generics: {}, module: {}, summary: {}, source_url: {}, demo_file: {}, usage: {}, usage_url: {}, members: [{}] }}",
            json_text(entry.key),
            json_text(entry.name),
            json_text(&api.generics),
            json_text(entry.module),
            json_text(entry.summary),
            json_text(&repository.map(|r| r.blob(entry.module)).unwrap_or_default()),
            json_text(&demo_file),
            json_text(usage.trim_end()),
            json_text(&repository.map(|r| r.blob(&demo_file)).unwrap_or_default()),
            members.join(", ")
        ));
    }
    Ok(format!("[{}]", docs.join(", ")))
}

/// A one-component app that runs a demo on its own, for embedding beside the
/// matching snippet in the static guide. Returns the source and its policy.
pub fn demo_app(entry: &crate::components::Entry) -> (String, String) {
    standalone_app(
        &format!("{} demo", entry.name),
        &format!(
            "  import {{\n    {}\n  }} from \"./{}\";\n",
            entry.demo,
            entry.demo_file()
        ),
        entry.demo,
        "",
        entry.focus,
    )
}

/// The front page's flow example on its own, for the static overview. It is
/// compiled beside `flow.wodget` and `types.wodget`, and gets the focus service
/// that its tabs request.
pub fn flow_app(outputs: &crate::flow::Outputs) -> (String, String) {
    standalone_app(
        "Flow contract example",
        "  import {\n    FlowExplorer\n  } from \"./flow.wodget\";\n  import {\n    FlowChecks\n  } from \"./types.wodget\";\n",
        "FlowExplorer",
        &format!(" checks={{{}}}", flow_checks(outputs)),
        true,
    )
}

/// The `FlowChecks` value the site app shows, as Wodget source.
fn flow_checks(outputs: &crate::flow::Outputs) -> String {
    format!(
        "FlowChecks {{ written: {}, value: {}, control: {} }}",
        json_text(&outputs.written),
        json_text(&outputs.value),
        json_text(&outputs.control)
    )
}

/// One actor that renders `<component props>` on a page with the demo
/// theme's surface. `imports` are the app's import statements. An app that
/// asks for focus gets exactly the focus service and nothing else.
fn standalone_app(
    title: &str,
    imports: &str,
    component: &str,
    props: &str,
    focus: bool,
) -> (String, String) {
    let pick = |text: &'static str| if focus { text } else { "" };
    let source = format!(
        "app {title} {{\n{imports}{focus_import}  layout workspace;\n{focus_capability}  style {{\n    body {{\n      margin: 0;\n      background: var(--demo-surface);\n    }}\n    .workspace {{\n      padding: 16px;\n    }}\n  }}\n  actor demo {{\n{focus_actor}    view {{\n      <{component}{props}{handler}></{component}>\n    }}\n  }}\n}}\n",
        title = json_text(title),
        focus_import = pick(
            "  import {\n    FocusInput,\n    FocusReply\n  } from \"./libraries/ui/focus.wodget\";\n"
        ),
        focus_capability = pick("  capability focus_input mutation(FocusInput) -> FocusReply;\n"),
        focus_actor = pick(
            "    uses focus_input;\n    action focus(target: element_ref<focusable>) concurrency latest lifetime actor {\n      let reply = await focus_input(FocusInput {\n        target: target,\n        prevent_scroll: true\n      });\n    }\n"
        ),
        handler = pick(" on:focus_requested={focus(event)}"),
    );
    let focus_record =
        |name: &str| json!({"record":format!("M$libraries/ui/focus.wodget::{name}")});
    let policy = if focus {
        json!({
            "schema_version":3,"data":{},"capabilities":{},
            "scalars":{
                "M$libraries/ui/focus.wodget::FocusStatus":{"kind":"enum","values":["focused","not_mounted","not_focusable","blocked_by_modal"]},
                "M$libraries/ui/focus.wodget::FocusError":{"kind":"enum","values":["denied","unsupported","invalid_input","stale_owner","stale_handle","limit_exceeded","busy","io_failure","activation_required","unknown_completion"]},
                "M$libraries/ui/focus.wodget::FocusRetry":{"kind":"enum","values":["never","explicit","reconcile"]},
                "M$libraries/ui/focus.wodget::FocusMessage":{"kind":"text","max_utf8_bytes":512}
            },
            "records":{
                "M$libraries/ui/focus.wodget::FocusProblem":{"code":focus_record("FocusError"),"retry":focus_record("FocusRetry"),"message":focus_record("FocusMessage")},
                "M$libraries/ui/focus.wodget::FocusInput":{"target":{"elementref":"focusable"},"prevent_scroll":"bool"}
            },
            "unions":{"M$libraries/ui/focus.wodget::FocusReply":{"Ok":focus_record("FocusStatus"),"Error":focus_record("FocusProblem")}},
            "actors":{"demo":{"reads":[],"uses":["focus_input"]}},
            "operations":{"focus_input":{"binding":"focus_input","kind":"mutation","input":focus_record("FocusInput"),"output":focus_record("FocusReply")}},
            "providers":{"focus_input":{"transport":"host","adapter":"focus"}}
        })
    } else {
        json!({"schema_version":3,"data":{},"capabilities":{},"actors":{"demo":{"reads":[],"uses":[]}}})
    };
    (
        source,
        serde_json::to_string_pretty(&policy).expect("json") + "\n",
    )
}

/// `content.wodget`: sample text, links, the playground's examples and the
/// component catalog. Without a repository the link functions return empty
/// text and `has_repository()` is false, so the app renders no repository
/// links.
pub fn content(
    samples: &Samples<'_>,
    modules: &BTreeMap<String, String>,
    repository: Option<&Repository>,
) -> Result<String, String> {
    let link =
        |make: &dyn Fn(&Repository) -> String| json_text(&repository.map(make).unwrap_or_default());
    let examples = playground_examples(samples.examples)?;
    let codes: Vec<String> = samples.error_codes.iter().map(|c| json_text(c)).collect();
    Ok(format!(
        "module {{\n  import {{\n    ComponentDoc,\n    ComponentMember,\n    FlowChecks,\n    PlaygroundExample,\n    SourceFile\n  }} from \"./types.wodget\";\n  export fn version() -> text = {};\n  export fn hello_source() -> text = {};\n  export fn hello_policy() -> text = {};\n  export fn hello_contract() -> text = {};\n  export fn hello_check() -> text = {};\n  export fn flow_checks() -> FlowChecks = {};\n  export fn has_repository() -> bool = {};\n  export fn hello_source_url() -> text = {};\n  export fn browser_compiler_url() -> text = {};\n  export fn component_docs() -> list<ComponentDoc> = {};\n  export fn playground_examples() -> list<PlaygroundExample> = {examples};\n  export fn default_example() -> PlaygroundExample = value_or(item_at(playground_examples(), 0), PlaygroundExample {{ key: \"\", name: \"\", summary: \"\", source: \"\", policy: \"\", contract: \"\", modules: [] }});\n  export fn error_codes() -> list<text> = [{codes}];\n}}\n",
        json_text(samples.version),
        json_text(samples.hello_source),
        json_text(samples.hello_policy),
        json_text(samples.hello_contract),
        json_text(samples.hello_check),
        flow_checks(samples.flow),
        repository.is_some(),
        link(&|r| r.blob("examples/hello-world/app.wodget")),
        link(&|r| r.tree("crates/wodget-wasm")),
        component_docs(modules, repository)?,
        codes = codes.join(", "),
    ))
}

/// `external_host` is the only HTTPS host `open_repository` may open.
/// `modules` maps repository paths below [`MODULE_DIRS`] to their text; they
/// are compiled with the app at the same relative paths.
pub fn inputs(
    content: String,
    modules: &BTreeMap<String, String>,
    base: &str,
    external_host: &str,
) -> Inputs {
    let invocation = json!({"schema_version":1,"family":"invocation","audience":"current_invocation","destination":"host:invocation"});
    let invocation_digest = hash(&serde_json::to_vec(&invocation).expect("plans serialize"));
    let plans = BTreeMap::from([(invocation_digest.clone(), invocation)]);

    let ports = json!([
        {"id":"pn.identity","direction":"ingress","family":"identity","schema":{"kind":"text"}},
        {"id":"pn.completion","direction":"ingress","family":"completion","schema":{"kind":"bool"}}
    ]);
    let grant = |family: &str| json!({"direction":"ingress","family":family,"audience":"current_invocation","destination":"host:invocation","plan_digest":invocation_digest});
    let grants = json!({"pn.identity":grant("identity"),"pn.completion":grant("completion")});
    let named = |name: &str| json!({"kind":"named","name":format!("types.wodget::{name}")});

    let mut operations = serde_json::Map::new();
    let mut exports = serde_json::Map::new();
    let mut operator_exports = serde_json::Map::new();
    let mut uses = serde_json::Map::new();
    for (name, input, output) in OPERATIONS {
        operations.insert(name.into(), json!({"kind":"mutation","input":named(input),"output":named(output),"ports":ports,"limits":Limits::default(),"errors":"host_failure1","retry":"no_automatic_retry"}));
        exports.insert(
            name.into(),
            json!({"contract_digest":"","operation":name,"ports":grants}),
        );
        operator_exports.insert(name.into(), json!({"contract_digest":"","operation":name,"kind":"mutation","limits":Limits::default(),"ports":grants}));
        uses.insert(name.into(), json!({"binding":BINDING,"export":name}));
    }
    let text = || json!({"kind":"text"});
    let list = |item: Value| json!({"kind":"list","item":item});
    let raw: Contract = serde_json::from_value(json!({"schema_version":1,"abi":"pn2","codec":"pn_value1","schemas":{
        "types.wodget::SourceFile":{"kind":"record","fields":{"path":text(),"text":text()}},
        "types.wodget::Program":{"kind":"record","fields":{"source":text(),"policy":text(),"contract":text(),"modules":list(named("SourceFile"))}},
        "types.wodget::Problem":{"kind":"record","fields":{"id":{"kind":"number"},"code":text(),"message":text(),"file":text(),"line":{"kind":"number"},"column":{"kind":"number"}}},
        "types.wodget::RuleResult":{"kind":"record","fields":{"id":text(),"status":text()}},
        "types.wodget::Compiled":{"kind":"record","fields":{"ok":{"kind":"bool"},"problems":list(named("Problem")),"outputs":list(text()),"flow_status":text(),"rules":list(named("RuleResult"))}},
        "types.wodget::ContractRequest":{"kind":"record","fields":{"source":text(),"contract":text(),"modules":list(named("SourceFile"))}},
        "types.wodget::ContractEndpoint":{"kind":"record","fields":{"id":text(),"role":text(),"kind":text(),"name":text(),"detail":text(),"json":text(),"known":{"kind":"bool"}}},
        "types.wodget::ContractRule":{"kind":"record","fields":{"key":text(),"id":text(),"source":text(),"sink":text()}},
        "types.wodget::ContractView":{"kind":"record","fields":{"ok":{"kind":"bool"},"problems":list(named("Problem")),"sources":list(named("ContractEndpoint")),"sinks":list(named("ContractEndpoint")),"rules":list(named("ContractRule"))}}
    },"operations":operations}))
    .expect("contract shape");
    let contract = contract::validate(raw.clone()).expect("valid compiler contract");
    let contract_digest = contract.digest();
    for export in exports.values_mut().chain(operator_exports.values_mut()) {
        export["contract_digest"] = contract_digest.clone().into();
    }
    let implementation_digest = hash(PROVIDER.as_bytes());
    let manifest: Manifest = serde_json::from_value(json!({"schema_version":1,"id":BINDING,"abi":"pn2","codec":"pn_value1","delivery":Delivery::Runtime,"trust":Trust::TrustedHost,"instance_scope":"invocation","implementation_digest":implementation_digest,"source_digest":null,"configuration":{"contract_digest":contract_digest,"schema":{"kind":"bool"},"custody":"browser","value":{"tag":"bool","value":false}},"exports":exports}))
        .expect("binding shape");
    let binding = binding::validate(
        manifest.clone(),
        &BTreeMap::from([(contract_digest.clone(), contract)]),
    )
    .expect("valid compiler binding");
    let approval: boundary::Policy = serde_json::from_value(json!({"schema_version":2,"bindings":{BINDING:{"digest":binding.digest(),"delivery":Delivery::Runtime,"trust":Trust::TrustedHost,"exports":operator_exports}},"actors":{ACTOR:uses}}))
        .expect("approval shape");

    let mut routes: serde_json::Map<String, Value> = ROUTES
        .iter()
        .map(|(name, path, query)| {
            let spec = match query {
                None => json!({"path":path}),
                Some((key, field)) => json!({"path":path,"query":{*key:field}}),
            };
            ((*name).to_owned(), spec)
        })
        .collect();
    for (name, path) in PAGE_ROUTES {
        routes.insert(name.into(), json!({"path":path}));
    }
    let record = |name: &str| json!({"record":format!("types.wodget::{name}")});
    let mut policy_operations = serde_json::Map::new();
    let mut policy_providers = serde_json::Map::new();
    for (name, input, output) in OPERATIONS {
        policy_operations.insert(
            name.into(),
            json!({"binding":name,"kind":"mutation","input":record(input),"output":record(output)}),
        );
        policy_providers.insert(
            name.into(),
            json!({"transport":"neutral","configuration":{"binding":BINDING,"export":name}}),
        );
    }
    policy_operations.insert("location".into(), json!({"binding":"location","kind":"stream","input":record("Empty"),"output":record("Location")}));
    policy_operations.insert("navigate".into(), json!({"binding":"navigate","kind":"mutation","input":record("Route"),"output":record("Location")}));
    policy_providers.insert(
        "location".into(),
        json!({"transport":"host","adapter":"history_watch","configuration":{"routes":routes}}),
    );
    policy_providers.insert(
        "navigate".into(),
        json!({"transport":"host","adapter":"history_push","configuration":{"routes":routes}}),
    );
    // External links open only HTTPS addresses on this one host.
    policy_operations.insert("open_repository".into(), json!({"binding":"open_repository","kind":"mutation","input":"text","output":record("Empty")}));
    policy_providers.insert(
        "open_repository".into(),
        json!({"transport":"host","adapter":"external_open","configuration":{"hosts":[external_host]}}),
    );
    // The browser focus service, which Tabs and MenuButton request when the
    // active item changes. Its types come from libraries/ui/focus.wodget.
    let focus = |name: &str| json!({"record":format!("M$libraries/ui/focus.wodget::{name}")});
    policy_operations.insert("focus_input".into(), json!({"binding":"focus_input","kind":"mutation","input":focus("FocusInput"),"output":focus("FocusReply")}));
    policy_providers.insert(
        "focus_input".into(),
        json!({"transport":"host","adapter":"focus"}),
    );
    let policy: Policy = serde_json::from_value(json!({
        "schema_version":3,"data":{},"capabilities":{},
        "scalars":{
            "M$libraries/ui/focus.wodget::FocusStatus":{"kind":"enum","values":["focused","not_mounted","not_focusable","blocked_by_modal"]},
            "M$libraries/ui/focus.wodget::FocusError":{"kind":"enum","values":["denied","unsupported","invalid_input","stale_owner","stale_handle","limit_exceeded","busy","io_failure","activation_required","unknown_completion"]},
            "M$libraries/ui/focus.wodget::FocusRetry":{"kind":"enum","values":["never","explicit","reconcile"]},
            "M$libraries/ui/focus.wodget::FocusMessage":{"kind":"text","max_utf8_bytes":512}
        },
        "records":{
            "types.wodget::Empty":{},
            "types.wodget::Location":{"route":{"option":record("Route")}},
            "types.wodget::SourceFile":{"path":"text","text":"text"},
            "types.wodget::Program":{"source":"text","policy":"text","contract":"text","modules":{"list":record("SourceFile")}},
            "types.wodget::Problem":{"id":"number","code":"text","message":"text","file":"text","line":"number","column":"number"},
            "types.wodget::RuleResult":{"id":"text","status":"text"},
            "types.wodget::Compiled":{"ok":"bool","problems":{"list":record("Problem")},"outputs":{"list":"text"},"flow_status":"text","rules":{"list":record("RuleResult")}},
            "types.wodget::ContractRequest":{"source":"text","contract":"text","modules":{"list":record("SourceFile")}},
            "types.wodget::ContractEndpoint":{"id":"text","role":"text","kind":"text","name":"text","detail":"text","json":"text","known":"bool"},
            "types.wodget::ContractRule":{"key":"text","id":"text","source":"text","sink":"text"},
            "types.wodget::ContractView":{"ok":"bool","problems":{"list":record("Problem")},"sources":{"list":record("ContractEndpoint")},"sinks":{"list":record("ContractEndpoint")},"rules":{"list":record("ContractRule")}},
            "types.wodget::ComponentName":{"name":"text"},
            "types.wodget::PlaygroundQuery":{"example":{"option":"text"}},
            "types.wodget::ErrorName":{"code":"text"},
            "M$libraries/ui/focus.wodget::FocusProblem":{"code":focus("FocusError"),"retry":focus("FocusRetry"),"message":focus("FocusMessage")},
            "M$libraries/ui/focus.wodget::FocusInput":{"target":{"elementref":"focusable"},"prevent_scroll":"bool"}
        },
        "unions":{
            "types.wodget::Route":{"Home":null,"Playground":record("PlaygroundQuery"),"Components":null,"Component":record("ComponentName"),"Guide":null,"GetStarted":null,"Gallery":null,"Why":null,"Errors":null,"ErrorCode":record("ErrorName")},
            "M$libraries/ui/focus.wodget::FocusReply":{"Ok":focus("FocusStatus"),"Error":focus("FocusProblem")}
        },
        "actors":{ACTOR:{"reads":[],"uses":["location","navigate","compile_program","run_program","describe_contract","open_repository","focus_input"]}},
        "operations":policy_operations,
        "providers":policy_providers
    }))
    .expect("policy shape");

    let approval_value = serde_json::to_value(&approval).expect("approval serializes");
    let environment = json!({
        "approval_digest":hash(&serde_json::to_vec(&approval_value).expect("approval serializes")),
        "implementation_digest":implementation_digest,
        "plans":plans
    });
    let package = Package {
        schema_version: 1,
        contracts: BTreeMap::from([(contract_digest, raw)]),
        bindings: BTreeMap::from([(BINDING.into(), manifest)]),
    };
    let pretty = |value: Value| serde_json::to_string_pretty(&value).expect("json") + "\n";
    let mut files = BTreeMap::from([
        ("app.wodget".into(), APP.replace("\r\n", "\n")),
        ("types.wodget".into(), TYPES.replace("\r\n", "\n")),
        ("flow.wodget".into(), FLOW.replace("\r\n", "\n")),
        ("contract.wodget".into(), CONTRACT.replace("\r\n", "\n")),
        ("content.wodget".into(), content),
        (
            "policy.json".into(),
            pretty(serde_json::to_value(&policy).expect("policy")),
        ),
        (
            "package.json".into(),
            pretty(serde_json::to_value(&package).expect("package")),
        ),
        ("approval.json".into(), pretty(approval_value)),
        (
            "build.json".into(),
            pretty(
                json!({"schema_version":2,"target":"embed","materials":{},"application_base":base}),
            ),
        ),
    ]);
    for (path, text) in modules {
        files.insert(path.clone(), text.replace("\r\n", "\n"));
    }
    Inputs { files, environment }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../");

    fn libraries() -> BTreeMap<String, String> {
        MODULE_DIRS
            .iter()
            .flat_map(|dir| {
                std::fs::read_dir(format!("{ROOT}{dir}"))
                    .unwrap()
                    .flatten()
                    .filter_map(move |entry| {
                        let name = entry.file_name().into_string().unwrap();
                        (name.ends_with(".ifc") || name.ends_with(".wodget")).then(|| {
                            let text = std::fs::read_to_string(entry.path()).unwrap();
                            (format!("{dir}/{name}"), text)
                        })
                    })
            })
            .collect()
    }

    static FLOW_OUTPUTS: crate::flow::Outputs = crate::flow::Outputs {
        written: String::new(),
        value: String::new(),
        control: String::new(),
    };

    fn example_files() -> &'static [ExampleFiles] {
        static FILES: std::sync::OnceLock<Vec<ExampleFiles>> = std::sync::OnceLock::new();
        FILES.get_or_init(|| {
            read_examples(|path| {
                std::fs::read_to_string(format!("{ROOT}{path}")).map_err(|e| e.to_string())
            })
            .unwrap()
        })
    }

    static CODES: [String; 0] = [];

    fn samples(source: &str) -> Samples<'_> {
        Samples {
            hello_source: source,
            hello_policy: "{}",
            hello_contract: "{}",
            hello_check: "ok",
            flow: &FLOW_OUTPUTS,
            version: "0.1.0",
            examples: example_files(),
            error_codes: &CODES,
        }
    }

    #[test]
    fn the_playground_offers_every_example_with_its_contract() {
        let module = module("app", None);
        assert!(module.contains(r#"export fn version() -> text = "0.1.0";"#));
        for example in EXAMPLES {
            assert!(module.contains(&format!(
                "PlaygroundExample {{ key: {}",
                json_text(example.key)
            )));
        }
        // The app starts on the first example; state starts from a literal.
        assert!(APP.contains(&format!(
            "state example_key: text = {};",
            json_text(EXAMPLES[0].key)
        )));
        let files = example_files();
        assert_eq!(files.len(), EXAMPLES.len());
        for (example, files) in EXAMPLES.iter().zip(files) {
            assert_eq!(
                files.contract.is_empty(),
                !example.contract,
                "{}",
                example.key
            );
            assert_eq!(files.modules.len(), example.modules.len());
        }
        assert!(module.contains(r#"SourceFile { path: "ui/panel.wodget""#));
        let policy: Value = serde_json::from_str(
            &inputs(module, &libraries(), "/", DEFAULT_REPOSITORY_HOST).files["policy.json"],
        )
        .unwrap();
        assert_eq!(
            policy["providers"]["location"]["configuration"]["routes"]["Playground"],
            json!({"path": "/playground", "query": {"example": "example"}})
        );
        assert_eq!(
            policy["providers"]["navigate"]["configuration"]["routes"]["ErrorCode"],
            json!({"path": "/errors/:code"})
        );
        assert!(
            policy["actors"][ACTOR]["uses"]
                .as_array()
                .unwrap()
                .contains(&json!("describe_contract"))
        );
    }

    #[test]
    fn flow_example_is_compiled_with_the_app_and_alone() {
        let outputs = crate::flow::Outputs {
            written: "checked (1 rules)".into(),
            value: "a \"value\" dependency".into(),
            control: "a control dependency".into(),
        };
        let module = content(&samples("app"), &libraries(), None).unwrap();
        assert!(module.contains("export fn flow_checks() -> FlowChecks = FlowChecks { written: \"\", value: \"\", control: \"\" };"));
        let files = inputs(module, &libraries(), "/", DEFAULT_REPOSITORY_HOST).files;
        assert_eq!(files["flow.wodget"], FLOW.replace("\r\n", "\n"));
        let (source, policy) = flow_app(&outputs);
        assert!(source.contains(r#"<FlowExplorer checks={FlowChecks { written: "checked (1 rules)", value: "a \"value\" dependency", control: "a control dependency" }} on:focus_requested={focus(event)}></FlowExplorer>"#));
        assert!(source.contains(r#"from "./flow.wodget""#));
        assert!(policy.contains(r#""adapter": "focus""#));
    }

    fn module(source: &str, repository: Option<&Repository>) -> String {
        content(&samples(source), &libraries(), repository).unwrap()
    }

    #[test]
    fn inputs_validate_and_are_deterministic() {
        let build = || {
            inputs(
                module("app", None),
                &libraries(),
                "/",
                DEFAULT_REPOSITORY_HOST,
            )
        };
        let (first, second) = (build(), build());
        assert_eq!(first.files, second.files);
        assert_eq!(first.environment, second.environment);
        let approval = &first.files["approval.json"];
        assert!(approval.contains(BINDING));
        assert!(
            !approval.contains("transport"),
            "the compiler binding has no network port"
        );
        assert_eq!(
            first.environment["implementation_digest"],
            hash(PROVIDER.as_bytes())
        );
        assert!(first.files.contains_key("examples/components/tabs.wodget"));
        assert!(first.files.contains_key("libraries/ui/tabs.wodget"));
    }

    #[test]
    fn content_is_escaped_as_wodget_strings() {
        let module = module("app \"x\" {\n}", None);
        assert!(module.contains(r#"export fn hello_source() -> text = "app \"x\" {\n}";"#));
        assert!(module.contains("export fn has_repository() -> bool = false;"));
        assert!(module.contains(r#"export fn hello_source_url() -> text = "";"#));
    }

    #[test]
    fn component_catalog_carries_declared_apis() {
        let module = module("app", None);
        assert!(module.contains(
            r#"ComponentDoc { key: "notices", name: "Notices", generics: "K: Key, T: Wire""#
        ));
        assert!(module.contains(r#"kind: "slot", signature: "content required""#));
        assert!(module.contains(r#"source_url: """#));
        assert!(module.contains(r#"demo_file: "examples/components/tabs.wodget""#));
        assert!(module.contains("export component TabsDemo"));
        let missing = content(&samples("app"), &BTreeMap::new(), None);
        assert!(
            missing
                .unwrap_err()
                .contains("libraries/ui/disclosure.wodget")
        );
    }

    #[test]
    fn standalone_demos_grant_focus_only_when_requested() {
        let entry = |key: &str| {
            crate::components::ENTRIES
                .iter()
                .find(|e| e.key == key)
                .unwrap()
        };
        let (tabs, tabs_policy) = demo_app(entry("tabs"));
        assert!(tabs.contains("<TabsDemo on:focus_requested={focus(event)}></TabsDemo>"));
        assert!(tabs.contains(r#"from "./examples/components/tabs.wodget""#));
        assert!(tabs_policy.contains(r#""adapter": "focus""#));
        let (listbox, listbox_policy) = demo_app(entry("listbox"));
        assert!(listbox.contains("<ListboxDemo></ListboxDemo>"));
        assert!(!listbox.contains("focus_input"));
        assert!(listbox_policy.contains(r#""uses": []"#));
    }

    #[test]
    fn repository_links_and_the_external_grant_name_one_host() {
        let repository = Repository::new("https://github.com/example/wodget", "main").unwrap();
        let module = module("app", Some(&repository));
        assert!(module.contains("export fn has_repository() -> bool = true;"));
        assert!(module.contains(
            r#""https://github.com/example/wodget/blob/main/examples/hello-world/app.wodget""#
        ));
        assert!(
            module.contains(r#""https://github.com/example/wodget/tree/main/crates/wodget-wasm""#)
        );
        assert!(module.contains(
            r#"source_url: "https://github.com/example/wodget/blob/main/libraries/ui/tabs.wodget""#
        ));
        let policy = &inputs(module, &libraries(), "/", repository.host()).files["policy.json"];
        let policy: Value = serde_json::from_str(policy).unwrap();
        let provider = &policy["providers"]["open_repository"];
        assert_eq!(provider["adapter"], "external_open");
        assert_eq!(provider["configuration"], json!({"hosts":["github.com"]}));
        let uses = policy["actors"][ACTOR]["uses"].as_array().unwrap();
        assert!(uses.contains(&json!("open_repository")));
        assert!(uses.contains(&json!("focus_input")));
        assert_eq!(policy["providers"]["focus_input"]["adapter"], "focus");
    }

    #[test]
    fn repository_hosts_must_be_exact_https_hosts() {
        for url in [
            "http://github.com/a/b",
            "https://GitHub.com/a/b",
            "https://github.com:8443/a/b",
            "https://user@github.com/a/b",
            "https://github.com/a/b/",
            "https://.github.com/a",
        ] {
            assert!(Repository::new(url, "main").is_err(), "{url}");
        }
    }
}
