#[allow(dead_code)]
#[path = "support/assets.rs"]
mod assets;

use serde_json::{Value, json};
use std::collections::BTreeMap;
use wodget::{
    artifacts::Artifacts,
    providers::neutral::{
        Error,
        admission::{self, Inputs},
        build::Plan,
    },
    web::profile::Profile,
};

const SOURCE: &str = r#"app "Inline assets" {layout workspace;
asset red:image from "./red.png";asset same:image from "./red.png";
asset body:font from "./body.ttf" licenses ["./OFL.txt"];
font bodyfont{regular:body;weight:400;style:normal;display:swap;}
style{.sample{font-family:bodyfont;}}
actor main{view{<img src={red} alt="Red"><img src={same} alt="Same"><p class="sample">Synthetic sample</p>}}}"#;

fn compile(target: &str, delivery: Option<&str>) -> Artifacts {
    let linked = assets::link(SOURCE, "module {}").unwrap();
    let policy = assets::policy();
    let inputs = Inputs::parse(r#"{"schema_version":1,"contracts":{},"bindings":{}}"#).unwrap();
    let approval =
        serde_json::from_value(json!({"schema_version":2,"bindings":{},"actors":{}})).unwrap();
    let checked =
        admission::check(&linked.program, &policy, Profile::Uix1, &inputs, &approval).unwrap();
    let mut raw = json!({"schema_version":2,"target":target,"materials":{}});
    if let Some(delivery) = delivery {
        raw["asset_delivery"] = json!(delivery);
    }
    Plan::parse(&raw.to_string())
        .unwrap()
        .emit(&checked, &BTreeMap::new())
        .unwrap()
}

fn decode_base64(input: &str) -> Vec<u8> {
    let mut bits = 0u32;
    let mut count = 0;
    let mut bytes = Vec::new();
    for byte in input.bytes().take_while(|b| *b != b'=') {
        let n = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => panic!("invalid base64"),
        };
        bits = (bits << 6) | u32::from(n);
        count += 6;
        if count >= 8 {
            count -= 8;
            bytes.push((bits >> count) as u8);
        }
    }
    bytes
}

#[test]
fn inline_assets_preserve_checked_identity_and_default_file_artifacts() {
    for target in ["embed", "shared_document", "embed_static"] {
        let default = compile(target, None);
        let files = compile(target, Some("files"));
        assert_eq!(default.files, files.files);
        let inline = compile(target, Some("inline"));
        for name in [
            "assets.json",
            "flow-contract.evidence.json",
            "capabilities.requirements.json",
            "capabilities.bindings.json",
        ] {
            assert_eq!(inline.files[name], files.files[name], "{name}");
        }
        for (path, binary) in &files.binary_files {
            assert_eq!(inline.binary_files[path].bytes(), binary.bytes());
            assert_eq!(inline.binary_files[path].mime(), binary.mime());
        }
        for (path, text) in &files.files {
            if path.starts_with("licenses/") {
                assert_eq!(inline.files[path], *text);
            }
        }
        let module = &inline.files["app.mjs"];
        assert!(!module.contains("const assetBase="));
        assert!(!module.contains("new URL(program.assets[symbol].path,assetBase)"));
        assert!(!module.contains("new URL(asset.path,assetBase)"));
        let raw = module
            .split("const assetUrls=Object.freeze(")
            .nth(1)
            .unwrap()
            .split(");")
            .next()
            .unwrap();
        let urls: BTreeMap<String, String> = serde_json::from_str(raw).unwrap();
        assert_eq!(
            urls.len(),
            files.binary_files.len(),
            "aliases share payload URL"
        );
        for (path, url) in urls {
            let binary = &files.binary_files[&path];
            let prefix = format!("data:{};base64,", binary.mime());
            assert_eq!(
                decode_base64(url.strip_prefix(&prefix).unwrap()),
                binary.bytes()
            );
            if binary.mime().starts_with("font/") {
                assert!(inline.files["app.css"].contains(&url));
            }
        }
        assert!(!inline.files["app.css"].contains("url(\"assets/"));
        inline.manifest().unwrap();
    }
}

#[test]
fn inline_asset_delivery_is_a_closed_build_selection() {
    for invalid in [
        Value::Null,
        json!(true),
        json!("remote"),
        json!({"inline":true}),
    ] {
        let raw = json!({"schema_version":2,"target":"embed_static","materials":{},"asset_delivery":invalid});
        assert_eq!(
            Plan::parse(&raw.to_string()).err(),
            Some(Error::Schema),
            "{invalid}"
        );
    }
    let schema = wodget::providers::neutral::schema::build();
    assert_eq!(
        schema["properties"]["asset_delivery"]["enum"],
        json!(["files", "inline"])
    );
}
