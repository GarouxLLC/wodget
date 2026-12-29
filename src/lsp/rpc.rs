//! LSP JSON-RPC 2.0 `Content-Length` stdio framing and panic-safe message helpers.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fmt,
    io::{self, BufRead, Write},
};

/// Strict maximum incoming LSP RPC frame payload size (`8 MiB`, spec Section 5).
pub const MAX_FRAME_BYTES: usize = 8 * 1024 * 1024;

/// Maximum length of a single HTTP-style LSP header line before rejection.
const MAX_HEADER_LINE_BYTES: usize = 8 * 1024;

/// Maximum number of header lines permitted in a single LSP frame.
const MAX_HEADER_LINES: usize = 32;

// Standard JSON-RPC 2.0 & LSP error codes.
pub const PARSE_ERROR: i64 = -32700;
pub const INVALID_REQUEST: i64 = -32600;
pub const METHOD_NOT_FOUND: i64 = -32601;
pub const INVALID_PARAMS: i64 = -32602;
pub const INTERNAL_ERROR: i64 = -32603;
pub const SERVER_NOT_INITIALIZED: i64 = -32002;
pub const REQUEST_FAILED: i64 = -32803;

/// Error returned while reading or validating an LSP `Content-Length` frame.
#[derive(Debug)]
pub enum FrameError {
    /// Clean EOF on frame boundary (client closed stdin).
    Eof,
    /// Unexpected EOF inside headers or frame body.
    UnexpectedEof,
    /// Header line exceeded [`MAX_HEADER_LINE_BYTES`].
    HeaderTooLong,
    /// Header block exceeded [`MAX_HEADER_LINES`].
    TooManyHeaders,
    /// Header line was not valid UTF-8 or malformed `Name: Value`.
    MalformedHeader(String),
    /// Frame omitted required `Content-Length` header.
    MissingContentLength,
    /// `Content-Length` was non-numeric or conflicting across duplicate headers.
    InvalidContentLength(String),
    /// Declared `Content-Length` exceeded [`MAX_FRAME_BYTES`] (checked BEFORE allocation).
    FrameTooLarge { declared: usize, max: usize },
    /// Underlying IO error.
    Io(io::Error),
}

impl fmt::Display for FrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Eof => write!(f, "end of input"),
            Self::UnexpectedEof => write!(f, "unexpected end of input while reading LSP frame"),
            Self::HeaderTooLong => {
                write!(f, "LSP header line exceeds {MAX_HEADER_LINE_BYTES} bytes")
            }
            Self::TooManyHeaders => {
                write!(f, "LSP frame exceeds maximum of {MAX_HEADER_LINES} headers")
            }
            Self::MalformedHeader(msg) => write!(f, "malformed LSP header: {msg}"),
            Self::MissingContentLength => write!(f, "missing Content-Length header in LSP frame"),
            Self::InvalidContentLength(val) => {
                write!(f, "invalid Content-Length header value `{val}`")
            }
            Self::FrameTooLarge { declared, max } => write!(
                f,
                "LSP frame Content-Length ({declared} bytes) exceeds maximum limit ({max} bytes / 8 MiB)"
            ),
            Self::Io(err) => write!(f, "I/O error reading LSP frame: {err}"),
        }
    }
}

impl std::error::Error for FrameError {}

impl From<io::Error> for FrameError {
    fn from(err: io::Error) -> Self {
        Self::Io(err)
    }
}

/// Incoming JSON-RPC 2.0 request or notification.
#[derive(Clone, Debug, Deserialize)]
pub struct IncomingMessage {
    pub jsonrpc: Option<String>,
    pub id: Option<Value>,
    pub method: Option<String>,
    #[serde(default)]
    pub params: Option<Value>,
}

/// JSON-RPC 2.0 error payload.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RpcError {
    pub code: i64,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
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

    pub fn invalid_params(message: impl Into<String>) -> Self {
        Self::new(INVALID_PARAMS, message)
    }

    pub fn invalid_request(message: impl Into<String>) -> Self {
        Self::new(INVALID_REQUEST, message)
    }

    pub fn method_not_found(method: &str) -> Self {
        Self::new(METHOD_NOT_FOUND, format!("unknown LSP method `{method}`"))
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(INTERNAL_ERROR, message)
    }

    pub fn request_failed(message: impl Into<String>) -> Self {
        Self::new(REQUEST_FAILED, message)
    }

    pub fn server_not_initialized() -> Self {
        Self::new(
            SERVER_NOT_INITIALIZED,
            "server has not been initialized yet",
        )
    }
}

/// Constructs a JSON-RPC 2.0 success response object.
pub fn ok_response(id: Value, result: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result,
    })
}

/// Constructs a JSON-RPC 2.0 error response object.
pub fn err_response(id: Value, error: RpcError) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": error,
    })
}

/// Constructs a JSON-RPC 2.0 notification object.
pub fn notification(method: &str, params: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "method": method,
        "params": params,
    })
}

