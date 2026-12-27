//! Local release rehearsals. No tagging, upload, publishing or license approval.
use crate::{build, digest, gate, process};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::{Component, Path},
    process::{Command, Stdio},
    time::{Duration, Instant},
};
type Error = Box<dyn std::error::Error>;

fn relative(name: &str) -> Result<&Path, Error> {
    let path = Path::new(name);
    if name.is_empty()
        || name.contains(['\\', ':', '\0'])
        || path
            .components()
            .any(|c| !matches!(c, Component::Normal(_)))
        || name
            .split('/')
            .any(|c| c.is_empty() || c == "." || c == "..")
    {
        return Err("noncanonical release path".into());
    }
    Ok(path)
}

fn read(root: &Path, name: &str) -> Result<Vec<u8>, Error> {
    let path = relative(name)?;
    let mut at = root.to_path_buf();
    gate::ordinary_file(&at)?;
    for part in path.components() {
        at.push(part);
        gate::ordinary_file(&at)?;
    }
    if fs::metadata(&at)?.len() > 256 * 1024 * 1024 {
        return Err("release file exceeds 256 MiB".into());
    }
    Ok(fs::read(at)?)
}

fn copy(root: &Path, name: &str, destination: &Path) -> Result<(), Error> {
    let bytes = read(root, name)?;
    let to = destination.join(relative(name)?);
    fs::create_dir_all(to.parent().ok_or("missing output parent")?)?;
    fs::write(to, bytes)?;
    Ok(())
}

fn files(root: &Path, at: &Path, result: &mut BTreeMap<String, String>) -> Result<(), Error> {
    gate::ordinary_file(at)?;
    for entry in fs::read_dir(at)? {
        let path = entry?.path();
        gate::ordinary_file(&path)?;
        if path.is_dir() {
            files(root, &path, result)?;
        } else {
            let name = path
                .strip_prefix(root)?
                .to_str()
                .ok_or("non-UTF8 release path")?
                .replace('\\', "/");
            result.insert(name.clone(), digest(&read(root, &name)?));
        }
    }
    Ok(())
}

fn run(command: &mut Command, out: &Path, name: &str) -> Result<(), Error> {
    if !process::run(command, out, name, Duration::from_secs(900))?.success() {
        return Err(format!("release rehearsal {name} failed; inspect its logs").into());
    }
    Ok(())
}

fn git(root: &Path, out: &Path, name: &str, args: &[&str]) -> Result<Vec<u8>, Error> {
    run(Command::new("git").current_dir(root).args(args), out, name)?;
    Ok(fs::read(out.join(format!("{name}.stdout")))?)
}

/// Only explicit project roots enter the source archive. Local tools, build
/// caches, captures and VCS internals are excluded even if accidentally tracked.
fn source_allowed(name: &str) -> bool {
    if relative(name).is_err() {
        return false;
    }
    let parts: Vec<_> = name.split('/').collect();
    if parts.iter().any(|p| {
        matches!(
            *p,
            ".git"
                | ".firebase"
                | "target"
                | ".tools"
                | ".evidence"
                | "test-output"
                | "node_modules"
        )
    }) {
        return false;
    }
    matches!(
        parts[0],
        "src"
            | "crates"
            | "harnesses"
            | "site"
            | "tests"
            | "examples"
            | "libraries"
            | "fixtures"
            | "vendor"
            | "docs"
            | "verification"
            | ".github"
    ) || parts.len() == 1
        && matches!(
            name,
            "Cargo.toml"
                | "Cargo.lock"
                | "rust-toolchain.toml"
                | "README.md"
                | "CHANGELOG.md"
                | "LICENSE"
                | "NOTICE"
                | "SECURITY.md"
                | "THIRD_PARTY_NOTICES.md"
                | ".gitignore"
                | ".gitattributes"
                | "AGENTS.md"
                | "firebase.json"
                | ".firebaserc"
        )
}

fn license_name(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    [
        "license",
        "licence",
        "notice",
        "copyright",
        "copying",
        "unlicense",
    ]
    .iter()
    .any(|p| n.starts_with(p))
}

