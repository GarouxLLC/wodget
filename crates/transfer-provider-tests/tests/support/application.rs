//! One synthetic principal and one editable document per isolated test.
use super::{
    Fault, Mode, Record,
    storage::{self, MIME, Store},
    tls::{Host, Request, Response},
};
use serde_json::{Value, json};
use std::{
    sync::{Arc, Mutex},
    time::SystemTime,
};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

const PARENT: &str = "document-17";
pub const PUBLIC: &str = "attachment-17";
struct Reservation {
    request: String,
    upload: String,
    parent: &'static str,
    size: usize,
    target_digest: [u8; 32],
}
#[derive(Default)]
struct State {
    pending: Option<Reservation>,
    attachment: Option<(&'static str, Vec<u8>)>,
    records: Vec<Record>,
    preflight: usize,
    refused: usize,
}
pub struct Application {
    pub fault: Fault,
    app: String,
    session: String,
    pdf: Vec<u8>,
    store: Option<Arc<Store>>,
    state: Mutex<State>,
    cancelled: (Mutex<bool>, std::sync::Condvar),
}
// The two control messages use the compact, sorted JSON wire format
// emitted by this profile. Compare bytes as well as fields so a duplicate
// (including an escaped duplicate) cannot disappear during parsing.
fn control(bytes: &[u8]) -> Option<Value> {
    let value: Value = serde_json::from_slice(bytes).ok()?;
    (value.is_object() && serde_json::to_vec(&value).ok()? == bytes).then_some(value)
}

fn approved_headers(r: &Request) -> bool {
    r.headers.iter().all(|(name, v)| {
        if v.len() > 1024 {
            return false;
        }
        match name.as_str() {
            "content-type" | "content-length" => r.method != "OPTIONS",
            "cookie" => r.method == "POST",
            "if-none-match" => r.method == "PUT",
            "access-control-request-headers" | "access-control-request-method" => {
                r.method == "OPTIONS"
            }
            "accept" => v == "*/*",
            "accept-language" => matches!(v.as_str(), "en-US,en;q=0.9" | "en-US" | "en"),
            "cache-control" | "pragma" => v == "no-cache",
            // Bound browser-owned headers. Origin and Host are also
            // checked against the listener at the relevant endpoint.
            "origin" | "host" | "user-agent" | "connection" | "accept-encoding" | "sec-ch-ua"
            | "sec-ch-ua-mobile" | "sec-ch-ua-platform" | "sec-fetch-mode" | "sec-fetch-site"
            | "sec-fetch-dest" => true,
            "priority" => matches!(v.as_str(), "u=1, i" | "u=1" | "u=0, i"),
            _ => false,
        }
    })
}
impl Application {
    pub fn new(app: &Host, store_host: &Host, mode: Mode, pdf: Vec<u8>) -> Self {
        Self {
            fault: Fault::None,
            app: app.origin.clone(),
            session: app.cookie.clone(),
            pdf,
            store: (mode != Mode::Direct)
                .then(|| Arc::new(Store::new(store_host.port, mode == Mode::S3))),
            state: Mutex::default(),
            cancelled: Default::default(),
        }
    }
    fn authenticated(&self, cookie: &str, parent: &str) -> bool {
        parent == PARENT && cookie == self.session
    }
    pub fn api(&self, r: Request) -> Response {
        let mut state = self.state.lock().unwrap();
        match self.handle(&mut state, &r) {
            Some(_)
                if matches!(
                    (self.fault, state.records.last().unwrap().step),
                    (Fault::DirectLost, "direct")
                        | (Fault::PrepareLost, "prepare")
                        | (Fault::ConfirmLost, "confirm")
                ) =>
            {
                Response::status(0)
            }
            Some(data) => Response(
                200,
                "application/json",
                String::new(),
                serde_json::to_vec(&data).unwrap(),
            ),
            None => {
                state.refused += 1;
                Response::status(403)
            }
        }
    }
    fn handle(&self, state: &mut State, r: &Request) -> Option<Value> {
        let session = r.headers.get("cookie")?;
        if !approved_headers(r)
            || r.method != "POST"
            || r.headers.get("origin")? != &self.app
            || r.headers.get("host")? != self.app.strip_prefix("https://")?
            || r.headers.contains_key("referer")
            || r.headers.contains_key("content-disposition")
            || r.headers.values().any(|v| v.contains("test.pdf"))
            || r.headers.contains_key("authorization")
            || r.headers.get("content-length")?.parse::<usize>().ok()? != r.bytes.len()
        {
            return None;
        }
        let media = r.headers.get("content-type")?;
        let (route, query) = r.target.split_once('?').unwrap_or((&r.target, ""));
        let data = match route {
            "/documents/upload" | "/documents/prepare" => {
                let parent = query.strip_prefix("document_id=")?;
                if !self.authenticated(session, parent)
                    || state.pending.is_some()
                    || state.attachment.is_some()
                {
                    return None;
                }
                if route == "/documents/upload" {
                    if self.store.is_some() || media != MIME || r.bytes != self.pdf {
                        return None;
                    }
                    state.attachment = Some((PARENT, r.bytes.clone()));
                    json!({"id":PUBLIC})
                } else {
                    if media != "application/json" {
                        return None;
                    }
                    let store = self.store.as_ref()?;
                    let meta: Value = control(&r.bytes)?;
                    let id = meta.get("request_id")?.as_str()?;
                    // First invocation of port zero in the fixture namespace.
                    if id != "request-1-0-1"
                        || meta
                            != json!({"request_id":id,"purpose":"review","media_type":MIME,"size":self.pdf.len()})
                    {
                        return None;
                    }
                    let upload = format!("private-{}", storage::nonce());
                    state.pending = Some(Reservation {
                        request: id.to_owned(),
                        upload: upload.clone(),
                        parent: PARENT,
                        size: self.pdf.len(),
                        target_digest: [0; 32],
                    });
                    let (url, until) = store.sign(SystemTime::now());
                    state.pending.as_mut()?.target_digest =
                        transfer_runtime::digest(url.as_bytes());
                    let expiry = OffsetDateTime::from_unix_timestamp(until as i64)
                        .ok()?
                        .format(&Rfc3339)
                        .ok()?;
                    json!({"version":1,"request_id":id,"upload_id":upload,"method":"PUT",
                        "headers":{"content-type":MIME,"if-none-match":"*"},"expected_bytes":self.pdf.len(),
                        "expires_at":expiry,"url":url})
                }
            }
            "/documents/confirm" => {
                if !query.is_empty() || media != "application/json" {
                    return None;
                }
                let body: Value = control(&r.bytes)?;
                let reservation = state.pending.as_ref()?;
                if body != json!({"request_id":reservation.request,"upload_id":reservation.upload})
                {
                    return None;
                }
                let id = self.confirm(state, session)?;
                json!({"id":id})
            }
            _ => return None,
        };
        state.records.push(Record::observe(r));
        Some(data)
    }

