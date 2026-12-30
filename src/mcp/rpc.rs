//! Stdio MCP JSON-RPC 2.0 transport and stateful server session (`wodget mcp`).
//!
//! Transport invariants (spec Sections 4 & 5):
//! - Supports standard MCP newline-delimited JSON messages (default) and also
//!   tolerates `Content-Length`-framed messages, responding in matching framing.
//! - Enforces the `8 MiB` (`8 * 1024 * 1024` bytes) frame cap BEFORE allocating
//!   or parsing the JSON payload, returning a clean JSON-RPC `-32600` error.
//! - Catches panics at the request boundary via `std::panic::catch_unwind`
//!   returning a clean JSON-RPC `-32603` internal error without corrupting
//!   server session state.

use crate::{
    ide::{
        COMPILER_VERSION, IdeEngine, IdeError, get_prompt, list_prompts, list_resources,
        read_resource,
    },
    mcp::{
        McpConfig,
        browser_preview::PreviewRequest,
        tools::{build_preview_request, call_tool_with_hook, is_tool_enabled, tool_definitions},
        workspace::{ConfinedWorkspace, WriteFaultHook},
    },
};
use serde_json::{Map, Value, json};
use std::{
    collections::BTreeMap,
    io::{self, BufRead, Write},
    panic::{AssertUnwindSafe, catch_unwind},
};

/// Maximum JSON-RPC message frame size in bytes (`8 MiB`, spec Section 5).
pub const MAX_RPC_FRAME_BYTES: usize = 8 * 1024 * 1024;

/// Maximum header line size accepted when parsing `Content-Length` frames.
const MAX_HEADER_LINE_BYTES: usize = 8 * 1024;

/// Default MCP protocol version advertised by `wodget-mcp`.
pub const DEFAULT_PROTOCOL_VERSION: &str = "2024-11-05";

/// Supported MCP protocol versions for negotiation during `initialize`.
const SUPPORTED_PROTOCOL_VERSIONS: &[&str] = &["2024-11-05", "2025-03-26", "2025-06-18"];

/// JSON-RPC 2.0 error codes.
pub const ERR_PARSE: i64 = -32700;
pub const ERR_INVALID_REQUEST: i64 = -32600;
pub const ERR_METHOD_NOT_FOUND: i64 = -32601;
pub const ERR_INVALID_PARAMS: i64 = -32602;
pub const ERR_INTERNAL: i64 = -32603;
pub const ERR_RESOURCE_NOT_FOUND: i64 = -32002;

/// Wire framing detected on an incoming RPC message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Framing {
    Newline,
    ContentLength,
}

/// JSON-RPC protocol error.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RpcError {
    pub code: i64,
    pub message: String,
    pub data: Option<Value>,
}

impl RpcError {
    pub fn new(code: i64, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            data: None,
        }
    }

    pub fn with_data(code: i64, message: impl Into<String>, data: Value) -> Self {
        Self {
            code,
            message: message.into(),
            data: Some(data),
        }
    }
}

/// Optional custom method handler hook (Rust API only, never exposed on CLI).
pub type CustomMethodHandler = fn(&mut McpServer, &Value) -> Result<Value, RpcError>;

/// Stateful stdio MCP server holding a confined workspace and warm [`IdeEngine`].
pub struct McpServer {
    workspace: ConfinedWorkspace,
    engine: IdeEngine,
    enable_browser_preview: bool,
    initialized: bool,
    custom_handlers: BTreeMap<String, CustomMethodHandler>,
    write_fault_hook: Option<WriteFaultHook>,
}

impl McpServer {
    /// Initializes an [`McpServer`] for `config`, discovering workspace files
    /// strictly inside `--workspace`.
    pub fn new(config: McpConfig) -> Result<Self, IdeError> {
        let workspace = ConfinedWorkspace::open(&config)?;
        let snapshot = workspace.discover_snapshot()?;
        let engine = IdeEngine::new(snapshot);
        Ok(Self {
            workspace,
            engine,
            enable_browser_preview: config.enable_browser_preview,
            initialized: false,
            custom_handlers: BTreeMap::new(),
            write_fault_hook: None,
        })
    }

    /// Returns a reference to the confined workspace.
    pub fn workspace(&self) -> &ConfinedWorkspace {
        &self.workspace
    }

