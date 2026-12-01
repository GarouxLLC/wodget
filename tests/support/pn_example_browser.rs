#[path = "../../examples/provider-neutral/driver.rs"]
mod driver;
#[path = "../../examples/provider-neutral/fixture.rs"]
pub(super) mod fixture;
#[path = "../../examples/provider-neutral/service.rs"]
mod service;
use std::{
    net::TcpListener,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
use wodget::providers::neutral::abi::{Delivery, Trust};

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn pn_portable_cli_example_query_mutation_stream_and_retirement_all_modes() {
    run_cases(&[
        (Delivery::Runtime, Trust::TrustedHost, false),
        (Delivery::Runtime, Trust::ConfinedAdapter, false),
        (Delivery::Bundled, Trust::TrustedHost, false),
        (Delivery::Bundled, Trust::ConfinedAdapter, false),
    ]);
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn pn_portable_cli_example_mixed_bindings() {
    run_cases(&[(Delivery::Runtime, Trust::TrustedHost, true)]);
}

fn run_cases(cases: &[(Delivery, Trust, bool)]) {
    for &(delivery, trust, mixed) in cases {
        for session in [false, true] {
            let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
            let origin = format!("http://{}", listener.local_addr().unwrap());
            let service = service::Service::start(listener).unwrap();
            let mut fixture = fixture::Fixture::new(&origin, delivery, trust);
            if mixed {
                split_mixed_bindings(&mut fixture);
            }
            let workspace = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("test-output")
                .join(format!(
                    "pn-notes-{}",
                    SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .unwrap()
                        .as_nanos()
                ));
            let mut artifacts = driver::compile(
                Path::new(env!("CARGO_BIN_EXE_wodget")),
                &workspace,
                &fixture,
            )
            .unwrap();
            driver::install_host(&mut artifacts, &fixture, &origin, session);
            let body = format!(
                r#"
await globalThis.notesHostReady;
const root=document.getElementById('app');
async function until(predicate){{for(let i=0;i<400;i++){{if(predicate())return;await new Promise(resolve=>setTimeout(resolve,10));}}throw Error('portable example timed out: '+root.textContent);}}
function input(selector,value){{const element=root.querySelector(selector);element.value=value;element.dispatchEvent(new Event('input',{{bubbles:true}}));}}
await until(()=>root.querySelectorAll('.note').length===1);
expect(root.textContent.includes('Hello from an independent provider 🌿'),'typed query with Unicode');
await until(()=>root.querySelector('.activity').textContent.includes('Stream complete'));
expect(root.querySelector('.activity').textContent==='Connected\nLive update 🌿\nStream complete\n','ordered typed streamed items');
input('.draft','Saved through the CLI 😀');root.querySelector('.save').click();
await until(()=>root.querySelectorAll('.note').length===2);
expect(root.querySelector('.message').textContent==='Saved note-2','settled typed mutation');
input('.filter','Saved');await until(()=>root.querySelectorAll('.note').length===1&&root.querySelector('.note').textContent.includes('Saved through'));
input('.filter','');await until(()=>root.querySelectorAll('.note').length===2);
input('.draft','!deny');root.querySelector('.save').click();await until(()=>root.querySelector('.message').textContent.includes('denied'));
expect(root.querySelectorAll('.note').length===2,'confirmed refusal did not write');
document.getElementById('lab-dispose').click();expect(root.childNodes.length===0,'host disposal removes all actor UI');
document.getElementById('lab-mount').click();await until(()=>root.querySelectorAll('.note').length===2);
if({session}){{document.getElementById('lab-session').click();expect(root.childNodes.length===0,'session replacement retires old mount');document.getElementById('lab-mount').click();await until(()=>root.querySelectorAll('.note').length===2);}}
document.getElementById('lab-dispose').click();await new Promise(resolve=>setTimeout(resolve,150));expect(root.childNodes.length===0,'late stream work cannot recreate retired UI');
document.getElementById('lab-mount').click();document.getElementById('lab-dispose').click();await new Promise(resolve=>setTimeout(resolve,150));expect(root.childNodes.length===0,'dispose during asynchronous admission cannot resurrect UI');
"#
            );
            let observed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                super::run_browser_observed(artifacts, &body)
            }));
            let evidence = match observed {
                Ok(evidence) => evidence,
                Err(error) => {
                    eprintln!("synthetic service received: {:?}", service.requests());
                    std::panic::resume_unwind(error);
                }
            };
            let observed: Vec<serde_json::Value> =
                serde_json::from_slice(&std::fs::read(evidence.join("network.json")).unwrap())
                    .unwrap();
            let document = observed
                .iter()
                .find(|event| event["type"] == "Document")
                .unwrap()["url"]
                .as_str()
                .unwrap()
                .to_owned();
            let allowed: Vec<_> = [
                "",
                "app.css",
                "app.js",
                "ses.js",
                "app.mjs",
                "browser-test.js",
                "favicon.ico",
            ]
            .map(|path| format!("{document}{path}"))
            .into_iter()
            .chain(
                ["/notes?prefix=", "/notes?prefix=Saved", "/notes", "/events"]
                    .map(|path| format!("{origin}{path}")),
            )
            .collect();
            for event in &observed {
                assert!(
                    allowed.iter().any(|url| event["url"] == *url),
                    "unexpected independent observation: {event}"
                );
                assert!(
                    event["redirect_from"].is_null(),
                    "unexpected redirect: {event}"
                );
            }
            let requests = service.requests();
            let effects: Vec<serde_json::Value> =
                serde_json::from_slice(&std::fs::read(evidence.join("effects.json")).unwrap())
                    .unwrap();
            assert!(
                effects.iter().any(
                    |event| event["event"] == "Page.frameNavigated" && event["url"] == document
                ),
                "document installation independently observed"
            );
            assert!(
                !effects.iter().any(|event| event["event"]
                    .as_str()
                    .unwrap()
                    .starts_with("DOMStorage.")
                    || event["event"] == "Page.navigatedWithinDocument"
                    || event["event"] == "Page.frameRequestedNavigation"
                    || event["event"] == "Page.windowOpen"),
                "notes example has no storage/navigation grant: {effects:?}"
            );
            assert_eq!(
                requests
                    .iter()
                    .filter(|(method, path)| method == "POST" && path == "/notes")
                    .count(),
                2
            );
            assert!(
                requests
                    .iter()
                    .any(|(method, path)| method == "GET" && path == "/events")
            );
            eprintln!(
                "portable notes {delivery:?}/{trust:?}/mixed={mixed}/session={session}: {} server requests; evidence {}",
                requests.len(),
                evidence.display()
            );
        }
    }
}