    fn confirm(&self, state: &mut State, session: &str) -> Option<&'static str> {
        let reservation = state.pending.as_ref()?;
        if !self.authenticated(session, reservation.parent) {
            return None;
        }
        if state.attachment.is_none() {
            let store = self.store.as_ref()?;
            // The object is create-only. Verify every byte against the
            // independently generated PDF before committing a private copy.
            let bytes = store.snapshot()?;
            if reservation.size != bytes.len() || bytes != self.pdf {
                return None;
            }
            state.attachment = Some((reservation.parent, bytes));
        }
        Some(PUBLIC)
    }

    pub fn storage(&self, r: Request) -> Response {
        let mut state = self.state.lock().unwrap();
        let Some(store) = &self.store else {
            state.refused += 1;
            return Response::status(403);
        };
        let allowed = approved_headers(&r)
            && state.pending.as_ref().is_some_and(|p| {
                p.target_digest
                    == transfer_runtime::digest(
                        format!("{}{}", store.origin(), r.target).as_bytes(),
                    )
            })
            && r.headers.get("origin") == Some(&self.app)
            && r.headers
                .get("host")
                .is_some_and(|h| Some(h.as_str()) == store.origin().strip_prefix("https://"))
            && r.target
                .split_once('?')
                .is_some_and(|(p, _)| p == store.path())
            && !["authorization", "cookie", "referer", "content-disposition"]
                .iter()
                .any(|key| r.headers.contains_key(*key))
            && !r
                .headers
                .values()
                .any(|v| v.contains(PARENT) || v.contains("test.pdf"))
            && !r.target.contains(PARENT)
            && !r.target.contains("test.pdf");
        let cors = format!(
            "Access-Control-Allow-Origin: {}\r\nAccess-Control-Allow-Methods: PUT\r\nAccess-Control-Allow-Headers: content-type, if-none-match\r\n",
            self.app
        );
        if allowed
            && r.method == "OPTIONS"
            && r.bytes.is_empty()
            && r.headers
                .get("access-control-request-method")
                .is_some_and(|m| m == "PUT")
            && r.headers
                .get("access-control-request-headers")
                .is_some_and(|h| h.replace(' ', "") == "content-type,if-none-match")
        {
            state.preflight += 1;
            if self.fault == Fault::Cors {
                return Response::status(403);
            }
            return Response(204, "text/plain", cors, vec![]);
        }
        if !allowed
            || r.method != "PUT"
            || r.headers.get("content-type").is_none_or(|v| v != MIME)
            || r.headers.get("if-none-match").is_none_or(|v| v != "*")
            || r.headers
                .get("content-length")
                .and_then(|v| v.parse::<usize>().ok())
                != Some(self.pdf.len())
            || r.bytes != self.pdf
        {
            state.refused += 1;
            return Response::status(403);
        }
        state.records.push(Record::observe(&r));
        match self.fault {
            Fault::Redirect => {
                return Response(
                    307,
                    "text/plain",
                    format!("{cors}Location: {}/forbidden\r\n", self.app),
                    vec![],
                );
            }
            Fault::Conflict => return Response(409, "text/plain", cors, vec![]),
            Fault::Exists => return Response(412, "text/plain", cors, vec![]),
            _ => (),
        }
        let status = store.put(&r.target, &r.headers, r.bytes);
        drop(state);
        if self.fault == Fault::PutLost {
            return Response::status(0);
        }
        if self.fault == Fault::Cancel {
            let (lock, ready) = &self.cancelled;
            let (seen, _) = ready
                .wait_timeout_while(
                    lock.lock().unwrap(),
                    std::time::Duration::from_secs(20),
                    |done| !*done,
                )
                .unwrap();
            assert!(*seen, "browser did not acknowledge abort");
        }
        Response(
            status,
            "text/plain",
            cors,
            b"private-provider-reply".to_vec(),
        )
    }

