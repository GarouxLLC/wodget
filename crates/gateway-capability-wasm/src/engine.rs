//! Panic-free linear-memory state machine for WASM Capability ABI v1.

use crate::{
    json::{
        COMPLETE_MAX_JSON_NODES, JsonError, JsonValue, MAX_JSON_DEPTH, parse_json,
        parse_json_with_limits, push_u64, unwrap_and_project, write_json_str,
    },
    plan::{
        BodyMode, EnvelopeFieldSpec, EnvelopePairRule, EnvelopePairSource, FailureCode,
        GatewayPlan, InnerBodyMode, LocalMode, MAX_COMPLETE_PAYLOAD_BYTES, MAX_PAYLOAD_BYTES,
        OpKind, OpPlan, PathSegment, PlanError, RequestEnvelopePlan, ResponseEnvelopePlan,
        is_valid_field_bytes, is_valid_path_segment,
    },
};

pub const CAP_ABI_VERSION: u32 = 1;
pub const MAX_INPUT_BYTES: usize = 1024 * 1024;
pub const MAX_COMPLETE_INPUT_BYTES: usize = MAX_COMPLETE_PAYLOAD_BYTES;
pub const MAX_STAGED_RESPONSE_HEADERS: usize = 1024;
pub const COMPLETE_MAX_STAGED_RESPONSE_HEADERS: usize = 16_384;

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
    pending_response_headers: Vec<(String, String)>,
    custom_max_input_bytes: Option<usize>,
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
            pending_response_headers: Vec::new(),
            custom_max_input_bytes: None,
        }
    }

    pub const fn with_max_input_bytes(limit: usize) -> Self {
        let clamped = if limit == 0 {
            1
        } else if limit > MAX_COMPLETE_INPUT_BYTES {
            MAX_COMPLETE_INPUT_BYTES
        } else {
            limit
        };
        Self {
            input: Vec::new(),
            output: Vec::new(),
            plan: None,
            phase: ActivePhase::Idle,
            stream_buf: Vec::new(),
            pending_response_headers: Vec::new(),
            custom_max_input_bytes: Some(clamped),
        }
    }

    pub fn max_input_bytes(&self) -> usize {
        self.effective_max_input_bytes()
    }

    pub fn set_max_input_bytes(&mut self, limit: usize) -> Result<usize, i32> {
        if limit == 0 || limit > MAX_COMPLETE_INPUT_BYTES {
            return Err(ERR_LIMIT_EXCEEDED);
        }
        self.custom_max_input_bytes = Some(limit);
        Ok(limit)
    }

    fn effective_max_input_bytes(&self) -> usize {
        if let Some(custom) = self.custom_max_input_bytes {
            return custom;
        }
        if self
            .plan
            .as_ref()
            .is_some_and(GatewayPlan::has_complete_unbounded_op)
        {
            return MAX_COMPLETE_INPUT_BYTES;
        }
        MAX_INPUT_BYTES
    }

    pub fn reserve_input(&mut self, len: usize) -> Option<*mut u8> {
        if len > self.effective_max_input_bytes() {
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
        if bytes.len() > self.effective_max_input_bytes() {
            return Err(ERR_LIMIT_EXCEEDED);
        }
        self.input.clear();
        self.input.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    pub fn init_plan_from_input(&mut self, len: usize) -> i32 {
        self.output.clear();
        self.stream_buf.clear();
        self.pending_response_headers.clear();
        self.phase = ActivePhase::Idle;
        if len > self.effective_max_input_bytes() {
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
        self.pending_response_headers.clear();
        let max_input = self.effective_max_input_bytes();
        if arg_len > max_input {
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
        let Some(op) = plan.ops.get(op_idx) else {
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
            match parse_json_for_op(text, op, max_input) {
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

        match op.kind {
            OpKind::Local => self.execute_local(op_idx, arg_val),
            OpKind::Http | OpKind::Stream => {
                let kind = op.kind;
                match build_normalized_request(op, &arg_val, max_input) {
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
        let unbounded = op.is_unbounded_response();
        let max_response_bytes = op.max_response_bytes;
        self.phase = ActivePhase::Finished;
        match projected {
            Ok(val) => {
                let Ok(json) = val.try_to_canonical_json() else {
                    self.output = FailureCode::Budget
                        .to_error_json("local result exceeds JSON serialization depth");
                    return STATUS_COMPLETE_ERR;
                };
                let bytes = json.into_bytes();
                if !unbounded && bytes.len() > max_response_bytes {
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

    pub fn set_response_headers_from_input(&mut self, len: usize) -> i32 {
        self.output.clear();
        self.pending_response_headers.clear();
        let op_idx = match self.phase {
            ActivePhase::AwaitingResponse { op_idx } | ActivePhase::Streaming { op_idx, .. } => {
                op_idx
            }
            _ => return ERR_BAD_STATE,
        };
        let max_input = self.effective_max_input_bytes();
        if len > max_input {
            return ERR_BAD_INPUT_LEN;
        }
        let Some(slice) = self.input.get(..len) else {
            return ERR_BAD_INPUT_LEN;
        };
        let Some(op) = self.plan.as_ref().and_then(|p| p.ops.get(op_idx)) else {
            return ERR_UNINITIALIZED;
        };
        let Ok(text) = std::str::from_utf8(slice) else {
            return ERR_UTF8;
        };
        let parsed = match parse_json_for_op(text, op, max_input) {
            Ok(v) => v,
            Err(JsonError::Limit) => return ERR_LIMIT_EXCEEDED,
            Err(JsonError::Syntax) => return ERR_BAD_INPUT_LEN,
        };
        let Some(arr) = parsed.as_array() else {
            return ERR_BAD_INPUT_LEN;
        };
        let max_headers = if op_uses_complete_limits(op) {
            COMPLETE_MAX_STAGED_RESPONSE_HEADERS
        } else {
            MAX_STAGED_RESPONSE_HEADERS
        };
        if arr.len() > max_headers {
            return ERR_LIMIT_EXCEEDED;
        }
        let mut staged = Vec::with_capacity(arr.len());
        for entry in arr {
            let Some(pair) = entry.as_array() else {
                return ERR_BAD_INPUT_LEN;
            };
            let [k_val, v_val] = pair else {
                return ERR_BAD_INPUT_LEN;
            };
            let (Some(k), Some(v)) = (k_val.as_str(), v_val.as_str()) else {
                return ERR_BAD_INPUT_LEN;
            };
            staged.push((k.to_owned(), v.to_owned()));
        }
        self.pending_response_headers = staged;
        STATUS_OK
    }

    pub fn on_response_from_input(&mut self, status: u32, body_len: usize) -> i32 {
        let staged = std::mem::take(&mut self.pending_response_headers);
        self.on_response_with_headers_from_input(status, &staged, body_len)
    }

    pub fn on_response_with_headers_from_input(
        &mut self,
        status: u32,
        headers: &[(String, String)],
        body_len: usize,
    ) -> i32 {
        self.output.clear();
        self.pending_response_headers.clear();
        let max_input = self.effective_max_input_bytes();
        if body_len > max_input {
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

        // Legacy v1 path when neither `response_envelope` nor typed status variants are configured.
        if op.response_envelope.is_none() && !op.uses_typed_variants() {
            if let Some(code) = FailureCode::from_http_status(status) {
                self.output = http_status_error_json(code, status);
                return STATUS_COMPLETE_ERR;
            }
            if !op.is_unbounded_response() && body_len > op.max_response_bytes {
                self.output =
                    FailureCode::Budget.to_error_json("response body exceeds max_response_bytes");
                return STATUS_COMPLETE_ERR;
            }
            if raw.is_empty() {
                self.output = b"null".to_vec();
                return STATUS_COMPLETE_OK;
            }
            let Ok(text) = std::str::from_utf8(raw) else {
                self.output =
                    FailureCode::Protocol.to_error_json("response body is not valid UTF-8");
                return STATUS_COMPLETE_ERR;
            };
            let parsed = match parse_json_for_op(text, op, max_input) {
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
            return match unwrap_and_project(
                parsed,
                op.response_unwrap.as_deref(),
                op.response_project.as_deref(),
            ) {
                Ok(val) => {
                    let Ok(json) = val.try_to_canonical_json() else {
                        self.output = FailureCode::Budget
                            .to_error_json("response exceeds JSON serialization depth");
                        return STATUS_COMPLETE_ERR;
                    };
                    let out = json.into_bytes();
                    if !op.is_unbounded_response() && out.len() > op.max_response_bytes {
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
            };
        }

        // Extended v2 path: response envelope unwrapping, header/envelope status extraction,
        // and typed status-to-variant completion mapping.
        if !op.is_unbounded_response() && body_len > op.max_response_bytes {
            self.output =
                FailureCode::Budget.to_error_json("response body exceeds max_response_bytes");
            return STATUS_COMPLETE_ERR;
        }

        let outcome = if let Some(env) = &op.response_envelope {
            process_enveloped_response(op, env, status, headers, raw, max_input)
        } else {
            process_direct_typed_response(op, status, raw, max_input)
        };

        match outcome {
            Ok(val) => {
                let Ok(json) = val.try_to_canonical_json() else {
                    self.output = FailureCode::Budget
                        .to_error_json("response exceeds JSON serialization depth");
                    return STATUS_COMPLETE_ERR;
                };
                let out = json.into_bytes();
                if !op.is_unbounded_response() && out.len() > op.max_response_bytes {
                    self.output = FailureCode::Budget
                        .to_error_json("projected response exceeds max_response_bytes");
                    return STATUS_COMPLETE_ERR;
                }
                self.output = out;
                STATUS_COMPLETE_OK
            }
            Err(err_bytes) => {
                self.output = err_bytes;
                STATUS_COMPLETE_ERR
            }
        }
    }

    pub fn on_chunk_from_input(&mut self, chunk_len: usize, is_eof: u32) -> i32 {
        self.output.clear();
        let max_input = self.effective_max_input_bytes();
        if chunk_len > max_input {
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
        let unbounded = op.is_unbounded_response();
        let max_bytes = if unbounded {
            max_input
        } else {
            op.max_response_bytes
        };
        let use_complete_json = op_uses_complete_limits(op);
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
            let parsed = if use_complete_json {
                parse_json_with_limits(text, MAX_JSON_DEPTH, COMPLETE_MAX_JSON_NODES, max_input)
            } else {
                parse_json(text)
            };
            let parsed = match parsed {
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
                    let Ok(json) = val.try_to_canonical_json() else {
                        self.phase = ActivePhase::Finished;
                        self.stream_buf.clear();
                        self.output = FailureCode::Budget
                            .to_error_json("stream item exceeds JSON serialization depth");
                        return STATUS_COMPLETE_ERR;
                    };
                    let out = json.into_bytes();
                    if !unbounded && out.len() > max_bytes {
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
        self.pending_response_headers.clear();
        self.plan = None;
        self.phase = ActivePhase::Idle;
        STATUS_OK
    }
}

fn op_uses_complete_limits(op: &OpPlan) -> bool {
    op.is_unbounded_response()
        || op.is_unbounded_body()
        || op.complete_profile
        || op.max_response_bytes > MAX_PAYLOAD_BYTES
        || op.max_body_bytes > MAX_PAYLOAD_BYTES
}

fn parse_json_for_op(text: &str, op: &OpPlan, max_input: usize) -> Result<JsonValue, JsonError> {
    if op_uses_complete_limits(op) {
        parse_json_with_limits(text, MAX_JSON_DEPTH, COMPLETE_MAX_JSON_NODES, max_input)
    } else {
        parse_json(text)
    }
}

fn http_status_error_json(code: FailureCode, status: u32) -> Vec<u8> {
    let mut msg = String::from("HTTP ");
    push_u64(&mut msg, u64::from(status));
    code.to_error_json(&msg)
}

fn extract_status_header(
    headers: &[(String, String)],
    header_name: &str,
) -> Result<Option<u32>, ()> {
    let mut found: Option<u32> = None;
    for (k, v) in headers {
        if k.eq_ignore_ascii_case(header_name) {
            if found.is_some() {
                return Err(());
            }
            let trimmed = v.trim_matches(|c| c == ' ' || c == '\t');
            let bytes = trimmed.as_bytes();
            if bytes.len() != 3 || !bytes.iter().all(u8::is_ascii_digit) {
                return Err(());
            }
            let code = u32::from(bytes[0] - b'0') * 100
                + u32::from(bytes[1] - b'0') * 10
                + u32::from(bytes[2] - b'0');
            if !(100..=599).contains(&code) {
                return Err(());
            }
            found = Some(code);
        }
    }
    Ok(found)
}

fn process_direct_typed_response(
    op: &OpPlan,
    status: u32,
    raw: &[u8],
    max_input: usize,
) -> Result<JsonValue, Vec<u8>> {
    let matched_rule = op
        .status_variants
        .iter()
        .find(|rule| u32::from(rule.status) == status);

    if matched_rule.is_none() && op.default_variant.is_none() {
        let code = FailureCode::from_http_status(status).unwrap_or(FailureCode::Protocol);
        return Err(http_status_error_json(code, status));
    }

    let payload = if raw.is_empty() {
        JsonValue::Null
    } else {
        let Ok(text) = std::str::from_utf8(raw) else {
            return Err(FailureCode::Protocol.to_error_json("response body is not valid UTF-8"));
        };
        match parse_json_for_op(text, op, max_input) {
            Ok(v) => v,
            Err(JsonError::Limit) => {
                return Err(FailureCode::Budget.to_error_json("response JSON exceeds parse limits"));
            }
            Err(JsonError::Syntax) => {
                return Err(FailureCode::Protocol.to_error_json("malformed response JSON"));
            }
        }
    };

    finalize_status_outcome(op, status, payload)
}

fn process_enveloped_response(
    op: &OpPlan,
    env: &ResponseEnvelopePlan,
    outer_status: u32,
    headers: &[(String, String)],
    raw: &[u8],
    max_input: usize,
) -> Result<JsonValue, Vec<u8>> {
    let header_status = if let Some(hdr_name) = &env.status_header {
        match extract_status_header(headers, hdr_name) {
            Ok(opt) => opt,
            Err(()) => {
                return Err(FailureCode::Protocol.to_error_json("invalid status_header value"));
            }
        }
    } else {
        None
    };

    let outer_is_2xx = (200..=299).contains(&outer_status);

    if raw.is_empty() {
        if !outer_is_2xx && header_status.is_none() {
            let code = FailureCode::from_http_status(outer_status).unwrap_or(FailureCode::Protocol);
            return Err(http_status_error_json(code, outer_status));
        }
        if env.kind_field.is_some()
            || env.payload_path.is_some()
            || env.status_path.is_some()
            || env.body_path.is_some()
        {
            return Err(FailureCode::Protocol
                .to_error_json("empty response body for configured response_envelope"));
        }
        let logical_status = if env.status_header.is_some() {
            let Some(hs) = header_status else {
                return Err(FailureCode::Protocol
                    .to_error_json("missing required status_header in response"));
            };
            hs
        } else {
            outer_status
        };
        if !env.allow_empty_body {
            return Err(FailureCode::Protocol.to_error_json("response envelope body is empty"));
        }
        return finalize_status_outcome(op, logical_status, JsonValue::Null);
    }

    let Ok(text) = std::str::from_utf8(raw) else {
        if !outer_is_2xx {
            let code = FailureCode::from_http_status(outer_status).unwrap_or(FailureCode::Protocol);
            return Err(http_status_error_json(code, outer_status));
        }
        return Err(FailureCode::Protocol.to_error_json("response body is not valid UTF-8"));
    };

    let root = match parse_json_for_op(text, op, max_input) {
        Ok(v) => v,
        Err(JsonError::Limit) => {
            return Err(FailureCode::Budget.to_error_json("response JSON exceeds parse limits"));
        }
        Err(JsonError::Syntax) => {
            if !outer_is_2xx {
                let code =
                    FailureCode::from_http_status(outer_status).unwrap_or(FailureCode::Protocol);
                return Err(http_status_error_json(code, outer_status));
            }
            return Err(FailureCode::Protocol.to_error_json("malformed response envelope JSON"));
        }
    };

    // 1. Validate discriminator field if configured.
    if let (Some(kind_path), Some(expected)) = (&env.kind_field, &env.expected_kind) {
        let actual = root.get_path(kind_path).and_then(JsonValue::as_str);
        if actual != Some(expected.as_str()) {
            return Err(
                FailureCode::Protocol.to_error_json("response envelope discriminator mismatch")
            );
        }
    }

    // 2. Verify payload_path exists if configured.
    if let Some(payload_path) = &env.payload_path
        && root.get_path(payload_path).is_none()
    {
        return Err(FailureCode::Protocol.to_error_json("response envelope missing payload_path"));
    }

    // 3. Resolve logical status code.
    let logical_status =
        if env.status_header.is_some() {
            let Some(hs) = header_status else {
                return Err(FailureCode::Protocol
                    .to_error_json("missing required status_header in response"));
            };
            hs
        } else if let Some(status_path) = &env.status_path {
            let Some(st) = root.get_path(status_path).and_then(JsonValue::as_u64) else {
                return Err(FailureCode::Protocol
                    .to_error_json("missing or invalid status in response envelope"));
            };
            if !(100..=599).contains(&st) {
                return Err(FailureCode::Protocol
                    .to_error_json("response envelope status out of HTTP range"));
            }
            st as u32
        } else {
            outer_status
        };

    // 4. Short-circuit undeclared error statuses before decoding inner body so non-JSON
    // error bodies on unhandled upstream statuses still report the proper FailureCode.
    if op.uses_typed_variants() {
        let matched = op
            .status_variants
            .iter()
            .any(|rule| u32::from(rule.status) == logical_status);
        if !matched && op.default_variant.is_none() {
            let code =
                FailureCode::from_http_status(logical_status).unwrap_or(FailureCode::Protocol);
            return Err(http_status_error_json(code, logical_status));
        }
    } else if let Some(code) = FailureCode::from_http_status(logical_status) {
        return Err(http_status_error_json(code, logical_status));
    }

    // 5. Extract inner body from body_path (or payload_path, or root).
    let raw_body_val = if let Some(body_path) = &env.body_path {
        let Some(v) = root.take_path(body_path) else {
            return Err(FailureCode::Protocol.to_error_json("response envelope missing body_path"));
        };
        v
    } else if let Some(payload_path) = &env.payload_path {
        let Some(v) = root.take_path(payload_path) else {
            return Err(
                FailureCode::Protocol.to_error_json("response envelope missing payload_path")
            );
        };
        v
    } else {
        root
    };

    // 6. Decode inner body (either JSON string or direct JSON value).
    let decoded_payload = if env.body_is_json_string {
        match raw_body_val {
            JsonValue::Null => {
                if env.allow_empty_body {
                    JsonValue::Null
                } else {
                    return Err(
                        FailureCode::Protocol.to_error_json("response envelope body is null")
                    );
                }
            }
            JsonValue::Str(s) => {
                if s.is_empty() {
                    if env.allow_empty_body {
                        JsonValue::Null
                    } else {
                        return Err(FailureCode::Protocol
                            .to_error_json("response envelope body string is empty"));
                    }
                } else {
                    match parse_json_for_op(&s, op, max_input) {
                        Ok(v) => v,
                        Err(JsonError::Limit) => {
                            return Err(FailureCode::Budget.to_error_json(
                                "response envelope body JSON exceeds parse limits",
                            ));
                        }
                        Err(JsonError::Syntax) => {
                            return Err(FailureCode::Protocol
                                .to_error_json("malformed JSON in response envelope body string"));
                        }
                    }
                }
            }
            _ => {
                return Err(FailureCode::Protocol
                    .to_error_json("response envelope body must be a JSON string"));
            }
        }
    } else if raw_body_val.is_null() && !env.allow_empty_body {
        return Err(FailureCode::Protocol.to_error_json("response envelope body is null"));
    } else {
        raw_body_val
    };

    finalize_status_outcome(op, logical_status, decoded_payload)
}

fn finalize_status_outcome(
    op: &OpPlan,
    logical_status: u32,
    payload: JsonValue,
) -> Result<JsonValue, Vec<u8>> {
    let is_2xx = (200..=299).contains(&logical_status);

    if op.uses_typed_variants() {
        if let Some(rule) = op
            .status_variants
            .iter()
            .find(|r| u32::from(r.status) == logical_status)
        {
            if rule.unit {
                return Ok(JsonValue::Object(vec![(
                    "tag".to_owned(),
                    JsonValue::Str(rule.variant.clone()),
                )]));
            }
            let unwrap_path = if is_2xx {
                rule.unwrap_path
                    .as_deref()
                    .or(op.response_unwrap.as_deref())
            } else {
                rule.unwrap_path.as_deref()
            };
            let project_fields = if is_2xx {
                rule.project_fields
                    .as_deref()
                    .or(op.response_project.as_deref())
            } else {
                rule.project_fields.as_deref()
            };
            let projected = unwrap_and_project(payload, unwrap_path, project_fields)
                .map_err(|msg| FailureCode::Protocol.to_error_json(msg))?;
            return Ok(JsonValue::Object(vec![
                ("tag".to_owned(), JsonValue::Str(rule.variant.clone())),
                ("value".to_owned(), projected),
            ]));
        }

        if let Some(default_variant) = &op.default_variant {
            let projected = if is_2xx {
                unwrap_and_project(
                    payload,
                    op.response_unwrap.as_deref(),
                    op.response_project.as_deref(),
                )
                .map_err(|msg| FailureCode::Protocol.to_error_json(msg))?
            } else {
                payload
            };
            return Ok(JsonValue::Object(vec![
                ("tag".to_owned(), JsonValue::Str(default_variant.clone())),
                ("value".to_owned(), projected),
            ]));
        }

        let code = FailureCode::from_http_status(logical_status).unwrap_or(FailureCode::Protocol);
        return Err(http_status_error_json(code, logical_status));
    }

    if let Some(code) = FailureCode::from_http_status(logical_status) {
        return Err(http_status_error_json(code, logical_status));
    }

    unwrap_and_project(
        payload,
        op.response_unwrap.as_deref(),
        op.response_project.as_deref(),
    )
    .map_err(|msg| FailureCode::Protocol.to_error_json(msg))
}

fn build_request_envelope(
    env: &RequestEnvelopePlan,
    arg: &JsonValue,
) -> Result<JsonValue, (FailureCode, &'static str)> {
    let mut fields: Vec<(String, JsonValue)> = Vec::with_capacity(env.fields.len());
    for (name, spec) in &env.fields {
        match spec {
            EnvelopeFieldSpec::Literal(val) => {
                fields.push((name.clone(), val.clone()));
            }
            EnvelopeFieldSpec::InnerMethod(method) => {
                fields.push((name.clone(), JsonValue::Str(method.as_str().to_owned())));
            }
            EnvelopeFieldSpec::InnerPath {
                segments,
                max_param_bytes,
            } => {
                let mut path = String::new();
                if segments.is_empty() {
                    path.push('/');
                } else {
                    for seg in segments {
                        match seg {
                            PathSegment::Literal(lit) => {
                                path.push('/');
                                path.push_str(lit);
                            }
                            PathSegment::Param(param) => {
                                let Some(val) = arg.get(param) else {
                                    return Err((
                                        FailureCode::Protocol,
                                        "missing required inner path parameter",
                                    ));
                                };
                                let Some(s) = val.to_param_string() else {
                                    return Err((
                                        FailureCode::Protocol,
                                        "inner path parameter must be scalar",
                                    ));
                                };
                                if s.len() > *max_param_bytes {
                                    return Err((
                                        FailureCode::Budget,
                                        "inner path parameter exceeds max_bytes",
                                    ));
                                }
                                if !is_valid_path_segment(&s) {
                                    return Err((
                                        FailureCode::Denied,
                                        "inner path parameter rejected by path-traversal check",
                                    ));
                                }
                                path.push('/');
                                path.push_str(&s);
                            }
                        }
                    }
                }
                fields.push((name.clone(), JsonValue::Str(path)));
            }
            EnvelopeFieldSpec::QueryPairs(rules) => {
                let pairs = eval_envelope_pairs(rules, arg, false)?;
                fields.push((name.clone(), JsonValue::Array(pairs)));
            }
            EnvelopeFieldSpec::HeaderPairs(rules) => {
                let pairs = eval_envelope_pairs(rules, arg, true)?;
                fields.push((name.clone(), JsonValue::Array(pairs)));
            }
            EnvelopeFieldSpec::InnerBody(mode) => match mode {
                InnerBodyMode::None => {}
                InnerBodyMode::Null => {
                    fields.push((name.clone(), JsonValue::Null));
                }
                InnerBodyMode::Arg => {
                    fields.push((name.clone(), arg.clone()));
                }
                InnerBodyMode::Field { field, required } => match arg.get(field) {
                    Some(v) => fields.push((name.clone(), v.clone())),
                    None => {
                        if *required {
                            return Err((
                                FailureCode::Protocol,
                                "missing required inner body field",
                            ));
                        }
                        fields.push((name.clone(), JsonValue::Null));
                    }
                },
                InnerBodyMode::JsonStringOfArg => {
                    let s = arg.try_to_canonical_json().map_err(|_| {
                        (
                            FailureCode::Budget,
                            "request body exceeds JSON serialization depth",
                        )
                    })?;
                    fields.push((name.clone(), JsonValue::Str(s)));
                }
                InnerBodyMode::JsonStringOfField { field, required } => match arg.get(field) {
                    Some(v) if !v.is_null() => {
                        let s = v.try_to_canonical_json().map_err(|_| {
                            (
                                FailureCode::Budget,
                                "request body exceeds JSON serialization depth",
                            )
                        })?;
                        fields.push((name.clone(), JsonValue::Str(s)));
                    }
                    _ => {
                        if *required {
                            return Err((
                                FailureCode::Protocol,
                                "missing required inner body field",
                            ));
                        }
                        fields.push((name.clone(), JsonValue::Null));
                    }
                },
            },
            EnvelopeFieldSpec::ArgField {
                arg_field,
                required,
            } => match arg.get(arg_field) {
                Some(v) if !v.is_null() => {
                    fields.push((name.clone(), v.clone()));
                }
                _ => {
                    if *required {
                        return Err((
                            FailureCode::Protocol,
                            "missing required request envelope field",
                        ));
                    }
                }
            },
        }
    }
    Ok(JsonValue::Object(fields))
}

fn eval_envelope_pairs(
    rules: &[EnvelopePairRule],
    arg: &JsonValue,
    is_header: bool,
) -> Result<Vec<JsonValue>, (FailureCode, &'static str)> {
    let mut out = Vec::with_capacity(rules.len());
    for rule in rules {
        match &rule.source {
            EnvelopePairSource::Literal(val) => {
                out.push(JsonValue::Array(vec![
                    JsonValue::Str(rule.name.clone()),
                    JsonValue::Str(val.clone()),
                ]));
            }
            EnvelopePairSource::ArgField {
                arg_field,
                required,
                max_bytes,
            } => match arg.get(arg_field) {
                None | Some(JsonValue::Null) => {
                    if *required {
                        return Err((
                            FailureCode::Protocol,
                            if is_header {
                                "missing required inner header parameter"
                            } else {
                                "missing required inner query parameter"
                            },
                        ));
                    }
                }
                Some(v) => {
                    let Some(s) = v.to_param_string() else {
                        return Err((
                            FailureCode::Protocol,
                            if is_header {
                                "inner header value must be scalar"
                            } else {
                                "inner query parameter must be scalar"
                            },
                        ));
                    };
                    if s.len() > *max_bytes {
                        return Err((
                            FailureCode::Budget,
                            if is_header {
                                "inner header value exceeds max_bytes"
                            } else {
                                "inner query parameter exceeds max_bytes"
                            },
                        ));
                    }
                    if !is_valid_field_bytes(s.as_bytes()) {
                        return Err((
                            FailureCode::Denied,
                            if is_header {
                                "inner header value contains control bytes"
                            } else {
                                "inner query parameter contains control bytes"
                            },
                        ));
                    }
                    out.push(JsonValue::Array(vec![
                        JsonValue::Str(rule.name.clone()),
                        JsonValue::Str(s),
                    ]));
                }
            },
        }
    }
    Ok(out)
}

fn build_normalized_request(
    op: &OpPlan,
    arg: &JsonValue,
    max_input: usize,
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

    // 4. Encode bounded request body (or declarative fixed-endpoint request envelope).
    let (has_body, body_bytes): (bool, Vec<u8>) = if let Some(env) = &op.request_envelope {
        let env_val = build_request_envelope(env, arg)?;
        let bytes = env_val
            .try_to_canonical_json()
            .map_err(|_| {
                (
                    FailureCode::Budget,
                    "request body exceeds JSON serialization depth",
                )
            })?
            .into_bytes();
        let limit = if op.is_unbounded_body() {
            max_input
        } else {
            op.max_body_bytes
        };
        if bytes.len() > limit {
            return Err((FailureCode::Budget, "request body exceeds max_body_bytes"));
        }
        (true, bytes)
    } else {
        let limit = if op.is_unbounded_body() {
            max_input
        } else {
            op.max_body_bytes
        };
        match op.body_mode {
            BodyMode::None => (false, Vec::new()),
            BodyMode::JsonArg => {
                let bytes = arg
                    .try_to_canonical_json()
                    .map_err(|_| {
                        (
                            FailureCode::Budget,
                            "request body exceeds JSON serialization depth",
                        )
                    })?
                    .into_bytes();
                if bytes.len() > limit {
                    return Err((FailureCode::Budget, "request body exceeds max_body_bytes"));
                }
                (true, bytes)
            }
            BodyMode::JsonField => {
                let field_name = op.body_field.as_deref().unwrap_or("");
                let Some(field_val) = arg.get(field_name) else {
                    return Err((FailureCode::Protocol, "missing required request body field"));
                };
                let bytes = field_val
                    .try_to_canonical_json()
                    .map_err(|_| {
                        (
                            FailureCode::Budget,
                            "request body exceeds JSON serialization depth",
                        )
                    })?
                    .into_bytes();
                if bytes.len() > limit {
                    return Err((FailureCode::Budget, "request body exceeds max_body_bytes"));
                }
                (true, bytes)
            }
        }
    };

    // 5. Serialize canonical normalized request payload JSON directly (no serde bloat).
    // Only the numeric HTTP `method` (0=GET..4=DELETE) verified by the broker is emitted;
    // no divergent unchecked `method_name` string is included.
    let mut out = String::with_capacity(body_bytes.len().saturating_mul(4).saturating_add(192));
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

#[cfg(test)]
mod tests {
    use super::*;

    fn load_plan(eng: &mut GatewayEngine, plan_json: &str) {
        let len = eng.set_input_bytes(plan_json.as_bytes()).expect("set plan");
        assert_eq!(eng.init_plan_from_input(len), STATUS_OK);
    }

    fn run_start(eng: &mut GatewayEngine, op_id: u32, arg_json: &str) -> (i32, JsonValue) {
        let len = eng.set_input_bytes(arg_json.as_bytes()).expect("set arg");
        let rc = eng.start_from_input(op_id, len);
        let out = std::str::from_utf8(eng.output()).expect("utf8 out");
        let val = if out.is_empty() {
            JsonValue::Null
        } else {
            parse_json(out).expect("parse out")
        };
        (rc, val)
    }

    fn extract_req_body(req: &JsonValue) -> String {
        let bytes: Vec<u8> = req
            .get("body_bytes")
            .and_then(JsonValue::as_array)
            .expect("body_bytes array")
            .iter()
            .map(|v| v.as_u64().expect("byte u64") as u8)
            .collect();
        String::from_utf8(bytes).expect("utf8 body")
    }

    fn run_response(
        eng: &mut GatewayEngine,
        status: u32,
        headers: &[(String, String)],
        body: &[u8],
    ) -> (i32, String) {
        let len = eng.set_input_bytes(body).expect("set resp");
        let rc = eng.on_response_with_headers_from_input(status, headers, len);
        let out = std::str::from_utf8(eng.output())
            .expect("utf8 resp out")
            .to_owned();
        (rc, out)
    }

    #[test]
    fn fixed_endpoint_request_envelope_canonical_shape_and_multi_op() {
        let plan = r#"{
            "schema_version": 2,
            "ops": [
                {
                    "op_id": 0,
                    "kind": "http",
                    "origin_id": 1,
                    "method": "POST",
                    "path_template": "/api/invoke",
                    "fixed_headers": [["content-type", "application/json"]],
                    "request_envelope": {
                        "fields": {
                            "schema_version": { "literal": 1 },
                            "method": { "inner_method": "GET" },
                            "path": { "inner_path": "/records" },
                            "query": { "query_pairs": [["limit", "25"]] },
                            "headers": { "header_pairs": [] },
                            "body": { "inner_body": "null" }
                        }
                    }
                },
                {
                    "op_id": 1,
                    "kind": "http",
                    "origin_id": 1,
                    "method": "POST",
                    "path_template": "/api/invoke",
                    "fixed_headers": [["content-type", "application/json"]],
                    "request_envelope": {
                        "fields": [
                            { "name": "schema_version", "kind": "literal", "value": 1 },
                            { "name": "method", "kind": "inner_method", "method": "PATCH" },
                            { "name": "path", "kind": "inner_path", "template": "/records/{record_id}/items/:item_id" },
                            {
                                "name": "query",
                                "kind": "query_pairs",
                                "pairs": [
                                    { "name": "version", "literal": "2" },
                                    { "name": "cursor", "arg_field": "cursor", "required": false, "max_bytes": 32 },
                                    { "name": "scope", "arg_field": "scope", "required": true, "max_bytes": 32 }
                                ]
                            },
                            {
                                "name": "headers",
                                "kind": "header_pairs",
                                "pairs": [
                                    ["accept", "application/json"],
                                    { "name": "x-idempotency-key", "arg_field": "idem", "required": false, "max_bytes": 64 }
                                ]
                            },
                            { "name": "body", "kind": "inner_body", "field": "payload" },
                            { "name": "omitted", "kind": "inner_body", "mode": "none" }
                        ]
                    }
                },
                {
                    "op_id": 2,
                    "kind": "http",
                    "origin_id": 1,
                    "method": "POST",
                    "path_template": "/api/invoke",
                    "request_envelope": {
                        "fields": {
                            "method": { "inner_method": "POST" },
                            "path": { "inner_path": "/submit" },
                            "body": { "inner_body": { "json_string_of_arg": true } }
                        }
                    }
                }
            ]
        }"#;

        let mut eng = GatewayEngine::new();
        load_plan(&mut eng, plan);

        // Op 0: exact example envelope shape on POST /api/invoke.
        let (rc0, req0) = run_start(&mut eng, 0, "{}");
        assert_eq!(rc0, STATUS_NEED_TRANSPORT);
        assert_eq!(req0.get("method"), Some(&JsonValue::Int(1)));
        assert_eq!(
            req0.get("path_segments"),
            Some(&JsonValue::Array(vec![
                JsonValue::Str("api".into()),
                JsonValue::Str("invoke".into()),
            ]))
        );
        assert_eq!(req0.get("has_body"), Some(&JsonValue::Bool(true)));
        assert_eq!(
            extract_req_body(&req0),
            r#"{"body":null,"headers":[],"method":"GET","path":"/records","query":[["limit","25"]],"schema_version":1}"#
        );

        // Op 1: templated inner path, ordered query/header pairs (optional cursor omitted), field body, omitted "none" field.
        let (rc1, req1) = run_start(
            &mut eng,
            1,
            r#"{"record_id":"rec-9","item_id":42,"scope":"active","idem":"k-1","payload":{"name":"Alpha","amount":12.50}}"#,
        );
        assert_eq!(rc1, STATUS_NEED_TRANSPORT);
        assert_eq!(
            extract_req_body(&req1),
            r#"{"body":{"amount":12.50,"name":"Alpha"},"headers":[["accept","application/json"],["x-idempotency-key","k-1"]],"method":"PATCH","path":"/records/rec-9/items/42","query":[["version","2"],["scope","active"]],"schema_version":1}"#
        );

        // Op 2: json_string_of_arg serializes canonical JSON string preserving exact numerics.
        let (rc2, req2) = run_start(
            &mut eng,
            2,
            r#"{"z":1,"big":9007199254740993,"dec":12345678901234567890.123456789}"#,
        );
        assert_eq!(rc2, STATUS_NEED_TRANSPORT);
        let env2 = parse_json(&extract_req_body(&req2)).expect("parse env2");
        assert_eq!(
            env2.get("body"),
            Some(&JsonValue::Str(
                r#"{"big":9007199254740993,"dec":12345678901234567890.123456789,"z":1}"#.into()
            ))
        );
    }

    #[test]
    fn response_envelope_unwrapping_nested_json_stringified_and_status_header() {
        let plan = r#"{
            "version": 1,
            "schema_version": 2,
            "ops": [
                {
                    "op_id": 0,
                    "method": "POST",
                    "path_template": "/api/invoke",
                    "response_envelope": {
                        "kind_field": "kind",
                        "expected_kind": "response",
                        "payload_path": ["response"],
                        "status_path": ["response", "status"],
                        "body_path": ["response", "body"],
                        "body_is_json_string": true
                    },
                    "status_variants": [
                        { "status": 200, "variant": "Status200", "project_fields": ["id", "total"] },
                        { "status": 204, "variant": "Status204", "unit": true },
                        { "status": 400, "variant": "Status400" },
                        { "status": 404, "variant": "Status404" },
                        { "status": 409, "variant": "Status409" },
                        { "status": 422, "variant": "Status422" }
                    ],
                    "default_variant": "DefaultResponse"
                },
                {
                    "op_id": 1,
                    "method": "GET",
                    "path_template": "/api/proxy",
                    "response_envelope": {
                        "payload_path": "envelope",
                        "body_path": ["envelope", "data"],
                        "status_header": "X-Upstream-Status",
                        "body_is_json_string": false
                    },
                    "status_variants": [
                        { "status": 200, "variant": "Ok" },
                        { "status": 404, "variant": "NotFound" }
                    ]
                }
            ]
        }"#;

        let mut eng = GatewayEngine::new();
        load_plan(&mut eng, plan);

        // 200 with JSON-stringified body & field projection & exact numbers.
        assert_eq!(run_start(&mut eng, 0, "{}").0, STATUS_NEED_TRANSPORT);
        let (rc, out) = run_response(
            &mut eng,
            200,
            &[],
            br#"{"kind":"response","response":{"status":200,"body":"{\"id\":9007199254740993,\"total\":12345678901234567890.123456789,\"secret\":\"drop\"}"}}"#,
        );
        assert_eq!(rc, STATUS_COMPLETE_OK);
        assert_eq!(
            out,
            r#"{"tag":"Status200","value":{"id":9007199254740993,"total":12345678901234567890.123456789}}"#
        );

        // 204 unit variant with empty/null inner body.
        assert_eq!(run_start(&mut eng, 0, "{}").0, STATUS_NEED_TRANSPORT);
        let (rc, out) = run_response(
            &mut eng,
            200,
            &[],
            br#"{"kind":"response","response":{"status":204,"body":""}}"#,
        );
        assert_eq!(rc, STATUS_COMPLETE_OK);
        assert_eq!(out, r#"{"tag":"Status204"}"#);

        // Declared non-2xx statuses (400, 404, 409, 422) complete with STATUS_COMPLETE_OK & tagged variants.
        for (st, tag) in [
            (400, "Status400"),
            (404, "Status404"),
            (409, "Status409"),
            (422, "Status422"),
        ] {
            assert_eq!(run_start(&mut eng, 0, "{}").0, STATUS_NEED_TRANSPORT);
            let body = format!(
                r#"{{"kind":"response","response":{{"status":{st},"body":"{{\"reason\":\"code_{st}\"}}"}}}}"#
            );
            let (rc, out) = run_response(&mut eng, 200, &[], body.as_bytes());
            assert_eq!(rc, STATUS_COMPLETE_OK);
            assert_eq!(
                out,
                format!(r#"{{"tag":"{tag}","value":{{"reason":"code_{st}"}}}}"#)
            );
        }

        // Undeclared status 503 falls back to explicit default_variant ("DefaultResponse").
        assert_eq!(run_start(&mut eng, 0, "{}").0, STATUS_NEED_TRANSPORT);
        let (rc, out) = run_response(
            &mut eng,
            200,
            &[],
            br#"{"kind":"response","response":{"status":503,"body":"{\"retry\":true}"}}"#,
        );
        assert_eq!(rc, STATUS_COMPLETE_OK);
        assert_eq!(out, r#"{"tag":"DefaultResponse","value":{"retry":true}}"#);

        // Op 1: status_header case-insensitive lookup + nested JSON body (not stringified).
        assert_eq!(run_start(&mut eng, 1, "{}").0, STATUS_NEED_TRANSPORT);
        let headers = vec![
            ("content-type".to_owned(), "application/json".to_owned()),
            ("x-upstream-status".to_owned(), " 404 \t".to_owned()),
        ];
        let (rc, out) = run_response(
            &mut eng,
            200,
            &headers,
            br#"{"envelope":{"data":{"missing":"item-7"}}}"#,
        );
        assert_eq!(rc, STATUS_COMPLETE_OK);
        assert_eq!(out, r#"{"tag":"NotFound","value":{"missing":"item-7"}}"#);

        // Op 1: undeclared status 500 without default_variant returns STATUS_COMPLETE_ERR with FailureCode::Unavailable.
        assert_eq!(run_start(&mut eng, 1, "{}").0, STATUS_NEED_TRANSPORT);
        let headers_500 = vec![("X-UPSTREAM-STATUS".to_owned(), "500".to_owned())];
        let (rc, out) = run_response(
            &mut eng,
            200,
            &headers_500,
            br#"{"envelope":{"data":{"err":"boom"}}}"#,
        );
        assert_eq!(rc, STATUS_COMPLETE_ERR);
        assert_eq!(
            parse_json(&out).unwrap().get("code"),
            Some(&JsonValue::Str("unavailable".into()))
        );

        // Op 1: undeclared 2xx status (201) without default_variant maps to FailureCode::Protocol.
        assert_eq!(run_start(&mut eng, 1, "{}").0, STATUS_NEED_TRANSPORT);
        let headers_201 = vec![("x-upstream-status".to_owned(), "201".to_owned())];
        let (rc, out) = run_response(&mut eng, 200, &headers_201, br#"{"envelope":{"data":{}}}"#);
        assert_eq!(rc, STATUS_COMPLETE_ERR);
        assert_eq!(
            parse_json(&out).unwrap().get("code"),
            Some(&JsonValue::Str("protocol".into()))
        );
    }

    #[test]
    fn exact_numeric_json_preservation_including_neg_zero_and_scientific() {
        let raw = r#"{"a":9007199254740993,"b":9223372036854775807,"c":-9223372036854775808,"d":18446744073709551615,"e":12345678901234567890.123456789,"f":-0,"g":-0.0,"h":1.25e+30,"i":3.5E-12}"#;
        let parsed = parse_json(raw).expect("parse exact numerics");
        assert_eq!(parsed.to_canonical_json(), raw);

        // Verify preservation through response envelope string parsing + canonical output.
        let plan = r#"{
            "schema_version": 2,
            "ops": [{
                "op_id": 0,
                "method": "GET",
                "path_template": "/nums",
                "response_envelope": {
                    "body_path": ["payload"],
                    "body_is_json_string": true
                }
            }]
        }"#;
        let mut eng = GatewayEngine::new();
        load_plan(&mut eng, plan);
        assert_eq!(run_start(&mut eng, 0, "{}").0, STATUS_NEED_TRANSPORT);
        let wrapped = JsonValue::Object(vec![("payload".into(), JsonValue::Str(raw.into()))])
            .to_canonical_json();
        let (rc, out) = run_response(&mut eng, 200, &[], wrapped.as_bytes());
        assert_eq!(rc, STATUS_COMPLETE_OK);
        assert_eq!(out, raw);
    }

    #[test]
    fn complete_profile_unbounded_response_and_v1_rejection() {
        let mut eng = GatewayEngine::new();

        // v1 plan with max_response_bytes == 0 MUST still be rejected with ERR_LIMIT_EXCEEDED.
        let v1_zero = r#"{"version":1,"ops":[{"op_id":0,"method":"GET","path_template":"/x","max_response_bytes":0}]}"#;
        let len = eng.set_input_bytes(v1_zero.as_bytes()).unwrap();
        assert_eq!(eng.init_plan_from_input(len), ERR_LIMIT_EXCEEDED);

        // v2 plan with max_response_bytes == 0 accepts responses larger than 1 MiB (e.g. 1.5 MiB).
        let v2_unbounded = r#"{
            "schema_version": 2,
            "ops": [{
                "op_id": 0,
                "method": "GET",
                "path_template": "/large",
                "max_response_bytes": 0
            }]
        }"#;
        load_plan(&mut eng, v2_unbounded);
        assert_eq!(eng.max_input_bytes(), MAX_COMPLETE_INPUT_BYTES);
        assert_eq!(run_start(&mut eng, 0, "{}").0, STATUS_NEED_TRANSPORT);

        let large_str = "x".repeat(1_500_000);
        let large_body = format!(r#"{{"blob":"{large_str}"}}"#);
        let (rc, out) = run_response(&mut eng, 200, &[], large_body.as_bytes());
        assert_eq!(rc, STATUS_COMPLETE_OK);
        assert_eq!(out, large_body);

        // Explicit custom ceiling overrides default & rejects invalid limits.
        assert_eq!(eng.set_max_input_bytes(0), Err(ERR_LIMIT_EXCEEDED));
        assert_eq!(
            eng.set_max_input_bytes(MAX_COMPLETE_INPUT_BYTES + 1),
            Err(ERR_LIMIT_EXCEEDED)
        );
        assert_eq!(eng.set_max_input_bytes(256), Ok(256));
        assert_eq!(
            eng.set_input_bytes(&vec![b'a'; 257]),
            Err(ERR_LIMIT_EXCEEDED)
        );

        // Const constructor with explicit cap.
        let mut custom = GatewayEngine::with_max_input_bytes(2 * 1024 * 1024);
        assert_eq!(custom.max_input_bytes(), 2 * 1024 * 1024);
        assert!(custom.reserve_input(1_500_000).is_some());
    }

    #[test]
    fn fail_closed_malformed_envelopes_discriminator_and_injection() {
        let mut eng = GatewayEngine::new();

        // Invalid v2 plan definitions rejected at init time.
        for bad_plan in [
            // Missing both version and schema_version
            r#"{"ops":[]}"#,
            // Unsupported schema_version
            r#"{"schema_version":3,"ops":[]}"#,
            // GET with request_envelope
            r#"{"schema_version":2,"ops":[{"method":"GET","path_template":"/x","request_envelope":{"fields":{"a":{"literal":1}}}}]}"#,
            // Empty request_envelope fields
            r#"{"schema_version":2,"ops":[{"method":"POST","path_template":"/x","request_envelope":{"fields":[]}}]}"#,
            // Duplicate envelope field names
            r#"{"schema_version":2,"ops":[{"method":"POST","path_template":"/x","request_envelope":{"fields":[{"name":"a","kind":"literal","value":1},{"name":"a","kind":"literal","value":2}]}}]}"#,
            // Path traversal inside inner_path template
            r#"{"schema_version":2,"ops":[{"method":"POST","path_template":"/x","request_envelope":{"fields":{"p":{"inner_path":"/a/../b"}}}}]}"#,
            // Forbidden actor header inside inner header_pairs
            r#"{"schema_version":2,"ops":[{"method":"POST","path_template":"/x","request_envelope":{"fields":{"h":{"header_pairs":[["authorization","Bearer x"]]}}}}]}"#,
            // kind_field without expected_kind
            r#"{"schema_version":2,"ops":[{"method":"GET","path_template":"/x","response_envelope":{"kind_field":"kind"}}]}"#,
            // Mutually exclusive status_path and status_header
            r#"{"schema_version":2,"ops":[{"method":"GET","path_template":"/x","response_envelope":{"status_path":"status","status_header":"x-status"}}]}"#,
            // Duplicate status in status_variants
            r#"{"schema_version":2,"ops":[{"method":"GET","path_template":"/x","status_variants":[{"status":200,"variant":"A"},{"status":200,"variant":"B"}]}]}"#,
            // Out-of-range HTTP status in status_variants
            r#"{"schema_version":2,"ops":[{"method":"GET","path_template":"/x","status_variants":[{"status":99,"variant":"Bad"}]}]}"#,
            // Invalid variant name
            r#"{"schema_version":2,"ops":[{"method":"GET","path_template":"/x","default_variant":"123Bad"}]}"#,
        ] {
            let len = eng.set_input_bytes(bad_plan.as_bytes()).unwrap();
            assert_eq!(
                eng.init_plan_from_input(len),
                ERR_INVALID_PLAN,
                "bad plan must be rejected: {bad_plan}"
            );
        }

        // Runtime fail-closed checks: inner path traversal, control bytes, bad discriminator, missing fields, malformed body string.
        let plan = r#"{
            "schema_version": 2,
            "ops": [
                {
                    "op_id": 0,
                    "method": "POST",
                    "path_template": "/api/invoke",
                    "request_envelope": {
                        "fields": {
                            "path": { "inner_path": "/items/{id}" },
                            "query": { "query_pairs": [{ "name": "q", "arg_field": "q", "required": false }] },
                            "headers": { "header_pairs": [{ "name": "x-tag", "arg_field": "tag", "required": false }] }
                        }
                    },
                    "response_envelope": {
                        "kind_field": "kind",
                        "expected_kind": "response",
                        "payload_path": ["response"],
                        "status_path": ["response", "status"],
                        "body_path": ["response", "body"],
                        "body_is_json_string": true,
                        "allow_empty_body": false
                    }
                },
                {
                    "op_id": 1,
                    "method": "GET",
                    "path_template": "/api/hdr",
                    "response_envelope": {
                        "status_header": "x-upstream-status"
                    },
                    "status_variants": [{ "status": 200, "variant": "Ok" }]
                }
            ]
        }"#;
        load_plan(&mut eng, plan);

        // Inner path traversal injection attempts -> Denied.
        for bad_id in ["..", ".", "a/b", r"a\b", "a%2fb", "a?x=1", "a#h", "x\ny"] {
            let arg = JsonValue::Object(vec![("id".into(), JsonValue::Str(bad_id.into()))])
                .to_canonical_json();
            let (rc, err) = run_start(&mut eng, 0, &arg);
            assert_eq!(rc, STATUS_COMPLETE_ERR, "must reject inner id {bad_id:?}");
            assert_eq!(err.get("code"), Some(&JsonValue::Str("denied".into())));
        }

        // Control byte in inner query & header -> Denied.
        let (rc, err) = run_start(&mut eng, 0, r#"{"id":"ok","q":"bad\nval"}"#);
        assert_eq!(rc, STATUS_COMPLETE_ERR);
        assert_eq!(err.get("code"), Some(&JsonValue::Str("denied".into())));

        let (rc, err) = run_start(&mut eng, 0, r#"{"id":"ok","tag":"bad\r\nval"}"#);
        assert_eq!(rc, STATUS_COMPLETE_ERR);
        assert_eq!(err.get("code"), Some(&JsonValue::Str("denied".into())));

        // Malformed response envelopes -> Protocol.
        for bad_resp in [
            // Wrong discriminator
            br#"{"kind":"error","response":{"status":200,"body":"{}"}}"#.as_slice(),
            // Missing discriminator
            br#"{"response":{"status":200,"body":"{}"}}"#.as_slice(),
            // Missing payload_path
            br#"{"kind":"response"}"#.as_slice(),
            // Missing status_path
            br#"{"kind":"response","response":{"body":"{}"}}"#.as_slice(),
            // Out-of-range status
            br#"{"kind":"response","response":{"status":999,"body":"{}"}}"#.as_slice(),
            // Missing body_path
            br#"{"kind":"response","response":{"status":200}}"#.as_slice(),
            // Non-string body when body_is_json_string == true
            br#"{"kind":"response","response":{"status":200,"body":{"a":1}}}"#.as_slice(),
            // Empty body when allow_empty_body == false
            br#"{"kind":"response","response":{"status":200,"body":""}}"#.as_slice(),
            // Malformed JSON inside body string
            br#"{"kind":"response","response":{"status":200,"body":"{not json"}}"#.as_slice(),
        ] {
            assert_eq!(
                run_start(&mut eng, 0, r#"{"id":"ok"}"#).0,
                STATUS_NEED_TRANSPORT
            );
            let (rc, out) = run_response(&mut eng, 200, &[], bad_resp);
            assert_eq!(rc, STATUS_COMPLETE_ERR, "must reject resp {bad_resp:?}");
            assert_eq!(
                parse_json(&out).unwrap().get("code"),
                Some(&JsonValue::Str("protocol".into()))
            );
        }

        // Missing, invalid, or duplicate status_header -> Protocol.
        for bad_hdrs in [
            vec![],
            vec![("x-upstream-status".into(), "abc".into())],
            vec![("x-upstream-status".into(), "999".into())],
            vec![
                ("x-upstream-status".into(), "200".into()),
                ("X-Upstream-Status".into(), "200".into()),
            ],
        ] {
            assert_eq!(run_start(&mut eng, 1, "{}").0, STATUS_NEED_TRANSPORT);
            let (rc, out) = run_response(&mut eng, 200, &bad_hdrs, b"{}");
            assert_eq!(rc, STATUS_COMPLETE_ERR);
            assert_eq!(
                parse_json(&out).unwrap().get("code"),
                Some(&JsonValue::Str("protocol".into()))
            );
        }

        // Outer non-2xx proxy failure with plain-text body maps to outer FailureCode (not protocol).
        assert_eq!(
            run_start(&mut eng, 0, r#"{"id":"ok"}"#).0,
            STATUS_NEED_TRANSPORT
        );
        let (rc, out) = run_response(&mut eng, 502, &[], b"Bad Gateway");
        assert_eq!(rc, STATUS_COMPLETE_ERR);
        assert_eq!(
            parse_json(&out).unwrap().get("code"),
            Some(&JsonValue::Str("unavailable".into()))
        );
    }

    #[test]
    fn direct_status_variants_without_envelope_and_complete_profile_flag() {
        let plan = r#"{
            "version": 1,
            "ops": [
                {
                    "op_id": 0,
                    "method": "GET",
                    "path_template": "/records/:id",
                    "complete_profile": true,
                    "max_response_bytes": 0,
                    "status_variants": [
                        { "status": 200, "variant": "Status200", "unwrap_path": "data" },
                        { "status": 404, "variant": "Status404" }
                    ]
                }
            ]
        }"#;
        let mut eng = GatewayEngine::new();
        load_plan(&mut eng, plan);

        // ABI v1 `on_response_from_input` forwards cleanly to typed variants.
        assert_eq!(
            run_start(&mut eng, 0, r#"{"id":"r1"}"#).0,
            STATUS_NEED_TRANSPORT
        );
        let body_len = eng
            .set_input_bytes(br#"{"data":{"ok":true}}"#)
            .expect("set 200");
        assert_eq!(
            eng.on_response_from_input(200, body_len),
            STATUS_COMPLETE_OK
        );
        assert_eq!(
            std::str::from_utf8(eng.output()).unwrap(),
            r#"{"tag":"Status200","value":{"ok":true}}"#
        );

        // Declared 404 completes as STATUS_COMPLETE_OK with Status404 variant (does not require 200 unwrap_path).
        assert_eq!(
            run_start(&mut eng, 0, r#"{"id":"r2"}"#).0,
            STATUS_NEED_TRANSPORT
        );
        let len_404 = eng
            .set_input_bytes(br#"{"error":"not found"}"#)
            .expect("set 404");
        assert_eq!(eng.on_response_from_input(404, len_404), STATUS_COMPLETE_OK);
        assert_eq!(
            std::str::from_utf8(eng.output()).unwrap(),
            r#"{"tag":"Status404","value":{"error":"not found"}}"#
        );

        // Undeclared 500 with plain-text body returns Unavailable (not JSON parse Protocol error).
        assert_eq!(
            run_start(&mut eng, 0, r#"{"id":"r3"}"#).0,
            STATUS_NEED_TRANSPORT
        );
        let len_500 = eng
            .set_input_bytes(b"Internal Server Error")
            .expect("set 500");
        assert_eq!(
            eng.on_response_from_input(500, len_500),
            STATUS_COMPLETE_ERR
        );
        let err = parse_json(std::str::from_utf8(eng.output()).unwrap()).unwrap();
        assert_eq!(err.get("code"), Some(&JsonValue::Str("unavailable".into())));
    }

    #[test]
    fn staged_response_headers_via_c_abi_helper_support_status_header_and_clear() {
        let plan = r#"{
            "schema_version": 2,
            "ops": [
                {
                    "op_id": 0,
                    "method": "POST",
                    "path_template": "/api/invoke",
                    "response_envelope": {
                        "payload_path": ["envelope"],
                        "body_path": ["envelope", "data"],
                        "status_header": "x-upstream-status"
                    },
                    "status_variants": [
                        { "status": 200, "variant": "Status200" },
                        { "status": 404, "variant": "Status404" }
                    ]
                }
            ]
        }"#;

        let mut eng = GatewayEngine::new();
        load_plan(&mut eng, plan);

        // Staging headers while Idle must fail closed with ERR_BAD_STATE.
        let hdr_len = eng
            .set_input_bytes(br#"[["x-upstream-status","200"]]"#)
            .expect("set hdr");
        assert_eq!(eng.set_response_headers_from_input(hdr_len), ERR_BAD_STATE);

        // Start op, stage response headers (mixed case + outer whitespace), then invoke `on_response_from_input`.
        assert_eq!(run_start(&mut eng, 0, "{}").0, STATUS_NEED_TRANSPORT);
        let hdr_len = eng
            .set_input_bytes(
                br#"[["content-type","application/json"],["X-Upstream-Status"," 404 "]]"#,
            )
            .expect("set hdr");
        assert_eq!(eng.set_response_headers_from_input(hdr_len), STATUS_OK);
        let body_len = eng
            .set_input_bytes(br#"{"envelope":{"data":{"missing":"rec-7"}}}"#)
            .expect("set body");
        assert_eq!(
            eng.on_response_from_input(200, body_len),
            STATUS_COMPLETE_OK
        );
        assert_eq!(
            std::str::from_utf8(eng.output()).unwrap(),
            r#"{"tag":"Status404","value":{"missing":"rec-7"}}"#
        );

        // Next invocation without staging headers MUST NOT see previously staged headers (fails closed as protocol).
        assert_eq!(run_start(&mut eng, 0, "{}").0, STATUS_NEED_TRANSPORT);
        let body_len = eng
            .set_input_bytes(br#"{"envelope":{"data":{"ok":true}}}"#)
            .expect("set body");
        assert_eq!(
            eng.on_response_from_input(200, body_len),
            STATUS_COMPLETE_ERR
        );
        let err = parse_json(std::str::from_utf8(eng.output()).unwrap()).unwrap();
        assert_eq!(err.get("code"), Some(&JsonValue::Str("protocol".into())));

        // Staged headers are also cleared on a new `start_from_input` and reject malformed JSON / non-UTF-8 / over-limit arrays.
        assert_eq!(run_start(&mut eng, 0, "{}").0, STATUS_NEED_TRANSPORT);
        let bad_utf8_len = eng.set_input_bytes(&[0xFF, 0xFE]).expect("set bad utf8");
        assert_eq!(eng.set_response_headers_from_input(bad_utf8_len), ERR_UTF8);
        for bad_hdr_json in [
            b"{}".as_slice(),
            b"[123]".as_slice(),
            br#"[["only-one"]]"#.as_slice(),
            br#"[["k",42]]"#.as_slice(),
            b"not-json".as_slice(),
        ] {
            let len = eng.set_input_bytes(bad_hdr_json).expect("set bad hdr");
            assert_eq!(
                eng.set_response_headers_from_input(len),
                ERR_BAD_INPUT_LEN,
                "must reject malformed headers {bad_hdr_json:?}"
            );
        }

        // Stage valid header, then restart op without calling on_response -> staged header must be cleared.
        let valid_len = eng
            .set_input_bytes(br#"[["x-upstream-status","200"]]"#)
            .expect("set valid hdr");
        assert_eq!(eng.set_response_headers_from_input(valid_len), STATUS_OK);
        assert_eq!(run_start(&mut eng, 0, "{}").0, STATUS_NEED_TRANSPORT);
        let body_len = eng
            .set_input_bytes(br#"{"envelope":{"data":{"ok":true}}}"#)
            .expect("set body");
        assert_eq!(
            eng.on_response_from_input(200, body_len),
            STATUS_COMPLETE_ERR
        );
        let err = parse_json(std::str::from_utf8(eng.output()).unwrap()).unwrap();
        assert_eq!(err.get("code"), Some(&JsonValue::Str("protocol".into())));
    }

    #[test]
    fn staged_response_headers_respect_complete_profile_vs_bounded_v1_limits() {
        fn build_headers_json(count: usize, extra_value_padding: usize) -> String {
            let mut out = String::with_capacity(count * 32 + extra_value_padding + 64);
            out.push_str(r#"[["x-upstream-status","200"]"#);
            for i in 1..count {
                out.push_str(r#",["x-h-"#);
                push_u64(&mut out, i as u64);
                out.push_str(r#"","v"#);
                if i == 1 && extra_value_padding > 0 {
                    for _ in 0..extra_value_padding {
                        out.push('a');
                    }
                }
                out.push_str(r#""]"#);
            }
            out.push(']');
            out
        }

        // Bounded v1 plan enforces MAX_STAGED_RESPONSE_HEADERS (1024).
        let bounded_plan = r#"{
            "version": 1,
            "ops": [{
                "op_id": 0,
                "method": "GET",
                "path_template": "/bounded"
            }]
        }"#;
        let mut eng = GatewayEngine::new();
        load_plan(&mut eng, bounded_plan);
        assert_eq!(run_start(&mut eng, 0, "{}").0, STATUS_NEED_TRANSPORT);

        let ok_1024 = build_headers_json(MAX_STAGED_RESPONSE_HEADERS, 0);
        let len_1024 = eng.set_input_bytes(ok_1024.as_bytes()).expect("set 1024");
        assert_eq!(eng.set_response_headers_from_input(len_1024), STATUS_OK);

        let over_1025 = build_headers_json(MAX_STAGED_RESPONSE_HEADERS + 1, 0);
        let len_1025 = eng.set_input_bytes(over_1025.as_bytes()).expect("set 1025");
        assert_eq!(
            eng.set_response_headers_from_input(len_1025),
            ERR_LIMIT_EXCEEDED
        );

        // Complete-profile v2 plan allows >1024 headers and >1 MiB staged header payloads,
        // and enforces COMPLETE_MAX_STAGED_RESPONSE_HEADERS with ERR_LIMIT_EXCEEDED.
        let complete_plan = r#"{
            "schema_version": 2,
            "ops": [{
                "op_id": 0,
                "method": "GET",
                "path_template": "/complete",
                "max_response_bytes": 0,
                "response_envelope": {
                    "status_header": "x-upstream-status"
                },
                "status_variants": [{ "status": 200, "variant": "Ok" }]
            }]
        }"#;
        load_plan(&mut eng, complete_plan);
        assert_eq!(run_start(&mut eng, 0, "{}").0, STATUS_NEED_TRANSPORT);

        // >1024 headers AND >1 MiB header value payload succeeds under Complete profile.
        let complete_hdrs = build_headers_json(1_500, 1_100_000);
        assert!(complete_hdrs.len() > MAX_INPUT_BYTES);
        let len_complete = eng
            .set_input_bytes(complete_hdrs.as_bytes())
            .expect("set complete headers");
        assert_eq!(eng.set_response_headers_from_input(len_complete), STATUS_OK);
        let body_len = eng.set_input_bytes(br#"{"ok":true}"#).expect("set body");
        assert_eq!(
            eng.on_response_from_input(200, body_len),
            STATUS_COMPLETE_OK
        );
        assert_eq!(
            std::str::from_utf8(eng.output()).unwrap(),
            r#"{"tag":"Ok","value":{"ok":true}}"#
        );

        // Exceeding COMPLETE_MAX_STAGED_RESPONSE_HEADERS fails closed with ERR_LIMIT_EXCEEDED.
        assert_eq!(run_start(&mut eng, 0, "{}").0, STATUS_NEED_TRANSPORT);
        let over_complete = build_headers_json(COMPLETE_MAX_STAGED_RESPONSE_HEADERS + 1, 0);
        let len_over = eng
            .set_input_bytes(over_complete.as_bytes())
            .expect("set over complete headers");
        assert_eq!(
            eng.set_response_headers_from_input(len_over),
            ERR_LIMIT_EXCEEDED
        );
    }

    #[test]
    fn max_depth_32_payload_wrapped_by_request_envelope_and_status_variants_has_no_null_corruption()
    {
        // Construct a 32-deep JSON object: outermost `{` at depth 0, innermost `{` at depth 31,
        // and scalar leaf `"deep-leaf"` at depth == MAX_JSON_DEPTH (32).
        let mut deep_32 = String::from(r#""deep-leaf""#);
        for _ in 0..MAX_JSON_DEPTH {
            deep_32 = format!(r#"{{"d":{deep_32}}}"#);
        }
        assert!(parse_json(&deep_32).is_ok());
        let deep_33 = format!(r#"{{"d":{deep_32}}}"#);
        assert_eq!(parse_json(&deep_33), Err(JsonError::Limit));

        let plan = r#"{
            "schema_version": 2,
            "ops": [{
                "op_id": 0,
                "method": "POST",
                "path_template": "/api/invoke",
                "request_envelope": {
                    "fields": {
                        "method": { "inner_method": "POST" },
                        "body": { "inner_body": "arg" }
                    }
                },
                "status_variants": [
                    { "status": 200, "variant": "Status200" }
                ],
                "default_variant": "FallbackVariant"
            }]
        }"#;
        let mut eng = GatewayEngine::new();
        load_plan(&mut eng, plan);

        // 1. Request envelope wraps 32-deep arg at depth 33 -> ZERO "null" corruption.
        let (rc_req, req) = run_start(&mut eng, 0, &deep_32);
        assert_eq!(rc_req, STATUS_NEED_TRANSPORT);
        let req_body = extract_req_body(&req);
        assert_eq!(req_body, format!(r#"{{"body":{deep_32},"method":"POST"}}"#));
        assert!(!req_body.contains("null"));

        // 2. status_variants wraps 32-deep response at depth 33 -> ZERO "null" corruption.
        let (rc_200, out_200) = run_response(&mut eng, 200, &[], deep_32.as_bytes());
        assert_eq!(rc_200, STATUS_COMPLETE_OK);
        assert_eq!(
            out_200,
            format!(r#"{{"tag":"Status200","value":{deep_32}}}"#)
        );
        assert!(!out_200.contains("null"));

        // 3. default_variant wraps 32-deep response at depth 33 -> ZERO "null" corruption.
        assert_eq!(run_start(&mut eng, 0, "{}").0, STATUS_NEED_TRANSPORT);
        let (rc_def, out_def) = run_response(&mut eng, 201, &[], deep_32.as_bytes());
        assert_eq!(rc_def, STATUS_COMPLETE_OK);
        assert_eq!(
            out_def,
            format!(r#"{{"tag":"FallbackVariant","value":{deep_32}}}"#)
        );
        assert!(!out_def.contains("null"));
    }
}
