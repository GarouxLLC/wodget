//! In-memory compilation for browser hosts.
//!
//! A request carries an entry file, a map of module sources and a language
//! policy, and optionally a flow contract, compilation target (`wasm` by
//! default, or `web` for legacy JS+SES compatibility), and
//! `per_actor_isolation` boolean (`true` by default for `wasm`). The response
//! carries either the emitted files (plus base64-encoded binary contents such
//! as `actor-0.wir`..`actor-{N-1}.wir` in default per-actor mode, or `app.wir`
//! when `per_actor_isolation` is `false`) or diagnostics, and the contract's
//! rule statuses. This uses the same linker, checker, flow-contract analysis,
//! WASM backend and web backend as `check --flow-contract`, `compile-wasm` and
//! `compile-web`; only the acquisition differs: sources come from the request
//! instead of the file system, and programs that declare assets are rejected
//! because no asset bytes are supplied.
//!
//! A `discover` request lists what a flow contract may name in the program:
//! its named input sites and its capabilities. It reads no policy.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use wodget::{
    Diagnostic,
    check::{ContractOptions, Policy},
    flow_contract::{Contract, analysis::Report, sites},
    language::ast::OperationKind,
    limits::CompilerLimits,
    modules,
    wasm::{self, WasmEmitOptions},
    web::{ApplicationBase, profile::Profile},
};

/// Upper bound on a request: the module graph budget plus room for the policy
/// and JSON escaping.
pub const MAX_REQUEST_BYTES: usize = 16 * 1024 * 1024;

fn deserialize_present_value<'de, D>(deserializer: D) -> Result<Option<serde_json::Value>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    serde_json::Value::deserialize(deserializer).map(Some)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    /// `compile` (default) or `discover`.
    #[serde(default)]
    pub operation: Option<String>,
    /// Compilation target: `wasm` (default) or `web`.
    #[serde(default)]
    pub target: Option<String>,
    /// Entry file name within `sources`, for example `app.wodget`.
    pub entry: String,
    /// Module sources by relative path. Imports resolve within this map only.
    pub sources: BTreeMap<String, String>,
    /// The language policy as JSON text. Required to compile; `discover`
    /// ignores it.
    #[serde(default)]
    pub policy: Option<String>,
    /// A flow contract as JSON text. When present, the program is checked
    /// against its rules before it is compiled, as `check --flow-contract`
    /// does. When absent, no flow rule is checked unless `require_flow_contract`
    /// is true.
    #[serde(default)]
    pub flow_contract: Option<String>,
    /// When true, reject compile requests that omit `flow_contract` or supply a
    /// contract with zero rules (`FLOW_CONTRACT_REQUIRED`).
    #[serde(default)]
    pub require_flow_contract: Option<bool>,
    /// `web-uix-1` (default) or `web-legacy`.
    #[serde(default)]
    pub profile: Option<String>,
    /// Deployment path such as `/` (default).
    #[serde(default)]
    pub application_base: Option<String>,
    /// Per-actor isolation for `wasm` compile requests (`true` by default).
    /// Must be a JSON boolean when supplied; rejected on `discover` or `web`.
    #[serde(default, deserialize_with = "deserialize_present_value")]
    pub per_actor_isolation: Option<serde_json::Value>,
}

#[derive(Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Response {
    Compiled {
        target: String,
        files: BTreeMap<String, String>,
        binary_files: Vec<String>,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        binary_contents: BTreeMap<String, String>,
        warnings: Vec<Diagnostic>,
        flow: Flow,
    },
    Rejected {
        diagnostics: Vec<Diagnostic>,
        /// Every rule's status, when the program passed all other checks and
        /// a flow rule did not pass.
        #[serde(skip_serializing_if = "Option::is_none")]
        flow: Option<Flow>,
    },
    Discovered {
        /// Named input sites, such as `actor:intake/ssn`.
        input_sites: Vec<String>,
        capabilities: Vec<Capability>,
    },
}

/// What the flow-contract check reported.
#[derive(Serialize)]
pub struct Flow {
    /// The contract's canonical identity, as `check` prints it.
    pub identity: String,
    /// `checked`, `not_requested`, or `failed` when a rule did not pass.
    pub status: String,
    pub rules: Vec<Rule>,
}

#[derive(Serialize)]
pub struct Rule {
    pub id: String,
    /// `passed`, `violated`, `unsupported` or `unresolved`.
    pub status: String,
}

impl Flow {
    fn of(identity: String, report: &Report) -> Self {
        Self {
            identity,
            status: report
                .status
                .map_or("failed", |status| status.name())
                .into(),
            rules: report
                .rules
                .iter()
                .map(|rule| Rule {
                    id: rule.id.clone(),
                    status: rule.status.name().into(),
                })
                .collect(),
        }
    }
}

/// A capability a flow contract may name: a shared write capability
/// (`write`) or an operation (`query`, `mutation`, `stream` or `view`).
#[derive(Serialize)]
pub struct Capability {
    pub name: String,
    pub kind: String,
}

fn reject(code: &str, message: impl Into<String>) -> Response {
    Response::Rejected {
        diagnostics: vec![Diagnostic::new(code, message, 1, 1)],
        flow: None,
    }
}

