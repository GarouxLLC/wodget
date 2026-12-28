//! Command-line driver: runs the compiler, writes the assembled site, and
//! serves a built site for local preview.

mod serve;

use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use wodget::wasm::{ActorIsolationMode, WasmManifest};
use wodget_site::flow;
use wodget_site::playground;
use wodget_site::repo::Repo;
use wodget_site::site::{
    self, AppBundle, DEMOS, Demo, GALLERY_DEMOS, Options, PrerenderedRoute, WasmRuntimes,
};

const USAGE: &str = "Usage:
  wodget-site build REPOSITORY_ROOT OUTPUT_DIRECTORY --compiler=PATH --wasm=PATH [--runtime-dir=PATH] [--repository=https://HOST/OWNER/REPO] [--revision=main] [--base=/]
  wodget-site serve OUTPUT_DIRECTORY PORT

build assembles the Wodget website. --compiler is a built compiler binary
(for example target/debug/wodget); --wasm is the browser compiler,
crates/wodget-wasm built for wasm32-wasip1; --runtime-dir optionally locates
prebuilt actor_wasm_runtime.wasm and fetch_broker_wasm.wasm (otherwise
discovered under crates/*/target/wasm32-wasip1/release/).
OUTPUT_DIRECTORY must be absent, empty, or a previous output of this command,
which is replaced.
serve previews a built site on 127.0.0.1 only.";

/// Upper bound on the compiled site app bundle read back from the compiler.
const BUNDLE_BYTES: usize = 64 * 1024 * 1024;

struct Arguments {
    root: PathBuf,
    out: PathBuf,
    compiler: PathBuf,
    wasm: PathBuf,
    runtime_dir: Option<PathBuf>,
    options: Options,
}

enum Request {
    Build(Arguments),
    Serve(PathBuf, u16),
}

fn request() -> Result<Request, String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let [command, directory, port] = args.as_slice()
        && command == "serve"
    {
        let port = port
            .parse()
            .map_err(|_| format!("invalid port {port}\n\n{USAGE}"))?;
        return Ok(Request::Serve(PathBuf::from(directory), port));
    }
    arguments().map(Request::Build)
}

fn arguments() -> Result<Arguments, String> {
    let mut positional = Vec::new();
    let mut compiler = None;
    let mut wasm = None;
    let mut runtime_dir = None;
    let mut options = Options {
        repository: None,
        revision: "main".into(),
        base: "/".into(),
    };
    for argument in std::env::args().skip(1) {
        if let Some(value) = argument.strip_prefix("--compiler=") {
            compiler = Some(PathBuf::from(value));
        } else if let Some(value) = argument.strip_prefix("--wasm=") {
            wasm = Some(PathBuf::from(value));
        } else if let Some(value) = argument.strip_prefix("--runtime-dir=") {
            runtime_dir = Some(PathBuf::from(value));
        } else if let Some(value) = argument.strip_prefix("--repository=") {
            options.repository = Some(value.to_owned());
        } else if let Some(value) = argument.strip_prefix("--revision=") {
            options.revision = value.to_owned();
        } else if let Some(value) = argument.strip_prefix("--base=") {
            options.base = value.to_owned();
        } else if argument.starts_with("--") {
            return Err(format!("unknown option {argument}\n\n{USAGE}"));
        } else {
            positional.push(argument);
        }
    }
    let [command, root, out] = positional.as_slice() else {
        return Err(USAGE.into());
    };
    if command != "build" {
        return Err(USAGE.into());
    }
    let compiler = compiler.ok_or_else(|| format!("--compiler=PATH is required\n\n{USAGE}"))?;
    let wasm = wasm.ok_or_else(|| format!("--wasm=PATH is required\n\n{USAGE}"))?;
    let absolute = |p: &Path| std::path::absolute(p).map_err(|e| format!("{}: {e}", p.display()));
    let runtime_dir = runtime_dir.as_deref().map(absolute).transpose()?;
    Ok(Arguments {
        root: absolute(Path::new(root))?,
        out: absolute(Path::new(out))?,
        compiler: absolute(&compiler)?,
        wasm: absolute(&wasm)?,
        runtime_dir,
        options,
    })
}

/// Bundle entries the host page loads from the WASM-compiled site app:
/// the manifest-declared portable WIR file(s) (`actor-0..N-1.wir` in
/// `per_actor` mode or `app.wir` in `shared` mode), its stylesheet, the
/// tree-shaken ES module DOM shell, optional streaming swap helper, declared
/// assets such as fonts, and their licenses. `manifest.json` is published
/// alongside them; shared runtime `.wasm` binaries (published once under
/// `runtime/`) and inspection artifacts such as `modules.json` are omitted.
fn published(path: &str, declared_wir: &BTreeSet<String>) -> bool {
    declared_wir.contains(path)
        || matches!(path, "app.css" | "dom-shell.mjs" | "stream-swap.mjs")
        || path.starts_with("licenses/")
        || path.starts_with("assets/")
}

/// Read back the digest-checked runtime entries of the WASM bundle just produced
/// and prerender every static app route for instant FCP + in-place hydration.
fn read_bundle(directory: &Path, base: &str) -> Result<AppBundle, String> {
    let manifest_bytes = fs::read(directory.join("manifest.json"))
        .map_err(|e| format!("compiled app has no manifest.json: {e}"))?;
    let manifest: WasmManifest = serde_json::from_slice(&manifest_bytes)
        .map_err(|e| format!("invalid manifest.json: {e}"))?;
    for forbidden in ["app.js", "ses.js"] {
        if manifest.artifacts.contains_key(forbidden) || directory.join(forbidden).exists() {
            return Err(format!(
                "compiled WASM app bundle unexpectedly contains {forbidden}"
            ));
        }
    }
    if manifest.actor_isolation == Some(ActorIsolationMode::PerActor)
        && (manifest.artifacts.contains_key("app.wir") || directory.join("app.wir").exists())
    {
        return Err("per_actor WASM app bundle unexpectedly contains aggregate app.wir".into());
    }
    let declared_wir = site::declared_wir_paths(&manifest)?;
    let declared_wir_set: BTreeSet<String> = declared_wir.iter().cloned().collect();
    for required in ["app.css", "dom-shell.mjs"] {
        if !manifest.artifacts.contains_key(required) {
            return Err(format!("compiled app bundle has no {required}"));
        }
    }
    for wir in &declared_wir {
        if !manifest.artifacts.contains_key(wir) {
            return Err(format!(
                "compiled app bundle manifest has no digest for {wir}"
            ));
        }
    }
    if let Some(modules) = manifest.runtime.actor_modules.as_deref() {
        for module in modules {
            if !site::is_valid_sha256_hex(&module.sha256) {
                return Err(format!(
                    "compiled app actor_module `{}` has invalid sha256 digest",
                    module.actor_name
                ));
            }
        }
    }
    let entries: Vec<_> = manifest
        .artifacts
        .iter()
        .filter(|(path, _)| published(path, &declared_wir_set))
        .collect();
    let total: usize = manifest_bytes.len() + entries.iter().map(|(_, d)| d.bytes).sum::<usize>();
    if total > BUNDLE_BYTES {
        return Err(format!(
            "published app files are {:.1} MiB, over the 64 MiB limit",
            total as f64 / 1048576.0
        ));
    }
    let mut files = BTreeMap::new();
    for (rel_path, digest) in entries {
        let path = rel_path
            .split('/')
            .fold(directory.to_path_buf(), |p, s| p.join(s));
        let bytes = fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        if bytes.len() != digest.bytes || format!("{:x}", Sha256::digest(&bytes)) != digest.sha256 {
            return Err(format!(
                "compiled app entry {rel_path} does not match manifest.json"
            ));
        }
        files.insert(rel_path.clone(), bytes);
    }
    files.insert("manifest.json".to_owned(), manifest_bytes);
    let prerendered = prerender_app_routes(directory, base)?;
    Ok(AppBundle {
        files,
        runtime_profile: manifest.runtime_profile,
        prerendered,
    })
}

/// Build-time SSR prerendering for every static app host route of wodget.dev
/// (`index.html`, `playground.html`, `component/<key>.html`).
fn prerender_app_routes(
    directory: &Path,
    base: &str,
) -> Result<BTreeMap<String, PrerenderedRoute>, String> {
    let ssr_bundle = wodget_ssr::SsrBundle::load_from_dir(directory)
        .map_err(|e| format!("failed to load compiled site app for SSR prerendering: {e}"))?;
    let mut routes: Vec<(String, String)> = vec![
        ("index.html".to_owned(), base.to_owned()),
        ("playground.html".to_owned(), format!("{base}playground")),
    ];
    for entry in wodget_site::components::ENTRIES {
        let output = format!("component/{}.html", entry.key);
        let url_path = format!("{base}component/{}", entry.key);
        routes.push((output, url_path));
    }
    let mut out = BTreeMap::new();
    for (output, url_path) in routes {
        let req = wodget_ssr::SsrRequest::new(&url_path, "").with_dom_prefix("wm-site");
        let page = wodget_ssr::prerender_route(&ssr_bundle, &req)
            .map_err(|e| format!("failed to prerender {output} ({url_path}): {e}"))?;
        out.insert(
            output,
            PrerenderedRoute {
                dom_prefix: page.dom_prefix,
                root_html: page.root_html,
                replay_json: page.replay_json,
                per_actor_replay_json: page.per_actor_replay_json,
            },
        );
    }
    Ok(out)
}

fn read_wasm_module(path: &Path, label: &str, hint: &str) -> Result<Vec<u8>, String> {
    let bytes = fs::read(path).map_err(|e| {
        format!(
            "missing {label} at {} ({e}).\nBuild the WebAssembly runtimes or pass --runtime-dir=PATH:\n{hint}",
            path.display()
        )
    })?;
    if !bytes.starts_with(b"\0asm") {
        return Err(format!("{} is not a WebAssembly module", path.display()));
    }
    Ok(bytes)
}

const RUNTIME_BUILD_HINT: &str = "  cargo build --locked --release --target wasm32-wasip1 --manifest-path crates/actor-wasm-runtime/Cargo.toml
  cargo build --locked --release --target wasm32-wasip1 --manifest-path crates/fetch-broker-wasm/Cargo.toml";

/// Load the shared WebAssembly runtime modules from `--runtime-dir` or
/// auto-discover them under `crates/*/target/wasm32-wasip1/release/`.
fn load_runtimes(root: &Path, runtime_dir: Option<&Path>) -> Result<WasmRuntimes, String> {
    let (actor_path, broker_path) = match runtime_dir {
        Some(dir) => (
            dir.join("actor_wasm_runtime.wasm"),
            dir.join("fetch_broker_wasm.wasm"),
        ),
        None => {
            let actor_rel = root.join("crates/actor-wasm-runtime/target/wasm32-wasip1/release");
            let broker_rel = root.join("crates/fetch-broker-wasm/target/wasm32-wasip1/release");
            (
                actor_rel.join("actor_wasm_runtime.wasm"),
                broker_rel.join("fetch_broker_wasm.wasm"),
            )
        }
    };
    Ok(WasmRuntimes {
        actor: read_wasm_module(&actor_path, "actor_wasm_runtime.wasm", RUNTIME_BUILD_HINT)?,
        broker: read_wasm_module(&broker_path, "fetch_broker_wasm.wasm", RUNTIME_BUILD_HINT)?,
    })
}

/// Point a compiled `play/*` demo's `manifest.json` runtime URLs to the shared
/// site `{base}runtime/` binaries instead of duplicating `.wasm` files per demo.
fn point_demo_to_shared_runtime(destination: &Path, base: &str, name: &str) -> Result<(), String> {
    for required in ["index.html", "dom-shell.mjs", "manifest.json"] {
        if !destination.join(required).is_file() {
            return Err(format!("compile-wasm wrote no {required} for play/{name}"));
        }
    }
    for forbidden in ["app.js", "ses.js"] {
        if destination.join(forbidden).exists() {
            return Err(format!(
                "compile-wasm unexpectedly wrote {forbidden} for play/{name}"
            ));
        }
    }
    let manifest_path = destination.join("manifest.json");
    let manifest_bytes =
        fs::read(&manifest_path).map_err(|e| format!("{}: {e}", manifest_path.display()))?;
    let mut manifest: WasmManifest = serde_json::from_slice(&manifest_bytes)
        .map_err(|e| format!("{}: {e}", manifest_path.display()))?;
    if manifest.actor_isolation == Some(ActorIsolationMode::PerActor)
        && destination.join("app.wir").exists()
    {
        return Err(format!(
            "compile-wasm unexpectedly wrote aggregate app.wir for per_actor play/{name}"
        ));
    }
    let declared_wir = site::declared_wir_paths(&manifest)
        .map_err(|e| format!("play/{name} manifest WIR validation failed: {e}"))?;
    for wir in &declared_wir {
        if !destination.join(wir).is_file() {
            return Err(format!("compile-wasm wrote no {wir} for play/{name}"));
        }
        if !manifest.artifacts.contains_key(wir) {
            return Err(format!(
                "play/{name} manifest has no artifact digest for {wir}"
            ));
        }
    }
    let actor_file = site::runtime_wasm_filename(&manifest.runtime.actor_wasm);
    manifest.runtime.actor_wasm = format!("{base}runtime/{actor_file}");
    manifest.runtime.broker_wasm = format!("{base}runtime/fetch_broker_wasm.wasm");
    if let Some(modules) = manifest.runtime.actor_modules.as_mut() {
        for mod_ref in modules.iter_mut() {
            if !site::is_valid_sha256_hex(&mod_ref.sha256) {
                return Err(format!(
                    "play/{name} actor_module `{}` has invalid sha256 digest",
                    mod_ref.actor_name
                ));
            }
            let mod_file = site::runtime_wasm_filename(&mod_ref.wasm);
            mod_ref.wasm = format!("{base}runtime/{mod_file}");
        }
    }
    for local_runtime in ["actor_wasm_runtime.wasm", "fetch_broker_wasm.wasm"] {
        let local_path = destination.join(local_runtime);
        if local_path.is_file() {
            fs::remove_file(&local_path)
                .map_err(|e| format!("cannot remove duplicated {}: {e}", local_path.display()))?;
        }
    }
    let updated = serde_json::to_string_pretty(&manifest)
        .map_err(|e| format!("failed to serialize {}: {e}", manifest_path.display()))?
        + "\n";
    // Finding 1: never mutate an existing manifest inode in place or leave a
    // divergent `.wodget-generations/` directory behind in flat static demos.
    let tmp_manifest = destination.join(format!(".manifest-site-{}.tmp", std::process::id()));
    fs::write(&tmp_manifest, updated).map_err(|e| format!("{}: {e}", tmp_manifest.display()))?;
    fs::rename(&tmp_manifest, &manifest_path)
        .map_err(|e| format!("{}: {e}", manifest_path.display()))?;
    let gens_dir = destination.join(wodget::wasm::GENERATIONS_DIR_NAME);
    if gens_dir.exists() {
        fs::remove_dir_all(&gens_dir)
            .map_err(|e| format!("cannot remove stale {}: {e}", gens_dir.display()))?;
    }
    Ok(())
}

/// Stage the loaded shared runtime `.wasm` binaries into a single directory so
/// compiler invocations can pin the exact SHA-256 digests of the binaries this
/// build publishes under `runtime/`.
fn stage_runtimes(runtimes: &WasmRuntimes) -> Result<PathBuf, String> {
    let dir = std::env::temp_dir().join(format!("wodget-site-runtimes-{}", std::process::id()));
    fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    for (name, bytes) in [
        ("actor_wasm_runtime.wasm", &runtimes.actor),
        ("fetch_broker_wasm.wasm", &runtimes.broker),
    ] {
        let target = dir.join(name);
        fs::write(&target, bytes).map_err(|e| format!("{}: {e}", target.display()))?;
    }
    Ok(dir)
}

/// Compile the site app (`site/app/`) with the real `providers-compile` CLI in
/// a private working directory, then return its checked bundle.
/// The reusable components and their demos, by repository path.
fn load_modules(root: &Path) -> Result<BTreeMap<String, String>, String> {
    let mut modules = BTreeMap::new();
    for dir in playground::MODULE_DIRS {
        let native = root.join(dir);
        for entry in fs::read_dir(&native)
            .map_err(|e| format!("{}: {e}", native.display()))?
            .flatten()
        {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.ends_with(".ifc") || name.ends_with(".wodget") {
                let text =
                    fs::read_to_string(entry.path()).map_err(|e| format!("{dir}/{name}: {e}"))?;
                modules.insert(format!("{dir}/{name}"), text.replace("\r\n", "\n"));
            }
        }
    }
    Ok(modules)
}

/// The binary assets the demo modules declare, by repository path.
fn load_assets(root: &Path) -> Result<BTreeMap<String, Vec<u8>>, String> {
    let dir = playground::ASSET_DIR;
    let native = root.join(dir);
    let mut assets = BTreeMap::new();
    for entry in fs::read_dir(&native)
        .map_err(|e| format!("{}: {e}", native.display()))?
        .flatten()
    {
        if entry.file_type().is_ok_and(|kind| kind.is_file()) {
            let name = entry.file_name().to_string_lossy().into_owned();
            let bytes = fs::read(entry.path()).map_err(|e| format!("{dir}/{name}: {e}"))?;
            assets.insert(format!("{dir}/{name}"), bytes);
        }
    }
    Ok(assets)
}

/// Write files below `directory`, creating parents.
fn write_tree<'a, T: AsRef<[u8]> + 'a>(
    directory: &Path,
    files: impl IntoIterator<Item = (&'a String, &'a T)>,
) -> Result<(), String> {
    for (name, text) in files {
        let target = name
            .split('/')
            .fold(directory.to_path_buf(), |p, s| p.join(s));
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        fs::write(&target, text).map_err(|e| format!("{name}: {e}"))?;
    }
    Ok(())
}

/// Compile each component demo as its own small app under `play/components/`,
/// so static guide pages can show it running beside its source.
fn compile_component_demos(
    arguments: &Arguments,
    runtime_dir: &Path,
    modules: &BTreeMap<String, String>,
    assets: &BTreeMap<String, Vec<u8>>,
) -> Result<(), String> {
    for entry in wodget_site::components::ENTRIES {
        let (source, policy) = playground::demo_app(entry);
        compile_standalone(
            arguments,
            runtime_dir,
            modules,
            assets,
            BTreeMap::new(),
            (source, policy),
            &format!("components/{}", entry.key),
        )?;
    }
    Ok(())
}

/// Compile the front page's flow example on its own under `play/flow/`, for
/// the static overview.
fn compile_flow_example(
    arguments: &Arguments,
    runtime_dir: &Path,
    modules: &BTreeMap<String, String>,
    assets: &BTreeMap<String, Vec<u8>>,
    outputs: &flow::Outputs,
) -> Result<(), String> {
    let siblings = BTreeMap::from([
        (
            "flow.wodget".to_owned(),
            playground::FLOW.replace("\r\n", "\n"),
        ),
        (
            "types.wodget".to_owned(),
            playground::TYPES.replace("\r\n", "\n"),
        ),
    ]);
    compile_standalone(
        arguments,
        runtime_dir,
        modules,
        assets,
        siblings,
        playground::flow_app(outputs),
        "flow",
    )
}

/// Compile one generated app (source and policy) with the library modules,
/// the demo assets and `extra` files beside it into `play/NAME/`.
fn compile_standalone(
    arguments: &Arguments,
    runtime_dir: &Path,
    modules: &BTreeMap<String, String>,
    assets: &BTreeMap<String, Vec<u8>>,
    extra: BTreeMap<String, String>,
    (source, policy): (String, String),
    name: &str,
) -> Result<(), String> {
    let work = std::env::temp_dir().join(format!(
        "wodget-play-{}-{}",
        std::process::id(),
        name.replace('/', "-")
    ));
    let result = (|| {
        let mut generated = extra;
        generated.insert("app.wodget".to_owned(), source);
        generated.insert("policy.json".to_owned(), policy);
        write_tree(&work, modules.iter().chain(generated.iter()))?;
        write_tree(&work, assets)?;
        let destination = name
            .split('/')
            .fold(arguments.out.join("play"), |p, s| p.join(s));
        let path = |p: &Path| p.to_string_lossy().into_owned();
        let runtime_dir_flag = format!("--runtime-dir={}", path(runtime_dir));
        run_compiler(
            &arguments.compiler,
            &arguments.root,
            &[
                "--root",
                &path(&work),
                &runtime_dir_flag,
                &format!("--application-base={}play/{name}/", arguments.options.base),
                "compile-wasm",
                &path(&work.join("app.wodget")),
                &path(&work.join("policy.json")),
                &path(&destination),
            ],
        )?;
        point_demo_to_shared_runtime(&destination, &arguments.options.base, name)
    })();
    let _ = fs::remove_dir_all(&work);
    result
}

/// Check the front page's flow edits with the real compiler, in a private
/// copy of the developer guide example. The output is kept only if every
/// outcome is the one the page describes.
fn check_flow_edits(arguments: &Arguments) -> Result<flow::Outputs, String> {
    let work = std::env::temp_dir().join(format!("wodget-flow-{}", std::process::id()));
    let result = (|| {
        let read = |name: &str| {
            fs::read_to_string(arguments.root.join(flow::EXAMPLE_DIR).join(name))
                .map(|text| text.replace("\r\n", "\n"))
                .map_err(|e| format!("{}/{name}: {e}", flow::EXAMPLE_DIR))
        };
        let source = read("app.wodget")?;
        let mut runs = Vec::new();
        for edit in flow::EDITS {
            let dir = work.join(edit.key());
            let mut files = BTreeMap::new();
            for name in flow::EXAMPLE_FILES {
                files.insert(name.to_owned(), read(name)?);
            }
            files.insert("app.wodget".to_owned(), edit.apply(&source)?);
            write_tree(&dir, &files)?;
            let check = |args: &[&str]| run_check(&arguments.compiler, &dir, args);
            runs.push((
                check(&[
                    "--flow-contract=flow.contract.json",
                    "check",
                    "app.wodget",
                    "policy.json",
                ])?,
                check(&["check", "app.wodget", "policy.json"])?,
            ));
        }
        let runs: [(flow::Run, flow::Run); 3] = runs
            .try_into()
            .map_err(|_| "expected one run per flow edit".to_owned())?;
        flow::verify(&runs)
    })();
    let _ = fs::remove_dir_all(&work);
    result
}

/// Run `check` in `dir`. A rejection is a result, not an error: keep standard
/// output when it succeeds and standard error when it does not.
fn run_check(compiler: &Path, dir: &Path, args: &[&str]) -> Result<flow::Run, String> {
    let output = Command::new(compiler)
        .current_dir(dir)
        .args(args)
        .output()
        .map_err(|e| format!("cannot run compiler {}: {e}", compiler.display()))?;
    let ok = output.status.success();
    let printed = if ok { &output.stdout } else { &output.stderr };
    Ok(flow::Run {
        ok,
        output: String::from_utf8_lossy(printed).replace("\r\n", "\n"),
    })
}

fn compile_app(
    arguments: &Arguments,
    runtime_dir: &Path,
    modules: &BTreeMap<String, String>,
    assets: &BTreeMap<String, Vec<u8>>,
    check_output: &str,
    flow_outputs: &flow::Outputs,
    catalog: &site::Catalog,
) -> Result<AppBundle, String> {
    let root = &arguments.root;
    let read = |path: &str| {
        fs::read_to_string(root.join(path))
            .map(|text| text.replace("\r\n", "\n"))
            .map_err(|e| format!("{path}: {e}"))
    };
    let hello = &DEMOS[0];
    let repository = arguments
        .options
        .repository
        .as_deref()
        .map(|url| playground::Repository::new(url, &arguments.options.revision))
        .transpose()?;
    let (hello_source, hello_policy, hello_contract) = (
        read(hello.source)?,
        read(hello.policy)?,
        read(hello.contract)?,
    );
    let samples = playground::Samples {
        hello_source: &hello_source,
        hello_policy: &hello_policy,
        hello_contract: &hello_contract,
        hello_check: check_output.trim(),
        flow: flow_outputs,
        version: &catalog.version,
        examples: &playground::read_examples(read)?,
        error_codes: &catalog.error_codes(),
    };
    let content = playground::content(&samples, modules, repository.as_ref())?;
    let external_host = repository
        .as_ref()
        .map_or(playground::DEFAULT_REPOSITORY_HOST, |r| r.host());
    let inputs = playground::inputs(content, modules, &arguments.options.base, external_host);
    let work = std::env::temp_dir().join(format!("wodget-site-{}", std::process::id()));
    let input_dir = work.join("inputs");
    let output_dir = work.join("compiled");
    let result = (|| {
        fs::create_dir_all(&input_dir).map_err(|e| format!("{}: {e}", input_dir.display()))?;
        write_tree(&input_dir, &inputs.files)?;
        write_tree(&input_dir, assets)?;
        let path = |p: &Path| p.to_string_lossy().into_owned();
        let file = |name: &str| path(&input_dir.join(name));
        let base_flag = format!("--application-base={}", arguments.options.base);
        let runtime_dir_flag = format!("--runtime-dir={}", path(runtime_dir));
        let report = run_compiler(
            &arguments.compiler,
            root,
            &[
                "--root",
                &path(&input_dir),
                "--limit=text_bytes=65536",
                "--value-profile=complete",
                &runtime_dir_flag,
                &base_flag,
                "--target=wasm",
                "--embed",
                "--enable-ssr",
                "providers-compile",
                &file("app.wodget"),
                &file("policy.json"),
                &file("package.json"),
                &file("approval.json"),
                &path(&output_dir),
            ],
        )?;
        for line in report.lines().filter(|l| l.starts_with("warning:")) {
            println!("site app {line}");
        }
        read_bundle(&output_dir, &arguments.options.base)
    })();
    let _ = fs::remove_dir_all(&work);
    result
}

fn run_compiler(compiler: &Path, root: &Path, args: &[&str]) -> Result<String, String> {
    let output = Command::new(compiler)
        .current_dir(root)
        .args(args)
        .output()
        .map_err(|e| format!("cannot run compiler {}: {e}", compiler.display()))?;
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    if !output.status.success() {
        return Err(format!(
            "compiler {} failed ({}):\n{stdout}{}",
            args.join(" "),
            output.status,
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    Ok(stdout)
}

/// Refuse to replace anything except an empty directory or a previous site.
fn prepare_output(out: &Path, root: &Path) -> Result<(), String> {
    if !out.exists() {
        return Ok(());
    }
    if out == root || out.join("Cargo.toml").exists() || root.starts_with(out) {
        return Err(format!("refusing to write the site over {}", out.display()));
    }
    let mut entries = fs::read_dir(out).map_err(|e| format!("{}: {e}", out.display()))?;
    if entries.next().is_none() {
        return Ok(());
    }
    let manifest = fs::read_to_string(out.join("site-manifest.json")).unwrap_or_default();
    if !manifest.contains("\"generator\": \"wodget-site\"") {
        return Err(format!(
            "{} is not empty and is not a previous site build; choose a new directory",
            out.display()
        ));
    }
    fs::remove_dir_all(out).map_err(|e| format!("cannot replace {}: {e}", out.display()))
}

fn build(arguments: &Arguments) -> Result<(), String> {
    let root = &arguments.root;
    if !root.join("docs/developers/README.md").is_file() {
        return Err(format!(
            "{} is not a Wodget repository root (docs/developers/README.md is missing)",
            root.display()
        ));
    }
    let wasm = fs::read(&arguments.wasm).map_err(|e| {
        format!(
            "cannot read the browser compiler {}: {e}",
            arguments.wasm.display()
        )
    })?;
    if !wasm.starts_with(b"\0asm") {
        return Err(format!(
            "{} is not a WebAssembly module",
            arguments.wasm.display()
        ));
    }
    let runtimes = load_runtimes(root, arguments.runtime_dir.as_deref())?;
    let staged_runtime_dir = if arguments.runtime_dir.is_none() {
        Some(stage_runtimes(&runtimes)?)
    } else {
        None
    };
    let effective_runtime_dir = arguments
        .runtime_dir
        .as_deref()
        .or(staged_runtime_dir.as_deref())
        .expect("runtime dir staged or provided");
    let result = (|| {
        // Hello World is checked against its flow contract, so the published
        // output reports the contract's rule as checked.
        let hello = &DEMOS[0];
        let contract_flag = format!("--flow-contract={}", hello.contract);
        let check_output = run_compiler(
            &arguments.compiler,
            root,
            &[&contract_flag, "check", hello.source, hello.policy],
        )?;
        let flow_outputs = check_flow_edits(arguments)?;
        let modules = load_modules(root)?;
        let assets = load_assets(root)?;
        let repo = Repo::new(root);
        let catalog = site::Catalog::read(&repo)?;
        let app = compile_app(
            arguments,
            effective_runtime_dir,
            &modules,
            &assets,
            &check_output,
            &flow_outputs,
            &catalog,
        )?;
        let site = site::build(
            &repo,
            &arguments.options,
            &Demo {
                check_output,
                app,
                wasm,
                runtimes,
                catalog,
            },
        )?;

        prepare_output(&arguments.out, root)?;
        for (path, bytes) in &site.files {
            let target = path
                .split('/')
                .fold(arguments.out.clone(), |p, s| p.join(s));
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
            }
            fs::write(&target, bytes).map_err(|e| format!("{}: {e}", target.display()))?;
        }
        let runtime_dir_flag = format!("--runtime-dir={}", effective_runtime_dir.display());
        for demo in DEMOS {
            let destination = arguments.out.join("play").join(demo.name);
            let base = format!(
                "--application-base={}play/{}/",
                arguments.options.base, demo.name
            );
            let destination_arg = destination.to_string_lossy().into_owned();
            run_compiler(
                &arguments.compiler,
                root,
                &[
                    &runtime_dir_flag,
                    &base,
                    "compile-wasm",
                    demo.source,
                    demo.policy,
                    &destination_arg,
                ],
            )?;
            point_demo_to_shared_runtime(&destination, &arguments.options.base, demo.name)?;
        }
        compile_component_demos(arguments, effective_runtime_dir, &modules, &assets)?;
        compile_flow_example(
            arguments,
            effective_runtime_dir,
            &modules,
            &assets,
            &flow_outputs,
        )?;
        for demo in GALLERY_DEMOS {
            let destination = arguments.out.join("play").join(demo.name);
            let base = format!(
                "--application-base={}play/{}/",
                arguments.options.base, demo.name
            );
            let destination_arg = destination.to_string_lossy().into_owned();
            let root_arg = root.to_string_lossy().into_owned();
            let mut args: Vec<String> =
                vec!["--root".into(), root_arg, runtime_dir_flag.clone(), base];
            if let Some(contract) = demo.contract {
                args.push(format!("--flow-contract={contract}"));
            }
            args.extend([
                "compile-wasm".into(),
                demo.source.into(),
                demo.policy.into(),
                destination_arg,
            ]);
            let refs: Vec<&str> = args.iter().map(String::as_str).collect();
            run_compiler(&arguments.compiler, root, &refs)?;
            point_demo_to_shared_runtime(&destination, &arguments.options.base, demo.name)?;
            let demo_dir = root.join(wodget_site::repo::parent(demo.source));
            let initial_md_path = demo_dir.join("initial.md");
            if initial_md_path.is_file() {
                let md = fs::read_to_string(&initial_md_path)
                    .map_err(|e| format!("{}: {e}", initial_md_path.display()))?
                    .replace("\r\n", "\n");
                let doc_json = parse_initial_markdown_to_doc_record(&md);
                let payload = serde_json::json!({
                    "document": doc_json,
                    "source": md,
                });
                let out_json = serde_json::to_string_pretty(&payload)
                    .map_err(|e| format!("failed to serialize initial.json: {e}"))?
                    + "\n";
                let api_dir = arguments.out.join("api").join(demo.name);
                fs::create_dir_all(&api_dir)
                    .map_err(|e| format!("create {}: {e}", api_dir.display()))?;
                fs::write(api_dir.join("initial.json"), out_json)
                    .map_err(|e| format!("write api/{}/initial.json: {e}", demo.name))?;
            }
        }
        println!(
            "Wrote {} site files and {} compiled example(s) to {}.",
            site.files.len(),
            DEMOS.len() + GALLERY_DEMOS.len() + wodget_site::components::ENTRIES.len() + 1,
            arguments.out.display()
        );
        if !site.unlinked.is_empty() {
            println!(
                "{} repository path(s) are shown without links because no --repository URL was given.",
                site.unlinked.len()
            );
        }
        Ok(())
    })();
    if let Some(dir) = staged_runtime_dir {
        let _ = fs::remove_dir_all(&dir);
    }
    result
}

/// Converts a demo's `initial.md` fixture into the ordinary typed `DocDocument`
/// JSON record consumed by the Tier 2 `document_editor` host view adapter.
fn parse_initial_markdown_to_doc_record(md: &str) -> serde_json::Value {
    let mut blocks: Vec<serde_json::Value> = Vec::new();
    let mut outline: Vec<serde_json::Value> = Vec::new();
    let lines: Vec<&str> = md.lines().collect();
    let mut i = 0usize;
    let mut next_block = 1usize;

    let make_block = |id: String,
                      kind: &str,
                      level: u32,
                      text: String,
                      items: Vec<serde_json::Value>,
                      rows: Vec<serde_json::Value>| {
        let inlines = if text.is_empty() {
            Vec::new()
        } else {
            vec![serde_json::json!({
                "id": format!("{id}-i1"),
                "kind": "text",
                "text": text,
                "marks": [],
                "key": "",
                "alt": ""
            })]
        };
        serde_json::json!({
            "id": id,
            "kind": kind,
            "level": level,
            "start": 1,
            "language": "",
            "text": text,
            "inlines": inlines,
            "items": items,
            "rows": rows
        })
    };

    while i < lines.len() {
        let trimmed = lines[i].trim();
        if trimmed.is_empty() {
            i += 1;
            continue;
        }
        let id = format!("b{next_block}");
        if let Some(rest) = trimmed.strip_prefix("### ") {
            let text = rest.trim().to_owned();
            outline.push(serde_json::json!({ "node": id, "level": 3, "text": text }));
            blocks.push(make_block(id, "heading", 3, text, Vec::new(), Vec::new()));
            next_block += 1;
            i += 1;
        } else if let Some(rest) = trimmed.strip_prefix("## ") {
            let text = rest.trim().to_owned();
            outline.push(serde_json::json!({ "node": id, "level": 2, "text": text }));
            blocks.push(make_block(id, "heading", 2, text, Vec::new(), Vec::new()));
            next_block += 1;
            i += 1;
        } else if let Some(rest) = trimmed.strip_prefix("# ") {
            let text = rest.trim().to_owned();
            outline.push(serde_json::json!({ "node": id, "level": 1, "text": text }));
            blocks.push(make_block(id, "heading", 1, text, Vec::new(), Vec::new()));
            next_block += 1;
            i += 1;
        } else if let Some(rest) = trimmed.strip_prefix("> ") {
            blocks.push(make_block(
                id,
                "blockquote",
                0,
                rest.trim().to_owned(),
                Vec::new(),
                Vec::new(),
            ));
            next_block += 1;
            i += 1;
        } else if trimmed.starts_with("- [") {
            let mut items = Vec::new();
            let mut idx = 1usize;
            while i < lines.len() {
                let t = lines[i].trim();
                let (checked, body) = if let Some(r) = t.strip_prefix("- [x] ") {
                    (true, r)
                } else if let Some(r) = t.strip_prefix("- [X] ") {
                    (true, r)
                } else if let Some(r) = t.strip_prefix("- [ ] ") {
                    (false, r)
                } else {
                    break;
                };
                items.push(serde_json::json!({
                    "id": format!("{id}-li{idx}"),
                    "text": body.trim(),
                    "checked": checked
                }));
                idx += 1;
                i += 1;
            }
            blocks.push(make_block(
                id,
                "task_list",
                0,
                String::new(),
                items,
                Vec::new(),
            ));
            next_block += 1;
        } else if trimmed.starts_with("| ") && trimmed.ends_with(" |") {
            let mut rows = Vec::new();
            let mut row_idx = 0usize;
            while i < lines.len() {
                let t = lines[i].trim();
                if !(t.starts_with('|') && t.ends_with('|')) {
                    break;
                }
                let cells: Vec<String> = t
                    .trim_matches('|')
                    .split('|')
                    .map(|c| c.trim().to_owned())
                    .collect();
                let is_sep = cells
                    .iter()
                    .all(|c| !c.is_empty() && c.chars().all(|ch| ch == '-' || ch == ':'));
                if !is_sep {
                    rows.push(serde_json::json!({
                        "header": row_idx == 0,
                        "cells": cells
                    }));
                    row_idx += 1;
                }
                i += 1;
            }
            blocks.push(make_block(id, "table", 0, String::new(), Vec::new(), rows));
            next_block += 1;
        } else {
            blocks.push(make_block(
                id,
                "paragraph",
                0,
                trimmed.to_owned(),
                Vec::new(),
                Vec::new(),
            ));
            next_block += 1;
            i += 1;
        }
    }

    serde_json::json!({
        "blocks": blocks,
        "outline": outline
    })
}

fn main() -> ExitCode {
    let result = request().and_then(|request| match request {
        Request::Build(arguments) => build(&arguments),
        Request::Serve(directory, port) => {
            if !directory.join("site-manifest.json").is_file() {
                return Err(format!("{} is not a built site", directory.display()));
            }
            serve::serve(&directory, port)
        }
    });
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn point_demo_to_shared_runtime_rewrites_per_actor_modules_preserving_digests() {
        let dir =
            std::env::temp_dir().join(format!("wodget-site-demo-rewrite-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let source = r#"app "Demo" {
  layout workspace;
  actor a {
    state n: number = 1;
    view { <p>{n}</p> }
  }
  actor b {
    state m: number = 2;
    view { <p>{m}</p> }
  }
}
"#;
        let policy = wodget::check::Policy::from_json(
            r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"a":{"reads":[],"uses":[]},"b":{"reads":[],"uses":[]}}}"#,
        )
        .unwrap();
        let bundle = wodget::wasm::compile_wasm(
            source,
            &policy,
            wodget::web::profile::Profile::Uix1,
            &wodget::wasm::WasmEmitOptions::default(),
        )
        .unwrap();
        let original_digests: Vec<String> = bundle
            .manifest
            .runtime
            .actor_modules
            .as_ref()
            .unwrap()
            .iter()
            .map(|m| m.sha256.clone())
            .collect();
        bundle.write_to(&dir).unwrap();
        // Simulate local runtime copies placed by `--runtime-dir`.
        fs::write(dir.join("actor_wasm_runtime.wasm"), b"\0asm").unwrap();
        fs::write(dir.join("fetch_broker_wasm.wasm"), b"\0asm").unwrap();

        point_demo_to_shared_runtime(&dir, "/wodget/", "demo").unwrap();

        assert!(!dir.join("app.wir").exists());
        assert!(dir.join("actor-0.wir").is_file());
        assert!(dir.join("actor-1.wir").is_file());
        assert!(!dir.join("actor_wasm_runtime.wasm").exists());
        assert!(!dir.join("fetch_broker_wasm.wasm").exists());

        let rewritten: WasmManifest =
            serde_json::from_slice(&fs::read(dir.join("manifest.json")).unwrap()).unwrap();
        assert_eq!(
            rewritten.actor_isolation,
            Some(ActorIsolationMode::PerActor)
        );
        assert_eq!(
            rewritten.runtime.actor_wasm,
            "/wodget/runtime/actor_wasm_runtime.wasm"
        );
        assert_eq!(
            rewritten.runtime.broker_wasm,
            "/wodget/runtime/fetch_broker_wasm.wasm"
        );
        let modules = rewritten.runtime.actor_modules.as_ref().unwrap();
        assert_eq!(modules.len(), 2);
        for (i, m) in modules.iter().enumerate() {
            assert_eq!(m.wasm, "/wodget/runtime/actor_wasm_runtime.wasm");
            assert_eq!(m.sha256, original_digests[i]);
            assert!(site::is_valid_sha256_hex(&m.sha256));
        }

        // Reject stray app.wir inside a per_actor bundle directory.
        fs::write(dir.join("app.wir"), b"stale").unwrap();
        assert!(point_demo_to_shared_runtime(&dir, "/wodget/", "demo").is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn read_bundle_publishes_only_manifest_declared_wir_slices_and_rejects_stray_app_wir() {
        let dir =
            std::env::temp_dir().join(format!("wodget-site-read-bundle-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let source = r#"app "BundleTest" {
  layout workspace;
  actor site {
    state count: number = 0;
    view { <p>{count}</p> }
  }
}
"#;
        let policy = wodget::check::Policy::from_json(
            r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"site":{"reads":[],"uses":[]}}}"#,
        )
        .unwrap();
        let bundle = wodget::wasm::compile_wasm(
            source,
            &policy,
            wodget::web::profile::Profile::Uix1,
            &wodget::wasm::WasmEmitOptions {
                embed: true,
                enable_ssr: true,
                ..wodget::wasm::WasmEmitOptions::default()
            },
        )
        .unwrap();
        bundle.write_to(&dir).unwrap();

        let app = read_bundle(&dir, "/").unwrap();
        assert!(app.files.contains_key("manifest.json"));
        assert!(app.files.contains_key("actor-0.wir"));
        assert!(app.files.contains_key("app.css"));
        assert!(app.files.contains_key("dom-shell.mjs"));
        assert!(!app.files.contains_key("app.wir"));
        assert!(!app.files.contains_key("actor_wasm_runtime_core.wasm"));
        assert!(!app.files.contains_key("fetch_broker_wasm.wasm"));
        assert!(app.prerendered.contains_key("index.html"));
        assert!(app.prerendered["index.html"].replay_json.is_none());

        // Stray app.wir on disk in a per_actor bundle must be rejected.
        fs::write(dir.join("app.wir"), b"stale").unwrap();
        assert!(read_bundle(&dir, "/").is_err());
        let _ = fs::remove_dir_all(&dir);
    }
}
