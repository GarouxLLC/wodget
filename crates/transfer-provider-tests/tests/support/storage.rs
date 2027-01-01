//! Local provider code. No signer or S3 dependency is linked to the runtime.
use aws_sdk_s3::{
    Client,
    config::{Credentials, Region, RequestChecksumCalculation},
    presigning::PresigningConfig,
};
use futures_util::StreamExt;
use ring::{
    hmac,
    rand::{SecureRandom, SystemRandom},
};
use s3s::{
    S3, S3Request, S3Response, S3Result,
    auth::SimpleAuth,
    dto::{PutObjectInput, PutObjectOutput},
    service::{S3Service, S3ServiceBuilder},
};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime},
};

pub type Headers = BTreeMap<String, String>;
pub const MIME: &str = "application/pdf";
const TTL: u64 = 90;
const BUCKET: &str = "staging";
pub fn nonce() -> String {
    let mut bytes = [0u8; 24];
    SystemRandom::new().fill(&mut bytes).unwrap();
    base64_simd::URL_SAFE_NO_PAD.encode_to_string(bytes)
}
fn epoch(t: SystemTime) -> u64 {
    t.duration_since(SystemTime::UNIX_EPOCH).unwrap().as_secs()
}
pub fn run<F: std::future::Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap()
        .block_on(future)
}

#[derive(Clone)]
struct Object {
    key: String,
    access: String,
    bytes: Arc<Mutex<Option<Vec<u8>>>>,
}
impl Object {
    fn create(&self, bytes: Vec<u8>) -> bool {
        let mut slot = self.bytes.lock().unwrap();
        if slot.is_some() || bytes.is_empty() || bytes.len() > 65536 {
            return false;
        }
        *slot = Some(bytes);
        true
    }
}

#[async_trait::async_trait]
impl S3 for Object {
    async fn put_object(
        &self,
        req: S3Request<PutObjectInput>,
    ) -> S3Result<S3Response<PutObjectOutput>> {
        let input = req.input;
        if req.credentials.is_none_or(|c| c.access_key != self.access)
            || input.bucket != BUCKET
            || input.key != self.key
            || input.content_type.as_deref() != Some(MIME)
            || input.if_none_match != Some(s3s::dto::ETagCondition::Any)
        {
            return Err(s3s::s3_error!(AccessDenied));
        }
        let mut stream = input.body.ok_or_else(|| s3s::s3_error!(InvalidRequest))?;
        let mut bytes = vec![];
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|_| s3s::s3_error!(InvalidRequest))?;
            if bytes.len() + chunk.len() > 65536 {
                return Err(s3s::s3_error!(EntityTooLarge));
            }
            bytes.extend_from_slice(&chunk);
        }
        if !self.create(bytes) {
            return Err(s3s::s3_error!(PreconditionFailed));
        }
        Ok(S3Response::new(PutObjectOutput::default()))
    }
}