    /// Returns a reference to the warm [`IdeEngine`].
    pub fn engine(&self) -> &IdeEngine {
        &self.engine
    }

    /// Returns a mutable reference to the warm [`IdeEngine`].
    pub fn engine_mut(&mut self) -> &mut IdeEngine {
        &mut self.engine
    }

    /// Refreshes workspace disk inputs coherently and builds a confined
    /// [`PreviewRequest`] for `verify_synthetic_preview` without launching a browser.
    pub fn build_preview_request(
        &mut self,
        args: &Map<String, Value>,
    ) -> Result<PreviewRequest, IdeError> {
        build_preview_request(args, &self.workspace, &mut self.engine)
    }

    /// Installs or clears a deterministic write fault-injection hook for Rust
    /// integration tests of transactional multi-file persistence.
    #[doc(hidden)]
    pub fn set_write_fault_hook(&mut self, hook: Option<WriteFaultHook>) {
        self.write_fault_hook = hook;
    }

    /// Registers a programmatic method handler for Rust-level integration tests
    /// (e.g. verifying panic containment at the request boundary).
    #[doc(hidden)]
    pub fn register_custom_handler(
        &mut self,
        method: impl Into<String>,
        handler: CustomMethodHandler,
    ) {
        self.custom_handlers.insert(method.into(), handler);
    }

    /// Processes a single raw JSON-RPC message string in-memory, enforcing the
    /// `8 MiB` frame cap and catching panics cleanly at the request boundary.
    ///
    /// Returns `Some(response_json)` for requests and errors, or `None` for
    /// JSON-RPC notifications (messages without an `id`).
    pub fn handle_message(&mut self, raw: &str) -> Option<String> {
        if raw.len() > MAX_RPC_FRAME_BYTES {
            let resp = error_response(
                Value::Null,
                RpcError::new(
                    ERR_INVALID_REQUEST,
                    format!(
                        "RPC frame size ({} bytes) exceeds maximum limit of {} bytes (8 MiB)",
                        raw.len(),
                        MAX_RPC_FRAME_BYTES
                    ),
                ),
            );
            return Some(resp.to_string());
        }

        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }

