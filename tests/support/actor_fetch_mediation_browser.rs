//! Real Chromium/native-fetch observations joined to the checked reference model.
//! Test-only host observations do not constitute a JavaScript refinement proof.
use fetch_boundary_checked::{
    authority::{Atom, Owner},
    dispatch::{Field, FieldRule, Plan, Request},
    effect_plan::{Grant, Policy},
    mediation::{Command, Frame, Observation, execute},
};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};
use wodget::{
    artifacts::Artifacts,
    providers::neutral::{
        contract::Limits,
        fetch_profile::{self, Report, Status},
    },
};

struct ProviderServer {
    origin: String,
    requests: Arc<Mutex<Vec<String>>>,
    stop: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
}
impl ProviderServer {
    fn start() -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let observed = requests.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = stop.clone();
        let worker = thread::spawn(move || {
            while !stopping.load(Ordering::SeqCst) {
                let (mut peer, _) = match listener.accept() {
                    Ok(p) => p,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2));
                        continue;
                    }
                    Err(e) => panic!("provider accept: {e}"),
                };
                peer.set_nonblocking(false).unwrap();
                peer.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
                peer.set_write_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let mut bytes = Vec::new();
                let mut chunk = [0u8; 4096];
                while !bytes.windows(4).any(|w| w == b"\r\n\r\n") {
                    let n = match peer.read(&mut chunk) {
                        Ok(0) => break,
                        Ok(n) => n,
                        Err(e)
                            if matches!(
                                e.kind(),
                                std::io::ErrorKind::WouldBlock
                                    | std::io::ErrorKind::TimedOut
                                    | std::io::ErrorKind::ConnectionReset
                            ) =>
                        {
                            break;
                        }
                        Err(e) => panic!("provider read: {e}"),
                    };
                    assert!(bytes.len() + n <= 65536);
                    bytes.extend_from_slice(&chunk[..n]);
                }
                // Chrome may open a speculative connection or abort before it
                // transmits a complete request. Those are not server requests.
                if !bytes.windows(4).any(|w| w == b"\r\n\r\n") {
                    continue;
                }
                let head = String::from_utf8(bytes).unwrap();
                let line = head.lines().next().unwrap().to_owned();
                assert!(
                    line.contains(" /records "),
                    "unexpected provider path: {line}"
                );
                observed.lock().unwrap().push(line.clone());
                if line.starts_with("OPTIONS ") {
                    peer.write_all(b"HTTP/1.1 204 No Content\r\nAccess-Control-Allow-Origin: *\r\nAccess-Control-Allow-Methods: GET, POST\r\nAccess-Control-Allow-Headers: authorization\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
                } else {
                    let _ = peer.write_all(b"HTTP/1.1 200 OK\r\nAccess-Control-Allow-Origin: *\r\nContent-Type: text/plain\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok");
                }
            }
        });
        Self {
            origin,
            requests,
            stop,
            worker: Some(worker),
        }
    }
    fn count(&self) -> usize {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .filter(|r| !r.starts_with("OPTIONS "))
            .count()
    }
}
impl Drop for ProviderServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(worker) = self.worker.take() {
            let joined = worker.join();
            if !thread::panicking() {
                joined.unwrap();
            }
        }
    }
}

fn hash(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(bytes))
}

