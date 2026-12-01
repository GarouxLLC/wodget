use serde_json::{Value, json};
use std::collections::BTreeMap;
use wodget::{
    artifacts::Artifacts,
    boundary::{admission as boundary, relay},
    check, parser,
    providers::neutral::admission::{self, Inputs, Package},
    web,
};

pub const SHARED: &str = r#"app "Shared relay" {layout workspace;
 data board {message:text="initial";}
 capability publish writes board.message;
 actor writer {uses publish;action save(){invoke publish("updated");}view{<button class="save" on:click={save()}>Save</button>}}
 actor reader {reads board;view{<p class="value">{board.message}</p>}}
}"#;

pub fn shared() -> (check::Policy, boundary::Policy) {
    let policy=serde_json::from_value(json!({"schema_version":3,"data":{"board":{"fields":{"message":"text"}}},"capabilities":{"publish":{"store":"board","field":"message"}},"actors":{"writer":{"reads":[],"uses":["publish"]},"reader":{"reads":["board"],"uses":[]}}})).unwrap();
    let approval=serde_json::from_value(json!({"schema_version":2,"bindings":{},"actors":{},"relays":[{"location":{"kind":"shared_field","store":"board","field":"message"},"writers":[endpoint("writer","shared_write","publish")],"readers":[endpoint("reader","shared_read","board.message")]}]})).unwrap();
    (policy, approval)
}
pub fn endpoint(actor: &str, port: &str, name: &str) -> Value {
    json!({"endpoint":{"actor":actor,"port":port,"name":name}})
}

pub const PREFERENCES: &str = r#"app "Preference relay" {layout workspace;record Empty {} record Saved {value:option<text>;}
 capability read query(Empty)->Saved;capability write mutation(text)->Saved;
 actor writer {uses write;action save(){await write("updated");}view{<button class="save" on:click={save()}>Save</button>}}
 actor reader {uses read;resource row:Saved=read(Empty {});action reload(){refresh row;}view{<button class="reload" on:click={reload()}>Reload</button><p class="value">{value_or(value_or(row.data,Saved{value:null}).value,"empty")}</p>}}
}"#;
pub fn preferences() -> (check::Policy, boundary::Policy) {
    let provider = |adapter| json!({"transport":"host","adapter":adapter,"configuration":{"namespace":"pn-relay","session":"workspace","key":"view","version":1,"scope":"application","max_bytes":4096}});
    let policy:check::Policy=serde_json::from_value(json!({"schema_version":3,"records":{"Empty":{},"Saved":{"value":{"option":"text"}}},"data":{},"capabilities":{},"actors":{"writer":{"reads":[],"uses":["write"]},"reader":{"reads":[],"uses":["read"]}},"operations":{"read":{"kind":"query","input":{"record":"Empty"},"output":{"record":"Saved"},"binding":"read"},"write":{"kind":"mutation","input":"text","output":{"record":"Saved"},"binding":"write"}},"providers":{"read":provider("preference_read"),"write":provider("preference_write")}})).unwrap();
    // Independent fixture approval pins the storage shape, not generated requirements.
    let schemas = json!({"output":{"record":"Saved"},"records":{"Saved":{"value":{"option":"text"}}},"unions":{},"scalars":{}});
    use sha2::{Digest, Sha256};
    let digest = format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&schemas).unwrap())
    );
    let approval=serde_json::from_value(json!({"schema_version":2,"bindings":{},"actors":{},"relays":[{"location":{"kind":"application_preference","namespace":"pn-relay","session":"workspace","key":"view","version":1,"output":{"record":"Saved"},"schema_digest":digest},"writers":[endpoint("writer","preference_write","write")],"readers":[endpoint("reader","preference_read","read")]}]})).unwrap();
    (policy, approval)
}

pub fn compile(
    source: &str,
    policy: &check::Policy,
    approval: &boundary::Policy,
) -> Result<Artifacts, wodget::Diagnostic> {
    let inputs = Inputs::validate(Package {
        schema_version: 1,
        contracts: BTreeMap::new(),
        bindings: BTreeMap::new(),
    })
    .unwrap();
    let program = parser::parse(source)?;
    let checked = admission::check(
        &program,
        policy,
        web::profile::Profile::Uix1,
        &inputs,
        approval,
    )?;
    web::embed::emit(&checked)
}

pub fn scope_collision() -> (String, check::Policy, boundary::Policy) {
    let (mut policy, mut approval) = preferences();
    let actor = policy.actors.remove("writer").unwrap();
    policy.actors.insert("application".into(), actor);
    let config = policy
        .providers
        .get_mut("write")
        .unwrap()
        .configuration
        .as_mut()
        .unwrap();
    config["scope"] = "actor".into();
    approval.relays[0].writers.clear();
    let source = PREFERENCES
        .replace(
            "actor writer {uses write;",
            r#"actor application {uses write;state secret:text="synthetic secret";"#,
        )
        .replace(r#"write("updated")"#, "write(secret)");
    (source, policy, approval)
}

pub fn required(out: &Artifacts) -> Vec<relay::Requirement> {
    serde_json::from_str::<boundary::Requirements>(&out.files["capabilities.requirements.json"])
        .unwrap()
        .relays
}
