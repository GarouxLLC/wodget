//! Panic-free linear-memory ABI v1 state machine for local-only layout
//! capability modules.

use crate::json::{JsonError, JsonVal, JsonWriter, parse};

pub const ABI_VERSION: u32 = 1;
pub const MAX_INPUT_BYTES: usize = 1_048_576;
pub const MAX_OUTPUT_BYTES: usize = 2_097_152;

pub const STATUS_OK: i32 = 0;
pub const STATUS_COMPLETE_OK: i32 = 2;
pub const STATUS_COMPLETE_ERR: i32 = 3;

pub const ERR_BAD_INPUT_LEN: i32 = -2;
pub const ERR_REENTRANT: i32 = -7;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CapError {
    pub code: &'static str,
    pub message: String,
}

impl CapError {
    #[inline(never)]
    pub fn invalid(message: impl Into<String>) -> Self {
        Self {
            code: "invalid_input",
            message: message.into(),
        }
    }

    #[inline(never)]
    pub fn budget(message: impl Into<String>) -> Self {
        Self {
            code: "budget",
            message: message.into(),
        }
    }

    #[inline(never)]
    pub fn unavailable(message: impl Into<String>) -> Self {
        Self {
            code: "unavailable",
            message: message.into(),
        }
    }

    #[inline(never)]
    pub fn to_json(&self) -> String {
        const MAX_ERR_JSON_BYTES: usize = 4096;
        const SAFE_CODE_BYTES: usize = 64;
        const SAFE_MSG_BYTES: usize = 512;

        let mut code = self.code;
        let mut msg = self.message.as_str();
        for _ in 0..2 {
            let mut w = JsonWriter::with_max_bytes(MAX_ERR_JSON_BYTES);
            w.begin_obj();
            w.field_str("code", code);
            w.field_str("message", msg);
            w.end_obj();
            if !w.is_overflow() {
                return w.into_string();
            }
            code = truncate_utf8(self.code, SAFE_CODE_BYTES);
            msg = truncate_utf8(&self.message, SAFE_MSG_BYTES);
        }
        String::from(r#"{"code":"error","message":"error message truncated"}"#)
    }
}

fn truncate_utf8(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    s.get(..end).unwrap_or("")
}

pub type LayoutHandler = fn(u32, &JsonVal, &mut JsonWriter) -> Result<(), CapError>;

pub struct AbiState {
    input: Vec<u8>,
    output: Vec<u8>,
}

impl Default for AbiState {
    fn default() -> Self {
        Self::new()
    }
}

impl AbiState {
    pub const fn new() -> Self {
        Self {
            input: Vec::new(),
            output: Vec::new(),
        }
    }

    /// Reserves at least `len` bytes (`<= MAX_INPUT_BYTES`) in the input buffer
    /// using fallible allocation and returns its linear-memory pointer, or
    /// `None` if `len` exceeds limits or allocation fails.
    pub fn reserve_input(&mut self, len: usize) -> Option<*mut u8> {
        if len > MAX_INPUT_BYTES {
            return None;
        }
        if self.input.len() < len {
            let extra = len - self.input.len();
            if self.input.try_reserve_exact(extra).is_err() {
                return None;
            }
            self.input.resize(len, 0);
        }
        Some(self.input.as_mut_ptr())
    }

    pub fn output(&self) -> &[u8] {
        &self.output
    }

    pub fn set_input_bytes(&mut self, bytes: &[u8]) -> Option<usize> {
        if bytes.len() > MAX_INPUT_BYTES {
            return None;
        }
        self.input.clear();
        if self.input.try_reserve_exact(bytes.len()).is_err() {
            return None;
        }
        self.input.extend_from_slice(bytes);
        Some(bytes.len())
    }

    pub fn start(&mut self, op_id: u32, arg_len: usize, handler: LayoutHandler) -> i32 {
        self.output.clear();
        if arg_len > MAX_INPUT_BYTES {
            return ERR_BAD_INPUT_LEN;
        }
        let Some(arg_bytes) = self.input.get(..arg_len) else {
            return ERR_BAD_INPUT_LEN;
        };

        let input_val = if arg_bytes.is_empty() {
            JsonVal::Null
        } else {
            let Ok(text) = std::str::from_utf8(arg_bytes) else {
                return self.write_error(&CapError::invalid("input is not valid UTF-8"));
            };
            match parse(text) {
                Ok(val) => val,
                Err(JsonError::Limit) => {
                    return self.write_error(&CapError::budget("input JSON exceeds parse limits"));
                }
                Err(JsonError::Syntax) => {
                    return self.write_error(&CapError::invalid("malformed input JSON"));
                }
            }
        };

        let mut writer = JsonWriter::with_max_bytes(MAX_OUTPUT_BYTES);
        match handler(op_id, &input_val, &mut writer) {
            Ok(()) => {
                if writer.is_overflow() || writer.as_bytes().len() > MAX_OUTPUT_BYTES {
                    self.write_error(&CapError::budget("output JSON exceeds MAX_OUTPUT_BYTES"))
                } else {
                    self.output = writer.into_bytes();
                    STATUS_COMPLETE_OK
                }
            }
            Err(err) => self.write_error(&err),
        }
    }

    fn write_error(&mut self, err: &CapError) -> i32 {
        self.output = err.to_json().into_bytes();
        STATUS_COMPLETE_ERR
    }

    pub fn dispose(&mut self) -> i32 {
        self.input.clear();
        self.input.shrink_to_fit();
        self.output.clear();
        self.output.shrink_to_fit();
        STATUS_OK
    }
}

/// Runs a layout handler through the full ABI v1 state machine for native unit tests.
pub fn invoke_json(input_json: &str, handler: LayoutHandler) -> (i32, String) {
    invoke_json_op(0, input_json, handler)
}

/// Runs a layout handler with an explicit `op_id` through the full ABI v1 state machine.
pub fn invoke_json_op(op_id: u32, input_json: &str, handler: LayoutHandler) -> (i32, String) {
    let mut state = AbiState::new();
    let Some(len) = state.set_input_bytes(input_json.as_bytes()) else {
        return (ERR_BAD_INPUT_LEN, String::new());
    };
    let rc = state.start(op_id, len, handler);
    let out = String::from_utf8(state.output().to_vec()).unwrap_or_default();
    let _ = state.dispose();
    (rc, out)
}
