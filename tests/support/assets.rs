//! Synthetic, decoder-valid local image data and pure asset compilation fixtures.
use std::collections::BTreeMap;
use wodget::{Diagnostic, artifacts::Artifacts, check::Policy, modules, web};

pub const FONT_TOKEN_SOURCE: &str = r#"app "Font tokens"{layout workspace;asset body:font from "./body.ttf";
  font px{regular:body;weight:400;style:normal;display:swap;}
  font face{regular:body;weight:400;style:normal;display:swap;}
  style{:root{--spacing:12px;--negative:-12px;--exponent:1e3px;--fraction:.5px;--color:#face;--family:px,face;}
    .sample{width:var(--spacing);color:var(--color);font-family:var(--family);}}
  actor main{view{<p class="sample">Sample</p>}}}"#;

pub fn png(rgb: [u8; 3]) -> Vec<u8> {
    fn chunk(out: &mut Vec<u8>, tag: &[u8; 4], data: &[u8]) {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let start = out.len();
        out.extend_from_slice(tag);
        out.extend_from_slice(data);
        let mut crc = !0u32;
        for byte in &out[start..] {
            crc ^= u32::from(*byte);
            for _ in 0..8 {
                crc = (crc >> 1) ^ (0xedb88320 & 0u32.wrapping_sub(crc & 1));
            }
        }
        out.extend_from_slice(&(!crc).to_be_bytes());
    }
    let row = [0, rgb[0], rgb[1], rgb[2]];
    let mut deflate = vec![0x78, 0x01, 1, 4, 0, 0xfb, 0xff];
    deflate.extend_from_slice(&row);
    let (mut a, mut b) = (1u32, 0u32);
    for byte in row {
        a = (a + u32::from(byte)) % 65521;
        b = (b + a) % 65521;
    }
    deflate.extend_from_slice(&((b << 16) | a).to_be_bytes());
    let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
    chunk(
        &mut bytes,
        b"IHDR",
        &[0, 0, 0, 1, 0, 0, 0, 1, 8, 2, 0, 0, 0],
    );
    chunk(&mut bytes, b"IDAT", &deflate);
    chunk(&mut bytes, b"IEND", &[]);
    bytes
}

pub fn policy() -> Policy {
    serde_json::from_str(r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]},"other":{"reads":[],"uses":[]}}}"#).unwrap()
}

#[allow(dead_code)] // Shared with browser tests, which pass their own policy.
pub fn compile(app: &str, library: &str) -> Result<Artifacts, Diagnostic> {
    compile_with_policy(app, library, &policy())
}

pub fn compile_with_policy(
    app: &str,
    library: &str,
    policy: &Policy,
) -> Result<Artifacts, Diagnostic> {
    let linked = link(app, library)?;
    Ok(web::emit(
        &linked.check_profile(policy, web::profile::Profile::Uix1)?,
    ))
}

pub fn link(app: &str, library: &str) -> Result<modules::LinkedProgram, Diagnostic> {
    let linked = modules::link(
        "app.ifc",
        &BTreeMap::from([
            ("app.ifc".into(), app.into()),
            ("ui/library.ifc".into(), library.into()),
        ]),
    )?
    .with_asset_snapshots(&BTreeMap::from([
        ("red.png".into(), png([255, 0, 0])),
        ("blue.png".into(), png([0, 0, 255])),
        (
            "synthetic.jpg".into(),
            include_bytes!("../../fixtures/uix-assets/synthetic.jpg").to_vec(),
        ),
        (
            "synthetic.webp".into(),
            include_bytes!("../../fixtures/uix-assets/synthetic.webp").to_vec(),
        ),
        (
            "mono.woff2".into(),
            include_bytes!("../../fixtures/uix-assets/RobotoMono-Regular.woff2").to_vec(),
        ),
        (
            "RobotoMono-LICENSE.txt".into(),
            include_bytes!("../../fixtures/uix-assets/RobotoMono-LICENSE.txt").to_vec(),
        ),
        (
            "body.ttf".into(),
            include_bytes!("../../fixtures/uix-assets/Outfit-Regular.ttf").to_vec(),
        ),
        (
            "OFL.txt".into(),
            include_bytes!("../../fixtures/uix-assets/OFL.txt").to_vec(),
        ),
    ]))?;
    Ok(linked)
}