enum Protocol {
    S3(Client, Box<S3Service>),
    Opaque(hmac::Key),
}
pub struct Store {
    origin: String,
    object: Object,
    protocol: Protocol,
}
impl Store {
    pub fn new(port: u16, aws: bool) -> Self {
        let origin = format!("https://127.0.0.1:{port}");
        let object = Object {
            key: format!("obj-{}", nonce()),
            access: nonce(),
            bytes: Arc::default(),
        };
        let secret = nonce();
        let protocol = if aws {
            let mut service = S3ServiceBuilder::new(object.clone());
            service.set_auth(SimpleAuth::from_single(
                object.access.clone(),
                secret.clone(),
            ));
            let config = aws_sdk_s3::Config::builder()
                .behavior_version_latest()
                .region(Region::new("us-east-1"))
                .endpoint_url(&origin)
                .force_path_style(true)
                .credentials_provider(Credentials::new(
                    object.access.clone(),
                    secret,
                    None,
                    None,
                    "loopback",
                ))
                .request_checksum_calculation(RequestChecksumCalculation::WhenRequired)
                .build();
            Protocol::S3(Client::from_conf(config), Box::new(service.build()))
        } else {
            Protocol::Opaque(hmac::Key::new(hmac::HMAC_SHA256, secret.as_bytes()))
        };
        Self {
            origin,
            object,
            protocol,
        }
    }
    pub fn origin(&self) -> &str {
        &self.origin
    }
    pub fn path(&self) -> String {
        format!("/{BUCKET}/{}", self.object.key)
    }
    fn message(&self, until: u64, media: &str, condition: &str) -> String {
        format!(
            "PUT\n{}{}\n{until}\n{media}\n{condition}",
            self.origin,
            self.path()
        )
    }
    pub fn sign(&self, start: SystemTime) -> (String, u64) {
        let until = epoch(start) + TTL;
        let url = match &self.protocol {
            Protocol::S3(client, _) => {
                let cfg = PresigningConfig::builder()
                    .start_time(start)
                    .expires_in(Duration::from_secs(TTL))
                    .build()
                    .unwrap();
                let req = run(client
                    .put_object()
                    .bucket(BUCKET)
                    .key(&self.object.key)
                    .content_type(MIME)
                    .if_none_match("*")
                    .presigned(cfg))
                .unwrap_or_else(|_| panic!("local presigning failed"));
                let mut headers = req
                    .headers()
                    .filter(|(k, _)| *k != "host")
                    .collect::<Vec<_>>();
                headers.sort_unstable();
                assert_eq!(headers, [("content-type", MIME), ("if-none-match", "*")]);
                let url = req.uri().to_owned();
                assert!(url.contains("X-Amz-SignedHeaders=content-type%3Bhost%3Bif-none-match"));
                url
            }
            Protocol::Opaque(key) => {
                let mac = hmac::sign(key, self.message(until, MIME, "*").as_bytes());
                let proof = base64_simd::URL_SAFE_NO_PAD.encode_to_string(mac.as_ref());
                format!("{}{}?until={until}&proof={proof}", self.origin, self.path())
            }
        };
        assert!(url.starts_with(&format!("{}{}?", self.origin, self.path())));
        (url, until)
    }
    // Pass the original method, target, headers and bytes to the service.
    pub fn put(&self, target: &str, headers: &Headers, body: Vec<u8>) -> u16 {
        let Some((path, query)) = target.split_once('?') else {
            return 403;
        };
        if path != self.path()
            || headers.get("host").map(String::as_str) != self.origin.strip_prefix("https://")
            || headers.contains_key("authorization")
            || headers.contains_key("cookie")
        {
            return 403;
        }
        match &self.protocol {
            Protocol::S3(_, service) => {
                let mut request = http::Request::put(target);
                for (k, v) in headers {
                    request = request.header(k, v);
                }
                let Ok(request) = request.body(s3s::Body::from(body)) else {
                    return 400;
                };
                run(service.call(request)).map_or(403, |r| r.status().as_u16())
            }
            Protocol::Opaque(key) => {
                let Some((end, proof)) = query
                    .strip_prefix("until=")
                    .and_then(|s| s.split_once("&proof="))
                else {
                    return 403;
                };
                let Ok(until) = end.parse::<u64>() else {
                    return 403;
                };
                let Ok(tag) = base64_simd::URL_SAFE_NO_PAD.decode_to_vec(proof) else {
                    return 403;
                };
                let (Some(media), Some(condition)) =
                    (headers.get("content-type"), headers.get("if-none-match"))
                else {
                    return 403;
                };
                if epoch(SystemTime::now()) >= until
                    || hmac::verify(key, self.message(until, media, condition).as_bytes(), &tag)
                        .is_err()
                {
                    return 403;
                }
                if self.object.create(body) { 200 } else { 412 }
            }
        }
    }
    // No remote read or deletion methods. Only the local verifier and
    // teardown have access to the private, create-only staging slot.
    pub fn snapshot(&self) -> Option<Vec<u8>> {
        self.object.bytes.lock().unwrap().clone()
    }
    pub fn verify(&self, expected: &[u8]) -> bool {
        self.object.bytes.lock().unwrap().as_deref() == Some(expected)
    }
    pub fn cleanup(&self) {
        self.object.bytes.lock().unwrap().take();
    }
    pub fn empty(&self) -> bool {
        self.object.bytes.lock().unwrap().is_none()
    }
}

#[test]
fn storage_authenticates_the_signed_request_and_prevents_overwrite() {
    for aws in [true, false] {
        let store = Store::new(19999, aws);
        let headers = Headers::from([
            ("host".into(), "127.0.0.1:19999".into()),
            ("content-type".into(), MIME.into()),
            ("content-length".into(), "4".into()),
            ("if-none-match".into(), "*".into()),
        ]);
        let send = |url: &str, headers: &Headers| {
            store.put(
                url.strip_prefix(store.origin()).unwrap(),
                headers,
                b"data".to_vec(),
            )
        };
        let now = SystemTime::now();
        let (old, _) = store.sign(now - Duration::from_secs(3600));
        assert_eq!(send(&old, &headers), 403);
        let (url, _) = store.sign(now);
        for (name, value) in [("content-type", "text/plain"), ("if-none-match", "other")] {
            let mut changed = headers.clone();
            changed.insert(name.into(), value.into());
            assert_eq!(send(&url, &changed), 403);
        }
        assert!(store.empty());
        assert_eq!(send(&url, &headers), 200);
        assert_eq!(send(&url, &headers), 412);
        assert!(store.verify(b"data"));
        store.cleanup();
    }
}
