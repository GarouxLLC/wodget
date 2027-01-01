use super::{Mode, Record};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use transfer_runtime::{Deployment, Path, Pins};
use wodget::{language::transfer, parser};

const APP: &str = include_str!("../../../../docs/t1-upload.wodget.txt");
const POLICY: &str = include_str!("../../../../docs/t1-upload.policy.json");
const PLAN: &str = include_str!("../../../../docs/t1-upload.plan.json");
const DELEGATED: &str = include_str!("../../../../docs/t1-delegated.steps.json");

fn materials(mode: Mode, app: &str, store: &str) -> (String, Value) {
    let source = parser::parse(APP).unwrap();
    let mut plan: Value = serde_json::from_str(PLAN).unwrap();
    if mode != Mode::Direct {
        plan["network"]["upload_document"]["protocol"] = serde_json::from_str(DELEGATED).unwrap();
    }
    let plan = plan
        .to_string()
        .replace("https://app.example.invalid", app)
        .replace("https://objects.example.invalid", store);
    let report =
        serde_json::to_value(transfer::requirements(&source, POLICY, &plan).unwrap()).unwrap();
    // Fixture approval. Require the exact two operations and the independent
    // local origin allowlist before packaging anything for the browser.
    let ports: Vec<_> = report["policy"]["ports"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(ports, ["choose_file", "upload_document"]);
    assert_eq!(report["actions"]["send"], json!(["upload_document"]));
    let mut allowed = vec![app];
    if mode != Mode::Direct {
        allowed.push(store);
    }
    allowed.sort();
    assert_eq!(report["connect_src"], json!(allowed));
    (plan, report)
}

fn deployment(module: [u8; 32]) -> Deployment {
    Deployment {
        actor: 0,
        path: Path::WebStatic,
        slots: vec!["main".into()],
        module,
    }
}
pub fn compile(
    path: Path,
    mode: Mode,
    app: &str,
    store: &str,
    module: [u8; 32],
) -> (Pins, Vec<u8>, Value) {
    let source = parser::parse(APP).unwrap();
    let (plan, report) = materials(mode, app, store);
    let (pins, image) = Deployment {
        path,
        ..deployment(module)
    }
    .reviewed_transport(&source, POLICY, &plan, &report.to_string())
    .unwrap();
    let (_, csp) = pins.assets(&image).unwrap();
    let origins = report["connect_src"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s.as_str().unwrap())
        .collect::<Vec<_>>()
        .join(" ");
    assert!(
        csp.split(';')
            .any(|s| s.trim() == format!("connect-src 'self' {origins}"))
    );
    (pins, image, report)
}

pub fn compare(report: &Value, observed: &[Record]) {
    let steps = report["plan"]["network"]["upload_document"]["protocol"]["steps"]
        .as_array()
        .unwrap();
    assert_eq!(steps.len(), observed.len());
    for (step, r) in steps.iter().zip(observed) {
        assert_eq!(step["origin"], r.origin);
        assert_eq!(step["method"], r.method);
        assert_eq!(step["path"], r.route);
        assert_eq!(step["id"], r.step);
        assert_eq!(step["discloses"], json!(r.fields));
        let prefix = format!("upload_document.{}.payload.", r.step);
        let fields: BTreeSet<_> = report["flows"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|sink| sink["to"].as_str().unwrap().strip_prefix(&prefix))
            .collect();
        assert_eq!(fields, r.fields.iter().map(String::as_str).collect());
    }
}

#[test]
fn missing_authority_cannot_produce_a_browser_package() {
    let source = parser::parse(APP).unwrap();
    for mode in [Mode::Direct, Mode::S3, Mode::Alternate] {
        let (plan, approval) = materials(mode, "https://127.0.0.1:3001", "https://127.0.0.1:3002");
        let install = |a: &Value| {
            deployment([1; 32]).reviewed_transport(&source, POLICY, &plan, &a.to_string())
        };
        assert!(install(&approval).is_ok());
        for permission in ["choose_file", "upload_document"] {
            let mut missing = approval.clone();
            missing["policy"]["ports"]
                .as_object_mut()
                .unwrap()
                .remove(permission)
                .unwrap();
            assert!(install(&missing).is_err());
        }
        for key in ["connect_src", "flows"] {
            for i in 0..approval[key].as_array().unwrap().len() {
                let mut missing = approval.clone();
                missing[key].as_array_mut().unwrap().remove(i);
                assert!(install(&missing).is_err());
            }
        }
        for (name, ops) in approval["actions"].as_object().unwrap() {
            for i in 0..ops.as_array().unwrap().len() {
                let mut missing = approval.clone();
                missing["actions"][name].as_array_mut().unwrap().remove(i);
                assert!(install(&missing).is_err());
            }
        }
        for (i, step) in approval["plan"]["network"]["upload_document"]["protocol"]["steps"]
            .as_array()
            .unwrap()
            .iter()
            .enumerate()
        {
            for field in ["origin", "path", "credentials", "body"] {
                let mut missing = approval.clone();
                missing["plan"]["network"]["upload_document"]["protocol"]["steps"][i]
                    .as_object_mut()
                    .unwrap()
                    .remove(field)
                    .unwrap();
                assert!(install(&missing).is_err());
            }
            for j in 0..step["discloses"].as_array().unwrap().len() {
                let mut missing = approval.clone();
                missing["plan"]["network"]["upload_document"]["protocol"]["steps"][i]["discloses"]
                    .as_array_mut()
                    .unwrap()
                    .remove(j);
                assert!(install(&missing).is_err());
            }
        }
    }
}

// Infer fields from the incoming HTTP request without consulting the
// compiler, signer or adapter. Never retain values or the storage query.
impl Record {
    pub fn observe(r: &super::tls::Request) -> Self {
        let (path, query) = r.target.split_once('?').unwrap_or((&r.target, ""));
        let (step, route) = match path {
            "/documents/upload" => ("direct", path),
            "/documents/prepare" => ("prepare", path),
            "/documents/confirm" => ("confirm", path),
            _ if path.starts_with("/staging/") => ("put", "/staging/"),
            _ => panic!("unapproved route"),
        };
        let mut fields = Vec::new();
        if step != "put" && !query.is_empty() {
            for pair in query.split('&') {
                fields.push(pair.split_once('=').unwrap().0.to_owned());
            }
        }
        if r.headers["content-type"] == "application/json" {
            let body: Value = serde_json::from_slice(&r.bytes).unwrap();
            fields.extend(body.as_object().unwrap().keys().cloned());
        } else {
            fields.push("media_type".into());
            if !r.bytes.is_empty() {
                fields.push("file_content".into())
            }
            if r.headers.contains_key("content-length") {
                fields.push("size".into())
            }
        }
        fields.sort();
        Self {
            step,
            method: r.method.clone(),
            origin: format!("https://{}", r.headers["host"]),
            route: route.into(),
            fields,
        }
    }
}
