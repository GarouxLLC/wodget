//! Bounded, loopback-only synthetic service; no authentication or durable data.
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    io::{self, Read, Write},
    net::{TcpListener, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::Duration,
};

pub struct Service {
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
    requests: Arc<Mutex<Vec<(String, String)>>>,
}
impl Service {
    pub fn start(listener: TcpListener) -> io::Result<Self> {
        if !listener.local_addr()?.ip().is_loopback() {
            return Err(io::Error::other("example requires loopback"));
        }
        listener.set_nonblocking(true)?;
        let stop = Arc::new(AtomicBool::new(false));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let notes = Arc::new(Mutex::new(vec![
            json!({"id":"note-1","body":"Hello from an independent provider 🌿"}),
        ]));
        let quitting = stop.clone();
        let log = requests.clone();
        let worker = thread::spawn(move || {
            let (tx, rx) = mpsc::sync_channel::<TcpStream>(8);
            let rx = Arc::new(Mutex::new(rx));
            let workers: Vec<_> = (0..4)
                .map(|_| {
                    let rx = rx.clone();
                    let notes = notes.clone();
                    let log = log.clone();
                    thread::spawn(move || {
                        loop {
                            let stream = rx.lock().unwrap().recv();
                            let Ok(stream) = stream else { break };
                            // A malformed request only closes its own connection.
                            let _ = handle(stream, &notes, &log);
                        }
                    })
                })
                .collect();
            while !quitting.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let _ = tx.try_send(stream);
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(10))
                    }
                    Err(_) => break,
                }
            }
            drop(tx);
            for worker in workers {
                let _ = worker.join();
            }
        });
        Ok(Self {
            stop,
            worker: Some(worker),
            requests,
        })
    }
    pub fn requests(&self) -> Vec<(String, String)> {
        self.requests.lock().unwrap().clone()
    }
}
impl Drop for Service {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn bad() -> io::Error {
    io::Error::other("malformed synthetic request")
}
fn decode(raw: &str) -> io::Result<String> {
    let mut bytes = Vec::new();
    let raw = raw.as_bytes();
    let mut i = 0;
    while i < raw.len() {
        if raw[i] == b'%' {
            let pair = raw.get(i + 1..i + 3).ok_or_else(bad)?;
            let hex = std::str::from_utf8(pair).map_err(|_| bad())?;
            bytes.push(u8::from_str_radix(hex, 16).map_err(|_| bad())?);
            i += 3;
        } else {
            bytes.push(raw[i]);
            i += 1;
        }
    }
    String::from_utf8(bytes).map_err(|_| bad())
}
fn response(stream: &mut TcpStream, status: u16, body: &[u8]) -> io::Result<()> {
    write!(
        stream,
        "HTTP/1.1 {status} Synthetic\r\nContent-Type: application/json\r\nAccess-Control-Allow-Origin: *\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    )?;
    stream.write_all(body)
}
fn handle(
    mut stream: TcpStream,
    notes: &Mutex<Vec<Value>>,
    log: &Mutex<Vec<(String, String)>>,
) -> io::Result<()> {
    // Windows accepted sockets inherit the listener's nonblocking mode.
    // Workers use bounded blocking reads; a not-yet-arrived header/body is not
    // a malformed request and must not close the client's connection.
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(3)))?;
    stream.set_write_timeout(Some(Duration::from_secs(3)))?;
    let mut bytes = Vec::new();
    let mut buffer = [0; 1024];
    let end = loop {
        if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
            break end + 4;
        }
        if bytes.len() >= 8192 {
            return Err(bad());
        }
        let count = stream.read(&mut buffer)?;
        if count == 0 {
            return Err(bad());
        }
        bytes.extend_from_slice(&buffer[..count]);
    };
    if end > 8192 {
        return Err(bad());
    }
    // Byte offsets apply before UTF-8 decoding, so invalid headers cannot panic.
    let header = std::str::from_utf8(&bytes[..end]).map_err(|_| bad())?;
    let mut lines = header.split("\r\n");
    let first: Vec<_> = lines.next().ok_or_else(bad)?.split(' ').collect();
    if first.len() != 3 || first[2] != "HTTP/1.1" {
        return Err(bad());
    }
    let method = first[0].to_owned();
    let target = first[1].to_owned();
    let mut content_length = None;
    for line in lines.filter(|s| !s.is_empty()) {
        let (name, value) = line.split_once(':').ok_or_else(bad)?;
        if name.eq_ignore_ascii_case("transfer-encoding") {
            return Err(bad());
        }
        if name.eq_ignore_ascii_case("content-length") {
            if content_length.is_some() {
                return Err(bad());
            }
            let count = value.trim().parse::<usize>().map_err(|_| bad())?;
            if count > 4096 {
                return Err(bad());
            }
            content_length = Some(count);
        }
    }
    let count = content_length.unwrap_or(0);
    while bytes.len() < end + count {
        let read = stream.read(&mut buffer)?;
        if read == 0 {
            return Err(bad());
        }
        bytes.extend_from_slice(&buffer[..read]);
    }
    {
        let mut log = log.lock().unwrap();
        if log.len() < 10000 {
            log.push((method.clone(), target.clone()));
        }
    }
    if method == "OPTIONS" {
        stream.write_all(b"HTTP/1.1 204 No Content\r\nAccess-Control-Allow-Origin: *\r\nAccess-Control-Allow-Methods: GET, POST\r\nAccess-Control-Allow-Headers: content-type\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")?;
    } else if method == "GET" && target == "/events" {
        stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/x-ndjson\r\nAccess-Control-Allow-Origin: *\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n")?;
        for item in ["Connected", "Live update 🌿", "Stream complete"] {
            let item = serde_json::to_string(item).unwrap() + "\n";
            write!(stream, "{:x}\r\n{}\r\n", item.len(), item)?;
            stream.flush()?;
            thread::sleep(Duration::from_millis(100));
        }
        stream.write_all(b"0\r\n\r\n")?;
    } else if method == "GET" && target.starts_with("/notes?prefix=") {
        let prefix = decode(target.strip_prefix("/notes?prefix=").unwrap())?;
        let selected: Vec<_> = notes
            .lock()
            .unwrap()
            .iter()
            .filter(|note| note["body"].as_str().unwrap().contains(&prefix))
            .cloned()
            .collect();
        response(&mut stream, 200, &serde_json::to_vec(&selected).unwrap())?;
    } else if method == "POST" && target == "/notes" {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct NewNote {
            body: String,
        }
        let input = serde_json::from_slice::<NewNote>(&bytes[end..end + count]);
        let mut notes = notes.lock().unwrap();
        match input {
            Ok(input)
                if !input.body.trim().is_empty()
                    && input.body.len() <= 256
                    && input.body != "!deny"
                    && notes.len() < 128 =>
            {
                let note = json!({"id":format!("note-{}",notes.len()+1),"body":input.body});
                notes.push(note.clone());
                response(&mut stream, 200, &serde_json::to_vec(&note).unwrap())?;
            }
            _ => response(&mut stream, 400, b"invalid note")?,
        }
    } else {
        response(&mut stream, 404, b"not found")?;
    }
    Ok(())
}