        let parsed: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(e) => {
                let resp = error_response(
                    Value::Null,
                    RpcError::new(ERR_PARSE, format!("invalid JSON: {e}")),
                );
                return Some(resp.to_string());
            }
        };

        self.handle_value(parsed).map(|v| v.to_string())
    }

    /// Drives the stdio JSON-RPC loop over arbitrary `BufRead` / `Write` streams.
    ///
    /// Supports newline-delimited JSON (MCP stdio default) and `Content-Length`
    /// framed messages, responding in matching framing. Enforces the `8 MiB`
    /// frame limit BEFORE allocating payloads.
    pub fn serve<R: BufRead, W: Write>(&mut self, mut reader: R, mut writer: W) -> io::Result<()> {
        while let Some(frame) = read_next_frame(&mut reader)? {
            match frame {
                FrameRead::Message { payload, framing } => {
                    if let Some(response) = self.handle_message(&payload) {
                        write_frame(&mut writer, &response, framing)?;
                    }
                }
                FrameRead::TooLarge {
                    framing,
                    reported_bytes,
                } => {
                    let msg = match reported_bytes {
                        Some(n) => format!(
                            "RPC frame size ({n} bytes) exceeds maximum limit of {MAX_RPC_FRAME_BYTES} bytes (8 MiB)"
                        ),
                        None => format!(
                            "RPC frame exceeds maximum limit of {MAX_RPC_FRAME_BYTES} bytes (8 MiB)"
                        ),
                    };
                    let resp = error_response(Value::Null, RpcError::new(ERR_INVALID_REQUEST, msg));
                    write_frame(&mut writer, &resp.to_string(), framing)?;
                }
                FrameRead::MalformedHeader { framing, message } => {
                    let resp =
                        error_response(Value::Null, RpcError::new(ERR_INVALID_REQUEST, message));
                    write_frame(&mut writer, &resp.to_string(), framing)?;
                }
            }
        }
        Ok(())
    }

    fn handle_value(&mut self, value: Value) -> Option<Value> {
        let Some(obj) = value.as_object() else {
            return Some(error_response(
                Value::Null,
                RpcError::new(
                    ERR_INVALID_REQUEST,
                    "JSON-RPC message must be a JSON object",
                ),
            ));
        };

        let id_opt = obj.get("id").cloned();

        if obj.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
            return Some(error_response(
                id_opt.unwrap_or(Value::Null),
                RpcError::new(
                    ERR_INVALID_REQUEST,
                    "missing or unsupported jsonrpc version (expected \"2.0\")",
                ),
            ));
        }

        let Some(method) = obj.get("method").and_then(Value::as_str) else {
            return Some(error_response(
                id_opt.unwrap_or(Value::Null),
                RpcError::new(ERR_INVALID_REQUEST, "missing or non-string `method` field"),
            ));
        };

        let params = obj.get("params").cloned().unwrap_or_else(|| json!({}));

        // Notifications have no `id` field and must not produce a JSON-RPC response.
        let is_notification = id_opt.is_none();

        let method_owned = method.to_owned();
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            self.dispatch_request(&method_owned, &params)
        }));

        if is_notification {
            // Even if a notification triggers an error or panic, never reply on wire.
            return None;
        }

        let id = id_opt.unwrap_or(Value::Null);
        match outcome {
            Ok(Ok(result)) => Some(json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": result,
            })),
            Ok(Err(err)) => Some(error_response(id, err)),
            Err(panic_payload) => {
                let detail = extract_panic_message(panic_payload);
                Some(error_response(
                    id,
                    RpcError::new(
                        ERR_INTERNAL,
                        format!("internal server panic contained at request boundary: {detail}"),
                    ),
                ))
            }
        }
    }

    fn dispatch_request(&mut self, method: &str, params: &Value) -> Result<Value, RpcError> {
        if let Some(handler) = self.custom_handlers.get(method).copied() {
            return handler(self, params);
        }

        match method {
            "initialize" => self.handle_initialize(params),
            "notifications/initialized" | "initialized" => {
                self.initialized = true;
                Ok(json!({}))
            }
            "notifications/cancelled" => Ok(json!({})),
            "ping" => Ok(json!({})),
            "tools/list" => Ok(json!({
                "tools": tool_definitions(self.enable_browser_preview),
            })),
            "tools/call" => self.handle_tools_call(params),
            "resources/list" => self.handle_resources_list(),
            "resources/templates/list" => self.handle_resource_templates_list(),
            "resources/read" => self.handle_resources_read(params),
            "prompts/list" => self.handle_prompts_list(),
            "prompts/get" => self.handle_prompts_get(params),
            other => Err(RpcError::new(
                ERR_METHOD_NOT_FOUND,
                format!("method not found: `{other}`"),
            )),
        }
    }

    fn handle_initialize(&mut self, params: &Value) -> Result<Value, RpcError> {
        let negotiated = params
            .get("protocolVersion")
            .and_then(Value::as_str)
            .filter(|v| SUPPORTED_PROTOCOL_VERSIONS.contains(v))
            .unwrap_or(DEFAULT_PROTOCOL_VERSION);

        self.initialized = true;
        Ok(json!({
            "protocolVersion": negotiated,
            "capabilities": {
                "tools": { "listChanged": false },
                "resources": { "subscribe": false, "listChanged": false },
                "prompts": { "listChanged": false }
            },
            "serverInfo": {
                "name": "wodget-mcp",
                "version": COMPILER_VERSION
            }
        }))
    }

    fn handle_tools_call(&mut self, params: &Value) -> Result<Value, RpcError> {
        let Some(obj) = params.as_object() else {
            return Err(RpcError::new(
                ERR_INVALID_PARAMS,
                "tools/call params must be a JSON object",
            ));
        };
        let Some(tool_name) = obj.get("name").and_then(Value::as_str) else {
            return Err(RpcError::new(
                ERR_INVALID_PARAMS,
                "tools/call requires string parameter `name`",
            ));
        };

        if !is_tool_enabled(tool_name, self.enable_browser_preview) {
            if tool_name == "verify_synthetic_preview" {
                return Err(RpcError::new(
                    ERR_METHOD_NOT_FOUND,
                    "tool `verify_synthetic_preview` is disabled; launch wodget mcp with --enable-browser-preview",
                ));
            }
            return Err(RpcError::new(
                ERR_METHOD_NOT_FOUND,
                format!("unknown tool `{tool_name}`"),
            ));
        }

        let empty = Map::new();
        let arguments = match obj.get("arguments") {
            None | Some(Value::Null) => &empty,
            Some(Value::Object(map)) => map,
            Some(_) => {
                return Err(RpcError::new(
                    ERR_INVALID_PARAMS,
                    "tools/call `arguments` must be a JSON object",
                ));
            }
        };

        match call_tool_with_hook(
            tool_name,
            arguments,
            &self.workspace,
            &mut self.engine,
            self.enable_browser_preview,
            self.write_fault_hook.as_ref(),
        ) {
            Ok(payload) => {
                let text = serde_json::to_string(&payload).unwrap_or_else(|_| "{}".to_owned());
                Ok(json!({
                    "content": [{ "type": "text", "text": text }],
                    "structuredContent": payload,
                    "isError": false
                }))
            }
            Err(err) => {
                let mut err_obj = Map::new();
                err_obj.insert("code".into(), json!(err.code));
                err_obj.insert("message".into(), json!(err.message));
                if let Some(details) = err.details {
                    err_obj.insert("details".into(), details);
                }
                let err_payload = json!({
                    "error": Value::Object(err_obj)
                });
                let text = serde_json::to_string(&err_payload).unwrap_or_default();
                Ok(json!({
                    "content": [{ "type": "text", "text": text }],
                    "structuredContent": err_payload,
                    "isError": true
                }))
            }
        }
    }

    fn handle_resources_list(&self) -> Result<Value, RpcError> {
        let resources: Vec<Value> = list_resources()
            .into_iter()
            .map(|r| {
                json!({
                    "uri": r.uri,
                    "name": r.name,
                    "description": r.description,
                    "mimeType": r.mime_type,
                })
            })
            .collect();
        Ok(json!({ "resources": resources }))
    }

    fn handle_resource_templates_list(&self) -> Result<Value, RpcError> {
        Ok(json!({
            "resourceTemplates": [
                {
                    "uriTemplate": "wodget://errors/{code}",
                    "name": "Compiler Error Details",
                    "description": "Cause and remediation for a specific Wodget compiler, DOM-vocab, or flow-contract error code.",
                    "mimeType": "application/json"
                },
                {
                    "uriTemplate": "wodget://examples/{name}",
                    "name": "Synthetic Wodget Example",
                    "description": "Self-contained local synthetic Wodget example (hello, crm, plan-review, document-editor, sankey, layout-slots).",
                    "mimeType": "application/json"
                }
            ]
        }))
    }

    fn handle_resources_read(&self, params: &Value) -> Result<Value, RpcError> {
        let Some(uri) = params.get("uri").and_then(Value::as_str) else {
            return Err(RpcError::new(
                ERR_INVALID_PARAMS,
                "resources/read requires string parameter `uri`",
            ));
        };
        let content = read_resource(uri).map_err(|e| {
            RpcError::with_data(
                ERR_RESOURCE_NOT_FOUND,
                e.message,
                json!({ "code": e.code, "uri": uri }),
            )
        })?;
        Ok(json!({
            "contents": [{
                "uri": content.uri,
                "mimeType": content.mime_type,
                "text": content.text,
            }]
        }))
    }

    fn handle_prompts_list(&self) -> Result<Value, RpcError> {
        let prompts: Vec<Value> = list_prompts()
            .into_iter()
            .map(|p| {
                json!({
                    "name": p.name,
                    "description": p.description,
                    "arguments": p.arguments,
                })
            })
            .collect();
        Ok(json!({ "prompts": prompts }))
    }

    fn handle_prompts_get(&self, params: &Value) -> Result<Value, RpcError> {
        let Some(name) = params.get("name").and_then(Value::as_str) else {
            return Err(RpcError::new(
                ERR_INVALID_PARAMS,
                "prompts/get requires string parameter `name`",
            ));
        };
        let mut prompt_args = BTreeMap::new();
        if let Some(arg_val) = params.get("arguments")
            && !arg_val.is_null()
        {
            let Some(map) = arg_val.as_object() else {
                return Err(RpcError::new(
                    ERR_INVALID_PARAMS,
                    "prompts/get `arguments` must be a JSON object of strings",
                ));
            };
            for (k, v) in map {
                let Some(s) = v.as_str() else {
                    return Err(RpcError::new(
                        ERR_INVALID_PARAMS,
                        format!("prompt argument `{k}` must be a string"),
                    ));
                };
                prompt_args.insert(k.clone(), s.to_owned());
            }
        }
        let template = get_prompt(name, &prompt_args)
            .map_err(|e| RpcError::new(ERR_INVALID_PARAMS, e.message))?;
        let messages: Vec<Value> = template
            .messages
            .into_iter()
            .map(|m| {
                json!({
                    "role": m.role,
                    "content": {
                        "type": "text",
                        "text": m.content
                    }
                })
            })
            .collect();
        Ok(json!({
            "description": template.description,
            "messages": messages,
        }))
    }
}

