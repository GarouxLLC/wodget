//! Browser correspondence for the exact synthetic formal corpus sources.
//! A violating fixture is intentionally compiled without its forbid contract
//! so its concrete effect can be observed. This does not bypass any checker.
use serde_json::Value;
use std::collections::BTreeMap;
use wodget::{check, modules, web};

fn output(id: &str, notes: &str) -> wodget::artifacts::Artifacts {
    let corpus: Value = serde_json::from_str(include_str!(
        "../../fixtures/verification/flow-kernel/corpus.json"
    ))
    .unwrap();
    let case = corpus["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == id)
        .unwrap();
    let sources: BTreeMap<String, String> =
        serde_json::from_value(case["sources"].clone()).unwrap();
    let linked = modules::link(case["entry"].as_str().unwrap(), &sources).unwrap();
    let policy = serde_json::from_value(case["policy"].clone()).unwrap();
    let checked =
        check::check_profile(&linked.program, &policy, web::profile::Profile::Uix1).unwrap();
    let mut artifacts = web::emit(&checked);
    let js = artifacts.files.get_mut("app.js").unwrap();
    let marker = "try{\n for(const d of Object.values(program.data))";
    assert_eq!(js.matches(marker).count(), 1);
    let delivery =
        serde_json::json!({"name":"","notes":notes,"contact":null,"tags":[]}).to_string();
    *js=js.replacen(marker,&format!(r#"
globalThis.formalBrowser={{deliveries:0,copies:[]}};
const fixtureFetch=window.fetch;window.fetch=async(url,init)=>{{
 if(url==='/demo-api/read_customer'){{formalBrowser.deliveries++;return new Response(JSON.stringify({delivery}),{{status:200,headers:{{'Content-Type':'application/json'}}}});}}
 if(url==='/demo-api/ticket_feed')return new Response('',{{status:200,headers:{{'Content-Type':'application/x-ndjson'}}}});
 return fixtureFetch(url,init);
}};
Object.defineProperty(navigator,'clipboard',{{configurable:true,value:{{writeText(text){{formalBrowser.copies.push({{text,active:navigator.userActivation.isActive}});return Promise.resolve();}}}}}});
{marker}"#),1);
    artifacts
}
const SETUP: &str = r#"
const pause=ms=>new Promise(r=>setTimeout(r,ms)),wait=async f=>{for(let i=0;i<200;i++){if(f())return;await pause(15);}throw Error('formal corpus browser timeout: '+f);};
await wait(()=>document.documentElement.dataset.ready==='true'&&formalBrowser.deliveries===1);
await pause(60);
const button=text=>[...document.querySelectorAll('[data-compartment=Editor] button')].find(b=>b.textContent===text);
"#;

#[test]
#[ignore = "requires real Chromium and local synthetic capability IO"]
fn formal_corpus_capability_delivery_controls_native_activation() {
    for variant in ["flow", "separate"] {
        for notes in ["x", ""] {
            let copy = variant == "flow" && notes == "x";
            super::run_browser(
                output(&format!("focus-activation-{variant}"), notes),
                &format!(
                    r#"{SETUP}
button('Go').click();await wait(()=>document.activeElement===button({focused:?}));
document.documentElement.dataset.testKey='Enter';await wait(()=>!document.documentElement.dataset.testKey);await pause(50);
expect(formalBrowser.copies.length==={count},'capability delivery determines whether constant clipboard invocation occurs');
expect(formalBrowser.copies.every(c=>c.text==='fixed'&&c.active),'constant argument and native user activation');
expect(!document.querySelector('[data-runtime-error]'),'no runtime failure');
"#,
                    focused = if copy { "Copy fixed" } else { "Other" },
                    count = usize::from(copy)
                ),
            );
        }
    }
}

#[test]
#[ignore = "requires real Chromium and local synthetic capability IO"]
fn formal_corpus_capability_delivery_controls_reference_eligibility() {
    for variant in ["flow", "separate"] {
        for notes in ["x", ""] {
            let succeeds = variant == "flow" && notes == "x";
            super::run_browser(
                output(&format!("reference-eligibility-{variant}"), notes),
                &format!(
                    r#"{SETUP}
button('Go').click();await pause(100);
expect(program.data.drafts.fields.body.value==={expected:?},'capability-dependent target mounting determines typed focus reply and write');
expect(!document.querySelector('[data-runtime-error]'),'no runtime failure');
"#,
                    expected = if succeeds { "fixed" } else { "" }
                ),
            );
        }
    }
}
