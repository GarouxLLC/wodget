//! Ephemeral loopback endpoints. Only this test browser trusts this key.
use rcgen::PublicKeyData;
use rustls::{ServerConfig, ServerConnection, StreamOwned, pki_types::PrivatePkcs8KeyDer};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    io::{self, BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    sync::{Arc, Mutex},
    thread,
    time::{Duration, SystemTime},
};
use time::OffsetDateTime;
use transfer_runtime::digest;

struct Received {
    storage: bool,
    line: String,
    headers: BTreeMap<String, String>,
    body: Vec<u8>,
}
type Log = Arc<Mutex<Vec<Received>>>;
pub struct Fixture {
    pub pin: String,
    app: String,
    storage: String,
    delegated: bool,
    workers: Mutex<Vec<thread::JoinHandle<()>>>,
    log: Log,
    stop: Arc<std::sync::atomic::AtomicBool>,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.drain();
    }
}

impl Fixture {
    pub fn new(delegated: bool) -> Self {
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
        let app = TcpListener::bind("127.0.0.1:0").unwrap();
        let store = TcpListener::bind("127.0.0.1:0").unwrap();
        let fx = Self {
            pin,
            app: format!("https://{}", app.local_addr().unwrap()),
            storage: format!("https://{}", store.local_addr().unwrap()),
            delegated,
            workers: Mutex::default(),
            log: Log::default(),
            stop: Arc::default(),
        };
        for (storage, listener) in [(false, app), (true, store)] {
            listener.set_nonblocking(true).unwrap();
            let (stop, log, config, origin) = (
                fx.stop.clone(),
                fx.log.clone(),
                config.clone(),
                fx.storage.clone(),
            );
            fx.workers.lock().unwrap().push(thread::spawn(move || {
                let mut jobs = Vec::new();
                while !stop.load(std::sync::atomic::Ordering::Acquire) {
                    if let Ok((tcp, _)) = listener.accept() {
                        let (log, config, origin) = (log.clone(), config.clone(), origin.clone());
                        assert!(jobs.len() < 64);
                        jobs.push(thread::spawn(move || {
                            let _ = serve(tcp, storage, config, origin, log);
                        }));
                    } else {
                        thread::sleep(Duration::from_millis(5));
                    }
                }
                for job in jobs {
                    job.join().unwrap();
                }
            }));
        }
        fx
    }
    pub fn plan(&self, raw: String) -> String {
        let mut plan: Value = serde_json::from_str(&raw).unwrap();
        if self.delegated {
            plan["network"]["upload_document"]["protocol"] =
                serde_json::from_str(include_str!("../../../../docs/t1-delegated.steps.json"))
                    .unwrap();
        }
        plan.to_string()
            .replace("https://app.example.invalid", &self.app)
            .replace("https://objects.example.invalid", &self.storage)
    }
    fn drain(&self) {
        self.stop.store(true, std::sync::atomic::Ordering::Release);
        let end = std::time::Instant::now() + Duration::from_secs(20);
        let workers = std::mem::take(&mut *self.workers.lock().unwrap());
        for worker in workers {
            while !worker.is_finished() && std::time::Instant::now() < end {
                thread::sleep(Duration::from_millis(20));
            }
            if !std::thread::panicking() {
                assert!(worker.is_finished(), "HTTPS shutdown timeout");
                worker.join().unwrap();
            }
        }
    }
    pub fn check_text(&self) {
        self.drain();
        let log = self.log.lock().unwrap();
        let [r] = &log[..] else {
            panic!("expected one upload")
        };
        assert!(!r.storage && r.line == "POST /documents/upload?document_id=document-17 HTTP/1.1");
        assert_eq!(r.headers["content-type"], "text/plain");
        assert_eq!(r.body, "\u{feff}first\r\nsecond 🌊\n".as_bytes());
    }
    pub fn check(&self) {
        self.drain();
        let log = self.log.lock().unwrap();
        assert_eq!(log.len(), if self.delegated { 3 } else { 1 });
        for r in log.iter() {
            for key in ["authorization", "cookie", "referer", "content-disposition"] {
                assert!(!r.headers.contains_key(key));
            }
            assert!(!r.line.contains("test.pdf"));
        }
        let binary = if self.delegated {
            let [prepare, put, confirm] = &log[..] else {
                panic!()
            };
            assert!(!prepare.storage && put.storage && !confirm.storage);
            assert_eq!(
                prepare.line,
                "POST /documents/prepare?document_id=document-17 HTTP/1.1"
            );
            let p: Value = serde_json::from_slice(&prepare.body).unwrap();
            assert_eq!(p["request_id"], "request-1-0-1");
            assert_eq!(
                p,
                json!({"request_id":p["request_id"],"size":4,"purpose":"review","media_type":"application/pdf"})
            );
            assert!(
                put.line == "PUT /staging/obj-1?opaque=synthetic%2Fkey&n=1 HTTP/1.1",
                "unexpected staging target"
            );
            assert_eq!(put.headers["if-none-match"], "*");
            assert_eq!(confirm.line, "POST /documents/confirm HTTP/1.1");
            assert_eq!(
                serde_json::from_slice::<Value>(&confirm.body).unwrap(),
                json!({"request_id":p["request_id"],"upload_id":"upload-42"})
            );
            put
        } else {
            assert!(!log[0].storage);
            assert_eq!(
                log[0].line,
                "POST /documents/upload?document_id=document-17 HTTP/1.1"
            );
            &log[0]
        };
        assert_eq!(binary.headers["content-type"], "application/pdf");
        assert_eq!(binary.body, b"xxxx");
    }
}