enum FrameRead {
    Message {
        payload: String,
        framing: Framing,
    },
    TooLarge {
        framing: Framing,
        reported_bytes: Option<usize>,
    },
    MalformedHeader {
        framing: Framing,
        message: String,
    },
}

/// Reads the next JSON-RPC frame (either newline-delimited or `Content-Length`)
/// without allocating beyond `MAX_RPC_FRAME_BYTES`.
fn read_next_frame<R: BufRead>(reader: &mut R) -> io::Result<Option<FrameRead>> {
    loop {
        let first_line = match read_bounded_line(reader, MAX_RPC_FRAME_BYTES)? {
            LineRead::Eof => return Ok(None),
            LineRead::ExceededLimit => {
                return Ok(Some(FrameRead::TooLarge {
                    framing: Framing::Newline,
                    reported_bytes: None,
                }));
            }
            LineRead::Line(bytes) => bytes,
        };

        let trimmed = trim_ascii_whitespace(&first_line);
        if trimmed.is_empty() {
            continue;
        }

        // Tolerate `Content-Length` / header-framed messages (LSP-style).
        if is_header_start(trimmed) {
            let mut content_length: Option<usize> = None;
            let mut header_err: Option<String> = None;
            parse_header_line(trimmed, &mut content_length, &mut header_err);

            loop {
                match read_bounded_line(reader, MAX_HEADER_LINE_BYTES)? {
                    LineRead::Eof => {
                        return Ok(Some(FrameRead::MalformedHeader {
                            framing: Framing::ContentLength,
                            message: "unexpected EOF while reading Content-Length headers".into(),
                        }));
                    }
                    LineRead::ExceededLimit => {
                        return Ok(Some(FrameRead::MalformedHeader {
                            framing: Framing::ContentLength,
                            message: "RPC header line exceeded maximum length".into(),
                        }));
                    }
                    LineRead::Line(line) => {
                        let t = trim_ascii_whitespace(&line);
                        if t.is_empty() {
                            break;
                        }
                        parse_header_line(t, &mut content_length, &mut header_err);
                    }
                }
            }

            if let Some(err) = header_err {
                return Ok(Some(FrameRead::MalformedHeader {
                    framing: Framing::ContentLength,
                    message: err,
                }));
            }

            let Some(len) = content_length else {
                return Ok(Some(FrameRead::MalformedHeader {
                    framing: Framing::ContentLength,
                    message: "missing Content-Length header".into(),
                }));
            };

            if len > MAX_RPC_FRAME_BYTES {
                drain_exact_bytes(reader, len)?;
                return Ok(Some(FrameRead::TooLarge {
                    framing: Framing::ContentLength,
                    reported_bytes: Some(len),
                }));
            }

            let mut buf = vec![0u8; len];
            reader.read_exact(&mut buf)?;
            let payload = match String::from_utf8(buf) {
                Ok(s) => s,
                Err(e) => {
                    return Ok(Some(FrameRead::MalformedHeader {
                        framing: Framing::ContentLength,
                        message: format!("frame payload is not valid UTF-8: {e}"),
                    }));
                }
            };
            return Ok(Some(FrameRead::Message {
                payload,
                framing: Framing::ContentLength,
            }));
        }

        // Standard MCP stdio newline-delimited JSON.
        let payload = match String::from_utf8(first_line) {
            Ok(s) => s,
            Err(e) => {
                return Ok(Some(FrameRead::MalformedHeader {
                    framing: Framing::Newline,
                    message: format!("message is not valid UTF-8: {e}"),
                }));
            }
        };
        return Ok(Some(FrameRead::Message {
            payload,
            framing: Framing::Newline,
        }));
    }
}