/// Compile one request under the default compiler limits.
pub fn compile(request: &Request) -> Response {
    CompilerLimits::default().run(|| {
        let result = match request.operation.as_deref() {
            None | Some("compile") => compile_checked(request),
            Some("discover") => discover(request),
            Some(other) => Err(Diagnostic::new(
                "REQUEST_FORMAT",
                format!("unknown operation {other}; expected compile or discover"),
                1,
                1,
            )),
        };
        match result {
            Ok(response) => response,
            Err(diagnostic) => Response::Rejected {
                diagnostics: vec![diagnostic],
                flow: None,
            },
        }
    })
}

fn link(request: &Request) -> Result<modules::LinkedProgram, Diagnostic> {
    let mut sources = BTreeMap::new();
    for (path, text) in &request.sources {
        sources.insert(
            modules::resolve_path("", &format!("./{path}"))?,
            text.clone(),
        );
    }
    let entry = modules::resolve_path("", &format!("./{}", request.entry))?;
    if !sources.contains_key(&entry) {
        return Err(Diagnostic::new(
            "MODULE_IO",
            format!("entry {entry} is not among the supplied sources"),
            1,
            1,
        ));
    }
    modules::link(&entry, &sources)
}

/// The file name contract diagnostics carry, since the contract is not one
/// of the request's sources.
pub const CONTRACT_FILE: &str = "flow.contract.json";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Target {
    Wasm,
    Web,
}

impl Target {
    fn parse(raw: Option<&str>) -> Result<Self, Diagnostic> {
        match raw {
            None | Some("wasm") => Ok(Self::Wasm),
            Some("web") => Ok(Self::Web),
            Some(other) => Err(Diagnostic::new(
                "REQUEST_FORMAT",
                format!("unknown target {other}; expected wasm or web"),
                1,
                1,
            )),
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Wasm => "wasm",
            Self::Web => "web",
        }
    }
}

