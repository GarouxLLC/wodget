use super::{APP, storage::nonce};
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs, path::PathBuf};
use transfer_runtime::{Deployment, LOADER, Path, digest};
use wodget::{check, language::transfer, parser, wasm, web};
pub type Assets = BTreeMap<String, (&'static str, Vec<u8>)>;
const ROOT: &str = env!("CARGO_MANIFEST_DIR");
pub fn review(path: Path, hydrated: bool) -> Assets {
    compile_review(
        path,
        hydrated,
        include_str!("app.wodget"),
        include_str!("policy.json"),
        None,
        None,
    )
}
pub fn handoff(path: Path, hydrated: bool) -> Assets {
    compile_review(
        path,
        hydrated,
        include_str!("handoff.wodget"),
        include_str!("handoff.policy.json"),
        Some(include_str!("handoff.flow.json")),
        None,
    )
}
#[cfg(test)]
pub fn held_handoff(path: Path) -> Assets {
    let mut assets = compile_review(
        path,
        true,
        include_str!("handoff.wodget"),
        include_str!("handoff.policy.json"),
        Some(include_str!("handoff.flow.json")),
        Some("/hold-hydration.mjs"),
    );
    assets.insert(
        "/hold-hydration.mjs".into(),
        (
            "text/javascript",
            include_bytes!("hold-hydration.mjs").to_vec(),
        ),
    );
    assets
}
#[cfg(test)]
pub fn viewer_rows(path: Path, surfaces: bool) -> Assets {
    let mut policy: Value = serde_json::from_str(include_str!("handoff.policy.json")).unwrap();
    policy["data"] = json!({});
    policy["capabilities"] = json!({});
    policy["actors"] = json!({"studio":{"reads":[],"uses":["preview_document"]}});
    for field in ["operations", "providers"] {
        policy[field]
            .as_object_mut()
            .unwrap()
            .retain(|k, _| k == "preview_document");
    }
    let mut source = include_str!("viewer-rows.wodget").to_owned();
    if surfaces {
        source = source
            .replace(
                "layout workspace;",
                r#"layout workspace {
            <main><actor-slot name="pdf"/><actor-slot name="feedback"/></main>
        }"#,
            )
            .replace("    view {", "    view in pdf {")
            .replace(
                "<div class=\"feedback\">",
                "} view in feedback { <div class=\"feedback\">",
            );
    }
    compile_review(path, false, &source, &policy.to_string(), None, None)
}
fn compile_review(
    path: Path,
    hydrated: bool,
    source: &str,
    policy: &str,
    contract: Option<&str>,
    bootstrap: Option<&str>,
) -> Assets {
    let policy: check::Policy = serde_json::from_str(policy).unwrap();
    let source = parser::parse(source).unwrap();
    let flow = wodget::flow_contract::Contract::from_boundary(contract).unwrap();
    let c = check::check_profile_with_contract(
        &source,
        &policy,
        web::profile::Profile::Uix1,
        check::ContractOptions::new(&flow),
    )
    .unwrap_or_else(|e| panic!("{}", e.diagnostic));
    let mut assets = Assets::new();
    let texts = if path.web() {
        web::emit_with_chrome(
            &c,
            &web::Chrome {
                before_app: include_str!("nav.html").into(),
                ..Default::default()
            },
        )
        .files
    } else {
        let staged = path == Path::Staged;
        let options = wasm::WasmEmitOptions {
            enable_ssr: hydrated,
            per_actor_isolation: path != Path::Shared,
            staged_isolation: staged,
            ..Default::default()
        };
        let mut b = wasm::emit_bundle(&c, Some(&policy), &options).unwrap();
        let runtime = std::env::temp_dir().join(nonce());
        fs::create_dir(&runtime).unwrap();
        for (name, crate_name) in [
            ("actor_wasm_runtime", "actor-wasm-runtime"),
            ("fetch_broker_wasm", "fetch-broker-wasm"),
        ] {
            let flavor = if staged && name == "fetch_broker_wasm" {
                "candidate/"
            } else {
                ""
            };
            let src = PathBuf::from(ROOT).join(format!(
                "../{crate_name}/target/{flavor}wasm32-unknown-unknown/release/{name}.wasm"
            ));
            fs::copy(src, runtime.join(format!("{name}.wasm")))
                .expect("build actor and broker runtimes first");
        }
        if staged && hydrated {
            b.attach_staged_ssr(&runtime, true).unwrap()
        } else if staged {
            b.attach_staged_csr(&runtime, true).unwrap()
        } else {
            b.attach_runtime_dir(&runtime).unwrap()
        }
        if hydrated {
            use wodget_ssr::{
                DeferringSsrTransport, InProcessActorEngine, InProcessBrokerEngine, SsrBundle,
                SsrRequest, stream_page,
            };
            let bundle = SsrBundle::from_wasm_bundle(&b).unwrap();
            let mut bytes = vec![];
            let mut request = SsrRequest::new("/", "");
            if let Some(module) = bootstrap {
                request = request.with_bootstrap_module(module);
            }
            stream_page(
                &bundle,
                &request,
                &mut InProcessActorEngine::new(),
                &mut InProcessBrokerEngine::new(),
                std::sync::Arc::new(DeferringSsrTransport),
                &mut bytes,
            )
            .unwrap();
            let html = String::from_utf8(bytes).unwrap();
            assert!(!html.contains("<iframe") && !html.contains("/preview.pdf"));
            b.index_html = Some(html);
        }
        for file in ["actor_wasm_runtime.wasm", "fetch_broker_wasm.wasm"] {
            fs::remove_file(runtime.join(file)).unwrap();
        }
        fs::remove_dir(runtime).unwrap();
        if let Some(wir) = b.app_wir {
            b.binary_files.insert("app.wir".into(), wir);
        }
        for (file, data) in b.binary_files {
            assets.insert(
                format!("/{file}"),
                (
                    if file.ends_with(".wasm") {
                        "application/wasm"
                    } else {
                        "application/octet-stream"
                    },
                    data,
                ),
            );
        }
        assert!(
            b.dom_shell_mjs.contains("revision_pdf_v1"),
            "missing preview adapter {:?}",
            b.manifest.dom_shell_features
        );
        let mut texts = b.extra_text_files;
        texts.insert(
            "index.html".into(),
            b.index_html
                .unwrap()
                .replace("<body>", &format!("<body>{}", include_str!("nav.html"))),
        );
        texts.insert("app.css".into(), b.app_css);
        texts.insert("manifest.json".into(), b.manifest_json);
        texts.insert("dom-shell.mjs".into(), b.dom_shell_mjs);
        texts
    };
    for (path, body) in texts {
        let mime = match path.as_str() {
            "index.html" => "text/html; charset=utf-8",
            "app.css" => "text/css",
            p if p.ends_with(".js") || p.ends_with(".mjs") => "text/javascript",
            "manifest.json" => "application/json",
            _ => continue,
        };
        assets.insert(
            if path == "index.html" {
                "/".to_owned()
            } else {
                format!("/{path}")
            },
            (mime, body.into_bytes()),
        );
    }
    assets
}
pub fn attach(path: Path, store: &str, hydrated: bool) -> Assets {
    let helper =
        fs::read(PathBuf::from(ROOT).join(
            "../transfer-runtime/target/wasm32-unknown-unknown/release/transfer_runtime.wasm",
        ))
        .expect("build the transfer runtime for wasm32 first");
    let module = digest(&helper);
    let source = parser::parse(include_str!("attach.wodget")).unwrap();
    let policy = include_str!("attach.policy.json");
    let plan = include_str!("attach.plan.json")
        .replace("https://app.example.invalid", APP)
        .replace("https://objects.example.invalid", store);
    let report =
        serde_json::to_value(transfer::requirements(&source, policy, &plan).unwrap()).unwrap();
    let ports: Vec<_> = report["policy"]["ports"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(ports, ["choose_pdf", "release_pdf", "upload_document"]);
    let mut allowed = [APP, store];
    allowed.sort();
    assert_eq!(report["connect_src"], json!(allowed));
    let (p, image) = Deployment {
        actor: 0,
        path,
        slots: vec!["main".into()],
        module,
    }
    .reviewed_transport(&source, policy, &plan, &report.to_string())
    .unwrap();
    let (shell, csp) = p.assets(&image).unwrap();
    let html = include_str!("attach.html")
        .replace("CSP_POLICY", &csp)
        .replace(
            "SES_SCRIPT",
            if path == Path::WebSes {
                include_str!("../../crates/transfer-runtime/tests/common/ses.html")
            } else {
                ""
            },
        )
        .replace(
            "SSR_CONTENT",
            &if hydrated {
                p.ssr(&image).unwrap()
            } else {
                String::new()
            },
        );
    let pins = json!({"path":p.path,"module":module,"image":p.image,"shell":p.shell,"plan":p.plan,"ir":p.ir,"program":p.program,"csp":p.csp,"epoch":1,"instance":1,"generation":1,"session":1,"revision":1,"namespace":1});
    let mount = include_str!("mount.mjs");
    #[cfg(test)]
    let mount = mount.replace("observe() {}", include_str!("observe-cleanup.js"));
    let mut assets = Assets::new();
    for (key, mime, bytes) in [
        ("/attach", "text/html; charset=utf-8", html.into_bytes()),
        (
            "/pins",
            "application/json",
            serde_json::to_vec(&pins).unwrap(),
        ),
        ("/image", "application/octet-stream", image),
        ("/helper", "application/wasm", helper),
        ("/shell.mjs", "text/javascript", shell.as_bytes().to_vec()),
        ("/mount.mjs", "text/javascript", mount.as_bytes().to_vec()),
        (
            "/bootstrap.mjs",
            "text/javascript",
            LOADER.as_bytes().to_vec(),
        ),
        (
            "/projection.mjs",
            "text/javascript",
            include_bytes!("../../crates/transfer-runtime/tests/common/projection.mjs").to_vec(),
        ),
        (
            "/ses.js",
            "text/javascript",
            include_bytes!("../../vendor/ses-2.3.0.umd.min.js").to_vec(),
        ),
    ] {
        assets.insert(key.into(), (mime, bytes));
    }
    assets
}
#[test]
fn paired_assets() {
    for p in [Path::WebSes, Path::Shared, Path::Immediate, Path::Staged] {
        let a = attach(p, "https://127.0.0.1:43210", true);
        assert!(a.contains_key("/attach"));
    }
}
pub fn pins(data: &[u8], generation: u64, session: u64) -> Vec<u8> {
    let mut v: Value = serde_json::from_slice(data).unwrap();
    v["session"] = json!(session);
    v["namespace"] = json!(generation);
    serde_json::to_vec(&v).unwrap()
}