/// Reads a single `Content-Length`-framed LSP message body from `reader`.
///
/// Validates `Content-Length <= MAX_FRAME_BYTES` (`8 MiB`) strictly BEFORE
/// allocating the body buffer so adversarial frames cannot cause OOM.
pub fn read_frame<R: BufRead>(reader: &mut R) -> Result<Vec<u8>, FrameError> {
    let mut content_length: Option<usize> = None;
    let mut header_count = 0usize;

    loop {
        let Some(line_bytes) = read_bounded_line(reader, MAX_HEADER_LINE_BYTES)? else {
            return if header_count == 0 {
                Err(FrameError::Eof)
            } else {
                Err(FrameError::UnexpectedEof)
            };
        };

        let line = std::str::from_utf8(&line_bytes)
            .map_err(|_| FrameError::MalformedHeader("header is not valid UTF-8".into()))?;
        let trimmed = line.trim_end_matches(['\r', '\n']);

        if trimmed.is_empty() {
            if header_count == 0 {
                // Reject bare blank lines before headers? Wait: some transports don't send them,
                // treat missing Content-Length as an explicit header error.
                return Err(FrameError::MissingContentLength);
            }
            break;
        }

        header_count += 1;
        if header_count > MAX_HEADER_LINES {
            return Err(FrameError::TooManyHeaders);
        }

        let Some((name, raw_value)) = trimmed.split_once(':') else {
            return Err(FrameError::MalformedHeader(format!(
                "missing `:` separator in `{trimmed}`"
            )));
        };
        let header_name = name.trim();
        let header_value = raw_value.trim();

        if header_name.eq_ignore_ascii_case("content-length") {
            let parsed = header_value
                .parse::<usize>()
                .map_err(|_| FrameError::InvalidContentLength(header_value.to_owned()))?;
            if let Some(prev) = content_length
                && prev != parsed
            {
                return Err(FrameError::InvalidContentLength(format!(
                    "conflicting Content-Length headers ({prev} vs {parsed})"
                )));
            }
            content_length = Some(parsed);
        }
        // Additional standard headers such as `Content-Type` are accepted and ignored.
    }

    let length = content_length.ok_or(FrameError::MissingContentLength)?;

    // Enforce the 8 MiB frame cap strictly BEFORE allocating the body buffer.
    if length > MAX_FRAME_BYTES {
        return Err(FrameError::FrameTooLarge {
            declared: length,
            max: MAX_FRAME_BYTES,
        });
    }

    let mut body = vec![0u8; length];
    if let Err(err) = reader.read_exact(&mut body) {
        return if err.kind() == io::ErrorKind::UnexpectedEof {
            Err(FrameError::UnexpectedEof)
        } else {
            Err(FrameError::Io(err))
        };
    }
    Ok(body)
}

/// Writes a JSON-RPC payload with standard `Content-Length: <n>\r\n\r\n` framing and flushes.
pub fn write_frame<W: Write>(writer: &mut W, payload: &[u8]) -> io::Result<()> {
    write!(writer, "Content-Length: {}\r\n\r\n", payload.len())?;
    writer.write_all(payload)?;
    writer.flush()
}

/// Serializes `value` as compact JSON and writes it as a framed LSP message.
pub fn write_message<W: Write>(writer: &mut W, value: &Value) -> io::Result<()> {
    let bytes =
        serde_json::to_vec(value).map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
    write_frame(writer, &bytes)
}

/// Reads up to `max_bytes` until `\n` (inclusive), preventing unbounded header allocation.
///
/// Returns `Ok(None)` on clean EOF before any bytes are read.
fn read_bounded_line<R: BufRead>(
    reader: &mut R,
    max_bytes: usize,
) -> Result<Option<Vec<u8>>, FrameError> {
    let mut line = Vec::new();
    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            return if line.is_empty() {
                Ok(None)
            } else {
                Err(FrameError::UnexpectedEof)
            };
        }
        if let Some(nl_pos) = available.iter().position(|&b| b == b'\n') {
            let take = nl_pos + 1;
            if line.len().saturating_add(take) > max_bytes {
                return Err(FrameError::HeaderTooLong);
            }
            line.extend_from_slice(&available[..take]);
            reader.consume(take);
            return Ok(Some(line));
        }
        let chunk_len = available.len();
        if line.len().saturating_add(chunk_len) > max_bytes {
            return Err(FrameError::HeaderTooLong);
        }
        line.extend_from_slice(available);
        reader.consume(chunk_len);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn reads_valid_frame_with_extra_headers() {
        let body = br#"{"jsonrpc":"2.0","id":1,"method":"shutdown"}"#;
        let wire = format!(
            "Content-Type: application/vscode-jsonrpc; charset=utf-8\r\nContent-Length: {}\r\n\r\n{}",
            body.len(),
            std::str::from_utf8(body).unwrap()
        );
        let mut cursor = Cursor::new(wire.as_bytes());
        let frame = read_frame(&mut cursor).unwrap();
        assert_eq!(frame, body);
        assert!(matches!(read_frame(&mut cursor), Err(FrameError::Eof)));
    }

    #[test]
    fn rejects_oversized_content_length_before_allocation() {
        let huge = MAX_FRAME_BYTES + 1;
        let wire = format!("Content-Length: {huge}\r\n\r\n");
        let mut cursor = Cursor::new(wire.as_bytes());
        let err = read_frame(&mut cursor).unwrap_err();
        assert!(matches!(
            err,
            FrameError::FrameTooLarge { declared, max } if declared == huge && max == MAX_FRAME_BYTES
        ));
    }

    #[test]
    fn rejects_unbounded_header_line() {
        let wire = vec![b'A'; MAX_HEADER_LINE_BYTES + 64];
        let mut cursor = Cursor::new(wire);
        let err = read_frame(&mut cursor).unwrap_err();
        assert!(matches!(err, FrameError::HeaderTooLong));
    }
}
