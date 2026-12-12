//! Compiles real Wodget example applications via the real Wodget compiler
//! (`source_files::load`, `Policy::from_json`, `compile_profile_at`), extracts the
//! real checked `ir.json` + `app.css`, encodes `ir.json` into compact `WIR1` binary IR,
//! and DISCARDS `app.js` and `ses.js` completely (recording their exact byte counts for
//! before/after TCB comparison).

use crate::ir_encoder;
use fetch_boundary_checked::{
    dispatch::{FieldRule, Plan},
    effect_plan::{Effect, Grant, Policy as BrokerPolicy, Verdict, check_plan},
};
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs, io,
    path::{Path, PathBuf},
    process::Command,
};
use wodget::{
    ast::OperationKind,
    check::Policy as WodgetPolicy,
    providers::Transport,
    source_files,
    web::{ApplicationBase, profile::Profile},
};

pub const DOM_SHELL_JS: &str = include_str!("web/dom-shell.js");
pub const HUD_CSS: &str = include_str!("web/hud.css");

pub const ORIGIN_SAME: usize = 1;
pub const ACTOR_DEFAULT: usize = 1;

pub const CHANNEL_PATH: u8 = 0;
pub const CHANNEL_HEADER: u8 = 2;

pub const METHOD_GET: u8 = 0;
pub const METHOD_POST: u8 = 1;
pub const METHOD_PUT: u8 = 2;
pub const METHOD_PATCH: u8 = 3;
pub const METHOD_DELETE: u8 = 4;

pub const KIND_QUERY: u8 = 0;
pub const KIND_MUTATION: u8 = 1;

#[derive(Clone, Copy, Debug)]
pub struct WasmAppSpec {
    pub id: &'static str,
    pub label: &'static str,
    pub subtitle: &'static str,
    pub entry: &'static str,
    pub policy: &'static str,
    pub use_repo_root: bool,
    pub profile: Profile,
    pub base_path: &'static str,
}

pub const SHOWCASE_APPS: [WasmAppSpec; 3] = [
    WasmAppSpec {
        id: "crm-board",
        label: "CRM Board",
        subtitle: "Kanban pipeline stages, labels & real p8_move mutation",
        entry: "examples/crm-board/app.wodget",
        policy: "examples/crm-board/policy.json",
        use_repo_root: false,
        profile: Profile::Legacy,
        base_path: "/apps/crm-board/",
    },
    WasmAppSpec {
        id: "p5-company",
        label: "CRM Queries",
        subtitle: "7 live Fixture queries, bind:value search/select & invalidation",
        entry: "examples/p5-company.wodget",
        policy: "examples/p5-company-policy.json",
        use_repo_root: false,
        profile: Profile::Legacy,
        base_path: "/apps/p5-company/",
    },
    WasmAppSpec {
        id: "ui-controls",
        label: "UI Controls",
        subtitle: "UIX-1 imported components (Disclosure & FormField), 0 network ops",
        entry: "examples/ui-controls/app.wodget",
        policy: "examples/ui-controls/policy.json",
        use_repo_root: true,
        profile: Profile::Uix1,
        base_path: "/apps/ui-controls/",
    },
];

#[derive(Clone, Debug, Serialize)]
pub struct WireGrant {
    pub actor: usize,
    pub capability: usize,
    pub binding: usize,
    pub export: usize,
    pub plan: usize,
    pub kind: u8,
}

