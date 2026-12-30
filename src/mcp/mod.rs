//! Stdio Agent MCP Server (`wodget mcp`) for deterministic analysis,
//! flow-contract checking, and opt-in local synthetic browser preview.

pub mod browser_preview;
pub mod rpc;
pub mod tools;
pub mod workspace;

pub use rpc::McpServer;
pub use workspace::{BatchWriteError, PendingWrite, max_file_bytes_for_path};

use std::{io, path::PathBuf};

const USAGE: &str = "Usage: wodget mcp --workspace <dir> [--policy <path>] [--flow-contract <path>] [--readonly] [--enable-browser-preview]";

/// Configuration parsed from `wodget mcp` CLI flags.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct McpConfig {
    pub workspace: PathBuf,
    pub policy: Option<PathBuf>,
    pub flow_contract: Option<PathBuf>,
    pub readonly: bool,
    pub enable_browser_preview: bool,
}

impl McpConfig {
    /// Creates a minimal configuration targeting `workspace` with default options.
    pub fn new(workspace: impl Into<PathBuf>) -> Self {
        Self {
            workspace: workspace.into(),
            policy: None,
            flow_contract: None,
            readonly: false,
            enable_browser_preview: false,
        }
    }
}

/// Parses CLI arguments after the `mcp` subcommand into an [`McpConfig`].
///
/// Accepts both `--flag value` and `--flag=value`. Rejects unknown flags,
/// duplicate flags, missing flag values, positional arguments, and missing
/// `--workspace`.
pub fn parse_cli_args(args: &[String]) -> Result<McpConfig, String> {
    let mut workspace: Option<PathBuf> = None;
    let mut policy: Option<PathBuf> = None;
    let mut flow_contract: Option<PathBuf> = None;
    let mut readonly = false;
    let mut enable_browser_preview = false;

    let mut i = 0usize;
    while i < args.len() {
        let arg = args[i].as_str();
        if let Some(val) = arg.strip_prefix("--workspace=") {
            set_unique_path(&mut workspace, val, "--workspace")?;
        } else if arg == "--workspace" {
            let val = next_flag_value(args, &mut i, "--workspace")?;
            set_unique_path(&mut workspace, val, "--workspace")?;
        } else if let Some(val) = arg.strip_prefix("--policy=") {
            set_unique_path(&mut policy, val, "--policy")?;
        } else if arg == "--policy" {
            let val = next_flag_value(args, &mut i, "--policy")?;
            set_unique_path(&mut policy, val, "--policy")?;
        } else if let Some(val) = arg.strip_prefix("--flow-contract=") {
            set_unique_path(&mut flow_contract, val, "--flow-contract")?;
        } else if arg == "--flow-contract" {
            let val = next_flag_value(args, &mut i, "--flow-contract")?;
            set_unique_path(&mut flow_contract, val, "--flow-contract")?;
        } else if arg == "--readonly" {
            if readonly {
                return Err(format!("--readonly supplied more than once\n{USAGE}"));
            }
            readonly = true;
        } else if arg.starts_with("--readonly=") {
            return Err(format!("--readonly does not accept a value\n{USAGE}"));
        } else if arg == "--enable-browser-preview" {
            if enable_browser_preview {
                return Err(format!(
                    "--enable-browser-preview supplied more than once\n{USAGE}"
                ));
            }
            enable_browser_preview = true;
        } else if arg.starts_with("--enable-browser-preview=") {
            return Err(format!(
                "--enable-browser-preview does not accept a value\n{USAGE}"
            ));
        } else {
            return Err(format!("unknown or unexpected argument `{arg}`\n{USAGE}"));
        }
        i += 1;
    }

    let Some(workspace) = workspace else {
        return Err(format!("missing required --workspace <dir>\n{USAGE}"));
    };

    Ok(McpConfig {
        workspace,
        policy,
        flow_contract,
        readonly,
        enable_browser_preview,
    })
}

fn next_flag_value<'a>(
    args: &'a [String],
    index: &mut usize,
    flag: &str,
) -> Result<&'a str, String> {
    let next = *index + 1;
    let Some(val) = args.get(next) else {
        return Err(format!("{flag} requires a value\n{USAGE}"));
    };
    if val.is_empty() || val.starts_with("--") {
        return Err(format!("{flag} requires a value\n{USAGE}"));
    }
    *index = next;
    Ok(val.as_str())
}

fn set_unique_path(slot: &mut Option<PathBuf>, raw: &str, flag: &str) -> Result<(), String> {
    if raw.is_empty() {
        return Err(format!("{flag} requires a non-empty path\n{USAGE}"));
    }
    if slot.is_some() {
        return Err(format!("{flag} supplied more than once\n{USAGE}"));
    }
    *slot = Some(PathBuf::from(raw));
    Ok(())
}

/// Entrypoint for `wodget mcp ...` running over standard input/output.
pub fn run_cli(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let config = parse_cli_args(args)?;
    let mut server = McpServer::new(config)?;
    let stdin = io::stdin();
    let stdout = io::stdout();
    server.serve(stdin.lock(), stdout.lock())?;
    Ok(())
}