fn split_mixed_bindings(fixture: &mut fixture::Fixture) {
    use sha2::{Digest, Sha256};
    use std::collections::BTreeMap;
    use wodget::providers::neutral::{binding, contract};
    let base = fixture.package.bindings.remove("notes.service").unwrap();
    let approval = fixture.approval.bindings.remove("notes.service").unwrap();
    let contracts = fixture
        .package
        .contracts
        .iter()
        .map(|(id, c)| (id.clone(), contract::validate(c.clone()).unwrap()))
        .collect();
    for (operation, id, delivery, trust) in [
        (
            "list_notes",
            "notes.read",
            Delivery::Runtime,
            Trust::TrustedHost,
        ),
        (
            "save_note",
            "notes.write",
            Delivery::Bundled,
            Trust::ConfinedAdapter,
        ),
        (
            "events",
            "notes.events",
            Delivery::Runtime,
            Trust::ConfinedAdapter,
        ),
    ] {
        let mut manifest = base.clone();
        manifest.id = id.into();
        manifest.delivery = delivery;
        manifest.trust = trust;
        manifest.source_digest = if trust == Trust::ConfinedAdapter {
            Some(base.implementation_digest.clone())
        } else {
            None
        };
        manifest.exports = BTreeMap::from([(operation.into(), base.exports[operation].clone())]);
        let digest = binding::validate(manifest.clone(), &contracts)
            .unwrap()
            .digest()
            .to_owned();
        fixture.package.bindings.insert(id.into(), manifest);
        // Fixed test operator approves these exact three placements, not a
        // compiler-produced requirements report.
        fixture.approval.bindings.insert(
            id.into(),
            wodget::boundary::admission::BindingGrant {
                digest,
                delivery,
                trust,
                exports: BTreeMap::from([(operation.into(), approval.exports[operation].clone())]),
            },
        );
        fixture
            .approval
            .actors
            .get_mut("notes")
            .unwrap()
            .get_mut(operation)
            .unwrap()
            .binding = id.into();
        fixture
            .policy
            .providers
            .get_mut(operation)
            .unwrap()
            .configuration
            .as_mut()
            .unwrap()["binding"] = id.into();
    }
    fixture.build["materials"] = serde_json::json!({"notes.write":{"source":"./provider.js","licenses":{"example":"./LICENSE.txt"},"dependencies":[]}});
    fixture.environment["approval_digest"] = format!(
        "{:x}",
        Sha256::digest(
            serde_json::to_vec(&serde_json::to_value(&fixture.approval).unwrap()).unwrap()
        )
    )
    .into();
}