#[derive(Clone, Debug, Serialize)]
pub struct WireFieldRule {
    pub name: usize,
    pub channel: u8,
    pub max_bytes: usize,
    pub fixed: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct WirePlan {
    pub origin: usize,
    pub method: u8,
    pub credentials: u8,
    pub request_bytes: usize,
    pub fields: Vec<WireFieldRule>,
}

#[derive(Clone, Debug, Serialize)]
pub struct RouteRule {
    pub slot: usize,
    pub path: String,
    pub method: String,
    pub method_code: u8,
    pub kind: String,
    pub operations: Vec<String>,
    pub request_bytes: usize,
    pub grant: WireGrant,
    pub plan: WirePlan,
}

#[derive(Clone, Debug, Serialize)]
pub struct AppNavTab {
    pub id: String,
    pub label: String,
    pub subtitle: String,
    pub href: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct WasmAppConfig {
    pub app_id: String,
    pub app_label: String,
    pub app_title: String,
    pub app_subtitle: String,
    pub profile: String,
    pub actor_count: usize,
    pub base_path: String,
    pub wir_url: String,
    pub actor_wasm_url: String,
    pub broker_wasm_url: String,
    pub baseline_app_js_bytes: usize,
    pub baseline_ses_js_bytes: usize,
    pub tabs: Vec<AppNavTab>,
    pub op_to_slot: BTreeMap<String, usize>,
    pub routes: Vec<RouteRule>,
}

pub struct CompiledWasmApp {
    pub spec: WasmAppSpec,
    #[allow(dead_code)]
    pub title: String,
    #[allow(dead_code)]
    pub actor_count: usize,
    pub index_html: Vec<u8>,
    pub app_css: Vec<u8>,
    pub app_wir: Vec<u8>,
    pub config_json: Vec<u8>,
    pub baseline_app_js_bytes: usize,
    pub baseline_ses_js_bytes: usize,
    #[allow(dead_code)]
    pub broker_policy: BrokerPolicy,
    pub broker_plans: Vec<Plan>,
    pub allowed_http_paths: BTreeSet<String>,
}

struct GroupedRoute {
    method_code: u8,
    kind_code: u8,
    request_bytes: usize,
    ops: BTreeSet<String>,
}

fn http_method_name(code: u8) -> &'static str {
    match code {
        METHOD_GET => "GET",
        METHOD_POST => "POST",
        METHOD_PUT => "PUT",
        METHOD_PATCH => "PATCH",
        METHOD_DELETE => "DELETE",
        _ => "POST",
    }
}

fn parse_method_code(method: &str) -> u8 {
    match method.to_ascii_uppercase().as_str() {
        "GET" => METHOD_GET,
        "POST" => METHOD_POST,
        "PUT" => METHOD_PUT,
        "PATCH" => METHOD_PATCH,
        "DELETE" => METHOD_DELETE,
        _ => METHOD_POST,
    }
}

fn html_escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

pub fn derive_broker_policy(
    spec: &WasmAppSpec,
    title: &str,
    actor_count: usize,
    policy: &WodgetPolicy,
    baseline_app_js_bytes: usize,
    baseline_ses_js_bytes: usize,
) -> (BrokerPolicy, Vec<Plan>, WasmAppConfig, BTreeSet<String>) {
    let mut grouped: BTreeMap<(String, String), GroupedRoute> = BTreeMap::new();

    for (op_name, op_policy) in &policy.operations {
        let Some(binding) = policy.providers.get(&op_policy.binding) else {
            continue;
        };
        if !matches!(
            binding.transport,
            Transport::Json | Transport::Ndjson | Transport::Wire
        ) {
            continue;
        }
        let method_code = match binding.transport {
            Transport::Json | Transport::Ndjson => METHOD_POST,
            Transport::Wire => binding
                .configuration
                .as_ref()
                .and_then(|c| c.get("method"))
                .and_then(|v| v.as_str())
                .map_or(METHOD_GET, parse_method_code),
            _ => continue,
        };
        let kind_code = match op_policy.kind {
            OperationKind::Mutation => KIND_MUTATION,
            _ => KIND_QUERY,
        };
        let request_bytes = 65_536;
        let key = (
            http_method_name(method_code).to_owned(),
            binding.path.clone(),
        );
        let entry = grouped.entry(key).or_insert_with(|| GroupedRoute {
            method_code,
            kind_code,
            request_bytes,
            ops: BTreeSet::new(),
        });
        if kind_code == KIND_MUTATION {
            entry.kind_code = KIND_MUTATION;
        }
        entry.ops.insert(op_name.clone());
    }

    let mut declared = Vec::new();
    let mut approved = Vec::new();
    let mut plans = Vec::new();
    let mut routes = Vec::new();
    let mut op_to_slot = BTreeMap::new();
    let mut allowed_http_paths = BTreeSet::new();

    for (slot, ((method_str, path), group)) in grouped.into_iter().enumerate() {
        allowed_http_paths.insert(path.clone());
        let grant = Grant {
            actor: ACTOR_DEFAULT,
            capability: 100 + slot,
            binding: 1000 + slot,
            export: 2000 + slot,
            plan: slot,
            kind: group.kind_code,
        };
        declared.push(grant);
        approved.push(grant);

        let mut fields = Vec::new();
        let mut wire_fields = Vec::new();
        let mut field_id = 0usize;
        for seg in path.split('/').filter(|s| !s.is_empty()) {
            let max_bytes = seg.len().max(64);
            fields.push(FieldRule {
                name: field_id,
                channel: CHANNEL_PATH,
                max_bytes,
                fixed: Some(seg.as_bytes().to_vec()),
            });
            wire_fields.push(WireFieldRule {
                name: field_id,
                channel: CHANNEL_PATH,
                max_bytes,
                fixed: Some(seg.to_owned()),
            });
            field_id += 1;
        }
        if group.method_code != METHOD_GET {
            fields.push(FieldRule {
                name: field_id,
                channel: CHANNEL_HEADER,
                max_bytes: 64,
                fixed: Some(b"application/json".to_vec()),
            });
            wire_fields.push(WireFieldRule {
                name: field_id,
                channel: CHANNEL_HEADER,
                max_bytes: 64,
                fixed: Some("application/json".to_owned()),
            });
        }

        plans.push(Plan {
            origin: ORIGIN_SAME,
            method: group.method_code,
            credentials: 0,
            request_bytes: group.request_bytes,
            fields,
        });

        for op in &group.ops {
            op_to_slot.insert(op.clone(), slot);
        }

        routes.push(RouteRule {
            slot,
            path,
            method: method_str,
            method_code: group.method_code,
            kind: if group.kind_code == KIND_MUTATION {
                "mutation".to_owned()
            } else {
                "query".to_owned()
            },
            operations: group.ops.into_iter().collect(),
            request_bytes: group.request_bytes,
            grant: WireGrant {
                actor: grant.actor,
                capability: grant.capability,
                binding: grant.binding,
                export: grant.export,
                plan: grant.plan,
                kind: grant.kind,
            },
            plan: WirePlan {
                origin: ORIGIN_SAME,
                method: group.method_code,
                credentials: 0,
                request_bytes: group.request_bytes,
                fields: wire_fields,
            },
        });
    }

    let broker_policy = BrokerPolicy { declared, approved };
    let effects: Vec<Effect> = broker_policy
        .declared
        .iter()
        .enumerate()
        .map(|(slot, &grant)| Effect::Invoke {
            grant,
            declared_slot: slot,
            approved_slot: slot,
        })
        .collect();
    let verdict = check_plan(&broker_policy, &effects, effects.len().saturating_add(16));
    assert_eq!(
        verdict,
        Verdict::Accepted,
        "derived broker policy for {} must pass verified check_plan",
        spec.id
    );

    let tabs = SHOWCASE_APPS
        .iter()
        .map(|s| AppNavTab {
            id: s.id.to_owned(),
            label: s.label.to_owned(),
            subtitle: s.subtitle.to_owned(),
            href: s.base_path.to_owned(),
        })
        .collect();

    let config = WasmAppConfig {
        app_id: spec.id.to_owned(),
        app_label: spec.label.to_owned(),
        app_title: title.to_owned(),
        app_subtitle: spec.subtitle.to_owned(),
        profile: match spec.profile {
            Profile::Legacy => "web-legacy".to_owned(),
            Profile::Uix1 => "web-uix-1".to_owned(),
        },
        actor_count,
        base_path: spec.base_path.to_owned(),
        wir_url: format!("{}app.wir", spec.base_path),
        actor_wasm_url: "/actor_wasm_runtime.wasm".to_owned(),
        broker_wasm_url: "/fetch_broker_wasm.wasm".to_owned(),
        baseline_app_js_bytes,
        baseline_ses_js_bytes,
        tabs,
        op_to_slot,
        routes,
    };

    (broker_policy, plans, config, allowed_http_paths)
}

fn build_thin_index_html(title: &str, base_path: &str) -> String {
    let escaped_title = html_escape(title);
    format!(
        "<!doctype html>\n<html lang=\"en\" data-app-base=\"{base_path}\">\n<head>\n  <meta charset=\"utf-8\">\n  <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\n  <title>{escaped_title}</title>\n  <link rel=\"stylesheet\" href=\"/hud.css\">\n  <link rel=\"stylesheet\" href=\"{base_path}app.css\">\n</head>\n<body class=\"lab-actor-body\">\n  <div id=\"app\"></div>\n  <script src=\"/dom-shell.js\"></script>\n</body>\n</html>\n"
    )
}

fn compile_single_wasm_app(repo_root: &Path, spec: WasmAppSpec) -> Result<CompiledWasmApp, String> {
    let entry_path = repo_root.join(spec.entry);
    let policy_path = repo_root.join(spec.policy);
    let root_opt = spec.use_repo_root.then_some(repo_root);

    let policy_text = fs::read_to_string(&policy_path)
        .map_err(|e| format!("failed to read {}: {e}", policy_path.display()))?;
    let policy = WodgetPolicy::from_json(&policy_text)
        .map_err(|e| format!("failed to parse policy for {}: {e}", spec.id))?;
    let linked = source_files::load(&entry_path, root_opt)
        .map_err(|e| format!("failed to load {}: {e}", entry_path.display()))?;
    let base = ApplicationBase::parse(spec.base_path)
        .map_err(|e| format!("invalid base path {}: {e}", spec.base_path))?;

    let title = linked.program.title.clone();
    let actor_count = linked.program.actors.len();

    // Compile through the real Wodget compiler to get checked `ir.json` + `app.css`
    // and baseline JS byte counts — then DISCARD `app.js` and `ses.js` completely!
    let artifacts = linked
        .compile_profile_at(&policy, false, spec.profile, &base)
        .map_err(|e| format!("failed to compile {}: {e}", spec.id))?;

    let ir_json = artifacts
        .files
        .get("ir.json")
        .ok_or_else(|| format!("{}: missing ir.json artifact", spec.id))?;
    let app_css = artifacts
        .files
        .get("app.css")
        .ok_or_else(|| format!("{}: missing app.css artifact", spec.id))?
        .as_bytes()
        .to_vec();
    let baseline_app_js_bytes = artifacts.files.get("app.js").map_or(0, String::len);
    let baseline_ses_js_bytes = artifacts.files.get("ses.js").map_or(0, String::len);

    let app_wir = ir_encoder::encode_wir(ir_json, &linked.program, &policy)?;

    let (broker_policy, broker_plans, config, allowed_http_paths) = derive_broker_policy(
        &spec,
        &title,
        actor_count,
        &policy,
        baseline_app_js_bytes,
        baseline_ses_js_bytes,
    );

    let config_json = serde_json::to_vec(&config)
        .map_err(|e| format!("failed to serialize config for {}: {e}", spec.id))?;
    let index_html = build_thin_index_html(&title, spec.base_path).into_bytes();

    Ok(CompiledWasmApp {
        spec,
        title,
        actor_count,
        index_html,
        app_css,
        app_wir,
        config_json,
        baseline_app_js_bytes,
        baseline_ses_js_bytes,
        broker_policy,
        broker_plans,
        allowed_http_paths,
    })
}

pub fn compile_all_wasm_apps(repo_root: &Path) -> Result<Vec<CompiledWasmApp>, String> {
    let root = repo_root.to_path_buf();
    let limits = wodget::limits::CompilerLimits::default();
    let stack_bytes = limits.run(wodget::limits::compiler_stack_bytes);
    let handle = std::thread::Builder::new()
        .name("wodget-wasm-actor-compiler".into())
        .stack_size(stack_bytes)
        .spawn(move || {
            limits.run(|| {
                let mut apps = Vec::with_capacity(SHOWCASE_APPS.len());
                for spec in SHOWCASE_APPS {
                    apps.push(compile_single_wasm_app(&root, spec)?);
                }
                Ok(apps)
            })
        })
        .map_err(|e| format!("failed to spawn compiler thread: {e}"))?;

    handle
        .join()
        .map_err(|_| "compiler thread panicked".to_owned())?
}

fn locate_or_build_crate_wasm(
    repo_root: &Path,
    env_var: &str,
    crate_dir: &str,
    wasm_name: &str,
) -> io::Result<PathBuf> {
    if let Some(explicit) = env::var_os(env_var) {
        let path = PathBuf::from(explicit);
        if path.is_file() {
            return Ok(path);
        }
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("{env_var} does not exist: {}", path.display()),
        ));
    }

    let candidates = [
        repo_root.join(format!(
            "{crate_dir}/target/wasm32-wasip1/release/{wasm_name}"
        )),
        repo_root.join(format!(
            "{crate_dir}/target/wasm32-unknown-unknown/release/{wasm_name}"
        )),
    ];
    for candidate in &candidates {
        if candidate.is_file() {
            return Ok(candidate.clone());
        }
    }

    let manifest = repo_root.join(format!("{crate_dir}/Cargo.toml"));
    if manifest.is_file() {
        let status = Command::new("cargo")
            .args([
                "build",
                "--locked",
                "--release",
                "--target",
                "wasm32-wasip1",
                "--manifest-path",
            ])
            .arg(&manifest)
            .status()?;
        if status.success() && candidates[0].is_file() {
            return Ok(candidates[0].clone());
        }
        return Err(io::Error::other(format!(
            "failed to build {crate_dir} for wasm32-wasip1"
        )));
    }

    Err(io::Error::new(
        io::ErrorKind::NotFound,
        format!("{wasm_name} not found; build {crate_dir} or set {env_var}"),
    ))
}

fn load_wasm_file(path: PathBuf) -> io::Result<(Vec<u8>, PathBuf)> {
    let bytes = fs::read(&path)?;
    if bytes.len() < 8 || &bytes[..4] != b"\0asm" {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("invalid WASM magic in {}", path.display()),
        ));
    }
    Ok((bytes, path))
}

pub fn load_actor_wasm_bytes(repo_root: &Path) -> io::Result<(Vec<u8>, PathBuf)> {
    let path = locate_or_build_crate_wasm(
        repo_root,
        "WODGET_ACTOR_WASM",
        "crates/actor-wasm-runtime",
        "actor_wasm_runtime.wasm",
    )?;
    load_wasm_file(path)
}

pub fn load_broker_wasm_bytes(repo_root: &Path) -> io::Result<(Vec<u8>, PathBuf)> {
    let path = locate_or_build_crate_wasm(
        repo_root,
        "WODGET_BROKER_WASM",
        "crates/fetch-broker-wasm",
        "fetch_broker_wasm.wasm",
    )?;
    load_wasm_file(path)
}