enum LineRead {
    Eof,
    Line(Vec<u8>),
    ExceededLimit,
}

/// Reads up to `\n` without ever allocating more than `max_bytes`.
/// If the line exceeds `max_bytes`, drains the remainder of the line to `\n`
/// (or EOF) without buffering it.
fn read_bounded_line<R: BufRead>(reader: &mut R, max_bytes: usize) -> io::Result<LineRead> {
    let mut out = Vec::new();
    let mut exceeded = false;
    let mut any_bytes = false;

    loop {
        let buf = reader.fill_buf()?;
        if buf.is_empty() {
            if !any_bytes {
                return Ok(LineRead::Eof);
            }
            return Ok(if exceeded {
                LineRead::ExceededLimit
            } else {
                LineRead::Line(out)
            });
        }
        any_bytes = true;

        if let Some(nl_pos) = buf.iter().position(|&b| b == b'\n') {
            let chunk = &buf[..=nl_pos];
            if !exceeded {
                if out.len().saturating_add(chunk.len()) > max_bytes {
                    exceeded = true;
                    out.clear();
                } else {
                    out.extend_from_slice(chunk);
                }
            }
            let consume_len = nl_pos + 1;
            reader.consume(consume_len);
            return Ok(if exceeded {
                LineRead::ExceededLimit
            } else {
                LineRead::Line(out)
            });
        }

        let len = buf.len();
        if !exceeded {
            if out.len().saturating_add(len) > max_bytes {
                exceeded = true;
                out.clear();
            } else {
                out.extend_from_slice(buf);
            }
        }
        reader.consume(len);
    }
}

