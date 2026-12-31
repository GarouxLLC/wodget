//! Export the fixed local example. A custom source or policy must obtain
//! a separate operator approval and cannot be passed to this example.
use std::{fs, path::PathBuf};
use transfer_runtime::{Deployment, LOADER, PICKER_CSS, Path, SHELL, csp, digest};
use wodget::parser;
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let dir = PathBuf::from(
        std::env::args_os()
            .nth(1)
            .ok_or("expected a new local output directory")?,
    );
    let here = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let helper =
        fs::read(here.join("target/wasm32-unknown-unknown/release/transfer_runtime.wasm"))?;
    let module = digest(&helper);
    let source = parser::parse(include_str!("../../../docs/t2-selection.wodget.txt")).unwrap();
    let policy = include_str!("../../../docs/t2-selection.policy.json");
    let plan = include_str!("../../../docs/t2-selection.plan.json");
    let approval = include_str!("../../../docs/t2-selection.fixture.json");
    let path = Path::WebStatic;
    let (p, image) = Deployment {
        path,
        actor: 0,
        slots: vec!["main".into()],
        module,
    }
    .reviewed_image(&source, policy, plan, approval)
    .unwrap();
    let pins = serde_json::json!({
        "path": path, "module": module, "image": p.image, "shell": p.shell,
        "plan": p.plan, "ir": p.ir, "program": p.program, "csp": p.csp,
        "epoch": 1, "instance": 1, "generation": 1, "session": 1,
        "revision": 1, "namespace": 1
    });
    let html = include_str!("../assets/example.html")
        .replace("CSP_POLICY", csp(path))
        .replace("SSR_CONTENT", &p.ssr(&image).unwrap());
    fs::create_dir(&dir)?;
    for (name, text) in [
        ("index.html", html.as_str()),
        ("bootstrap.mjs", LOADER),
        ("shell.mjs", SHELL),
        ("example.mjs", include_str!("../assets/example.mjs")),
        ("picker.css", PICKER_CSS),
    ] {
        fs::write(dir.join(name), text)?;
    }
    fs::write(dir.join("pins.json"), serde_json::to_vec_pretty(&pins)?)?;
    fs::write(dir.join("helper.wasm"), helper)?;
    fs::write(dir.join("actor.bin"), image)?;
    println!("Exported local selection example to {}", dir.display());
    Ok(())
}
