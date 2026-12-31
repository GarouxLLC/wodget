//! Stdio Language Server Protocol (LSP) frontend for Wodget (`wodget lsp`, Spec Section 3).

pub mod handlers;
pub mod rpc;
pub mod workspace;

use crate::lsp::{
    rpc::{
        FrameError, IncomingMessage, PARSE_ERROR, RpcError, err_response, ok_response, read_frame,
        write_message,
    },
    workspace::LspWorkspace,
};
use serde_json::Value;
use std::{
    env,
    io::{self, BufRead, Write},
    panic::{AssertUnwindSafe, catch_unwind},
    path::PathBuf,
};

/// Configuration for launching [`LspServer`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LspConfig {
    /// Optional CLI-pinned workspace root directory (`--workspace <dir>`).
    /// When `None`, `initialize.rootUri` / `workspaceFolders` / current working directory is used.
    pub workspace: Option<PathBuf>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LifecycleState {
    Uninitialized,
    Initialized,
    ShuttingDown,
    Exited,
}

/// Pure-Rust stdio Language Server backed by [`crate::ide::IdeEngine`].
pub struct LspServer {
    config: LspConfig,
    workspace: Option<LspWorkspace>,
    pinned_limits: Option<crate::limits::CompilerLimits>,
    state: LifecycleState,
    clean_shutdown: bool,
}

impl LspServer {
    /// Creates a new [`LspServer`]. If `config.workspace` is specified, validates and loads it
    /// eagerly (deferring `WORKSPACE_FILE_LIMIT` discovery overflow so `initialize` surfaces a
    /// visible LSP error and blocks workspace edits until complete discovery succeeds).
    pub fn new(config: LspConfig) -> Result<Self, Box<dyn std::error::Error>> {
        let mut pinned_limits = None;
        let workspace = match &config.workspace {
            Some(dir) => match LspWorkspace::from_dir(dir) {
                Ok(ws) => Some(ws),
                Err(err) if err.code == "WORKSPACE_FILE_LIMIT" => {
                    pinned_limits = Some(crate::limits::CompilerLimits::current());
                    None
                }
                Err(err) => return Err(err.into()),
            },
            None => None,
        };
        Ok(Self {
            config,
            workspace,
            pinned_limits,
            state: LifecycleState::Uninitialized,
            clean_shutdown: false,
        })
    }

    /// Returns `true` if the client executed a clean `shutdown` -> `exit` sequence.
    pub fn exited_cleanly(&self) -> bool {
        self.clean_shutdown
    }

    /// Runs the `Content-Length` framed JSON-RPC 2.0 LSP loop over `reader` and `writer`.
    pub fn serve<R: BufRead, W: Write>(
        &mut self,
        mut reader: R,
        mut writer: W,
    ) -> Result<(), Box<dyn std::error::Error>> {
        while self.state != LifecycleState::Exited {
            let frame = match read_frame(&mut reader) {
                Ok(bytes) => bytes,
                Err(FrameError::Eof) => break,
                Err(err @ FrameError::FrameTooLarge { .. }) => {
                    let msg = err_response(Value::Null, RpcError::invalid_request(err.to_string()));
                    write_message(&mut writer, &msg)?;
                    break;
                }
                Err(err) => {
                    let msg = err_response(Value::Null, RpcError::invalid_request(err.to_string()));
                    write_message(&mut writer, &msg)?;
                    break;
                }
            };

            let incoming: IncomingMessage = match serde_json::from_slice(&frame) {
                Ok(msg) => msg,
                Err(err) => {
                    let resp = err_response(
                        Value::Null,
                        RpcError::new(PARSE_ERROR, format!("malformed JSON-RPC payload: {err}")),
                    );
                    write_message(&mut writer, &resp)?;
                    continue;
                }
            };

            let outgoing = self.dispatch_contained(incoming);
            for message in outgoing {
                write_message(&mut writer, &message)?;
            }
        }
        Ok(())
    }

