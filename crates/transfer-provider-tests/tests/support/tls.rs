//! Bounded one-request HTTPS connections on ephemeral loopback ports.
use super::storage::{Headers, nonce};
use rcgen::PublicKeyData;
use rustls::{ServerConfig, ServerConnection, StreamOwned, pki_types::PrivatePkcs8KeyDer};
use std::{
    io::{self, BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};
use transfer_runtime::digest;

pub struct Request {
    pub method: String,
    pub target: String,
    pub headers: Headers,
    pub bytes: Vec<u8>,
}
pub struct Response(pub u16, pub &'static str, pub String, pub Vec<u8>);
impl Response {
    pub fn status(code: u16) -> Self {
        Self(code, "text/plain", String::new(), vec![])
    }
}
pub struct Host {
    pub port: u16,
    pub origin: String,
    pub pin: String,
    pub cookie: String,
    config: Arc<ServerConfig>,
    listener: Option<TcpListener>,
    worker: Option<thread::JoinHandle<()>>,
    stop: Arc<AtomicBool>,
    invalid: Arc<AtomicBool>,
}
impl Drop for Host {
    fn drop(&mut self) {
        let _ = self.shutdown();
    }
}
impl Host {
    pub fn bind() -> Self {
        let rcgen::CertifiedKey { cert, signing_key } =
            rcgen::generate_simple_self_signed(vec!["127.0.0.1".into()]).unwrap();
        let pin =
            base64_simd::STANDARD.encode_to_string(digest(&signing_key.subject_public_key_info()));
        let key = PrivatePkcs8KeyDer::from(signing_key.serialize_der());
        let config = Arc::new(
            ServerConfig::builder()
                .with_no_client_auth()
                .with_single_cert(vec![cert.der().clone()], key.into())
                .unwrap(),
        );
        Self::open(config, pin)
    }
    pub fn fresh(&self) -> Self {
        Self::open(self.config.clone(), self.pin.clone())
    }
    fn open(config: Arc<ServerConfig>, pin: String) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        Self {
            port,
            origin: format!("https://127.0.0.1:{port}"),
            cookie: format!("session={}", nonce()),
            pin,
            listener: Some(listener),
            worker: None,
            config,
            stop: Arc::default(),
            invalid: Arc::default(),
        }
    }

    fn shutdown(&mut self) -> thread::Result<()> {
        if let Some(worker) = self.worker.take() {
            self.stop.store(true, Ordering::Release);
            // Wake the blocking accept on this fixture's own loopback port.
            let _ = TcpStream::connect_timeout(
                &([127, 0, 0, 1], self.port).into(),
                Duration::from_secs(2),
            );
            let end = std::time::Instant::now() + Duration::from_secs(25);
            while !worker.is_finished() {
                if std::time::Instant::now() >= end {
                    return Err(Box::new("service shutdown timed out"));
                }
                thread::sleep(Duration::from_millis(10));
            }
            worker.join()?;
        }
        Ok(())
    }
    pub fn check_requests(&mut self) {
        self.shutdown().expect("local service worker failed");
        assert!(
            !self.invalid.load(Ordering::Acquire),
            "unaccounted HTTP input"
        );
    }

    pub fn serve(&mut self, handle: impl Fn(Request) -> Response + Send + Sync + 'static) {
        let invalid = self.invalid.clone();
        let listener = self.listener.take().unwrap();
        let (stop, config, handle) = (self.stop.clone(), self.config.clone(), Arc::new(handle));
        self.worker = Some(thread::spawn(move || {
            let mut connections = Vec::new();
            loop {
                let (tcp, _) = listener.accept().expect("loopback accept");
                if stop.load(Ordering::Acquire) {
                    break;
                }
                let mut i = 0;
                while i < connections.len() {
                    let job: &thread::JoinHandle<()> = &connections[i];
                    if job.is_finished() {
                        connections
                            .swap_remove(i)
                            .join()
                            .expect("local HTTP worker failed");
                    } else {
                        i += 1
                    }
                }
                if connections.len() >= 64 {
                    invalid.store(true, Ordering::Release);
                    break;
                }
                let (config, handle) = (config.clone(), handle.clone());
                let invalid = invalid.clone();
                connections.push(thread::spawn(move || {
                    let _ = exchange(tcp, config, &invalid, |request| handle(request));
                }));
            }
            for job in connections {
                job.join().expect("local HTTP worker failed");
            }
        }));
    }
}

#[test]
fn unused_and_active_listeners_retire_before_returning() {
    for connected in [false, true] {
        let mut host = Host::bind();
        host.serve(|_| panic!("HTTP not expected"));
        if connected {
            drop(TcpStream::connect(("127.0.0.1", host.port)).unwrap());
        }
        host.check_requests();
        assert!(host.worker.is_none() && host.listener.is_none());
    }
}

fn exchange(
    tcp: TcpStream,
    config: Arc<ServerConfig>,
    invalid: &AtomicBool,
    handle: impl FnOnce(Request) -> Response,
) -> io::Result<()> {
    tcp.set_nonblocking(false)?;
    tcp.set_read_timeout(Some(Duration::from_secs(8)))?;
    tcp.set_write_timeout(Some(Duration::from_secs(8)))?;
    let mut s = StreamOwned::new(ServerConnection::new(config).unwrap(), tcp);
    let mut reader = BufReader::new((&mut s).take(96 * 1024));
    // A speculative TLS connection may close without an HTTP message.
    // Once bytes arrive, even a rejected request must affect the verdict.
    if reader.fill_buf()?.is_empty() {
        return Ok(());
    }
    let request = read_request(&mut reader).inspect_err(|_| {
        invalid.store(true, Ordering::Release);
    })?;
    let head = request.method == "HEAD";
    let Response(status, mime, extra, body) = handle(request);
    if status == 0 {
        return Ok(());
    }
    write_response(&mut s, head, Response(status, mime, extra, body))?;
    s.conn.send_close_notify();
    s.flush()
}

fn write_response(mut s: impl Write, head: bool, response: Response) -> io::Result<()> {
    let Response(status, mime, extra, body) = response;
    write!(
        s,
        "HTTP/1.1 {status} Local\r\nConnection: close\r\nCache-Control: private, no-store\r\nContent-Type: {mime}\r\n"
    )?;
    if !matches!(status, 204 | 304) {
        write!(s, "Content-Length: {}\r\n", body.len())?;
    }
    write!(s, "{extra}\r\n")?;
    if head || matches!(status, 204 | 304) {
        return Ok(());
    }
    if mime.starts_with("text/html") {
        let split = body.len() / 2;
        s.write_all(&body[..split])?;
        s.flush()?;
        thread::sleep(Duration::from_millis(12));
        s.write_all(&body[split..])?;
    } else {
        for part in body.chunks(8192) {
            s.write_all(part)?;
        }
    }
    Ok(())
}
#[test]
fn representation_length_on_wire() {
    for (status, head, len) in [
        (200, true, 42),
        (200, false, 42),
        (206, false, 8),
        (304, false, 0),
    ] {
        let mut wire = Vec::new();
        write_response(
            &mut wire,
            head,
            Response(status, "application/pdf", String::new(), vec![65; len]),
        )
        .unwrap();
        let text = String::from_utf8(wire).unwrap();
        let (headers, body) = text.split_once("\r\n\r\n").unwrap();
        assert_eq!(body.len(), if head { 0 } else { len });
        if status == 304 {
            assert!(!headers.contains("Content-Length"))
        } else {
            assert!(headers.contains(&format!("Content-Length: {len}")))
        }
    }
}
fn read_request(reader: &mut impl BufRead) -> io::Result<Request> {
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let mut parts = line.split_whitespace();
    let (Some(method), Some(target), Some("HTTP/1.1"), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(io::ErrorKind::InvalidData.into());
    };
    let mut headers = Headers::new();
    loop {
        let mut h = String::new();
        reader.read_line(&mut h)?;
        if h == "\r\n" {
            break;
        }
        let Some((key, value)) = h.split_once(':') else {
            return Err(io::ErrorKind::InvalidData.into());
        };
        if headers.len() >= 100
            || headers
                .insert(key.to_ascii_lowercase(), value.trim().to_string())
                .is_some()
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
    }
    let len = headers
        .get("content-length")
        .map_or(0, |n| n.parse::<usize>().unwrap_or(usize::MAX));
    if len > 65536 || headers.contains_key("transfer-encoding") {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut bytes = vec![0; len];
    reader.read_exact(&mut bytes)?;
    Ok(Request {
        method: method.into(),
        target: target.into(),
        headers,
        bytes,
    })
}

#[test]
fn malformed_requests_cannot_disappear_from_service_evidence() {
    for request in [
        "GET / HTTP/1.0\r\n\r\n",
        "GET / HTTP/1.1\r\nX-Test: a\r\nx-test: b\r\n\r\n",
        "PUT / HTTP/1.1\r\nContent-Length: 3\r\n\r\na",
        "PUT / HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n",
        "GET / HTTP/1.1\r\nInvalid\r\n\r\n",
    ] {
        assert!(read_request(&mut request.as_bytes()).is_err());
    }
    assert!(read_request(&mut "GET / HTTP/1.1\r\n\r\n".as_bytes()).is_ok());
}
