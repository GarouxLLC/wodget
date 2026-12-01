//! Command-line driver: runs the compiler, writes the assembled site, and
//! serves a built site for local preview.

mod serve;

use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use wodget::artifacts::BundleManifest;
use wodget_site::flow;
use wodget_site::playground;
use wodget_site::repo::Repo;
use wodget_site::site::{self, AppBundle, DEMOS, Demo, Options};

const USAGE: &str = "Usage:
  wodget-site build REPOSITORY_ROOT OUTPUT_DIRECTORY --compiler=PATH --wasm=PATH [--repository=https://HOST/OWNER/REPO] [--revision=main] [--base=/]
  wodget-site serve OUTPUT_DIRECTORY PORT

build assembles the Wodget website. --compiler is a built compiler binary
(for example target/debug/wodget); --wasm is the browser compiler,
crates/wodget-wasm built for wasm32-wasip1. OUTPUT_DIRECTORY must be absent,
empty, or a previous output of this command, which is replaced.
serve previews a built site on 127.0.0.1 only.";

/// Upper bound on the compiled site app bundle read back from the compiler.
const BUNDLE_BYTES: usize = 64 * 1024 * 1024;

struct Arguments {
    root: PathBuf,
    out: PathBuf,
    compiler: PathBuf,
    wasm: PathBuf,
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
    Ok(Arguments {
        root: absolute(Path::new(root))?,
        out: absolute(Path::new(out))?,
        compiler: absolute(&compiler)?,
        wasm: absolute(&wasm)?,
        options,
    })
}

/// Bundle entries the host page loads: the module, its stylesheet, the pinned
/// SES runtime, declared assets such as fonts, and their licenses. Inspection
/// artifacts such as `ir.json` (which grows with every expanded library
/// component) are not published.
fn published(path: &str) -> bool {
    matches!(path, "app.mjs" | "app.css" | "ses.js")
        || path.starts_with("licenses/")
        || path.starts_with("assets/")
}

/// Read back the digest-checked runtime entries of the bundle just produced.
fn read_bundle(directory: &Path) -> Result<BTreeMap<String, Vec<u8>>, String> {
    let manifest_bytes = fs::read(directory.join("bundle.json"))
        .map_err(|e| format!("compiled app has no bundle.json: {e}"))?;
    let manifest: BundleManifest =
        serde_json::from_slice(&manifest_bytes).map_err(|e| format!("invalid bundle.json: {e}"))?;
    manifest.validate().map_err(|e| e.to_string())?;
    let entries: Vec<_> = manifest
        .entries
        .into_iter()
        .filter(|e| published(&e.path))
        .collect();
    for required in ["app.mjs", "app.css", "ses.js"] {
        if !entries.iter().any(|e| e.path == required) {
            return Err(format!("compiled app bundle has no {required}"));
        }
    }
    let total: usize = entries.iter().map(|e| e.bytes).sum();
    if total > BUNDLE_BYTES {
        return Err(format!(
            "published app files are {:.1} MiB, over the 64 MiB limit",
            total as f64 / 1048576.0
        ));
    }
    let mut files = BTreeMap::new();
    for entry in entries {
        let path = entry
            .path
            .split('/')
            .fold(directory.to_path_buf(), |p, s| p.join(s));
        let bytes = fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        if bytes.len() != entry.bytes || format!("{:x}", Sha256::digest(&bytes)) != entry.sha256 {
            return Err(format!(
                "compiled app entry {} does not match bundle.json",
                entry.path
            ));
        }
        files.insert(entry.path, bytes);
    }
    Ok(files)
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
    modules: &BTreeMap<String, String>,
    assets: &BTreeMap<String, Vec<u8>>,
) -> Result<(), String> {
    for entry in wodget_site::components::ENTRIES {
        let (source, policy) = playground::demo_app(entry);
        compile_standalone(
            arguments,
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
        run_compiler(
            &arguments.compiler,
            &arguments.root,
            &[
                "--root",
                &path(&work),
                "--target-profile=web-uix-1",
                &format!("--application-base={}play/{name}/", arguments.options.base),
                "compile-web",
                &path(&work.join("app.wodget")),
                &path(&work.join("policy.json")),
                &path(&destination),
            ],
        )?;
        if !destination.join("index.html").is_file() {
            return Err(format!("compile-web wrote no index.html for play/{name}"));
        }
        Ok(())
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
        let report = run_compiler(
            &arguments.compiler,
            root,
            &[
                "--root",
                &path(&input_dir),
                "--target-profile=web-uix-1",
                "providers-compile",
                "--experimental",
                &file("app.wodget"),
                &file("policy.json"),
                &file("package.json"),
                &file("approval.json"),
                &file("build.json"),
                &path(&input_dir),
                &path(&output_dir),
            ],
        )?;
        for line in report.lines().filter(|l| l.starts_with("warning:")) {
            println!("site app {line}");
        }
        read_bundle(&output_dir)
    })();
    let _ = fs::remove_dir_all(&work);
    Ok(AppBundle {
        files: result?,
        environment: inputs.environment.to_string(),
    })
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
        &modules,
        &assets,
        &check_output,
        &flow_outputs,
        &catalog,
    )?;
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
    let site = site::build(
        &repo,
        &arguments.options,
        &Demo {
            check_output,
            app,
            wasm,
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
                &base,
                "compile-web",
                demo.source,
                demo.policy,
                &destination_arg,
            ],
        )?;
        if !destination.join("index.html").is_file() {
            return Err(format!("compile-web wrote no index.html for {}", demo.name));
        }
    }
    compile_component_demos(arguments, &modules, &assets)?;
    compile_flow_example(arguments, &modules, &assets, &flow_outputs)?;
    println!(
        "Wrote {} site files and {} compiled example(s) to {}.",
        site.files.len(),
        DEMOS.len() + wodget_site::components::ENTRIES.len() + 1,
        arguments.out.display()
    );
    if !site.unlinked.is_empty() {
        println!(
            "{} repository path(s) are shown without links because no --repository URL was given.",
            site.unlinked.len()
        );
    }
    Ok(())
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
