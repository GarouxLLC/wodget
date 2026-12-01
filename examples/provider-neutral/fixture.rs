//! Fixed synthetic provider/operator fixture. This is not an approval generator
//! for arbitrary applications: the operations, actor and grants are fixed here.
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use wodget::{
    boundary::admission as boundary,
    check::Policy,
    providers::neutral::{
        abi::{Delivery, Trust},
        admission::Package,
        binding::{self, Manifest},
        contract::{self, Contract, Limits},
        plans,
    },
};

pub const APP: &str = include_str!("app.wodget");
pub const TYPES: &str = include_str!("types.wodget");
pub const PROVIDER: &str = include_str!("provider.js");
pub const LICENSE: &str = include_str!("LICENSE.txt");

fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub struct Fixture {
    pub package: Package,
    pub approval: boundary::Policy,
    pub policy: Policy,
    pub build: Value,
    pub environment: Value,
    pub delivery: Delivery,
    pub trust: Trust,
}

impl Fixture {
    pub fn new(origin: &str, delivery: Delivery, trust: Trust) -> Self {
        // The example can only approve its own loopback service, never a remote
        // production destination. Runtime host-plan validation checks the port.
        assert!(
            origin.starts_with("http://127.0.0.1:")
                && origin[17..].bytes().all(|b| b.is_ascii_digit())
        );
        let invocation = json!({"schema_version":1,"family":"invocation","audience":"current_invocation","destination":"host:invocation"});
        let session = json!({"schema_version":1,"family":"session","audience":"current_invocation","destination":"host:session"});
        let invocation_digest = hash(&serde_json::to_vec(&invocation).unwrap());
        let session_digest = hash(&serde_json::to_vec(&session).unwrap());
        let mut host_plans = BTreeMap::from([
            (invocation_digest.clone(), invocation),
            (session_digest.clone(), session),
        ]);
        let mut operations = serde_json::Map::new();
        let mut exports = serde_json::Map::new();
        let mut operator_exports = serde_json::Map::new();
        let mut policy_operations = serde_json::Map::new();
        let mut policy_providers = serde_json::Map::new();
        let mut uses = serde_json::Map::new();
        for (name, kind, input, output, language_input, language_output) in [
            (
                "list_notes",
                "query",
                json!({"kind":"text"}),
                json!({"kind":"list","item":{"kind":"named","name":"types.wodget::Note"}}),
                "text",
                "list<types.wodget::Note>",
            ),
            (
                "save_note",
                "mutation",
                json!({"kind":"named","name":"types.wodget::SaveInput"}),
                json!({"kind":"named","name":"types.wodget::Note"}),
                "types.wodget::SaveInput",
                "types.wodget::Note",
            ),
            (
                "events",
                "stream",
                json!({"kind":"text"}),
                json!({"kind":"text"}),
                "text",
                "text",
            ),
        ] {
            let transport = json!({"schema_version":1,"family":"transport","audience":"synthetic-notes","destination":origin,"transport":{
                "origin":origin,"path":[{"kind":"literal","value":if name=="events"{"events"}else{"notes"}}],
                "query":if name=="list_notes"{json!({"prefix":1024})}else{json!({})},"method":if name=="save_note"{"POST"}else{"GET"},
                "headers":{},"credential_headers":{},"credentials":"omit","request_bytes":65536,"response_bytes":65536,"deadline_ms":20000,
                "stream":if name=="events"{json!({"abi":"pn_stream1","chunk_bytes":4096,"chunks":4096,"staging_bytes":65536})}else{Value::Null},
                "evaluator":{"schema_version":1,"rules":[
                    {"status":200,"body_sha256":null,"headers":{},"verdict":"applied","completion":if name=="events"{json!({"tag":"end"})}else{json!({"tag":"ok","variant":null})}},
                    {"status":400,"body_sha256":hash(b"invalid note"),"headers":{},"verdict":"not_applied","completion":{"tag":"failed","code":"denied"}}
                ]}
            }});
            let transport = plans::parse(&transport.to_string()).unwrap();
            let transport_digest = transport.digest().to_string();
            host_plans.insert(
                transport_digest.clone(),
                serde_json::to_value(transport.plan()).unwrap(),
            );
            let port = |id, direction, family, schema| json!({"id":id,"direction":direction,"family":family,"schema":schema});
            let ports = vec![
                port("pn.identity", "ingress", "identity", json!({"kind":"text"})),
                port(
                    "pn.completion",
                    "ingress",
                    "completion",
                    json!({"kind":"bool"}),
                ),
                port("pn.session", "ingress", "session", json!({"kind":"bool"})),
                port("request", "egress", "transport", json!({"kind":"text"})),
                port("response", "ingress", "transport", json!({"kind":"text"})),
            ];
            let grant = |direction, family, audience, destination, digest| json!({"direction":direction,"family":family,"audience":audience,"destination":destination,"plan_digest":digest});
            let grants = json!({
                "pn.identity":grant("ingress","identity","current_invocation","host:invocation",&invocation_digest),
                "pn.completion":grant("ingress","completion","current_invocation","host:invocation",&invocation_digest),
                "pn.session":grant("ingress","session","current_invocation","host:session",&session_digest),
                "request":grant("egress","transport","synthetic-notes",origin,&transport_digest),
                "response":grant("ingress","transport","synthetic-notes",origin,&transport_digest)
            });
            operations.insert(name.into(),json!({"kind":kind,"input":input,"output":output,"ports":ports,"limits":Limits::default(),"errors":"host_failure1","retry":"no_automatic_retry"}));
            exports.insert(
                name.into(),
                json!({"contract_digest":"","operation":name,"ports":grants}),
            );
            operator_exports.insert(name.into(),json!({"contract_digest":"","operation":name,"kind":kind,"limits":Limits::default(),"ports":grants}));
            let language_type = |name: &str| match name {
                "text" => json!("text"),
                "list<types.wodget::Note>" => json!({"list":{"record":"types.wodget::Note"}}),
                name => json!({"record":name}),
            };
            policy_operations.insert(name.into(),json!({"kind":kind,"input":language_type(language_input),"output":language_type(language_output),"binding":name}));
            policy_providers.insert(name.into(),json!({"transport":"neutral","configuration":{"binding":"notes.service","export":name}}));
            uses.insert(
                name.into(),
                json!({"binding":"notes.service","export":name}),
            );
        }
        let raw: Contract = serde_json::from_value(json!({"schema_version":1,"abi":"pn2","codec":"pn_value1","schemas":{
            "types.wodget::Note":{"kind":"record","fields":{"id":{"kind":"text"},"body":{"kind":"text"}}},
            "types.wodget::SaveInput":{"kind":"record","fields":{"body":{"kind":"text"}}}
        },"operations":operations})).unwrap();
        let contract = contract::validate(raw.clone()).unwrap();
        let contract_digest = contract.digest();
        for export in exports.values_mut().chain(operator_exports.values_mut()) {
            export["contract_digest"] = contract_digest.clone().into();
        }
        let source_digest = hash(PROVIDER.as_bytes());
        let manifest: Manifest = serde_json::from_value(json!({"schema_version":1,"id":"notes.service","abi":"pn2","codec":"pn_value1","delivery":delivery,"trust":trust,"instance_scope":"invocation","implementation_digest":source_digest,"source_digest":if delivery==Delivery::Bundled||trust==Trust::ConfinedAdapter{Some(&source_digest)}else{None},"configuration":{"contract_digest":contract_digest,"schema":{"kind":"bool"},"custody":"browser","value":{"tag":"bool","value":false}},"exports":exports})).unwrap();
        let binding = binding::validate(
            manifest.clone(),
            &BTreeMap::from([(contract_digest.clone(), contract)]),
        )
        .unwrap();
        // Explicit operator fixture: the only actor, operations, ports, plans,
        // trust and limits above are selected here before application admission.
        let approval: boundary::Policy = serde_json::from_value(json!({"schema_version":2,"bindings":{"notes.service":{"digest":binding.digest(),"delivery":delivery,"trust":trust,"exports":operator_exports}},"actors":{"notes":uses}})).unwrap();
        let policy: Policy = serde_json::from_value(json!({"schema_version":3,"data":{},"capabilities":{},"records":{"types.wodget::Note":{"id":"text","body":"text"},"types.wodget::SaveInput":{"body":"text"}},"actors":{"notes":{"reads":[],"uses":["list_notes","save_note","events"]}},"operations":policy_operations,"providers":policy_providers})).unwrap();
        let materials = if delivery == Delivery::Bundled {
            json!({"notes.service":{"source":"./provider.js","licenses":{"example":"./LICENSE.txt"},"dependencies":[]}})
        } else {
            json!({})
        };
        let environment = json!({"approval_digest":hash(&serde_json::to_vec(&serde_json::to_value(&approval).unwrap()).unwrap()),"implementation_digest":source_digest,"plans":host_plans});
        Self {
            package: Package {
                schema_version: 1,
                contracts: BTreeMap::from([(contract_digest, raw)]),
                bindings: BTreeMap::from([("notes.service".into(), manifest)]),
            },
            approval,
            policy,
            build: json!({"schema_version":2,"target":"embed","materials":materials}),
            environment,
            delivery,
            trust,
        }
    }

    pub fn files(&self) -> BTreeMap<String, String> {
        let json = |value| serde_json::to_string_pretty(&value).unwrap() + "\n";
        BTreeMap::from([
            ("app.wodget".into(), APP.into()),
            ("types.wodget".into(), TYPES.into()),
            ("provider.js".into(), PROVIDER.into()),
            ("LICENSE.txt".into(), LICENSE.into()),
            (
                "policy.json".into(),
                json(serde_json::to_value(&self.policy).unwrap()),
            ),
            (
                "package.json".into(),
                json(serde_json::to_value(&self.package).unwrap()),
            ),
            (
                "fixture-approval.json".into(),
                json(serde_json::to_value(&self.approval).unwrap()),
            ),
            ("build.json".into(), json(self.build.clone())),
            (
                "expected-environment.json".into(),
                json(self.environment.clone()),
            ),
        ])
    }
}