fn serve(
    tcp: TcpStream,
    storage: bool,
    config: Arc<ServerConfig>,
    origin: String,
    log: Log,
) -> io::Result<()> {
    tcp.set_nonblocking(false)?;
    tcp.set_write_timeout(Some(Duration::from_secs(5)))?;
    tcp.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut s = StreamOwned::new(ServerConnection::new(config).unwrap(), tcp);
    let mut reader = BufReader::new(&mut s);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let line = line.trim().to_owned();
    let mut headers = BTreeMap::new();
    for h in reader.by_ref().lines().take(100) {
        let h = h?;
        let Some((k, v)) = h.split_once(':') else {
            break;
        };
        headers.insert(k.to_ascii_lowercase(), v.trim().to_owned());
    }
    let n = headers
        .get("content-length")
        .and_then(|n| n.parse::<usize>().ok())
        .unwrap_or(0);
    if n > 65536 {
        return Ok(());
    }
    let mut body = vec![0; n];
    reader.read_exact(&mut body)?;
    let response = if line.starts_with("OPTIONS ") {
        String::new()
    } else {
        let response = if storage {
            "ignored provider response".to_string()
        } else if line.starts_with("POST /documents/prepare?") {
            let request: Value = serde_json::from_slice(&body)?;
            let now = SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_secs();
            let t = OffsetDateTime::from_unix_timestamp(now as i64 + 90).unwrap();
            let expiry = format!(
                "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
                t.year(),
                t.month() as u8,
                t.day(),
                t.hour(),
                t.minute(),
                t.second()
            );
            json!({"version":1,"request_id":request["request_id"],"upload_id":"upload-42",
                "method":"PUT","url":format!("{origin}/staging/obj-1?opaque=synthetic%2Fkey&n=1"),
                "headers":{"content-type":"application/pdf","if-none-match":"*"},
                "expected_bytes":4,"expires_at":expiry})
            .to_string()
        } else {
            json!({"id":"accepted"}).to_string()
        };
        log.lock().unwrap().push(Received {
            storage,
            line,
            headers,
            body,
        });
        response
    };
    write!(
        s,
        "HTTP/1.1 200 OK\r\nConnection: close\r\nAccess-Control-Allow-Origin: *\r\nAccess-Control-Allow-Methods: POST, PUT, OPTIONS\r\nAccess-Control-Allow-Headers: content-type, if-none-match\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{response}",
        response.len()
    )?;
    s.conn.send_close_notify();
    s.flush()
}
