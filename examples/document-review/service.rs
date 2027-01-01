use super::{
    APP, DOCS,
    bundle::{self, Assets},
    delivery::Access,
    ledger::{Ledger, Phase},
    sample,
    storage::{MIME, Store, nonce},
    tls::{Host, Request, Response},
};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use transfer_runtime::Path;
#[cfg(test)]
#[path = "service_tests.rs"]
mod tests;
pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}
#[derive(Clone)]
struct Ticket {
    expires: u64,
    previous: Option<(String, u64)>,
}
#[cfg(test)]
pub struct ResponseGate {
    pub path: &'static str,
    pub waiting: std::sync::mpsc::Sender<()>,
    pub release: std::sync::mpsc::Receiver<()>,
}
pub struct Service {
    pub db: Ledger,
    pub access: Access,
    session: String,
    login: Option<(String, u64)>,
    generation: u64,
    active: bool,
    store_port: u16,
    aws: bool,
    stores: BTreeMap<String, Store>,
    retries: BTreeMap<String, Ticket>,
    mounts: BTreeMap<String, Ticket>,
    next_mount: u64,
    #[cfg(test)]
    pub next_history: Option<Value>,
    #[cfg(test)]
    pub pause_sweep: bool,
    #[cfg(test)]
    pub gate: Option<ResponseGate>,
    pub puts: usize,
    #[cfg(test)]
    pub put_attempts: usize,
    pub lose_confirm: bool,
}
fn denied() -> Response {
    Response::status(403)
}
fn page(mime: &'static str, b: &[u8]) -> Response {
    Response(200,mime,"X-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nContent-Security-Policy: frame-ancestors 'none'\r\n".into(),b.to_vec())
}
impl Service {
    pub fn new(dir: PathBuf, port: u16, aws: bool) -> Self {
        Self {
            db: Ledger::open(dir),
            access: Access::new(format!("document={}", nonce()), now()),
            session: format!("review={}", nonce()),
            login: None,
            generation: 0,
            active: false,
            store_port: port,
            aws,
            stores: BTreeMap::new(),
            retries: BTreeMap::new(),
            mounts: BTreeMap::new(),
            next_mount: 0,
            #[cfg(test)]
            next_history: None,
            #[cfg(test)]
            pause_sweep: false,
            #[cfg(test)]
            gate: None,
            puts: 0,
            #[cfg(test)]
            put_attempts: 0,
            lose_confirm: false,
        }
    }
    pub fn tick(&mut self, t: u64) {
        self.db.sweep(t).expect("local journal failure");
        self.db.clean();
        self.retries.retain(|_, v| v.expires > t);
        self.mounts.retain(|id, v| {
            v.expires > t
                && self
                    .db
                    .row(id)
                    .is_none_or(|r| matches!(r.phase, Phase::Pending | Phase::Stored))
        });
        self.stores.retain(|id, store| {
            if self.db.row(id).is_some_and(|r| r.phase == Phase::Pending) {
                return true;
            }
            store.cleanup();
            assert!(store.empty());
            false
        });
    }
    fn allocate(&mut self, replacement: Option<&str>, t: u64) -> Option<u64> {
        self.tick(t);
        if self.mounts.len() >= 128 {
            return None;
        }
        // Correlation only. Authentication and session generation are checked
        // separately. Never recycle expired IDs or a persisted request.
        let (id, req) = loop {
            self.next_mount = self
                .next_mount
                .checked_add(1)
                .filter(|n| *n <= 1_000_000_000)?;
            let req = format!("request-{}-0-1", self.next_mount);
            if self.db.row(&req).is_none() {
                break (self.next_mount, req);
            }
        };
        let ticket = match replacement {
            Some(key) => self.retries.remove(key)?,
            None => Ticket {
                expires: t + 300,
                previous: None,
            },
        };
        self.mounts.insert(req, ticket);
        Some(id)
    }
    fn api(&mut self, path: &str, v: &Value, t: u64) -> Option<Value> {
        if !self.access.authorized("marsh", t) {
            return None;
        }
        if path == "/documents/prepare?document_id=marsh" {
            let request = v["request_id"].as_str()?;
            let size = usize::try_from(v["size"].as_u64()?).ok()?;
            if *v != json!({"request_id":request,"purpose":"review","size":size,"media_type":MIME})
            {
                return None;
            }
            let mount = self.mounts.get(request)?;
            if t >= mount.expires {
                return None;
            }
            let prior = mount.previous.clone();
            let r = self.db.prepare(request, size, t, prior)?;
            self.mounts.get_mut(request)?.expires = r.deadline;
            let store = self
                .stores
                .entry(request.into())
                .or_insert_with(|| Store::new(self.store_port, self.aws));
            let (url, until) =
                store.sign(UNIX_EPOCH + std::time::Duration::from_secs(r.deadline - 90));
            let expires = OffsetDateTime::from_unix_timestamp(until as i64)
                .ok()?
                .format(&Rfc3339)
                .ok()?;
            return Some(
                json!({"version":1,"request_id":request,"upload_id":r.upload,"method":"PUT","headers":{"content-type":MIME,"if-none-match":"*"},"expected_bytes":size,"expires_at":expires,"url":url}),
            );
        }
        if path == "/documents/confirm" {
            if v.as_object()?.len() != 2 {
                return None;
            }
            let request = v["request_id"].as_str()?;
            if !self.mounts.contains_key(request) && self.db.row(request)?.phase != Phase::Attached
            {
                return None;
            }
            let r = self
                .db
                .confirm(v["request_id"].as_str()?, v["upload_id"].as_str()?, t)?;
            return Some(json!({"id":r.document}));
        }
        if path == "/api/dispatch" && v.as_str().is_some_and(|s| s.len() <= 2048) {
            return Some(json!(format!("Received {}", v.as_str()?)));
        }
        #[cfg(test)]
        if path == "/api/attachment_status"
            && let Some(page) = self.next_history.take()
        {
            return Some(page);
        }
        if path == "/api/actions" && v.as_object()?.len() == 2 && v["id"] == "marsh" {
            let rev = v["revision"].as_str()?;
            let permits = |action| self.access.permits(rev, action, &self.db);
            return Some(json!({
                "revision": rev,
                "view_ok": permits("view"),
                "download": permits("download"),
                "preview": permits("preview.pdf")
            }));
        }
        if v["parent"] != "marsh" || v.as_object()?.len() != 4 {
            return None;
        }
        match path {
            "/api/attachment_status" => return self.db.page(v, t),
            "/api/save_review" | "/api/approve_review" => {
                if !self.access.available(v["revision"].as_str()?, &self.db) {
                    return None;
                }
                return self.db.review(v, path == "/api/approve_review");
            }
            _ => {}
        }
        let id = v["request"].as_str()?;
        let row = self.db.row(id)?;
        if row.upload != v["upload"]
            || (v["revision"] != row.revision && row.phase != Phase::Attached)
        {
            return None;
        }
        match path {
            "/api/recover_attachment" => {
                self.db.confirm(id, v["upload"].as_str()?, t)?;
            }
            "/api/cancel_attachment" => self.db.close(id, Phase::Cancelled)?,
            "/api/retry_attachment" if row.public()["retry"] == "fenced_retry" => {
                self.retries.retain(|_, v| v.expires > t);
                if self.retries.len() >= 64 {
                    return None;
                }
                let ticket = nonce();
                self.retries.insert(
                    ticket.clone(),
                    Ticket {
                        expires: t + 180,
                        previous: Some((id.into(), row.revision)),
                    },
                );
                return Some(json!({"entries":[row.public()],"cursor":"","ticket":ticket}));
            }
            _ => return None,
        }
        Some(json!({"entries":[self.db.row(id)?.public()],"cursor":"","ticket":""}))
    }
    fn app(&mut self, r: Request, assets: &Assets) -> Response {
        let t = now();
        if r.headers.get("host").map(String::as_str) != APP.strip_prefix("https://") {
            return denied();
        }
        if r.method == "GET"
            && r.target.starts_with("/start/")
            && self
                .login
                .as_ref()
                .is_some_and(|(k, until)| t < *until && r.target == format!("/start/{k}"))
            && r.headers
                .get("sec-fetch-dest")
                .is_some_and(|s| s == "document")
        {
            self.login = None;
            self.active = true;
            let html = include_str!("login.html")
                .replace("REVIEW_GENERATION", &self.generation.to_string());
            let mut reply = page("text/html", html.as_bytes());
            reply.2.push_str(&format!(
                "Set-Cookie: {}; Secure; HttpOnly; SameSite=Strict; Path=/\r\n",
                self.session
            ));
            return reply;
        }
        if !self.active
            || !self.access.authorized("marsh", t)
            || r.headers.get("cookie") != Some(&self.session)
        {
            return Response::status(401);
        }
        if r.method == "GET" {
            match r.target.as_str() {
                "/session-state" => {
                    return Response::status(
                        if r.headers.get("x-review-generation")
                            == Some(&self.generation.to_string())
                        {
                            204
                        } else {
                            401
                        },
                    );
                }
                "/session-client.js" => {
                    return page("text/javascript", include_bytes!("session-client.js"));
                }
                "/session.js" => return page("text/javascript", include_bytes!("session.js")),
                "/start.js" => return page("text/javascript", include_bytes!("start.js")),
                "/sample.pdf" => return page(MIME, &sample()),
                "/" => {
                    return Response(
                        303,
                        "text/plain",
                        format!("Location: /?review={}\r\n", self.generation),
                        vec![],
                    );
                }
                _ => {}
            }
            let mut replacement = None;
            let route = if let Some(rest) = r.target.strip_prefix("/retry/") {
                let Some((key, kind)) = rest.split_once('/') else {
                    return denied();
                };
                if !self
                    .retries
                    .get(key)
                    .is_some_and(|ticket| ticket.expires > t)
                {
                    return page("text/html; charset=utf-8", include_bytes!("retry.html"));
                }
                replacement = Some(key);
                match kind {
                    "attach" => "/attach",
                    "pins" => "/pins",
                    _ => return denied(),
                }
            } else if r.target == format!("/?review={}", self.generation) {
                "/"
            } else {
                &r.target
            };
            let Some((mime, body)) = assets.get(route) else {
                return Response::status(404);
            };
            if route == "/pins" {
                if r.headers.get("x-review-generation") != Some(&self.generation.to_string()) {
                    return Response::status(401);
                }
                let Some(id) = self.allocate(replacement, t) else {
                    return denied();
                };
                return page(mime, &bundle::pins(body, id, self.generation));
            }
            if route == "/attach" {
                let html = std::str::from_utf8(body)
                    .unwrap()
                    .replace("REVIEW_GENERATION", &self.generation.to_string());
                return page(mime, html.as_bytes());
            }
            return page(mime, body);
        }
        if r.target.starts_with("/api/")
            && r.headers.get("x-review-generation") != Some(&self.generation.to_string())
        {
            return Response::status(401);
        }
        if r.method != "POST"
            || r.headers.get("origin").map(String::as_str) != Some(APP)
            || r.headers
                .get("content-type")
                .is_none_or(|s| s != "application/json")
            || r.bytes.len() > 32768
        {
            return denied();
        }
        let Ok(value) = serde_json::from_slice::<Value>(&r.bytes) else {
            return denied();
        };
        let Some(reply) = self.api(&r.target, &value, t) else {
            return denied();
        };
        if r.target == "/documents/confirm" && std::mem::take(&mut self.lose_confirm) {
            return Response::status(0);
        }
        page("application/json", &serde_json::to_vec(&reply).unwrap())
    }
    fn docs(&mut self, r: Request) -> Response {
        if r.headers.get("host").map(String::as_str) != DOCS.strip_prefix("https://") {
            return denied();
        }
        if r.headers
            .get("sec-fetch-dest")
            .is_some_and(|s| s == "document")
        {
            if r.target == "/sign-in" && r.method == "GET" {
                let mut sign = page("text/html", include_bytes!("signin.html"));
                sign.2 = sign.2.replace("no-referrer", "same-origin");
                return sign;
            }
            if r.target == "/login"
                && r.method == "POST"
                && r.headers.get("origin").map(String::as_str) == Some(DOCS)
                && self.access.allowed
            {
                let code = nonce();
                self.active = false;
                self.session = format!("review={}", nonce());
                self.access.cookie = format!("document={}", nonce());
                self.generation += 1;
                self.mounts.clear();
                self.retries.clear();
                self.db.invalidate_cursors();
                self.login = Some((code.clone(), now() + 60));
                self.access.until = now() + 1800;
                return Response(
                    303,
                    "text/plain",
                    format!(
                        "Location: {APP}/start/{code}\r\nReferrer-Policy: no-referrer\r\nSet-Cookie: {}; Secure; HttpOnly; SameSite=Strict; Path=/v1\r\n",
                        self.access.cookie
                    ),
                    vec![],
                );
            }
        }
        self.access.serve(&r, &self.db, now())
    }
    fn storage(&mut self, r: Request) -> Response {
        #[cfg(test)]
        if r.method == "PUT" {
            self.put_attempts += 1;
        }
        if r.headers.get("origin").map(String::as_str) != Some(APP)
            || ["authorization", "cookie", "referer"]
                .iter()
                .any(|h| r.headers.contains_key(*h))
        {
            return denied();
        }
        let Some((path, _)) = r.target.split_once('?') else {
            return denied();
        };
        let Some((id, store)) = self.stores.iter().find(|(_, s)| s.path() == path) else {
            return denied();
        };
        if r.headers.get("host").map(String::as_str) != store.origin().strip_prefix("https://") {
            return denied();
        }
        let cors = format!(
            "Access-Control-Allow-Origin: {APP}\r\nAccess-Control-Allow-Methods: PUT\r\nAccess-Control-Allow-Headers: content-type, if-none-match\r\n"
        );
        if r.method == "OPTIONS"
            && r.headers
                .get("access-control-request-method")
                .is_some_and(|s| s == "PUT")
        {
            return Response(204, "text/plain", cors, vec![]);
        }
        if r.method != "PUT" {
            return denied();
        }
        if !self.mounts.contains_key(id) || !self.access.authorized("marsh", now()) {
            return denied();
        }
        let code = store.put(&r.target, &r.headers, r.bytes);
        if code == 200 {
            self.puts += 1;
            let bytes = store.snapshot().unwrap();
            if !store.verify(&bytes) || self.db.stage(id, &bytes, now()).is_none() {
                return denied();
            }
        }
        Response(code, "text/plain", cors, vec![])
    }
}
pub struct Site {
    pub service: Arc<Mutex<Service>>,
    pub app: Host,
    pub docs: Host,
    pub objects: Host,
}
impl Site {
    pub fn start(dir: PathBuf, path: Path, hydrated: bool, aws: bool) -> Self {
        Self::with_review(dir, path, hydrated, aws, bundle::review(path, hydrated))
    }
    pub fn with_review(
        dir: PathBuf,
        path: Path,
        hydrated: bool,
        aws: bool,
        mut assets: Assets,
    ) -> Self {
        let mut app = Host::bind();
        let mut docs = app.fresh();
        let mut objects = Host::bind();

        assets.extend(bundle::attach(path, &objects.origin, hydrated));
        let mut state = Service::new(dir, objects.port, aws);
        state.session = app.cookie.clone();
        state.access.cookie = docs.cookie.clone();
        let service = Arc::new(Mutex::new(state));
        let s = service.clone();
        app.serve(move |r| {
            #[cfg(test)]
            let gate = s.lock().unwrap().gate.take_if(|gate| r.target == gate.path);
            #[cfg(test)]
            let slow = r.target == "/api/approve_review";
            let result = s.lock().unwrap().app(r, &assets);
            #[cfg(test)]
            if let Some(gate) = gate {
                let _ = gate.waiting.send(());
                let _ = gate
                    .release
                    .recv_timeout(std::time::Duration::from_secs(25));
            }
            #[cfg(test)]
            if slow {
                std::thread::sleep(std::time::Duration::from_millis(650));
            }
            result
        });
        let s = service.clone();
        docs.serve(move |r| s.lock().unwrap().docs(r));
        let s = service.clone();
        objects.serve(move |r| s.lock().unwrap().storage(r));
        let s = Arc::downgrade(&service);
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(std::time::Duration::from_secs(1));
                let Some(state) = s.upgrade() else { break };
                let mut service = state.lock().unwrap();
                #[cfg(test)]
                if service.pause_sweep {
                    continue;
                }
                service.tick(now());
            }
        });
        Self {
            service,
            app,
            docs,
            objects,
        }
    }
    pub fn launch(&self, profile: &std::path::Path, headless: bool) -> std::process::Child {
        let browser = std::env::var_os("BROWSER_BIN")
            .map(PathBuf::from)
            .or_else(|| {
                [
                    r"C:\Program Files\Google\Chrome\Application\chrome.exe",
                    "/usr/bin/google-chrome",
                    "/usr/bin/chromium",
                ]
                .into_iter()
                .map(PathBuf::from)
                .find(|p| p.is_file())
            })
            .expect("set BROWSER_BIN");
        let mut command = std::process::Command::new(browser);
        if headless {
            command.args([
                "--headless=new",
                "--remote-debugging-port=0",
                "--disable-gpu",
            ]);
        }
        command.args(["--no-first-run","--no-default-browser-check","--no-proxy-server","--disable-background-networking","--disable-component-update","--disable-sync","--disable-extensions","--window-size=1440,1000"])
 .arg(format!("--user-data-dir={}",profile.display()))
 .arg(format!("--ignore-certificate-errors-spki-list={},{}",self.app.pin,self.objects.pin))
 .arg(format!("--host-resolver-rules=MAP review.wodget.test 127.0.0.1:{}, MAP documents.wodget.test 127.0.0.1:{}, MAP * ~NOTFOUND, EXCLUDE 127.0.0.1",self.app.port,self.docs.port))
 .arg(format!("{DOCS}/sign-in")).stderr(std::process::Stdio::null()).spawn().unwrap()
    }
    pub fn finish(&mut self) {
        self.app.check_requests();
        self.docs.check_requests();
        self.objects.check_requests();
        self.service.lock().unwrap().tick(now());
    }
}