const BASE64_TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Standard RFC 4648 base64 encoder with `=` padding.
fn encode_base64(input: &[u8]) -> String {
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0];
        let b1 = chunk.get(1).copied().unwrap_or(0);
        let b2 = chunk.get(2).copied().unwrap_or(0);
        let triple = (u32::from(b0) << 16) | (u32::from(b1) << 8) | u32::from(b2);
        out.push(BASE64_TABLE[((triple >> 18) & 0x3f) as usize] as char);
        out.push(BASE64_TABLE[((triple >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(BASE64_TABLE[((triple >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(BASE64_TABLE[(triple & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

fn parse_per_actor_isolation(raw: Option<&serde_json::Value>) -> Result<Option<bool>, Diagnostic> {
    match raw {
        None => Ok(None),
        Some(serde_json::Value::Bool(enabled)) => Ok(Some(*enabled)),
        Some(_) => Err(Diagnostic::new(
            "REQUEST_FORMAT",
            "per_actor_isolation must be a boolean",
            1,
            1,
        )),
    }
}

fn compile_checked(request: &Request) -> Result<Response, Diagnostic> {
    let target = Target::parse(request.target.as_deref())?;
    let per_actor_isolation = parse_per_actor_isolation(request.per_actor_isolation.as_ref())?;
    if target == Target::Web && per_actor_isolation.is_some() {
        return Err(Diagnostic::new(
            "REQUEST_FORMAT",
            "per_actor_isolation is only supported for the wasm target",
            1,
            1,
        ));
    }
    let policy = Policy::from_json(request.policy.as_deref().ok_or_else(|| {
        Diagnostic::new("REQUEST_FORMAT", "a compile request needs a policy", 1, 1)
    })?)?;
    let profile = match request.profile.as_deref() {
        None => Profile::default(),
        Some(name) => Profile::parse(name)?,
    };
    let base = match request.application_base.as_deref() {
        None => ApplicationBase::default(),
        Some(path) => ApplicationBase::parse(path)?,
    };
    let contract = request
        .flow_contract
        .as_deref()
        .map(|text| {
            Contract::from_boundary(Some(text)).map_err(|error| {
                let mut diagnostic = Diagnostic::new(error.code.name(), error.to_string(), 0, 0);
                diagnostic.source = Some(CONTRACT_FILE.into());
                diagnostic
            })
        })
        .transpose()?;
    if request.require_flow_contract.unwrap_or(false) {
        wodget::flow_contract::require_contract(contract.as_ref()).map_err(|mut diagnostic| {
            diagnostic.source = Some(CONTRACT_FILE.into());
            diagnostic
        })?;
    }
    let linked = link(request)?.with_asset_snapshots(&BTreeMap::new())?;
    let flow = match &contract {
        None => Flow {
            identity: Contract::empty().identity(),
            status: "not_requested".into(),
            rules: vec![],
        },
        Some(contract) => match linked.check_profile_with_contract(
            &policy,
            profile,
            ContractOptions::new(contract),
        ) {
            Ok(checked) => Flow::of(
                checked.flow_contract_identity().to_owned(),
                checked.flow_contract(),
            ),
            Err(failure) => {
                return Ok(match failure.report {
                    Some(report) => Response::Rejected {
                        flow: Some(Flow::of(contract.identity(), &report)),
                        diagnostics: report.diagnostics,
                    },
                    None => Response::Rejected {
                        diagnostics: vec![failure.diagnostic],
                        flow: None,
                    },
                });
            }
        },
    };

    match target {
        Target::Wasm => {
            let options = WasmEmitOptions {
                base,
                per_actor_isolation: per_actor_isolation.unwrap_or(true),
                ..WasmEmitOptions::default()
            };
            let bundle = wasm::compile_wasm_linked(
                &linked,
                &policy,
                profile,
                contract.as_ref().map(ContractOptions::new),
                &options,
            )
            .map_err(|failure| failure.diagnostic)?;

            let mut files = bundle.extra_text_files;
            files.insert("app.css".to_owned(), bundle.app_css);
            files.insert("dom-shell.mjs".to_owned(), bundle.dom_shell_mjs);
            files.insert("manifest.json".to_owned(), bundle.manifest_json);
            if let Some(index_html) = bundle.index_html {
                files.insert("index.html".to_owned(), index_html);
            }

            let mut binary_contents = BTreeMap::new();
            if let Some(app_wir) = bundle.app_wir {
                binary_contents.insert("app.wir".to_owned(), encode_base64(&app_wir));
            }
            for (name, bytes) in bundle.binary_files {
                binary_contents.insert(name, encode_base64(&bytes));
            }
            let binary_files = binary_contents.keys().cloned().collect();

            Ok(Response::Compiled {
                target: target.name().into(),
                files,
                binary_files,
                binary_contents,
                warnings: bundle.warnings,
                flow,
            })
        }
        Target::Web => {
            let artifacts = linked.compile_profile_at(&policy, false, profile, &base)?;
            let mut binary_contents = BTreeMap::new();
            for (name, bin) in &artifacts.binary_files {
                binary_contents.insert(name.clone(), encode_base64(bin.bytes()));
            }
            let binary_files = artifacts.binary_files.keys().cloned().collect();
            Ok(Response::Compiled {
                target: target.name().into(),
                files: artifacts.files,
                binary_files,
                binary_contents,
                warnings: artifacts.warnings,
                flow,
            })
        }
    }
}

/// The named input sites and capabilities of a linked program, as the
/// compiler's own input-site pass records them. Nothing is checked against a
/// policy, and no edge is proposed.
fn discover(request: &Request) -> Result<Response, Diagnostic> {
    if parse_per_actor_isolation(request.per_actor_isolation.as_ref())?.is_some() {
        return Err(Diagnostic::new(
            "REQUEST_FORMAT",
            "per_actor_isolation is only supported for wasm compile requests",
            1,
            1,
        ));
    }
    if request.require_flow_contract.is_some() {
        return Err(Diagnostic::new(
            "REQUEST_FORMAT",
            "require_flow_contract is only supported for compile requests",
            1,
            1,
        ));
    }
    let mut program = link(request)?.program;
    let declared = sites::collect(&mut program)?;
    let input_sites = declared.declared().keys().cloned().collect();
    let mut capabilities: Vec<Capability> = program
        .capabilities
        .iter()
        .map(|capability| Capability {
            name: capability.name.clone(),
            kind: "write".into(),
        })
        .collect();
    capabilities.extend(program.operations.iter().map(|operation| {
        Capability {
            name: operation.name.clone(),
            kind: match operation.kind {
                OperationKind::View => "view",
                OperationKind::Query => "query",
                OperationKind::Mutation => "mutation",
                OperationKind::Stream => "stream",
            }
            .into(),
        }
    }));
    capabilities.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(Response::Discovered {
        input_sites,
        capabilities,
    })
}

/// Decode a JSON request, compile it and encode the JSON response.
pub fn handle(input: &[u8]) -> Vec<u8> {
    let response = if input.len() > MAX_REQUEST_BYTES {
        reject("REQUEST_SIZE", "compile request exceeds 16 MiB")
    } else {
        match serde_json::from_slice::<Request>(input) {
            Ok(request) => compile(&request),
            Err(error) => reject(
                "REQUEST_FORMAT",
                format!("invalid compile request: {error}"),
            ),
        }
    };
    serde_json::to_vec(&response).expect("responses serialize")
}

#[cfg(test)]
mod tests {
    use super::encode_base64;

    #[test]
    fn base64_matches_rfc4648_vectors() {
        assert_eq!(encode_base64(b""), "");
        assert_eq!(encode_base64(b"f"), "Zg==");
        assert_eq!(encode_base64(b"fo"), "Zm8=");
        assert_eq!(encode_base64(b"foo"), "Zm9v");
        assert_eq!(encode_base64(b"foob"), "Zm9vYg==");
        assert_eq!(encode_base64(b"fooba"), "Zm9vYmE=");
        assert_eq!(encode_base64(b"foobar"), "Zm9vYmFy");
        assert_eq!(encode_base64(b"WIR1"), "V0lSMQ==");
        assert_eq!(encode_base64(&[0x00, 0x10, 0x83, 0xff]), "ABCD/w==");
    }
}