    /// Dispatches a single incoming JSON-RPC message with panic containment at the request boundary.
    fn dispatch_contained(&mut self, msg: IncomingMessage) -> Vec<Value> {
        let req_id = msg.id.clone();
        match catch_unwind(AssertUnwindSafe(|| self.dispatch(msg))) {
            Ok(messages) => messages,
            Err(_) => {
                if let Some(id) = req_id {
                    vec![err_response(
                        id,
                        RpcError::internal("internal server error: request handler panicked"),
                    )]
                } else {
                    Vec::new()
                }
            }
        }
    }

    fn dispatch(&mut self, msg: IncomingMessage) -> Vec<Value> {
        if msg.jsonrpc.as_deref() != Some("2.0") {
            return match msg.id {
                Some(id) => vec![err_response(
                    id,
                    RpcError::invalid_request("expected jsonrpc `2.0`"),
                )],
                None => Vec::new(),
            };
        }

        let Some(method) = msg.method else {
            return match msg.id {
                Some(id) => vec![err_response(
                    id,
                    RpcError::invalid_request("missing JSON-RPC `method`"),
                )],
                None => Vec::new(),
            };
        };

        let params = msg.params.unwrap_or(Value::Null);

        // `exit` notification terminates the server in any lifecycle state.
        if method == "exit" {
            self.clean_shutdown = self.state == LifecycleState::ShuttingDown;
            self.state = LifecycleState::Exited;
            return Vec::new();
        }

        match self.state {
            LifecycleState::Uninitialized => {
                if method == "initialize" {
                    let Some(id) = msg.id else {
                        return Vec::new();
                    };
                    match self.handle_initialize(params) {
                        Ok(result) => vec![ok_response(id, result)],
                        Err(err) => vec![err_response(id, err)],
                    }
                } else if let Some(id) = msg.id {
                    vec![err_response(id, RpcError::server_not_initialized())]
                } else {
                    Vec::new()
                }
            }
            LifecycleState::ShuttingDown => match msg.id {
                Some(id) => vec![err_response(
                    id,
                    RpcError::invalid_request("server is shutting down"),
                )],
                None => Vec::new(),
            },
            LifecycleState::Exited => Vec::new(),
            LifecycleState::Initialized => match msg.id {
                Some(id) => self.handle_request(id, &method, params),
                None => self.handle_notification(&method, params),
            },
        }
    }

    fn handle_initialize(&mut self, params: Value) -> Result<Value, RpcError> {
        if self.workspace.is_none() {
            let map_init_err = |err: crate::lsp::workspace::WorkspaceError| {
                if err.code == "WORKSPACE_FILE_LIMIT" {
                    RpcError::request_failed(err.to_string())
                } else {
                    RpcError::invalid_params(err.to_string())
                }
            };
            let ws = if let Some(dir) = &self.config.workspace {
                match &self.pinned_limits {
                    Some(limits) => limits.run(|| LspWorkspace::from_dir(dir)),
                    None => LspWorkspace::from_dir(dir),
                }
                .map_err(map_init_err)?
            } else if let Some(uri) = extract_initialize_root_uri(&params) {
                LspWorkspace::from_file_uri(&uri).map_err(map_init_err)?
            } else if let Some(root_path) = params
                .get("rootPath")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            {
                LspWorkspace::from_dir(std::path::Path::new(root_path)).map_err(map_init_err)?
            } else {
                let cwd = env::current_dir().map_err(|err| {
                    RpcError::internal(format!("cannot determine working directory: {err}"))
                })?;
                LspWorkspace::from_dir(&cwd).map_err(|err| {
                    if err.code == "WORKSPACE_FILE_LIMIT" {
                        RpcError::request_failed(err.to_string())
                    } else {
                        RpcError::internal(err.to_string())
                    }
                })?
            };
            self.workspace = Some(ws);
        }

        // Preserve explicit `--workspace` pinning from CLI when configured.
        let _ = &self.config;
        self.state = LifecycleState::Initialized;
        Ok(handlers::server_capabilities())
    }