/// Discards up to `count` bytes from `reader` using a fixed stack buffer so
/// oversized `Content-Length` frames never cause a large allocation.
fn drain_exact_bytes<R: BufRead>(reader: &mut R, mut remaining: usize) -> io::Result<()> {
    let mut scratch = [0u8; 8192];
    while remaining > 0 {
        let to_read = remaining.min(scratch.len());
        let n = reader.read(&mut scratch[..to_read])?;
        if n == 0 {
            break;
        }
        remaining -= n;
    }
    Ok(())
}

fn is_header_start(line: &[u8]) -> bool {
    if line.first().is_some_and(|&b| b == b'{' || b == b'[') {
        return false;
    }
    let Ok(text) = std::str::from_utf8(line) else {
        return false;
    };
    if let Some((name, _)) = text.split_once(':') {
        name.eq_ignore_ascii_case("content-length") || name.eq_ignore_ascii_case("content-type")
    } else {
        false
    }
}

fn parse_header_line(line: &[u8], content_length: &mut Option<usize>, err: &mut Option<String>) {
    let Ok(text) = std::str::from_utf8(line) else {
        *err = Some("non-UTF-8 RPC header line".into());
        return;
    };
    let Some((name, value)) = text.split_once(':') else {
        *err = Some(format!("malformed RPC header line: `{text}`"));
        return;
    };
    if name.trim().eq_ignore_ascii_case("content-length") {
        match value.trim().parse::<usize>() {
            Ok(n) => *content_length = Some(n),
            Err(_) => {
                *err = Some(format!("invalid Content-Length value: `{}`", value.trim()));
            }
        }
    }
}

fn trim_ascii_whitespace(mut bytes: &[u8]) -> &[u8] {
    while let Some((&first, rest)) = bytes.split_first() {
        if first.is_ascii_whitespace() {
            bytes = rest;
        } else {
            break;
        }
    }
    while let Some((&last, rest)) = bytes.split_last() {
        if last.is_ascii_whitespace() {
            bytes = rest;
        } else {
            break;
        }
    }
    bytes
}

fn write_frame<W: Write>(writer: &mut W, payload: &str, framing: Framing) -> io::Result<()> {
    match framing {
        Framing::Newline => {
            writer.write_all(payload.as_bytes())?;
            writer.write_all(b"\n")?;
        }
        Framing::ContentLength => {
            write!(writer, "Content-Length: {}\r\n\r\n", payload.len())?;
            writer.write_all(payload.as_bytes())?;
        }
    }
    writer.flush()
}

fn error_response(id: Value, err: RpcError) -> Value {
    let mut error_obj = Map::new();
    error_obj.insert("code".into(), json!(err.code));
    error_obj.insert("message".into(), json!(err.message));
    if let Some(data) = err.data {
        error_obj.insert("data".into(), data);
    }
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": Value::Object(error_obj),
    })
}

fn extract_panic_message(payload: Box<dyn std::any::Any + Send>) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_owned()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "unknown panic payload".to_owned()
    }
}