fn licenses(root: &Path, out: &Path, native: &Path) -> Result<Value, Error> {
    let mut command = build::cargo(root)?;
    command.args(["metadata", "--locked", "--offline", "--format-version", "1"]);
    run(&mut command, out, "licenses-metadata")?;
    let metadata: Value = serde_json::from_slice(&fs::read(out.join("licenses-metadata.stdout"))?)?;
    let packages = metadata["packages"]
        .as_array()
        .ok_or("missing Cargo packages")?;
    let mut entries = Vec::new();
    let mut identities = BTreeSet::new();
    for package in packages {
        let name = package["name"].as_str().ok_or("package name")?;
        let version = package["version"].as_str().ok_or("package version")?;
        let identity = format!("{name}-{version}");
        if !identity
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-._+".contains(&b))
            || !identities.insert(identity.clone())
        {
            return Err("ambiguous dependency identity".into());
        }
        let manifest = Path::new(package["manifest_path"].as_str().ok_or("manifest path")?);
        let directory = manifest.parent().ok_or("package directory")?;
        gate::ordinary_file(directory)?;
        let mut retained = BTreeMap::new();
        for item in fs::read_dir(directory)? {
            let item = item?;
            let filename = item
                .file_name()
                .into_string()
                .map_err(|_| "non-UTF8 license name")?;
            if license_name(&filename) && item.path().is_file() {
                let bytes = read(directory, &filename)?;
                let target = format!("licenses/dependencies/{identity}/{filename}");
                let path = native.join(relative(&target)?);
                fs::create_dir_all(path.parent().ok_or("license parent")?)?;
                fs::write(path, &bytes)?;
                retained.insert(target, digest(&bytes));
            }
        }
        if package["source"].is_null() && directory.starts_with(root) {
            let target = format!("licenses/dependencies/{identity}/LICENSE");
            let path = native.join(&target);
            fs::create_dir_all(path.parent().ok_or("license parent")?)?;
            let bytes = read(root, "LICENSE")?;
            fs::write(path, &bytes)?;
            retained.insert(target, digest(&bytes));
        }
        // Metadata is evidence, not a legal compatibility decision. Missing
        // material stays explicit and prevents a publication-ready assertion.
        entries.push(json!({"name":name,"version":version,"source":package["source"],"declared_license":package["license"],"retained":retained,"needs_review":retained.is_empty() || package["license"].is_null()}));
    }
    entries.sort_by_key(|e| {
        (
            e["name"].as_str().unwrap().to_owned(),
            e["version"].as_str().unwrap().to_owned(),
        )
    });
    Ok(
        json!({"schema":1,"scope":"root compiler locked dependency graph, including build dependencies; optional integration harnesses need separate review","publication_clearance":false,"packages":entries}),
    )
}

pub fn verify(native: &Path) -> Result<(), Error> {
    let native = native.canonicalize()?;
    let record: Value = serde_json::from_slice(&read(&native, "package.json")?)?;
    if record["schema"] != 1
        || record["kind"] != "native_rehearsal"
        || record["publication_authorized"] != false
    {
        return Err("unknown package manifest".into());
    }
    let declared = record["files"].as_object().ok_or("package files")?;
    let mut actual = BTreeMap::new();
    files(&native, &native, &mut actual)?;
    actual.remove("package.json");
    if actual.is_empty() || declared.len() != actual.len() {
        return Err("missing/extra package files".into());
    }
    for (name, hash) in declared {
        relative(name)?;
        if hash.as_str() != actual.get(name).map(String::as_str) {
            return Err(format!("package integrity mismatch: {name}").into());
        }
    }
    Ok(())
}

