//! IO for the fixed synthetic example. The public CLI performs compilation.
use super::fixture::{Fixture, PROVIDER};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Read},
    path::Path,
    process::Command,
};
use wodget::{
    artifacts::{Artifacts, BundleManifest},
    providers::neutral::abi::{Delivery, Trust},
};

fn read_bounded(path: &Path, maximum: usize) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(maximum as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > maximum {
        return Err(io::Error::other("example artifact exceeds bound"));
    }
    Ok(bytes)
}

pub fn compile(compiler: &Path, workspace: &Path, fixture: &Fixture) -> io::Result<Artifacts> {
    fs::create_dir_all(workspace)?;
    let inputs = workspace.join("inputs");
    let output = workspace.join("compiled");
    Artifacts {
        files: fixture.files(),
        ..Artifacts::default()
    }
    .write_to(&inputs)?;
    let args = [
        "--root".into(),
        inputs.as_os_str().to_owned(),
        "--target-profile=web-uix-1".into(),
        "providers-compile".into(),
        "--experimental".into(),
        inputs.join("app.wodget").into_os_string(),
        inputs.join("policy.json").into_os_string(),
        inputs.join("package.json").into_os_string(),
        inputs.join("fixture-approval.json").into_os_string(),
        inputs.join("build.json").into_os_string(),
        inputs.as_os_str().to_owned(),
        output.as_os_str().to_owned(),
    ];
    let result = Command::new(compiler).args(&args).output()?;
    if !result.status.success() {
        return Err(io::Error::other(format!(
            "example CLI compilation failed:\n{}",
            String::from_utf8_lossy(&result.stderr)
        )));
    }
    // Read back only the validated, digest-matched text entries of the bundle
    // just produced by the CLI. This example has no binary assets.
    let manifest: BundleManifest =
        serde_json::from_slice(&read_bounded(&output.join("bundle.json"), 4 * 1024 * 1024)?)
            .map_err(io::Error::other)?;
    manifest.validate().map_err(io::Error::other)?;
    let mut artifacts = Artifacts::default();
    let mut total = 0usize;
    for entry in manifest.entries {
        total = total
            .checked_add(entry.bytes)
            .ok_or_else(|| io::Error::other("artifact total overflow"))?;
        if total > 128 * 1024 * 1024 {
            return Err(io::Error::other("example bundle exceeds 128 MiB"));
        }
        let bytes = read_bounded(&output.join(&entry.path), entry.bytes)?;
        if bytes.len() != entry.bytes || format!("{:x}", Sha256::digest(&bytes)) != entry.sha256 {
            return Err(io::Error::other("example artifact digest mismatch"));
        }
        artifacts.files.insert(
            entry.path,
            String::from_utf8(bytes).map_err(io::Error::other)?,
        );
    }
    Ok(artifacts)
}

/// The expected environment comes from the fixed operator fixture, never from
/// the compiled module's self-reported approval identity.
pub fn install_host(
    artifacts: &mut Artifacts,
    fixture: &Fixture,
    origin: &str,
    session_bound: bool,
) {
    let bindings: Vec<_> = fixture
        .package
        .bindings
        .iter()
        .filter(|(_, manifest)| manifest.delivery == Delivery::Runtime)
        .map(|(id, manifest)| {
            let implementation = match manifest.trust {
                Trust::TrustedHost => format!("factory:{PROVIDER}"),
                Trust::ConfinedAdapter => {
                    format!("source:{}", serde_json::to_string(PROVIDER).unwrap())
                }
                Trust::ConfinedWasm => {
                    unreachable!(
                        "confined_wasm is hosted by the WASM backend, not the SES provider-neutral driver"
                    )
                }
            };
            format!(
                "{}:{{implementation_digest:approved.implementation_digest,{implementation}}}",
                serde_json::to_string(id).unwrap()
            )
        })
        .collect();
    let binding = format!("{{{}}}", bindings.join(","));
    artifacts.files.insert("index.html".into(),format!(r#"<!doctype html>
<html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<meta http-equiv="Content-Security-Policy" content="default-src 'none';script-src 'self' 'unsafe-eval';style-src 'self';connect-src {origin};img-src 'self';font-src 'self';base-uri 'none';form-action 'none'">
<title>Portable provider example</title><link rel="stylesheet" href="./app.css"></head>
<body><header class="lab-example"><p>Synthetic local notes — {:?} / {:?}</p><button id="lab-mount">Mount</button> <button id="lab-dispose">Dispose</button> <button id="lab-session"{}>Change session</button><p id="lab-status" role="status">Starting</p></header>
<main id="app"></main><script src="./ses.js"></script><script src="./app.js"></script></body></html>"#,fixture.delivery,fixture.trust,if session_bound{""}else{" disabled"}));
    artifacts.files.get_mut("app.css").unwrap().push_str("\n.lab-example{font:14px system-ui,sans-serif;padding:12px 24px;background:#edf3f6;color:#173048}.lab-example button{padding:6px 10px}\n");
    artifacts.files.insert("app.js".into(),format!(r#"'use strict';
lockdown();
globalThis.notesHostReady=(async()=>{{
 const approved={},bindings={binding},sessionBound={session_bound};
 const module=await import('./app.mjs'),root=document.getElementById('app'),status=document.getElementById('lab-status');
 const listeners=new Set();let generation=1,mounted=null,controller=null,busy=false;
 let snapshot={{principal:'synthetic-user',tenant:null,generation:String(generation),status:'active'}};
 const session=sessionBound?{{read:()=>snapshot,subscribe:notify=>{{listeners.add(notify);return {{dispose:()=>listeners.delete(notify)}};}}}}:null;
 async function start(){{
   if(busy)return;busy=true;const next=new AbortController();controller=next;
   try{{if(mounted)mounted.dispose();mounted=null;mounted=await module.mount(root,{{bindings,plans:approved.plans,session,signal:next.signal,approved_environment:{{approval_digest:approved.approval_digest}}}});status.textContent=sessionBound?'Mounted: session '+generation:'Mounted: anonymous';}}
   catch(error){{if(next.signal.aborted){{status.textContent='Disposed';return;}}status.textContent='Mount rejected';throw error;}}finally{{busy=false;}}
 }}
 document.getElementById('lab-mount').onclick=()=>{{void start().catch(()=>{{}});}};
 document.getElementById('lab-dispose').onclick=()=>{{if(controller)controller.abort();if(mounted)mounted.dispose();mounted=null;status.textContent='Disposed';}};
 document.getElementById('lab-session').onclick=()=>{{snapshot={{...snapshot,generation:String(++generation)}};for(const notify of [...listeners])notify(snapshot);status.textContent='Session changed; old mount retired';}};
 await start();
}})();
"#,fixture.environment));
}
