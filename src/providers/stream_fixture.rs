//! Explicit local-only streaming fixture. Browser/IO timing is outside deterministic language checks.
use std::{io::Write, net::TcpStream, time::Duration};
pub fn respond(stream: &mut TcpStream, body: &[u8]) -> std::io::Result<()> {
    let prompt: String = match serde_json::from_slice(body) {
        Ok(p) => p,
        Err(_) => {
            stream.write_all(
                b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            )?;
            return Ok(());
        }
    };
    let chunks = if prompt == "__invalid__" {
        vec![
            serde_json::json!({"text":"Partial "}),
            serde_json::json!({"text":42}),
        ]
    } else {
        [
            "Local ",
            "response ",
            "to “",
            &prompt,
            "” — ",
            "stream complete.",
        ]
        .into_iter()
        .map(|text| serde_json::json!({"text":text}))
        .collect()
    };
    let mut lines: Vec<Vec<u8>> = chunks
        .into_iter()
        .map(|c| {
            let mut line = serde_json::to_vec(&c).unwrap();
            line.push(b'\n');
            line
        })
        .collect();
    if prompt == "__truncated__" {
        lines.last_mut().unwrap().pop();
    }
    let size: usize = lines.iter().map(Vec::len).sum();
    write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Type: application/x-ndjson\r\nContent-Length: {size}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n"
    )?;
    stream.flush()?;
    for line in lines {
        std::thread::sleep(Duration::from_millis(if prompt.contains("__slow__") {
            120
        } else {
            35
        }));
        // Small writes exercise incremental framing, including split UTF-8 characters.
        for bytes in line.chunks(3) {
            stream.write_all(bytes)?;
            stream.flush()?;
        }
    }
    Ok(())
}
