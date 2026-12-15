//! Compiles real Wodget transactional example apps via the `wodget` library APIs
//! and derives Verus-verified `fetch-boundary-checked` policies & request plans
//! directly from each app's checked `policy.json` operations and provider routes.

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
    web::{ApplicationBase, navigation::Plan as NavPlan, profile::Profile},
};

pub const INTERCEPTOR_JS: &str = include_str!("web/wasm-broker-interceptor.js");
pub const HUD_CSS: &str = include_str!("web/wasm-broker-hud.css");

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

/// Metadata for each real example app compiled into the showcase.
#[derive(Clone, Copy, Debug)]
pub struct ExampleSpec {
    pub id: &'static str,
    pub label: &'static str,
    pub subtitle: &'static str,
    pub entry: &'static str,
    pub policy: &'static str,
    pub use_repo_root: bool,
    pub profile: Profile,
    pub base_path: &'static str,
}

pub const SHOWCASE_APPS: [ExampleSpec; 3] = [
    ExampleSpec {
        id: "crm",
        label: "CRM Workspace",
        subtitle: "Multi-actor CRUD, search & pipeline",
        entry: "examples/crm/app.wodget",
        policy: "examples/crm/policy.json",
        use_repo_root: false,
        profile: Profile::Legacy,
        base_path: "/apps/crm/",
    },
    ExampleSpec {
        id: "crm-board",
        label: "CRM Board",
        subtitle: "Kanban pipeline stages & mutations",
        entry: "examples/crm-board/app.wodget",
        policy: "examples/crm-board/policy.json",
        use_repo_root: false,
        profile: Profile::Legacy,
        base_path: "/apps/crm-board/",
    },
    ExampleSpec {
        id: "plan-review",
        label: "Plan Review",
        subtitle: "UIX-1 split-pane document reviewer",
        entry: "examples/plan-review/app.wodget",
        policy: "examples/plan-review/policy.json",
        use_repo_root: true,
        profile: Profile::Uix1,
        base_path: "/apps/plan-review/",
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
    pub actors: Vec<String>,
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
pub struct BrokerAppConfig {
    pub app_id: String,
    pub app_label: String,
    pub app_title: String,
    pub app_subtitle: String,
    pub profile: String,
    pub actor_count: usize,
    pub base_path: String,
    pub wasm_url: String,
    pub tabs: Vec<AppNavTab>,
    pub routes: Vec<RouteRule>,
}

pub struct CompiledApp {
    pub spec: ExampleSpec,
    #[allow(dead_code)]
    pub title: String,
    #[allow(dead_code)]
    pub actor_count: usize,
    pub base: ApplicationBase,
    pub nav_routes: Vec<NavPlan>,
    pub files: BTreeMap<String, Vec<u8>>,
    #[allow(dead_code)]
    pub broker_policy: BrokerPolicy,
    #[allow(dead_code)]
    pub broker_plans: Vec<Plan>,
    #[allow(dead_code)]
    pub broker_config: BrokerAppConfig,
    pub allowed_http_paths: BTreeSet<String>,
}

#[derive(Clone, Copy, Debug)]
struct OpRouteEntry {
    method_code: u8,
    kind_code: u8,
    request_bytes: usize,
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

struct GroupedRoute {
    meta: OpRouteEntry,
    ops: BTreeSet<String>,
    actors: BTreeSet<String>,
}

/// Derives `fetch-boundary-checked` `Policy` + `Plan`s + browser wire metadata
/// strictly from a checked Wodget `Policy`'s declared HTTP provider bindings.
pub fn derive_broker_policy(
    spec: &ExampleSpec,
    title: &str,
    actor_count: usize,
    policy: &WodgetPolicy,
) -> (BrokerPolicy, Vec<Plan>, BrokerAppConfig, BTreeSet<String>) {
    // Group operations by canonical (method, path) so each HTTP endpoint gets an
    // exact deterministic plan and grant slot.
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
        let request_bytes = if binding.path.starts_with("/demo-api/p7_") {
            2_000_000
        } else {
            65_536
        };

        let key = (
            http_method_name(method_code).to_owned(),
            binding.path.clone(),
        );
        let entry = grouped.entry(key).or_insert_with(|| GroupedRoute {
            meta: OpRouteEntry {
                method_code,
                kind_code,
                request_bytes,
            },
            ops: BTreeSet::new(),
            actors: BTreeSet::new(),
        });
        // If any operation sharing this route is a mutation, keep mutation kind.
        if kind_code == KIND_MUTATION {
            entry.meta.kind_code = KIND_MUTATION;
        }
        entry.meta.request_bytes = entry.meta.request_bytes.max(request_bytes);
        entry.ops.insert(op_name.clone());

        for (actor_name, actor_policy) in &policy.actors {
            if actor_policy.uses.iter().any(|u| u == op_name) {
                entry.actors.insert(actor_name.clone());
            }
        }
    }

    let mut declared = Vec::new();
    let mut approved = Vec::new();
    let mut plans = Vec::new();
    let mut routes = Vec::new();
    let mut allowed_http_paths = BTreeSet::new();

    for (slot, ((method_str, path), GroupedRoute { meta, ops, actors })) in
        grouped.into_iter().enumerate()
    {
        allowed_http_paths.insert(path.clone());

        let grant = Grant {
            actor: ACTOR_DEFAULT,
            capability: 100 + slot,
            binding: 1000 + slot,
            export: 2000 + slot,
            plan: slot,
            kind: meta.kind_code,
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

        // For JSON/NDJSON POST operations, require exact `content-type: application/json`.
        if meta.method_code != METHOD_GET {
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
            method: meta.method_code,
            credentials: 0,
            request_bytes: meta.request_bytes,
            fields,
        });

        routes.push(RouteRule {
            slot,
            path,
            method: method_str,
            method_code: meta.method_code,
            kind: if meta.kind_code == KIND_MUTATION {
                "mutation".to_owned()
            } else {
                "query".to_owned()
            },
            operations: ops.into_iter().collect(),
            actors: actors.into_iter().collect(),
            request_bytes: meta.request_bytes,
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
                method: meta.method_code,
                credentials: 0,
                request_bytes: meta.request_bytes,
                fields: wire_fields,
            },
        });
    }

    let broker_policy = BrokerPolicy { declared, approved };

    // Verify the derived policy passes `fetch_boundary_checked::effect_plan::check_plan`.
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

    let config = BrokerAppConfig {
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
        wasm_url: "/fetch_broker_wasm.wasm".to_owned(),
        tabs,
        routes,
    };

    (broker_policy, plans, config, allowed_http_paths)
}

fn inject_broker_into_html(html: &str, base_path: &str) -> Result<String, String> {
    let hud_link = r#"<link rel="stylesheet" href="/wasm-broker-hud.css">"#;
    let html = html.replacen("</head>", &format!("{hud_link}</head>"), 1);

    let ses_tag = format!(r#"<script src="{base_path}ses.js"></script>"#);
    if !html.contains(&ses_tag) {
        return Err(format!(
            "compiled index.html missing expected SES script tag `{ses_tag}`"
        ));
    }
    let broker_tags = format!(
        r#"<script src="{base_path}broker-config.js"></script><script src="/wasm-broker-interceptor.js"></script>{ses_tag}"#
    );
    let html = html.replacen(&ses_tag, &broker_tags, 1);

    // Add `lab-broker-body` class on `<body>` (UIX-safe `lab-*` prefix).
    let html = html.replacen("<body>", r#"<body class="lab-broker-body">"#, 1);
    Ok(html)
}

fn compile_single_app_on_current_thread(
    repo_root: &Path,
    spec: ExampleSpec,
) -> Result<CompiledApp, String> {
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

    let artifacts = linked
        .compile_profile_at(&policy, false, spec.profile, &base)
        .map_err(|e| format!("failed to compile {}: {e}", spec.id))?;

    let nav_routes: Vec<NavPlan> = match artifacts.files.get("routes.json") {
        Some(raw) => serde_json::from_str(raw)
            .map_err(|e| format!("invalid routes.json for {}: {e}", spec.id))?,
        None => Vec::new(),
    };

    let (broker_policy, broker_plans, broker_config, allowed_http_paths) =
        derive_broker_policy(&spec, &title, actor_count, &policy);

    let mut files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    for (name, content) in artifacts.files {
        if name == "index.html" {
            let patched = inject_broker_into_html(&content, spec.base_path)?;
            files.insert(name, patched.into_bytes());
        } else {
            files.insert(name, content.into_bytes());
        }
    }
    for (name, artifact) in artifacts.binary_files {
        files.insert(name, artifact.bytes().to_vec());
    }

    let config_json = serde_json::to_string(&broker_config)
        .map_err(|e| format!("failed to serialize broker config for {}: {e}", spec.id))?;
    let config_js =
        format!("'use strict';\nglobalThis.__WODGET_BROKER_CONFIG__ = {config_json};\n");
    files.insert("broker-config.js".to_owned(), config_js.into_bytes());

    Ok(CompiledApp {
        spec,
        title,
        actor_count,
        base,
        nav_routes,
        files,
        broker_policy,
        broker_plans,
        broker_config,
        allowed_http_paths,
    })
}

/// Compiles all 3 real Wodget showcase applications on a worker thread with the
/// compiler's declared stack size (avoiding Windows 1 MiB default stack limits).
pub fn compile_all_apps(repo_root: &Path) -> Result<Vec<CompiledApp>, String> {
    let root = repo_root.to_path_buf();
    let limits = wodget::limits::CompilerLimits::default();
    let stack_bytes = limits.run(wodget::limits::compiler_stack_bytes);
    let handle = std::thread::Builder::new()
        .name("wodget-showcase-compiler".into())
        .stack_size(stack_bytes)
        .spawn(move || {
            limits.run(|| {
                let mut apps = Vec::with_capacity(SHOWCASE_APPS.len());
                for spec in SHOWCASE_APPS {
                    apps.push(compile_single_app_on_current_thread(&root, spec)?);
                }
                Ok(apps)
            })
        })
        .map_err(|e| format!("failed to spawn compiler thread: {e}"))?;

    handle
        .join()
        .map_err(|_| "compiler thread panicked".to_owned())?
}

/// Resolves the compiled `fetch_broker_wasm.wasm` artifact path:
/// 1. `WODGET_BROKER_WASM` env override if set.
/// 2. `crates/fetch-broker-wasm/target/wasm32-wasip1/release/fetch_broker_wasm.wasm`.
/// 3. `crates/fetch-broker-wasm/target/wasm32-unknown-unknown/release/fetch_broker_wasm.wasm`.
///
/// Builds `crates/fetch-broker-wasm` for `wasm32-wasip1` if missing.
pub fn locate_or_build_wasm(repo_root: &Path) -> io::Result<PathBuf> {
    if let Some(explicit) = env::var_os("WODGET_BROKER_WASM") {
        let path = PathBuf::from(explicit);
        if path.is_file() {
            return Ok(path);
        }
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("WODGET_BROKER_WASM does not exist: {}", path.display()),
        ));
    }

    let candidates = [
        repo_root
            .join("crates/fetch-broker-wasm/target/wasm32-wasip1/release/fetch_broker_wasm.wasm"),
        repo_root.join(
            "crates/fetch-broker-wasm/target/wasm32-unknown-unknown/release/fetch_broker_wasm.wasm",
        ),
    ];
    for candidate in &candidates {
        if candidate.is_file() {
            return Ok(candidate.clone());
        }
    }

    let manifest = repo_root.join("crates/fetch-broker-wasm/Cargo.toml");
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
        return Err(io::Error::other(
            "failed to build crates/fetch-broker-wasm for wasm32-wasip1",
        ));
    }

    Err(io::Error::new(
        io::ErrorKind::NotFound,
        "fetch_broker_wasm.wasm not found; build crates/fetch-broker-wasm or set WODGET_BROKER_WASM",
    ))
}

pub fn load_wasm_bytes(repo_root: &Path) -> io::Result<(Vec<u8>, PathBuf)> {
    let path = locate_or_build_wasm(repo_root)?;
    let bytes = fs::read(&path)?;
    if bytes.len() < 8 || &bytes[..4] != b"\0asm" {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("invalid WASM magic in {}", path.display()),
        ));
    }
    Ok((bytes, path))
}