    fn status(&self, state: &State, cookie: &str, parent: &str) -> Option<&'static str> {
        if !self.authenticated(cookie, parent) || state.attachment.as_ref()?.0 != parent {
            return None;
        }
        Some(PUBLIC)
    }
    fn json_request(&self, route: &str, cookie: &str, body: Value) -> Request {
        let bytes = serde_json::to_vec(&body).unwrap();
        Request {
            method: "POST".into(),
            target: route.into(),
            headers: storage::Headers::from([
                ("origin".into(), self.app.clone()),
                (
                    "host".into(),
                    self.app.strip_prefix("https://").unwrap().into(),
                ),
                ("cookie".into(), cookie.into()),
                ("content-type".into(), "application/json".into()),
                ("content-length".into(), bytes.len().to_string()),
            ]),
            bytes,
        }
    }
    pub fn release_cancelled(&self) {
        let (lock, ready) = &self.cancelled;
        let mut seen = lock.lock().unwrap();
        assert!(!*seen);
        *seen = true;
        ready.notify_one();
    }
    pub fn stored(&self) -> bool {
        self.store.as_ref().is_some_and(|s| s.verify(&self.pdf))
    }
    pub fn finish_fault(&self) {
        let state = self.state.lock().unwrap();
        assert_eq!(state.refused, 0);
        let (expected, write, attached): (&[&str], bool, bool) = match self.fault {
            Fault::DirectLost => (&["direct"], false, true),
            Fault::Cors | Fault::PrepareLost => (&["prepare"], false, false),
            Fault::Conflict | Fault::Exists | Fault::Redirect => {
                (&["prepare", "put"], false, false)
            }
            Fault::Cancel | Fault::PutLost => (&["prepare", "put"], true, false),
            Fault::ConfirmLost | Fault::Reject | Fault::Partial => {
                (&["prepare", "put", "confirm"], true, true)
            }
            Fault::None => unreachable!(),
        };
        assert_eq!(
            state.records.iter().map(|r| r.step).collect::<Vec<_>>(),
            expected
        );
        assert_eq!(
            state.preflight,
            usize::from(!matches!(
                self.fault,
                Fault::PrepareLost | Fault::DirectLost
            ))
        );
        assert_eq!(self.stored(), write);
        assert_eq!(state.attachment.is_some(), attached);
        if let Some(store) = &self.store {
            store.cleanup();
        }
    }
    pub fn finish(&self, report: &Value) {
        let mut state = self.state.lock().unwrap();
        assert_eq!(state.refused, 0);
        super::review::compare(report, &state.records);
        if let Some(store) = &self.store {
            assert_eq!(state.preflight, 1);
            assert!(store.verify(&self.pdf));
            store.cleanup();
            assert!(store.empty());
            // The network trace is complete. Replay through the API handler
            // after staging cleanup, using only the original correlation IDs.
            let pending = state.pending.as_ref().unwrap();
            let ids = json!({"request_id": pending.request, "upload_id": pending.upload});
            let confirm =
                |session: &str, body| self.json_request("/documents/confirm", session, body);
            let mut wrong = ids.clone();
            wrong["upload_id"] = json!("unrelated");
            assert!(
                self.handle(&mut state, &confirm(&self.session, wrong))
                    .is_none()
            );
            assert!(
                self.handle(&mut state, &confirm("wrong session", ids.clone()))
                    .is_none()
            );
            assert_eq!(
                self.handle(&mut state, &confirm(&self.session, ids)),
                Some(json!({"id": PUBLIC}))
            );
        }
        assert_eq!(self.status(&state, &self.session, PARENT), Some(PUBLIC));
        assert_eq!(self.status(&state, "other session", PARENT), None);
        assert_eq!(self.status(&state, &self.session, "other record"), None);
        let (parent, verified) = state.attachment.as_ref().expect("one confirmed attachment");
        assert!(self.authenticated(&self.session, parent));
        assert!(verified == &self.pdf);
        state.pending = None;
    }
}