fn observe_bundle(out: &mut Artifacts) -> Value {
    let profile = Report::parse(&out.files[fetch_profile::FILE]).unwrap();
    assert_eq!(profile.status, Status::ApplicableConditional);
    for entry in &profile.bundle {
        let bytes = out
            .files
            .get(&entry.path)
            .map(|s| s.as_bytes())
            .or_else(|| out.binary_files.get(&entry.path).map(|asset| asset.bytes()))
            .unwrap();
        assert_eq!(
            hash(bytes),
            entry.sha256,
            "original bundle entry {}",
            entry.path
        );
        assert_eq!(bytes.len(), entry.bytes);
    }
    let js = out.files.get_mut("app.mjs").unwrap();
    let original = hash(js.as_bytes());
    assert_eq!(
        profile
            .bundle
            .iter()
            .find(|e| e.path == "app.mjs")
            .unwrap()
            .sha256,
        original
    );
    // Observers only: no guard, argument, callback order or dispatch is replaced.
    // Keep original/instrumented identities so this is not mislabeled as an
    // authenticated unmodified release bundle or a proof of the JavaScript.
    for (needle, replacement) in [
        (
            "pnInvocations.add(invocation);",
            "globalThis.__fetchTrace.push({kind:'call',mount:pnDomPrefix,generation:admitted.snapshot?.generation??null,actor:op.actor,capability:op.name,binding:resolution.binding,export:resolution.export,plan:transportPort?.plan_digest??null,invocation:invocationContext.invocation_id});pnInvocations.add(invocation);",
        ),
        (
            "()=>{evidence.dispatched=true;}",
            "()=>{evidence.dispatched=true;globalThis.__fetchTrace.push({kind:'dispatch',mount:pnDomPrefix,invocation:invocationContext.invocation_id});}",
        ),
        (
            "terminal=true;if(code==='CANCELLED')",
            "globalThis.__fetchTrace.push({kind:'retire',mount:pnDomPrefix,invocation:invocationContext.invocation_id,code});terminal=true;if(code==='CANCELLED')",
        ),
        (
            "if(pnRetired)return;pnRetired=true;",
            "if(pnRetired)return;globalThis.__fetchTrace.push({kind:'dispose',mount:pnDomPrefix});pnRetired=true;",
        ),
    ] {
        assert_eq!(
            js.matches(needle).count(),
            1,
            "unique observer site: {needle}"
        );
        *js = js.replacen(needle, replacement, 1);
    }
    json!({"status":"instrumented_browser_correspondence_only","original_module_sha256":original,
        "instrumented_module_sha256":hash(js.as_bytes()),"profile":profile})
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn confined_fetch_authority_and_request_denials_have_no_native_dispatch() {
    let cases = [
        (
            "direct-fetch",
            "await fetch('https://example.invalid/escape');",
        ),
        (
            "aliased-global-fetch",
            "const f=globalThis['fetch'];await f('https://example.invalid/escape');",
        ),
        (
            "constructor-evaluator",
            "await ({}).constructor.constructor('return fetch')()('https://example.invalid/escape');",
        ),
        (
            "callable-return",
            "return {tag:'ok',value:{tag:'text',value:context.endowments.transport.issue}};",
        ),
        (
            "get-body",
            "await context.endowments.transport.issue({path:{},query:{},headers:{},body:[1]});",
        ),
        (
            "forged-actor",
            "await context.endowments.transport.issue({actor:'second',path:{},query:{},headers:{},body:null});",
        ),
        (
            "inspection-reentry",
            "const plain={path:{},query:{},headers:{},body:null};let entered=false;const request=new Proxy(plain,{getOwnPropertyDescriptor(target,key){if(!entered){entered=true;context.endowments.transport.issue(plain).catch(()=>{});}return Reflect.getOwnPropertyDescriptor(target,key);}});await context.endowments.transport.issue(request);",
        ),
        (
            "retained-during-dispose",
            "held=context.endowments.transport.issue;return {tag:'ok',value:input};",
        ),
    ];
    for delivery in ["runtime", "bundled"] {
        for (case, attack) in cases {
            let server = ProviderServer::start();
            let mut plan = super::pn_runtime_browser::transport_plan(&server.origin);
            plan["transport"]["credential_headers"] = json!({});
            let provider = format!(
                "(()=>{{let held;return {{create(){{return {{async invoke(input,context){{{attack}return {{tag:'ok',value:input}};}},dispose(){{if(held)held({{path:{{}},query:{{}},headers:{{}},body:null}}).catch(()=>{{}});}}}};}}}};}})()"
            );
            let (mut out, environment) = super::pn_runtime_browser::mounted_fixture_kind(
                false,
                Some(plan),
                None,
                delivery,
                "confined_adapter",
                Some(&provider),
                ("query", Limits::default()),
            );
            let identities = observe_bundle(&mut out);
            let requirements: Value =
                serde_json::from_str(&out.files["capabilities.requirements.json"]).unwrap();
            *out.files.get_mut("index.html").unwrap() = out.files["index.html"].replace(
                "connect-src 'none'",
                &format!("connect-src {} https://example.invalid", server.origin),
            );
            let expected = if case == "retained-during-dispose" {
                "first"
            } else {
                "protocol/never"
            };
            let body = format!(
                r#"{OBSERVE}
const approved={environment},source={source},delivery={delivery:?};globalThis.fetch=observedFetch;
const module=await import('/app.mjs'),root=document.createElement('main');document.body.append(root);
const mounted=await module.mount(root,{{bindings:delivery==='runtime'?{{'local.service':{{implementation_digest:'a'.repeat(64),source}}}}:{{}},plans:approved.plans,session:null,signal:new AbortController().signal,approved_environment:{{approval_digest:approved.approval_digest}}}});
root.querySelector('.read').click();await wait(()=>root.querySelector('.answer').textContent==={expected:?});await wait(()=>__fetchTrace.some(e=>e.kind==='retire'));
mounted.dispose();await new Promise(resolve=>setTimeout(resolve,30));save();
"#,
                source = serde_json::to_string(&provider).unwrap()
            );
            let root = super::run_browser_observed(out, &body);
            let evidence = read_evidence(&root);
            let model = replay(&evidence, &requirements, &environment, 0);
            assert_eq!(server.count(), 0);
            let network: Vec<Value> =
                serde_json::from_slice(&std::fs::read(root.join("network.json")).unwrap()).unwrap();
            assert!(!network.iter().any(|e| {
                e["url"].as_str().is_some_and(|url| {
                    url.starts_with(&server.origin) || url.starts_with("https://example.invalid/")
                })
            }));
            std::fs::write(root.join("actor-fetch-correspondence.json"), serde_json::to_vec_pretty(&json!({"identities":identities,"observed":evidence,"model":model,"requirements":requirements,"environment":environment,"delivery":delivery,"negative_case":case})).unwrap()).unwrap();
            eprintln!(
                "Actor fetch negative correspondence: {delivery}, {case}, {}",
                root.display()
            );
        }
    }
}

const OBSERVE: &str = r#"
globalThis.__fetchTrace=[];const native=[];const underlying=globalThis.fetch;
const observedFetch=(url,options)=>{const last=__fetchTrace.findLast(e=>e.kind==='dispatch');native.push({url:String(url),method:options.method,credentials:options.credentials,headers:Array.from(options.headers.entries()),body:options.body===null?null:Array.from(options.body),redirect:options.redirect,cache:options.cache,referrerPolicy:options.referrerPolicy,mode:options.mode,invocation:last?.invocation??null});return Reflect.apply(underlying,globalThis,[url,options]);};
const wait=async predicate=>{for(let i=0;i<400;i++){if(predicate())return;await new Promise(resolve=>setTimeout(resolve,10));}throw Error('observation timeout');};
const save=()=>{const pre=document.createElement('pre');pre.id='fetch-model-evidence';pre.textContent=JSON.stringify({trace:__fetchTrace,native});document.body.append(pre);};
"#;

fn read_evidence(root: &std::path::Path) -> Value {
    let html = std::fs::read_to_string(root.join("result.html")).unwrap();
    let raw = html
        .split("<pre id=\"fetch-model-evidence\">")
        .nth(1)
        .unwrap()
        .split("</pre>")
        .next()
        .unwrap();
    serde_json::from_str(
        &raw.replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&amp;", "&"),
    )
    .unwrap()
}

fn replay(evidence: &Value, requirements: &Value, environment: &Value, expected: usize) -> Value {
    let mounts: std::collections::BTreeSet<_> = evidence["trace"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| {
            e["mount"]
                .as_str()
                .expect("observed physical mount identity")
        })
        .collect();
    assert!(!mounts.is_empty());
    assert_eq!(evidence["native"].as_array().unwrap().len(), expected);
    let mut results = Vec::new();
    let mut total = 0;
    let mut seen = std::collections::BTreeSet::new();
    for mount in mounts {
        let trace: Vec<_> = evidence["trace"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["mount"] == mount)
            .collect();
        let ids: std::collections::BTreeSet<_> = trace
            .iter()
            .filter(|e| e["kind"] == "call")
            .map(|e| e["invocation"].as_str().unwrap())
            .collect();
        for id in &ids {
            assert!(seen.insert(*id), "invocation identity reused across mounts");
        }
        let native: Vec<_> = evidence["native"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| ids.contains(e["invocation"].as_str().unwrap()))
            .collect();
        total += native.len();
        results.push(json!({"mount":mount,"result":replay_mount(&json!({"trace":trace,"native":native}), requirements, environment, native.len())}));
    }
    assert_eq!(
        total, expected,
        "every native fetch has a recorded invocation owner"
    );
    json!({"model":"actor-fetch-model-v1","dispatches":expected,"mounts":results,"limitations":"C1 normalization and instrumentation; not JS refinement"})
}

fn replay_mount(
    evidence: &Value,
    requirements: &Value,
    environment: &Value,
    expected: usize,
) -> Value {
    let plan_digest = &environment["transport_digest"];
    let approved_plan = &environment["plans"][plan_digest.as_str().unwrap()];
    let transport = &approved_plan["transport"];
    // This deliberately closed fixture normalizer rejects other plan shapes;
    // it does not silently replace an observed request with a compliant one.
    assert_eq!(
        transport["path"],
        json!([{"kind":"literal","value":"records"}])
    );
    assert_eq!(transport["query"], json!({}));
    assert_eq!(transport["headers"], json!({}));
    assert_eq!(transport["credential_headers"], json!({}));
    assert_eq!(transport["method"], "GET");
    assert_eq!(transport["credentials"], "omit");
    let approved_url = format!("{}/records", transport["origin"].as_str().unwrap());
    let mut declared = Vec::new();
    let mut approved = Vec::new();
    let mut lookup = std::collections::BTreeMap::new();
    let approval = &environment["approval"];
    for op in requirements["operations"].as_array().unwrap() {
        let actor = match op["actor"].as_str().unwrap() {
            "first" => 0,
            "second" => 1,
            other => panic!("unmapped actor {other}"),
        };
        let capability = match op["capability"].as_str().unwrap() {
            "read" => 0,
            "write" => 1,
            other => panic!("unmapped capability {other}"),
        };
        let selected =
            &approval["actors"][op["actor"].as_str().unwrap()][op["capability"].as_str().unwrap()];
        assert_eq!(selected["binding"], op["binding"]);
        assert_eq!(selected["export"], op["export"]);
        assert_eq!(op["binding"], "local.service");
        assert_eq!(op["export"], op["capability"]);
        let binding = &approval["bindings"][selected["binding"].as_str().unwrap()];
        for (a, r) in [
            ("digest", "binding_digest"),
            ("delivery", "delivery"),
            ("trust", "trust"),
        ] {
            assert_eq!(binding[a], op[r]);
        }
        let exported = &binding["exports"][selected["export"].as_str().unwrap()];
        for member in ["contract_digest", "operation", "kind", "ports"] {
            assert_eq!(exported[member], op[member]);
        }
        assert_eq!(&op["ports"]["wire.request"]["plan_digest"], plan_digest);
        let kind = |v: &Value| match v.as_str().unwrap() {
            "query" => 0,
            "mutation" => 1,
            "stream" => 2,
            other => panic!("unknown operation kind {other}"),
        };
        assert!(lookup.insert((actor, capability), declared.len()).is_none());
        declared.push(Grant {
            actor,
            capability,
            binding: 0,
            export: capability,
            plan: 0,
            kind: kind(&op["kind"]),
        });
        // Independently read the operator's selected export; the checks
        // above establish the closed string-to-atom mapping for this corpus.
        approved.push(Grant {
            actor,
            capability,
            binding: 0,
            export: capability,
            plan: 0,
            kind: kind(&exported["kind"]),
        });
    }
    let policy = Policy { approved, declared };
    let plans = vec![Plan {
        origin: 0,
        method: 0,
        credentials: 0,
        request_bytes: transport["request_bytes"]
            .as_u64()
            .unwrap()
            .try_into()
            .unwrap(),
        fields: vec![FieldRule {
            name: 0,
            channel: 0,
            max_bytes: 4096,
            fixed: Some(b"records".to_vec()),
        }],
    }];
    let mut frames = Vec::new();
    let mut api = std::collections::BTreeMap::new();
    let mut calls = std::collections::BTreeMap::new();
    let mut slot = 0;
    let mut issued = Vec::new();
    for event in evidence["trace"].as_array().unwrap() {
        match event["kind"].as_str().unwrap() {
            "call" => {
                let actor = match event["actor"].as_str().unwrap() {
                    "first" => 0,
                    "second" => 1,
                    other => panic!("unknown actor {other}"),
                };
                let capability = match event["capability"].as_str().unwrap() {
                    "read" => 0,
                    "write" => 1,
                    other => panic!("unknown capability {other}"),
                };
                assert_eq!(event["binding"], "local.service");
                assert_eq!(event["export"], event["capability"]);
                assert_eq!(&event["plan"], plan_digest);
                let owner = Owner::Actor {
                    actor,
                    instance: 1,
                    generation: 1,
                };
                let api_slot = *api.entry(actor).or_insert_with(|| {
                    frames.push(Frame {
                        caller: owner,
                        command: Command::Enter,
                    });
                    let at = slot;
                    slot += 1;
                    at
                });
                let at = lookup[&(actor, capability)];
                let grant = policy.declared[at];
                let invocation = calls.len();
                let id = event["invocation"].as_str().unwrap().to_owned();
                assert!(!calls.contains_key(&id));
                calls.insert(id, (grant, invocation, slot));
                slot += 1;
                frames.push(Frame {
                    caller: owner,
                    command: Command::Call {
                        api: api_slot,
                        grant,
                        declared_slot: at,
                        approved_slot: at,
                        arguments: vec![Atom::Data],
                    },
                });
            }
            "dispatch" => {
                let id = event["invocation"].as_str().unwrap();
                let (grant, invocation, handle) = calls[id];
                let at = lookup[&(grant.actor, grant.capability)];
                let observed = &evidence["native"][issued.len()];
                assert_eq!(observed["invocation"], id);
                assert_eq!(observed["url"], approved_url);
                assert_eq!(observed["method"], "GET");
                assert_eq!(observed["credentials"], "omit");
                assert_eq!(observed["headers"], json!([]));
                assert!(observed["body"].is_null());
                for (key, value) in [
                    ("redirect", "error"),
                    ("cache", "no-store"),
                    ("referrerPolicy", "no-referrer"),
                    ("mode", "cors"),
                ] {
                    assert_eq!(observed[key], value);
                }
                let path = observed["url"]
                    .as_str()
                    .unwrap()
                    .strip_prefix(&format!("{}/", transport["origin"].as_str().unwrap()))
                    .unwrap();
                frames.push(Frame {
                    caller: Owner::Adapter {
                        grant,
                        instance: 1,
                        generation: 1,
                        invocation,
                    },
                    command: Command::Issue {
                        invocation,
                        handle,
                        declared_slot: at,
                        approved_slot: at,
                        request: Request {
                            origin: 0,
                            method: 0,
                            credentials: 0,
                            fields: vec![Field {
                                name: 0,
                                channel: 0,
                                value: path.as_bytes().to_vec(),
                            }],
                            has_body: false,
                            body: vec![],
                        },
                    },
                });
                issued.push(id.to_owned());
            }
            "retire" => {
                let (grant, invocation, _) = calls[event["invocation"].as_str().unwrap()];
                frames.push(if event["code"].is_null() {
                    Frame {
                        caller: Owner::Adapter {
                            grant,
                            instance: 1,
                            generation: 1,
                            invocation,
                        },
                        command: Command::Return {
                            invocation,
                            value: vec![Atom::Data],
                        },
                    }
                } else {
                    Frame {
                        caller: Owner::Host,
                        command: Command::Cancel { invocation },
                    }
                });
            }
            "generation" => frames.push(Frame {
                caller: Owner::Host,
                command: Command::ReplaceGeneration,
            }),
            "dispose" => frames.push(Frame {
                caller: Owner::Host,
                command: Command::Dispose,
            }),
            other => panic!("unmapped boundary event {other}"),
        }
    }
    let result = execute(&policy, &plans, 1, 1, &frames, 10_000_000);
    assert!(result.complete);
    assert!(
        !result
            .observations
            .iter()
            .any(|v| matches!(v, Observation::Denied | Observation::Incomplete)),
        "model rejected observed boundary trace"
    );
    assert_eq!(
        result
            .observations
            .iter()
            .filter(|v| matches!(v, Observation::Dispatch { .. }))
            .count(),
        expected
    );
    let actual = evidence["native"].as_array().unwrap();
    assert_eq!(actual.len(), expected);
    assert_eq!(
        issued,
        actual
            .iter()
            .map(|r| r["invocation"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    );
    for request in actual {
        assert_eq!(request["method"], "GET");
        assert_eq!(request["url"], approved_url);
    }
    json!({"model":"actor-fetch-model-v1","frames":frames.len(),"dispatches":expected,
        "limitations":"C1 normalization and instrumentation; not JS refinement"})
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn confined_fetch_query_mutation_and_stream_match_model_in_both_deliveries() {
    for delivery in ["runtime", "bundled"] {
        for stream in [false, true] {
            let server = ProviderServer::start();
            let mut plan = if stream {
                super::pn_runtime_browser::incremental_plan(&server.origin)
            } else {
                super::pn_runtime_browser::transport_plan(&server.origin)
            };
            plan["transport"]["credential_headers"] = json!({});
            plan["transport"]["deadline_ms"] = 20000.into();
            let provider = if stream {
                r#"({create(){return {async subscribe(input,context,emit){const response=await context.endowments.transport.open_stream({path:{},query:{},headers:{},body:null});for(;;){const chunk=await response.read();if(chunk.tag==='eof')break;await emit({tag:'text',value:String.fromCharCode(...chunk.bytes)});}return {tag:'end'};},dispose(){}};}})"#
            } else {
                r#"({create(){return {async invoke(input,context){const issue=context.endowments.transport.issue;const response=await issue({path:{},query:{},headers:{},body:null});return {tag:'ok',value:{tag:'text',value:input.value+':'+response.status}};},dispose(){}};}})"#
            };
            let source = stream.then(|| {
                super::pn_runtime_browser::STREAM_SOURCE.replace("uses read,write;", "uses read;")
            });
            let (mut out, environment) = super::pn_runtime_browser::mounted_fixture_kind(
                false,
                Some(plan),
                source.as_deref(),
                delivery,
                "confined_adapter",
                Some(provider),
                (if stream { "stream" } else { "query" }, Limits::default()),
            );
            let identities = observe_bundle(&mut out);
            let requirements: Value =
                serde_json::from_str(&out.files["capabilities.requirements.json"]).unwrap();
            *out.files.get_mut("index.html").unwrap() = out.files["index.html"].replace(
                "connect-src 'none'",
                &format!("connect-src {}", server.origin),
            );
            let body = format!(
                r#"{OBSERVE}
const approved={environment},source={source},delivery={delivery:?},stream={stream};
// Exercise both the captured native alias and the supplied equivalent host hook.
if(delivery==='runtime')globalThis.fetch=observedFetch;
const module=await import('/app.mjs'),root=document.createElement('main');document.body.append(root);
const env={{bindings:delivery==='runtime'?{{'local.service':{{implementation_digest:'a'.repeat(64),source}}}}:{{}},plans:approved.plans,session:null,signal:new AbortController().signal,approved_environment:{{approval_digest:approved.approval_digest}},...(delivery==='bundled'?{{transport:{{fetch:observedFetch}}}}:{{}})}};
const mounted=await module.mount(root,env);
if(stream){{await wait(()=>root.querySelector('.status').textContent==='ready'&&root.querySelector('.log').textContent==='ok');}}
else{{const first=root.querySelector('[data-compartment=first]'),second=root.querySelector('[data-compartment=second]');first.querySelector('.read').click();await wait(()=>first.querySelector('.answer').textContent==='first:200');second.querySelector('.write').click();await wait(()=>second.querySelector('.answer').textContent==='second:200');first.querySelector('.read').click();}}
await wait(()=>__fetchTrace.filter(e=>e.kind==='retire').length===(stream?1:3));mounted.dispose();save();
"#,
                source = serde_json::to_string(provider).unwrap()
            );
            let root = super::run_browser_observed(out, &body);
            let evidence = read_evidence(&root);
            let expected = if stream { 1 } else { 3 };
            let model = replay(&evidence, &requirements, &environment, expected);
            assert_eq!(server.count(), expected);
            let network: Vec<Value> =
                serde_json::from_slice(&std::fs::read(root.join("network.json")).unwrap()).unwrap();
            assert_eq!(
                network
                    .iter()
                    .filter(|e| e["url"] == format!("{}/records", server.origin)
                        && e["method"] != "OPTIONS")
                    .count(),
                expected
            );
            std::fs::write(root.join("actor-fetch-correspondence.json"),serde_json::to_vec_pretty(&json!({"identities":identities,"observed":evidence,"model":model,"requirements":requirements,"environment":environment,"delivery":delivery,"stream":stream})).unwrap()).unwrap();
            eprintln!(
                "Actor fetch correspondence: {delivery}, stream={stream}, {expected} dispatches, {}",
                root.display()
            );
        }
    }
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn confined_fetch_retirement_before_and_after_dispatch_matches_model() {
    for delivery in ["runtime", "bundled"] {
        for cause in ["abort", "dispose", "generation"] {
            for after in [false, true] {
                let server = ProviderServer::start();
                let mut plan = super::pn_runtime_browser::transport_plan(&server.origin);
                plan["transport"]["credential_headers"] = json!({});
                plan["transport"]["deadline_ms"] = 20000.into();
                let provider = r#"({create(){let held;return {async invoke(input,context){held=context.endowments.transport.issue;const cancelled=new Promise(resolve=>context.cancel.on(resolve));try{if(input.value==='after')await held({path:{},query:{},headers:{},body:null});await cancelled;await held({path:{},query:{},headers:{},body:null});}catch{}return {tag:'ok',value:input};},dispose(){if(held)held({path:{},query:{},headers:{},body:null}).catch(()=>{});}};}})"#;
                let (mut out, environment) = super::pn_runtime_browser::mounted_fixture_kind(
                    cause == "generation",
                    Some(plan),
                    None,
                    delivery,
                    "confined_adapter",
                    Some(provider),
                    ("query", Limits::default()),
                );
                let identities = observe_bundle(&mut out);
                let requirements: Value =
                    serde_json::from_str(&out.files["capabilities.requirements.json"]).unwrap();
                *out.files.get_mut("index.html").unwrap() = out.files["index.html"].replace(
                    "connect-src 'none'",
                    &format!("connect-src {}", server.origin),
                );
                let body = format!(
                    r#"{OBSERVE}
const approved={environment},source={source},delivery={delivery:?},cause={cause:?},after={after};
let completed=false;globalThis.fetch=(url,options)=>{{const result=observedFetch(url,options);result.then(()=>{{completed=true;}},()=>{{}});return result;}};
const module=await import('/app.mjs'),root=document.createElement('main');document.body.append(root);const controller=new AbortController();
let snapshot={{principal:'synthetic-alice',tenant:'synthetic-team',generation:'one',status:'active'}},notify;
const session={{read:()=>snapshot,subscribe(callback){{notify=callback;return {{dispose(){{notify=null;}}}};}}}};
const mounted=await module.mount(root,{{bindings:delivery==='runtime'?{{'local.service':{{implementation_digest:'a'.repeat(64),source}}}}:{{}},plans:approved.plans,session:cause==='generation'?session:null,signal:controller.signal,approved_environment:{{approval_digest:approved.approval_digest}}}});
const actor=root.querySelector('[data-compartment=first]'),input=actor.querySelector('input');input.value=after?'after':'before';input.dispatchEvent(new Event('input',{{bubbles:true}}));actor.querySelector('.read').click();
await wait(()=>__fetchTrace.some(e=>e.kind==='call'));if(after)await wait(()=>completed);
if(cause==='abort')controller.abort();else if(cause==='dispose')mounted.dispose();else{{snapshot={{...snapshot,generation:'two'}};__fetchTrace.push({{kind:'generation',mount:__fetchTrace.find(e=>e.kind==='call').mount}});notify(snapshot);}}
await wait(()=>root.childNodes.length===0&&__fetchTrace.some(e=>e.kind==='retire'));await new Promise(resolve=>setTimeout(resolve,40));mounted.dispose();save();
expect(native.length===(after?1:0),'retirement cannot create another request or erase an earlier dispatch');
"#,
                    source = serde_json::to_string(provider).unwrap()
                );
                let root = super::run_browser_observed(out, &body);
                let evidence = read_evidence(&root);
                let expected = usize::from(after);
                let model = replay(&evidence, &requirements, &environment, expected);
                assert_eq!(server.count(), expected);
                assert!(
                    evidence["trace"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|e| e["kind"] == "retire" && e["code"] == "CANCELLED")
                );
                let network: Vec<Value> =
                    serde_json::from_slice(&std::fs::read(root.join("network.json")).unwrap())
                        .unwrap();
                assert_eq!(
                    network
                        .iter()
                        .filter(|e| e["url"] == format!("{}/records", server.origin)
                            && e["method"] != "OPTIONS")
                        .count(),
                    expected
                );
                std::fs::write(root.join("actor-fetch-correspondence.json"),serde_json::to_vec_pretty(&json!({"identities":identities,"observed":evidence,"model":model,"requirements":requirements,"environment":environment,"delivery":delivery,"retirement":cause,"after_dispatch":after})).unwrap()).unwrap();
                eprintln!(
                    "Actor fetch retirement: {delivery}/{cause}, after={after}, {}",
                    root.display()
                );
            }
        }
    }
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn confined_fetch_instances_cannot_share_facets_or_reuse_invocation_strings() {
    for delivery in ["runtime", "bundled"] {
        let server = ProviderServer::start();
        let mut plan = super::pn_runtime_browser::transport_plan(&server.origin);
        plan["transport"]["credential_headers"] = json!({});
        plan["transport"]["deadline_ms"] = 20000.into();
        let provider = r#"(()=>{let count=0,held;return {create(){return {async invoke(input,context){count++;held=context.endowments.transport.issue;if(input.value==='wait'){await new Promise(resolve=>context.cancel.on(resolve));await held({path:{},query:{},headers:{},body:null});}else if(input.value.startsWith('foreign:')){await held({invocation:input.value.slice(8),path:{},query:{},headers:{},body:null});}else{await held({path:{},query:{},headers:{},body:null});}return {tag:'ok',value:{tag:'text',value:context.invocation_id+':'+count}};},dispose(){if(held)held({path:{},query:{},headers:{},body:null}).catch(()=>{});}};}};})()"#;
        let (mut out, environment) = super::pn_runtime_browser::mounted_fixture_kind(
            false,
            Some(plan),
            None,
            delivery,
            "confined_adapter",
            Some(provider),
            ("query", Limits::default()),
        );
        let identities = observe_bundle(&mut out);
        let requirements: Value =
            serde_json::from_str(&out.files["capabilities.requirements.json"]).unwrap();
        *out.files.get_mut("index.html").unwrap() = out.files["index.html"].replace(
            "connect-src 'none'",
            &format!("connect-src {}", server.origin),
        );
        let body = format!(
            r#"{OBSERVE}
const approved={environment},source={source},delivery={delivery:?};globalThis.fetch=observedFetch;
const module=await import('/app.mjs'),a=document.createElement('main'),b=document.createElement('main');document.body.append(a,b);
const env=()=>({{bindings:delivery==='runtime'?{{'local.service':{{implementation_digest:'a'.repeat(64),source}}}}:{{}},plans:approved.plans,session:null,signal:new AbortController().signal,approved_environment:{{approval_digest:approved.approval_digest}}}});
const ma=await module.mount(a,env()),mb=await module.mount(b,env());
const send=(root,text)=>{{const actor=root.querySelector('[data-compartment=first]'),input=actor.querySelector('input');input.value=text;input.dispatchEvent(new Event('input',{{bubbles:true}}));actor.querySelector('.read').click();}};
const answer=root=>root.querySelector('.answer').textContent;
send(a,'fresh');await wait(()=>answer(a).endsWith(':1'));const id=answer(a).slice(0,-2);
send(b,'foreign:'+id);await wait(()=>answer(b)==='protocol/never');expect(native.length===1,'ordinary invocation string cannot grant a foreign facet');
send(a,'wait');await wait(()=>__fetchTrace.filter(e=>e.kind==='call').length===3);ma.dispose();await wait(()=>a.childNodes.length===0);
send(b,'fresh');await wait(()=>answer(b).endsWith(':1'));expect(answer(b)!==id+':1','fresh invocation identity and fresh compartment state');
await wait(()=>__fetchTrace.filter(e=>e.kind==='retire').length===4);mb.dispose();await new Promise(resolve=>setTimeout(resolve,40));save();expect(native.length===2,'retained facets from another retired instance cannot dispatch');
"#,
            source = serde_json::to_string(provider).unwrap()
        );
        let root = super::run_browser_observed(out, &body);
        let evidence = read_evidence(&root);
        let model = replay(&evidence, &requirements, &environment, 2);
        assert_eq!(model["mounts"].as_array().unwrap().len(), 2);
        assert_eq!(server.count(), 2);
        std::fs::write(root.join("actor-fetch-correspondence.json"),serde_json::to_vec_pretty(&json!({"identities":identities,"observed":evidence,"model":model,"requirements":requirements,"environment":environment,"delivery":delivery,"cross_instance":true})).unwrap()).unwrap();
        eprintln!(
            "Actor fetch instance correspondence: {delivery}, {}",
            root.display()
        );
    }
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn confined_fetch_mount_rejects_wrong_binding_plan_and_approval_before_startup() {
    for delivery in ["runtime", "bundled"] {
        let server = ProviderServer::start();
        let mut plan = super::pn_runtime_browser::transport_plan(&server.origin);
        plan["transport"]["credential_headers"] = json!({});
        let provider = r#"({create(){return {async invoke(input,context){await context.endowments.transport.issue({path:{},query:{},headers:{},body:null});return {tag:'ok',value:input};},dispose(){}};}})"#;
        let (mut out, environment) = super::pn_runtime_browser::mounted_fixture_kind(
            false,
            Some(plan),
            None,
            delivery,
            "confined_adapter",
            Some(provider),
            ("query", Limits::default()),
        );
        let identities = observe_bundle(&mut out);
        let requirements: Value =
            serde_json::from_str(&out.files["capabilities.requirements.json"]).unwrap();
        *out.files.get_mut("index.html").unwrap() = out.files["index.html"].replace(
            "connect-src 'none'",
            &format!("connect-src {}", server.origin),
        );
        let body = format!(
            r#"{OBSERVE}
const approved={environment},source={source},delivery={delivery:?};globalThis.fetch=observedFetch;
const module=await import('/app.mjs'),root=document.createElement('main');document.body.append(root);
const env=()=>({{bindings:delivery==='runtime'?{{'local.service':{{implementation_digest:'a'.repeat(64),source}}}}:{{}},plans:JSON.parse(JSON.stringify(approved.plans)),session:null,signal:new AbortController().signal,approved_environment:{{approval_digest:approved.approval_digest}}}});
const cases=[['approval',e=>{{e.approved_environment.approval_digest='0'.repeat(64);}}],['missing-plan',e=>{{delete e.plans[approved.transport_digest];}}],['changed-plan',e=>{{e.plans[approved.transport_digest].transport.method='POST';}}],['extra-binding',e=>{{e.bindings.extra={{implementation_digest:'a'.repeat(64),source}};}}]];
if(delivery==='runtime')cases.push(['wrong-binding',e=>{{e.bindings.other=e.bindings['local.service'];delete e.bindings['local.service'];}}],['wrong-implementation',e=>{{e.bindings['local.service'].implementation_digest='b'.repeat(64);}}],['wrong-source',e=>{{e.bindings['local.service'].source+=' ';}}]);
for(const [name,change] of cases){{const candidate=env();change(candidate);let rejected=false;try{{await module.mount(root,candidate);}}catch{{rejected=true;}}expect(rejected&&root.childNodes.length===0&&native.length===0&&__fetchTrace.length===0,'reject before actor/factory activity: '+name);}}
const mounted=await module.mount(root,env());root.querySelector('.read').click();await wait(()=>root.querySelector('.answer').textContent==='first');await wait(()=>__fetchTrace.some(e=>e.kind==='retire'));mounted.dispose();save();
"#,
            source = serde_json::to_string(provider).unwrap()
        );
        let root = super::run_browser_observed(out, &body);
        let evidence = read_evidence(&root);
        let model = replay(&evidence, &requirements, &environment, 1);
        assert_eq!(server.count(), 1);
        std::fs::write(root.join("actor-fetch-correspondence.json"),serde_json::to_vec_pretty(&json!({"identities":identities,"observed":evidence,"model":model,"requirements":requirements,"environment":environment,"delivery":delivery,"admission_rejections":if delivery=="runtime"{7}else{4}})).unwrap()).unwrap();
        eprintln!(
            "Actor fetch admission correspondence: {delivery}, {}",
            root.display()
        );
    }
}
