//! Panic-free linear-memory state machine for WASM Capability ABI v1.

use crate::{
    json::{JsonError, JsonValue, parse_json, push_u64, unwrap_and_project, write_json_str},
    plan::{
        BodyMode, FailureCode, GatewayPlan, LocalMode, OpKind, OpPlan, PathSegment, PlanError,
        is_valid_field_bytes, is_valid_path_segment,
    },
};

pub const CAP_ABI_VERSION: u32 = 1;
pub const MAX_INPUT_BYTES: usize = 1024 * 1024;

// Non-negative status tags (>= 0).
pub const STATUS_OK: i32 = 0;
pub const STATUS_NEED_TRANSPORT: i32 = 1;
pub const STATUS_COMPLETE_OK: i32 = 2;
pub const STATUS_COMPLETE_ERR: i32 = 3;
pub const STATUS_YIELD_ITEM: i32 = 4;

// Negative wire/protocol error codes (< 0).
pub const ERR_UNINITIALIZED: i32 = -1;
pub const ERR_BAD_INPUT_LEN: i32 = -2;
pub const ERR_INVALID_PLAN: i32 = -3;
pub const ERR_UNKNOWN_OP: i32 = -4;
pub const ERR_BAD_STATE: i32 = -5;
pub const ERR_LIMIT_EXCEEDED: i32 = -6;
pub const ERR_REENTRANT: i32 = -7;
pub const ERR_UTF8: i32 = -8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ActivePhase {
    Idle,
    AwaitingResponse { op_idx: usize },
    Streaming { op_idx: usize, eof: bool },
    Finished,
}

pub struct GatewayEngine {
    input: Vec<u8>,
    output: Vec<u8>,
    plan: Option<GatewayPlan>,
    phase: ActivePhase,
    stream_buf: Vec<u8>,
}

impl Default for GatewayEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl GatewayEngine {
    pub const fn new() -> Self {
        Self {
            input: Vec::new(),
            output: Vec::new(),
            plan: None,
            phase: ActivePhase::Idle,
            stream_buf: Vec::new(),
        }
    }

    pub fn reserve_input(&mut self, len: usize) -> Option<*mut u8> {
        if len > MAX_INPUT_BYTES {
            return None;
        }
        if self.input.len() < len {
            self.input.resize(len, 0);
        }
        Some(self.input.as_mut_ptr())
    }

    pub fn output(&self) -> &[u8] {
        &self.output
    }

