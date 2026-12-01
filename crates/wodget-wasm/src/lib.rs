//! In-memory compilation for browser hosts.
//!
//! A request carries an entry file, a map of module sources and a language
//! policy, and optionally a flow contract. The response carries either the
//! emitted files or diagnostics, and the contract's rule statuses. This uses
//! the same linker, checker, flow-contract analysis and web backend as
//! `check --flow-contract` and `compile-web`; only the acquisition differs:
//! sources come from the request instead of the file system, and programs that
//! declare assets are rejected because no asset bytes are supplied.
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
    web::{ApplicationBase, profile::Profile},
};

/// Upper bound on a request: the module graph budget plus room for the policy
/// and JSON escaping.
pub const MAX_REQUEST_BYTES: usize = 16 * 1024 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    /// `compile` (default) or `discover`.
    #[serde(default)]
    pub operation: Option<String>,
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
    /// does. When absent, no flow rule is checked.
    #[serde(default)]
    pub flow_contract: Option<String>,
    /// `web-legacy` (default) or `web-uix-1`.
    #[serde(default)]
    pub profile: Option<String>,
    /// Deployment path such as `/` (default).
    #[serde(default)]
    pub application_base: Option<String>,
}

#[derive(Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Response {
    Compiled {
        files: BTreeMap<String, String>,
        binary_files: Vec<String>,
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

fn compile_checked(request: &Request) -> Result<Response, Diagnostic> {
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
    let linked = link(request)?.with_asset_snapshots(&BTreeMap::new())?;
    let flow = match &contract {
        None => Flow {
            identity: Contract::empty().identity(),
            status: "not_requested".into(),
            rules: vec![],
        },
        Some(contract) => {
            match linked.check_profile_with_contract(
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
            }
        }
    };
    let artifacts = linked.compile_profile_at(&policy, false, profile, &base)?;
    Ok(Response::Compiled {
        binary_files: artifacts.binary_files.keys().cloned().collect(),
        warnings: artifacts.warnings,
        files: artifacts.files,
        flow,
    })
}

/// The named input sites and capabilities of a linked program, as the
/// compiler's own input-site pass records them. Nothing is checked against a
/// policy, and no edge is proposed.
fn discover(request: &Request) -> Result<Response, Diagnostic> {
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