#[test]
fn require_authorized_parent_and_verified_bytes_before_publication() {
    let app = Host::bind();
    let object = Host::bind();
    let pdf = super::pdf();
    let api = Application::new(&app, &object, Mode::Alternate, pdf.clone());
    let request = |route, cookie, body| api.json_request(route, cookie, body);
    let route = "/documents/prepare?document_id=document-17";
    let meta =
        json!({"request_id":"request-1-0-1","purpose":"review","media_type":MIME,"size":pdf.len()});
    let mut state = State::default();
    for substitute in ["request-1-0-2", "test.pdf", "request-2-0-1"] {
        let mut wrong = meta.clone();
        wrong["request_id"] = json!(substitute);
        assert!(
            api.handle(&mut state, &request(route, &app.cookie, wrong))
                .is_none()
        );
        assert!(state.pending.is_none());
    }
    for (path, cookie) in [
        (route, "unknown"),
        (
            "/documents/prepare?document_id=unrelated",
            app.cookie.as_str(),
        ),
    ] {
        assert!(
            api.handle(&mut state, &request(path, cookie, meta.clone()))
                .is_none()
        );
        assert!(state.pending.is_none());
    }
    for (name, value) in [
        ("x-upload-id", "extra"),
        ("accept", "extra"),
        ("accept-language", "extra"),
    ] {
        let mut changed = request(route, &app.cookie, meta.clone());
        changed.headers.insert(name.into(), value.into());
        assert!(api.handle(&mut state, &changed).is_none());
    }
    assert!(control(br#"{"purpose":"extra","purpose":"review"}"#).is_none());
    assert!(control(br#"{"request_id":"wrong","request\u005fid":"right"}"#).is_none());
    let descriptor = api
        .handle(&mut state, &request(route, &app.cookie, meta))
        .unwrap();
    let confirmation = |id: &str| {
        request(
            "/documents/confirm",
            &app.cookie,
            json!({"request_id":id,"upload_id":descriptor["upload_id"]}),
        )
    };
    assert!(api.handle(&mut state, &confirmation("wrong")).is_none());
    assert!(
        api.handle(&mut state, &confirmation("request-1-0-1"))
            .is_none()
    );
    assert!(api.status(&state, &app.cookie, PARENT).is_none());
    let store = api.store.as_ref().unwrap();
    let target = descriptor["url"]
        .as_str()
        .unwrap()
        .strip_prefix(store.origin())
        .unwrap();
    let headers = storage::Headers::from([
        ("host".into(), format!("127.0.0.1:{}", object.port)),
        ("content-type".into(), MIME.into()),
        ("if-none-match".into(), "*".into()),
    ]);
    *api.state.lock().unwrap() = std::mem::take(&mut state);
    let preflight = |url: String| Request {
        method: "OPTIONS".into(),
        target: url,
        headers: storage::Headers::from([
            ("host".into(), format!("127.0.0.1:{}", object.port)),
            ("origin".into(), app.origin.clone()),
            ("access-control-request-method".into(), "PUT".into()),
            (
                "access-control-request-headers".into(),
                "content-type,if-none-match".into(),
            ),
        ]),
        bytes: vec![],
    };
    assert_eq!(api.storage(preflight(format!("{target}&extra=1"))).0, 403);
    assert_eq!(api.storage(preflight(target.into())).0, 204);
    state = std::mem::take(&mut *api.state.lock().unwrap());
    assert_eq!((state.preflight, state.refused), (1, 1));
    let mut changed = pdf;
    changed[0] = 0;
    assert_eq!(store.put(target, &headers, changed), 200);
    assert!(
        api.handle(&mut state, &confirmation("request-1-0-1"))
            .is_none()
    );
    assert!(state.attachment.is_none());
    store.cleanup();
}