    pub fn set_input_bytes(&mut self, bytes: &[u8]) -> Result<usize, i32> {
        if bytes.len() > MAX_INPUT_BYTES {
            return Err(ERR_LIMIT_EXCEEDED);
        }
        self.input.clear();
        self.input.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    pub fn init_plan_from_input(&mut self, len: usize) -> i32 {
        self.output.clear();
        self.stream_buf.clear();
        self.phase = ActivePhase::Idle;
        if len > MAX_INPUT_BYTES {
            return ERR_BAD_INPUT_LEN;
        }
        let Some(slice) = self.input.get(..len) else {
            return ERR_BAD_INPUT_LEN;
        };
        match GatewayPlan::parse_json_bytes(slice) {
            Ok(plan) => {
                self.plan = Some(plan);
                STATUS_OK
            }
            Err(PlanError::Utf8) => ERR_UTF8,
            Err(PlanError::Limit) => ERR_LIMIT_EXCEEDED,
            Err(PlanError::Invalid) => ERR_INVALID_PLAN,
        }
    }

    pub fn start_from_input(&mut self, op_id: u32, arg_len: usize) -> i32 {
        self.output.clear();
        self.stream_buf.clear();
        if arg_len > MAX_INPUT_BYTES {
            return ERR_BAD_INPUT_LEN;
        }
        let Some(arg_bytes) = self.input.get(..arg_len) else {
            return ERR_BAD_INPUT_LEN;
        };
        let Some(plan) = self.plan.as_ref() else {
            return ERR_UNINITIALIZED;
        };
        let Some(op_idx) = plan.ops.iter().position(|o| o.op_id == op_id) else {
            return ERR_UNKNOWN_OP;
        };
        let arg_val = if arg_bytes.is_empty() {
            JsonValue::Null
        } else {
            let Ok(text) = std::str::from_utf8(arg_bytes) else {
                self.phase = ActivePhase::Finished;
                self.output = FailureCode::Protocol.to_error_json("argument is not valid UTF-8");
                return STATUS_COMPLETE_ERR;
            };
            match parse_json(text) {
                Ok(v) => v,
                Err(JsonError::Limit) => {
                    self.phase = ActivePhase::Finished;
                    self.output =
                        FailureCode::Budget.to_error_json("argument JSON exceeds parse limits");
                    return STATUS_COMPLETE_ERR;
                }
                Err(JsonError::Syntax) => {
                    self.phase = ActivePhase::Finished;
                    self.output = FailureCode::Protocol.to_error_json("malformed argument JSON");
                    return STATUS_COMPLETE_ERR;
                }
            }
        };

        let Some(op) = plan.ops.get(op_idx) else {
            return ERR_UNKNOWN_OP;
        };
        match op.kind {
            OpKind::Local => self.execute_local(op_idx, arg_val),
            OpKind::Http | OpKind::Stream => {
                let kind = op.kind;
                match build_normalized_request(op, &arg_val) {
                    Ok(req_json) => {
                        self.output = req_json;
                        self.phase = match kind {
                            OpKind::Stream => ActivePhase::Streaming { op_idx, eof: false },
                            OpKind::Http | OpKind::Local => {
                                ActivePhase::AwaitingResponse { op_idx }
                            }
                        };
                        STATUS_NEED_TRANSPORT
                    }
                    Err((code, msg)) => {
                        self.phase = ActivePhase::Finished;
                        self.output = code.to_error_json(msg);
                        STATUS_COMPLETE_ERR
                    }
                }
            }
        }
    }

    fn execute_local(&mut self, op_idx: usize, arg_val: JsonValue) -> i32 {
        let Some(op) = self.plan.as_ref().and_then(|p| p.ops.get(op_idx)) else {
            return ERR_UNINITIALIZED;
        };
        let base = match op.local_mode {
            LocalMode::Static => op.local_result.clone(),
            LocalMode::Echo | LocalMode::Project => arg_val,
        };
        let projected = unwrap_and_project(
            base,
            op.response_unwrap.as_deref(),
            op.response_project.as_deref(),
        );
        self.phase = ActivePhase::Finished;
        match projected {
            Ok(val) => {
                let bytes = val.to_canonical_json().into_bytes();
                if bytes.len() > op.max_response_bytes {
                    self.output =
                        FailureCode::Budget.to_error_json("local result exceeds response limit");
                    return STATUS_COMPLETE_ERR;
                }
                self.output = bytes;
                STATUS_COMPLETE_OK
            }
            Err(msg) => {
                self.output = FailureCode::Protocol.to_error_json(msg);
                STATUS_COMPLETE_ERR
            }
        }
    }

    pub fn on_response_from_input(&mut self, status: u32, body_len: usize) -> i32 {
        self.output.clear();
        if body_len > MAX_INPUT_BYTES {
            return ERR_BAD_INPUT_LEN;
        }
        let Some(raw) = self.input.get(..body_len) else {
            return ERR_BAD_INPUT_LEN;
        };
        let op_idx = match self.phase {
            ActivePhase::AwaitingResponse { op_idx } => op_idx,
            ActivePhase::Streaming { op_idx, .. } => op_idx,
            _ => return ERR_BAD_STATE,
        };
        let Some(op) = self.plan.as_ref().and_then(|p| p.ops.get(op_idx)) else {
            return ERR_UNINITIALIZED;
        };
        self.phase = ActivePhase::Finished;

        if let Some(code) = FailureCode::from_http_status(status) {
            let mut msg = String::from("HTTP ");
            push_u64(&mut msg, u64::from(status));
            self.output = code.to_error_json(&msg);
            return STATUS_COMPLETE_ERR;
        }
        if body_len > op.max_response_bytes {
            self.output =
                FailureCode::Budget.to_error_json("response body exceeds max_response_bytes");
            return STATUS_COMPLETE_ERR;
        }
        if raw.is_empty() {
            self.output = b"null".to_vec();
            return STATUS_COMPLETE_OK;
        }
        let Ok(text) = std::str::from_utf8(raw) else {
            self.output = FailureCode::Protocol.to_error_json("response body is not valid UTF-8");
            return STATUS_COMPLETE_ERR;
        };
        let parsed = match parse_json(text) {
            Ok(v) => v,
            Err(JsonError::Limit) => {
                self.output =
                    FailureCode::Budget.to_error_json("response JSON exceeds parse limits");
                return STATUS_COMPLETE_ERR;
            }
            Err(JsonError::Syntax) => {
                self.output = FailureCode::Protocol.to_error_json("malformed response JSON");
                return STATUS_COMPLETE_ERR;
            }
        };
        match unwrap_and_project(
            parsed,
            op.response_unwrap.as_deref(),
            op.response_project.as_deref(),
        ) {
            Ok(val) => {
                let out = val.to_canonical_json().into_bytes();
                if out.len() > op.max_response_bytes {
                    self.output = FailureCode::Budget
                        .to_error_json("projected response exceeds max_response_bytes");
                    return STATUS_COMPLETE_ERR;
                }
                self.output = out;
                STATUS_COMPLETE_OK
            }
            Err(msg) => {
                self.output = FailureCode::Protocol.to_error_json(msg);
                STATUS_COMPLETE_ERR
            }
        }
    }

    pub fn on_chunk_from_input(&mut self, chunk_len: usize, is_eof: u32) -> i32 {
        self.output.clear();
        if chunk_len > MAX_INPUT_BYTES {
            return ERR_BAD_INPUT_LEN;
        }
        let Some(chunk_slice) = self.input.get(..chunk_len) else {
            return ERR_BAD_INPUT_LEN;
        };
        let (op_idx, prev_eof) = match self.phase {
            ActivePhase::Streaming { op_idx, eof } => (op_idx, eof),
            _ => return ERR_BAD_STATE,
        };
        let Some(op) = self.plan.as_ref().and_then(|p| p.ops.get(op_idx)) else {
            return ERR_UNINITIALIZED;
        };
        let max_bytes = op.max_response_bytes;
        let unwrap_path = op.response_unwrap.clone();
        let project_fields = op.response_project.clone();

        if prev_eof && chunk_len > 0 {
            return ERR_BAD_STATE;
        }
        if chunk_len > 0 {
            if self.stream_buf.len().saturating_add(chunk_len) > max_bytes {
                self.phase = ActivePhase::Finished;
                self.stream_buf.clear();
                self.output =
                    FailureCode::Budget.to_error_json("stream buffer exceeds max_response_bytes");
                return STATUS_COMPLETE_ERR;
            }
            self.stream_buf.extend_from_slice(chunk_slice);
        }
        let eof = prev_eof || is_eof != 0;
        self.phase = ActivePhase::Streaming { op_idx, eof };

        loop {
            let next_line = if let Some(nl) = self.stream_buf.iter().position(|&b| b == b'\n') {
                let mut line = self.stream_buf.get(..nl).unwrap_or(&[]).to_vec();
                let tail = self.stream_buf.get(nl + 1..).unwrap_or(&[]).to_vec();
                self.stream_buf = tail;
                if line.last() == Some(&b'\r') {
                    line.pop();
                }
                Some(line)
            } else if eof && !self.stream_buf.is_empty() {
                let mut line = std::mem::take(&mut self.stream_buf);
                if line.last() == Some(&b'\r') {
                    line.pop();
                }
                Some(line)
            } else {
                None
            };

            let Some(line) = next_line else {
                if eof {
                    self.phase = ActivePhase::Finished;
                    return STATUS_COMPLETE_OK;
                }
                return STATUS_OK;
            };

            // Skip blank/whitespace-only lines in NDJSON streams.
            if line
                .iter()
                .all(|b| matches!(b, b' ' | b'\t' | b'\r' | b'\n'))
            {
                continue;
            }

            let Ok(text) = std::str::from_utf8(&line) else {
                self.phase = ActivePhase::Finished;
                self.stream_buf.clear();
                self.output =
                    FailureCode::Protocol.to_error_json("stream chunk is not valid UTF-8");
                return STATUS_COMPLETE_ERR;
            };
            let parsed = match parse_json(text) {
                Ok(v) => v,
                Err(JsonError::Limit) => {
                    self.phase = ActivePhase::Finished;
                    self.stream_buf.clear();
                    self.output =
                        FailureCode::Budget.to_error_json("stream JSON item exceeds parse limits");
                    return STATUS_COMPLETE_ERR;
                }
                Err(JsonError::Syntax) => {
                    self.phase = ActivePhase::Finished;
                    self.stream_buf.clear();
                    self.output = FailureCode::Protocol.to_error_json("malformed NDJSON item");
                    return STATUS_COMPLETE_ERR;
                }
            };
            match unwrap_and_project(parsed, unwrap_path.as_deref(), project_fields.as_deref()) {
                Ok(val) => {
                    let out = val.to_canonical_json().into_bytes();
                    if out.len() > max_bytes {
                        self.phase = ActivePhase::Finished;
                        self.stream_buf.clear();
                        self.output = FailureCode::Budget
                            .to_error_json("stream item exceeds max_response_bytes");
                        return STATUS_COMPLETE_ERR;
                    }
                    self.output = out;
                    return STATUS_YIELD_ITEM;
                }
                Err(msg) => {
                    self.phase = ActivePhase::Finished;
                    self.stream_buf.clear();
                    self.output = FailureCode::Protocol.to_error_json(msg);
                    return STATUS_COMPLETE_ERR;
                }
            }
        }
    }

    pub fn dispose(&mut self) -> i32 {
        self.input.fill(0);
        self.input.clear();
        self.output.fill(0);
        self.output.clear();
        self.stream_buf.fill(0);
        self.stream_buf.clear();
        self.plan = None;
        self.phase = ActivePhase::Idle;
        STATUS_OK
    }
}

fn build_normalized_request(
    op: &OpPlan,
    arg: &JsonValue,
) -> Result<Vec<u8>, (FailureCode, &'static str)> {
    // 1. Substitute path template segments with strict path-traversal checks.
    let mut path_segments = Vec::with_capacity(op.path_segments.len());
    for seg in &op.path_segments {
        match seg {
            PathSegment::Literal(lit) => path_segments.push(lit.clone()),
            PathSegment::Param(param) => {
                let Some(val) = arg.get(param) else {
                    return Err((FailureCode::Protocol, "missing required path parameter"));
                };
                let Some(s) = val.to_param_string() else {
                    return Err((FailureCode::Protocol, "path parameter must be scalar"));
                };
                if !is_valid_path_segment(&s) {
                    return Err((
                        FailureCode::Denied,
                        "path parameter rejected by path-traversal check",
                    ));
                }
                path_segments.push(s);
            }
        }
    }

    // 2. Collect query pairs in canonical plan order.
    // Every declared `query_params` rule emits one entry so the shell's
    // 2-field `CHANNEL_QUERY` broker fields always match `plan.fields.len()`:
    // - Required (`required: true`, default): missing/`null` rejects with
    //   `FailureCode::Protocol` (`rc = 3`); present (including empty `""`)
    //   emits `[name, value_str]` and MUST appear in `URLSearchParams`.
    // - Optional (`required: false`): omitted emits `[name, null]` (shell
    //   encodes presence tag `b"-"` to broker and omits from URL); present
    //   (including `""`) emits `[name, value_str]` (shell encodes `b"=" + utf8`
    //   to broker and appends to URL).
    let mut query_pairs: Vec<(&str, Option<String>)> = Vec::with_capacity(op.query_params.len());
    for qp in &op.query_params {
        match arg.get(&qp.arg_field) {
            None | Some(JsonValue::Null) => {
                if qp.required {
                    return Err((FailureCode::Protocol, "missing required query parameter"));
                }
                query_pairs.push((qp.name.as_str(), None));
            }
            Some(v) => {
                let Some(s) = v.to_param_string() else {
                    return Err((FailureCode::Protocol, "query parameter must be scalar"));
                };
                if s.len() > qp.max_bytes {
                    return Err((FailureCode::Budget, "query parameter exceeds max_bytes"));
                }
                if !is_valid_field_bytes(s.as_bytes()) {
                    return Err((
                        FailureCode::Denied,
                        "query parameter contains control bytes",
                    ));
                }
                query_pairs.push((qp.name.as_str(), Some(s)));
            }
        }
    }

    // 3. Collect fixed + allowed headers (strictly bounded, deterministic order).
    let mut header_pairs: Vec<(&str, String)> =
        Vec::with_capacity(op.fixed_headers.len() + op.allowed_headers.len());
    for (k, v) in &op.fixed_headers {
        header_pairs.push((k.as_str(), v.clone()));
    }
    for ah in &op.allowed_headers {
        if let Some(v) = arg.get(&ah.arg_field)
            && !v.is_null()
        {
            let Some(s) = v.to_param_string() else {
                return Err((FailureCode::Protocol, "header value must be scalar"));
            };
            if s.len() > ah.max_bytes {
                return Err((FailureCode::Budget, "header value exceeds max_bytes"));
            }
            if !is_valid_field_bytes(s.as_bytes()) {
                return Err((FailureCode::Denied, "header value contains control bytes"));
            }
            header_pairs.push((ah.name.as_str(), s));
        }
    }

    // 4. Encode bounded request body if enabled.
    let (has_body, body_bytes): (bool, Vec<u8>) = match op.body_mode {
        BodyMode::None => (false, Vec::new()),
        BodyMode::JsonArg => {
            let bytes = arg.to_canonical_json().into_bytes();
            if bytes.len() > op.max_body_bytes {
                return Err((FailureCode::Budget, "request body exceeds max_body_bytes"));
            }
            (true, bytes)
        }
        BodyMode::JsonField => {
            let field_name = op.body_field.as_deref().unwrap_or("");
            let Some(field_val) = arg.get(field_name) else {
                return Err((FailureCode::Protocol, "missing required request body field"));
            };
            let bytes = field_val.to_canonical_json().into_bytes();
            if bytes.len() > op.max_body_bytes {
                return Err((FailureCode::Budget, "request body exceeds max_body_bytes"));
            }
            (true, bytes)
        }
    };

    // 5. Serialize canonical normalized request payload JSON directly (no serde bloat).
    // Only the numeric HTTP `method` (0=GET..4=DELETE) verified by the broker is emitted;
    // no divergent unchecked `method_name` string is included.
    let mut out = String::with_capacity(192 + body_bytes.len() * 4);
    out.push_str("{\"origin_id\":");
    push_u64(&mut out, u64::from(op.origin_id));
    if let Some(origin) = &op.origin {
        out.push_str(",\"origin\":");
        write_json_str(&mut out, origin);
    }
    out.push_str(",\"method\":");
    push_u64(&mut out, u64::from(op.method.code()));
    out.push_str(",\"credentials\":");
    push_u64(&mut out, u64::from(op.credentials));
    out.push_str(",\"path_segments\":[");
    for (i, seg) in path_segments.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        write_json_str(&mut out, seg);
    }
    out.push_str("],\"query_pairs\":[");
    for (i, (k, v)) in query_pairs.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push('[');
        write_json_str(&mut out, k);
        out.push(',');
        match v {
            Some(s) => write_json_str(&mut out, s),
            None => out.push_str("null"),
        }
        out.push(']');
    }
    out.push_str("],\"header_pairs\":[");
    for (i, (k, v)) in header_pairs.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push('[');
        write_json_str(&mut out, k);
        out.push(',');
        write_json_str(&mut out, v);
        out.push(']');
    }
    out.push_str("],\"has_body\":");
    out.push_str(if has_body { "true" } else { "false" });
    out.push_str(",\"body_bytes\":[");
    for (i, &b) in body_bytes.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        push_u64(&mut out, u64::from(b));
    }
    out.push_str("]}");
    Ok(out.into_bytes())
}