    fn handle_request(&mut self, id: Value, method: &str, params: Value) -> Vec<Value> {
        if method == "shutdown" {
            self.state = LifecycleState::ShuttingDown;
            return vec![ok_response(id, Value::Null)];
        }
        if method == "initialize" {
            return vec![err_response(
                id,
                RpcError::invalid_request("server is already initialized"),
            )];
        }

        let Some(ws) = self.workspace.as_mut() else {
            return vec![err_response(id, RpcError::server_not_initialized())];
        };

        let result = match method {
            "wodget/accessibilityReport" => handlers::accessibility_report(ws, params),
            "textDocument/hover" => handlers::handle_hover(ws, params),
            "textDocument/definition" => handlers::handle_definition(ws, params),
            "textDocument/references" => handlers::handle_references(ws, params),
            "textDocument/prepareRename" => handlers::handle_prepare_rename(ws, params),
            "textDocument/rename" => handlers::handle_rename(ws, params),
            "textDocument/completion" => handlers::handle_completion(ws, params),
            "textDocument/codeAction" => handlers::handle_code_action(ws, params),
            "textDocument/documentSymbol" => handlers::handle_document_symbol(ws, params),
            "workspace/symbol" => handlers::handle_workspace_symbol(ws, params),
            "textDocument/formatting" => handlers::handle_formatting(ws, params),
            "textDocument/semanticTokens/full" => handlers::handle_semantic_tokens_full(ws, params),
            other => Err(RpcError::method_not_found(other)),
        };

        match result {
            Ok(value) => vec![ok_response(id, value)],
            Err(err) => vec![err_response(id, err)],
        }
    }

    fn handle_notification(&mut self, method: &str, params: Value) -> Vec<Value> {
        let Some(ws) = self.workspace.as_mut() else {
            return Vec::new();
        };

        let outcome = match method {
            "initialized" => Ok(handlers::handle_initialized(ws)),
            "textDocument/didOpen" => handlers::handle_did_open(ws, params),
            "textDocument/didChange" => handlers::handle_did_change(ws, params),
            "textDocument/didSave" => handlers::handle_did_save(ws, params),
            "textDocument/didClose" => handlers::handle_did_close(ws, params),
            // Ignore optional client notifications (`$/cancelRequest`, `$/setTrace`, etc.).
            _ => return Vec::new(),
        };
        match outcome {
            Ok(messages) => messages,
            Err(err) => vec![handlers::log_message_notification(
                handlers::MESSAGE_TYPE_WARNING,
                err.message,
            )],
        }
    }
}

/// Parses CLI flags for `wodget lsp [--workspace <dir>]`.
pub fn parse_cli_args(args: &[String]) -> Result<LspConfig, Box<dyn std::error::Error>> {
    let mut workspace: Option<PathBuf> = None;
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        if arg == "--workspace" {
            if workspace.is_some() {
                return Err("--workspace must be supplied at most once".into());
            }
            let Some(val) = args.get(i + 1) else {
                return Err("--workspace requires a directory path".into());
            };
            if val.is_empty() || val.starts_with('-') {
                return Err("--workspace requires a valid directory path".into());
            }
            workspace = Some(PathBuf::from(val));
            i += 2;
        } else if let Some(val) = arg.strip_prefix("--workspace=") {
            if workspace.is_some() {
                return Err("--workspace must be supplied at most once".into());
            }
            if val.is_empty() {
                return Err("--workspace requires a directory path".into());
            }
            workspace = Some(PathBuf::from(val));
            i += 1;
        } else {
            return Err(format!(
                "unknown option `{arg}` for `wodget lsp`; usage: wodget lsp [--workspace <dir>]"
            )
            .into());
        }
    }
    Ok(LspConfig { workspace })
}

/// CLI entrypoint for `wodget lsp [--workspace <dir>]`.
pub fn run_cli(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let config = parse_cli_args(args)?;
    let mut server = LspServer::new(config)?;
    let stdin = io::stdin();
    let stdout = io::stdout();
    server.serve(stdin.lock(), stdout.lock())?;
    if server.state == LifecycleState::Exited && !server.exited_cleanly() {
        return Err("LSP client sent `exit` without a preceding `shutdown` request".into());
    }
    Ok(())
}

fn extract_initialize_root_uri(params: &Value) -> Option<String> {
    if let Some(uri) = params
        .get("rootUri")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        return Some(uri.to_owned());
    }
    params
        .get("workspaceFolders")
        .and_then(Value::as_array)
        .and_then(|folders| folders.first())
        .and_then(|first| first.get("uri"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}