fn smoke_server(binary: &Path, page: &Path, out: &Path) -> Result<(), Error> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    drop(listener);
    let mut child = Command::new(binary)
        .arg("serve")
        .arg(page)
        .arg(port.to_string())
        .stdout(Stdio::from(fs::File::create(
            out.join("smoke-serve.stdout"),
        )?))
        .stderr(Stdio::from(fs::File::create(
            out.join("smoke-serve.stderr"),
        )?))
        .spawn()?;
    let result = (|| -> Result<(), Error> {
        let deadline = Instant::now() + Duration::from_secs(15);
        let mut stream = loop {
            if child.try_wait()?.is_some() {
                return Err("unpacked server exited before HTTP smoke".into());
            }
            if let Ok(stream) = TcpStream::connect(("127.0.0.1", port)) {
                break stream;
            }
            if Instant::now() > deadline {
                return Err("unpacked server startup timed out".into());
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        stream.set_read_timeout(Some(Duration::from_secs(5)))?;
        stream.set_write_timeout(Some(Duration::from_secs(5)))?;
        write!(
            stream,
            "GET / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
        )?;
        let mut bytes = Vec::new();
        stream.take(2 * 1024 * 1024).read_to_end(&mut bytes)?;
        if !bytes.starts_with(b"HTTP/1.1 200") || !String::from_utf8_lossy(&bytes).contains("Hello")
        {
            return Err("unpacked server did not serve Hello World".into());
        }
        Ok(())
    })();
    let _ = child.kill();
    let deadline = Instant::now() + Duration::from_secs(10);
    while child.try_wait()?.is_none() {
        if Instant::now() > deadline {
            return Err("unpacked server cleanup timed out".into());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    result
}

pub fn package(root: &Path, binary: &Path, output: &Path, candidate: bool) -> Result<(), Error> {
    let root = root.canonicalize()?;
    gate::ordinary_file(binary)?;
    let binary = binary.canonicalize()?;
    if output.exists() {
        return Err("package output must be new".into());
    }
    fs::create_dir_all(output)?;
    let out = output.canonicalize()?;
    if out.starts_with(&root) && !out.starts_with(root.join("target")) {
        return Err("in-repository package output must be under target".into());
    }
    let commit = String::from_utf8(git(&root, &out, "revision", &["rev-parse", "HEAD"])?)?
        .trim()
        .to_owned();
    let dirty = !git(
        &root,
        &out,
        "worktree",
        &["status", "--porcelain", "--untracked-files=normal"],
    )?
    .is_empty();
    if candidate && dirty {
        return Err("candidate rehearsal requires a clean checkout".into());
    }
    let native = out.join("native");
    let source = out.join("source");
    fs::create_dir_all(native.join("bin"))?;
    fs::create_dir_all(&source)?;
    let listing = git(
        &root,
        &out,
        "source-list",
        &[
            "ls-files",
            "--cached",
            "--others",
            "--exclude-standard",
            "-z",
        ],
    )?;
    let mut paths = BTreeSet::new();
    for item in listing.split(|b| *b == 0).filter(|b| !b.is_empty()) {
        let name = std::str::from_utf8(item)?;
        if source_allowed(name) {
            paths.insert(name.to_owned());
        }
    }
    for required in [
        "Cargo.toml",
        "Cargo.lock",
        "LICENSE",
        "NOTICE",
        "SECURITY.md",
        "THIRD_PARTY_NOTICES.md",
        "src/main.rs",
        "examples/hello-world/app.wodget",
        "examples/hello-world/policy.json",
    ] {
        if !paths.contains(required) {
            return Err(format!("missing source distribution input: {required}").into());
        }
    }
    for path in &paths {
        copy(&root, path, &source)?;
    }
    for path in [
        "LICENSE",
        "NOTICE",
        "SECURITY.md",
        "THIRD_PARTY_NOTICES.md",
        "examples/hello-world/app.wodget",
        "examples/hello-world/policy.json",
        "examples/hello-world/flow.contract.json",
    ] {
        copy(&root, path, &native)?;
    }
    for entry in fs::read_dir(root.join("vendor"))? {
        let entry = entry?;
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str.starts_with("SES-LICENSE") || name_str == "README.md" {
            copy(
                &root,
                &format!("vendor/{}", name.to_str().ok_or("vendor name")?),
                &native,
            )?;
        }
    }
    copy(
        &root,
        "fixtures/formatting/jiff-tzdb-LICENSE-MIT.txt",
        &native,
    )?;
    let dependency_licenses = licenses(&root, &out, &native)?;
    fs::write(
        native.join("dependency-licenses.json"),
        serde_json::to_vec_pretty(&dependency_licenses)?,
    )?;
    let executable = if cfg!(windows) {
        "wodget.exe"
    } else {
        "wodget"
    };
    fs::copy(&binary, native.join("bin").join(executable))?;
    fs::write(
        native.join("README.txt"),
        "Experimental compiler rehearsal; not a published or security-approved release.\nRun bin/wodget[.exe] compile-web examples/hello-world/app.wodget examples/hello-world/policy.json dist\nThen bin/wodget[.exe] serve dist 5180\nNo verifier, Node, or external runtime is required. Dependencies and notices are included.\n",
    )?;
    let mut hashes = BTreeMap::new();
    files(&native, &native, &mut hashes)?;
    let metadata: toml::Value = toml::from_str(&fs::read_to_string(root.join("Cargo.toml"))?)?;
    let record = json!({"schema":1,"kind":"native_rehearsal","publication_authorized":false,"commit":commit,"dirty":dirty,"compiler_version":metadata["package"]["version"].as_str(),"os":std::env::consts::OS,"arch":std::env::consts::ARCH,"files":hashes,"limitations":["Supplied binary identity is recorded, not authenticated as built from this commit; CI builds it in the same clean job","All candidate-wide gates and publication decisions remain separate"]});
    fs::write(
        native.join("package.json"),
        serde_json::to_vec_pretty(&record)?,
    )?;
    verify(&native)?;
    let mut source_hashes = BTreeMap::new();
    files(&source, &source, &mut source_hashes)?;
    fs::write(
        out.join("source-manifest.json"),
        serde_json::to_vec_pretty(
            &json!({"schema":1,"commit":commit,"dirty":dirty,"files":source_hashes,"publication_authorized":false}),
        )?,
    )?;
    for (name, directory) in [("native.tar.gz", "native"), ("source.tar.gz", "source")] {
        run(
            Command::new("tar")
                .current_dir(&out)
                .args(["-czf", name, directory]),
            &out,
            &format!("archive-{directory}"),
        )?;
    }
    let unpacked = out.join("unpacked space Ω");
    fs::create_dir(&unpacked)?;
    run(
        // Windows tar can decode Unicode arguments through the active code page.
        // Set the Unicode working directory through the native process API.
        Command::new("tar")
            .current_dir(&unpacked)
            .args(["-xzf", "../native.tar.gz"]),
        &out,
        "unpack",
    )?;
    let installed = unpacked.join("native");
    verify(&installed)?;
    let installed_binary = installed.join("bin").join(executable);
    let hello_output = unpacked.join("hello-output");
    for (name, args) in [
        (
            "smoke-check",
            vec![
                std::ffi::OsString::from("check"),
                std::ffi::OsString::from("examples/hello-world/app.wodget"),
                std::ffi::OsString::from("examples/hello-world/policy.json"),
            ],
        ),
        (
            "smoke-format",
            vec![
                std::ffi::OsString::from("fmt"),
                std::ffi::OsString::from("examples/hello-world/app.wodget"),
            ],
        ),
        (
            "smoke-compile",
            vec![
                std::ffi::OsString::from("compile-web"),
                std::ffi::OsString::from("examples/hello-world/app.wodget"),
                std::ffi::OsString::from("examples/hello-world/policy.json"),
                hello_output.clone().into_os_string(),
            ],
        ),
    ] {
        run(
            Command::new(&installed_binary)
                .current_dir(&installed)
                .args(args),
            &out,
            name,
        )?;
    }
    if !hello_output.join("index.html").is_file() {
        return Err("unpacked compiler produced no page".into());
    }
    smoke_server(&installed_binary, &hello_output, &out)?;
    // Recheck the archived input bytes after all subprocesses and fail if a
    // concurrent edit would make the source manifest misleading.
    for (path, hash) in &source_hashes {
        if digest(&read(&root, path)?) != *hash {
            return Err("source changed during packaging".into());
        }
    }
    let checksums = ["native.tar.gz", "source.tar.gz"]
        .iter()
        .map(|name| Ok(format!("{}  {name}\n", digest(&fs::read(out.join(name))?))))
        .collect::<Result<Vec<_>, Error>>()?
        .concat();
    fs::write(out.join("SHA256SUMS"), checksums)?;
    fs::write(
        out.join("rehearsal.json"),
        serde_json::to_vec_pretty(
            &json!({"schema":1,"status":"local_rehearsal_passed_not_publication_approval","commit":commit,"dirty":dirty,"source_files":source_hashes.len(),"native_files":hashes.len(),"unpacked_check_format_compile_serve":true,"source_archive_build":"separate required CI job","remaining":["publication and history rights audit","outsider onboarding","candidate-wide CI and formal evidence","signing/attestation and publication authorization"]}),
        )?,
    )?;
    println!(
        "Source/native rehearsal prepared; unpacked check/format/compile/serve passed; publication remains unauthorized"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn source_allowlist_excludes_local_tools_and_traversal() {
        for name in [
            "../LICENSE",
            "/etc/passwd",
            "C:/secrets",
            "src/../secret",
            "src\\file.rs",
            "src//a",
            "verification/.tools/verus",
            "harnesses/a/target/cache",
            "site/target/debug/wodget-site",
            ".git/config",
            "test-output/private.html",
        ] {
            assert!(!source_allowed(name), "{name}");
        }
        for name in [
            "LICENSE",
            "src/main.rs",
            "crates/x/Cargo.toml",
            "site/Cargo.toml",
            "site/assets/site.css",
            ".github/workflows/ci.yml",
            "verification/README.md",
        ] {
            assert!(source_allowed(name), "{name}");
        }
    }
    #[test]
    fn package_manifest_rejects_tampering_and_extra_files() {
        let path = std::env::temp_dir().join(format!(
            "release-integrity-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&path).unwrap();
        fs::write(path.join("file"), b"good").unwrap();
        fs::write(path.join("package.json"), serde_json::to_vec(&json!({"schema":1,"kind":"native_rehearsal","publication_authorized":false,"files":{"file":digest(b"good")}})).unwrap()).unwrap();
        verify(&path).unwrap();
        fs::write(path.join("file"), b"bad").unwrap();
        assert!(verify(&path).is_err());
        fs::write(path.join("file"), b"good").unwrap();
        fs::write(path.join("extra"), b"x").unwrap();
        assert!(verify(&path).is_err());
        fs::remove_dir_all(path).unwrap();
    }
}
