use std::{
    env, fs,
    path::{Path, PathBuf},
    process::ExitCode,
};
use wodget::{check::Policy, server, source_files};

fn arguments()
-> Result<(Vec<String>, wodget::limits::CompilerLimits, bool), Box<dyn std::error::Error>> {
    let mut args: Vec<_> = env::args().skip(1).collect();
    let mut limits = wodget::limits::CompilerLimits::default();
    let mut names = std::collections::BTreeSet::new();
    let mut rest = Vec::new();
    for argument in args {
        if let Some(value) = argument.strip_prefix("--limit=") {
            let name = value.split('=').next().unwrap_or_default().to_owned();
            if !names.insert(name.clone()) {
                return Err(format!("compiler limit {name} supplied more than once").into());
            }
            limits.override_value(value)?;
        } else {
            rest.push(argument);
        }
    }
    args = rest;
    Ok((args, limits, !names.is_empty()))
}
fn run(
    args: Vec<String>,
    limits: wodget::limits::CompilerLimits,
    has_limits: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    if args.first().is_some_and(|arg| arg == "limits") && args.len() == 1 {
        println!("{}", serde_json::to_string_pretty(&limits.describe())?);
        return Ok(());
    }
    limits.run(|| run_with_args(args, has_limits))
}

fn run_with_args(
    mut args: Vec<String>,
    has_limits: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    // Removed means rejected: neither value of the option is accepted and
    // ignored, in any position and for any command.
    if args
        .iter()
        .any(|a| a == "--flow-enforcement" || a.starts_with("--flow-enforcement="))
    {
        return Err(wodget::removed::error_text("the `--flow-enforcement` option").into());
    }
    if let Some(command) = args.first().map(String::as_str) {
        if command == "lsp" {
            return wodget::lsp::run_cli(&args[1..]);
        }
        if command == "mcp" {
            return wodget::mcp::run_cli(&args[1..]);
        }
    }
    let contract_flags: Vec<_> = args
        .iter()
        .filter(|a| a.starts_with("--flow-contract="))
        .cloned()
        .collect();
    if contract_flags.len() > 1 {
        return Err("--flow-contract must be supplied at most once".into());
    }
    args.retain(|a| !a.starts_with("--flow-contract="));
    let flow_contract = contract_flags
        .first()
        .map(|flag| PathBuf::from(flag.trim_start_matches("--flow-contract=")));
    if args
        .iter()
        .any(|a| a.starts_with("--require-flow-contract="))
    {
        return Err("--require-flow-contract does not accept a value".into());
    }
    let mut require_flow_contract = false;
    while let Some(index) = args.iter().position(|a| a == "--require-flow-contract") {
        if require_flow_contract {
            return Err("--require-flow-contract must be supplied at most once".into());
        }
        args.remove(index);
        require_flow_contract = true;
    }
    if args.iter().any(|a| a.starts_with("--strict-css=")) {
        return Err("--strict-css does not accept a value".into());
    }
    let mut strict_css = false;
    while let Some(index) = args.iter().position(|a| a == "--strict-css") {
        if strict_css {
            return Err("--strict-css must be supplied at most once".into());
        }
        args.remove(index);
        strict_css = true;
    }
    if args.iter().any(|a| a.starts_with("--require-wcag-aa=")) {
        return Err("--require-wcag-aa does not accept a value".into());
    }
    let mut require_wcag_aa = false;
    while let Some(index) = args.iter().position(|a| a == "--require-wcag-aa") {
        if require_wcag_aa {
            return Err("--require-wcag-aa must be supplied at most once".into());
        }
        args.remove(index);
        require_wcag_aa = true;
    }
    let mut a11y_report: Option<PathBuf> = None;
    while let Some(index) = args
        .iter()
        .position(|a| a == "--a11y-report" || a.starts_with("--a11y-report="))
    {
        if a11y_report.is_some() {
            return Err("--a11y-report must be supplied at most once".into());
        }
        let flag = args.remove(index);
        let raw = if let Some(val) = flag.strip_prefix("--a11y-report=") {
            val.to_owned()
        } else {
            if index >= args.len() {
                return Err("--a11y-report requires an output file path".into());
            }
            args.remove(index)
        };
        if raw.is_empty() {
            return Err("--a11y-report requires an output file path".into());
        }
        a11y_report = Some(PathBuf::from(raw));
    }
    let mut value_profile = None;
    while let Some(index) = args.iter().position(|s| s.starts_with("--value-profile=")) {
        if value_profile.is_some() {
            return Err("--value-profile must be supplied at most once".into());
        }
        value_profile = Some(
            match args
                .remove(index)
                .split_once('=')
                .expect("selected value-profile flag")
                .1
            {
                "bounded" => wodget::wasm::ValueProfile::Bounded,
                "complete" => wodget::wasm::ValueProfile::Complete,
                _ => return Err("--value-profile requires bounded or complete".into()),
            },
        );
    }
    let requested_application_base = args.iter().any(|a| a.starts_with("--application-base="));
    let application_base = if let Some(index) = args
        .iter()
        .position(|a| a.starts_with("--application-base="))
    {
        let option = args.remove(index);
        wodget::web::ApplicationBase::parse(option.trim_start_matches("--application-base="))?
    } else {
        wodget::web::ApplicationBase::default()
    };
    let mut profile = wodget::web::profile::Profile::Uix1;
    let requested_profile = args
        .iter()
        .any(|a| a.starts_with("--target-profile=") || a.starts_with("--profile="));
    if let Some(index) = args
        .iter()
        .position(|a| a.starts_with("--target-profile=") || a.starts_with("--profile="))
    {
        let option = args.remove(index);
        let raw = option
            .strip_prefix("--target-profile=")
            .or_else(|| option.strip_prefix("--profile="))
            .unwrap_or_default();
        profile = wodget::web::profile::Profile::parse(raw)?;
    }
    let mut target_wasm = false;
    let mut requested_target = false;
    if let Some(index) = args.iter().position(|a| a.starts_with("--target=")) {
        requested_target = true;
        let option = args.remove(index);
        match option.trim_start_matches("--target=") {
            "wasm" => target_wasm = true,
            "web" => target_wasm = false,
            other => {
                return Err(format!("unsupported --target={other}; expected web or wasm").into());
            }
        }
    }
    let mut wasm_embed = false;
    if let Some(index) = args.iter().position(|a| a == "--embed") {
        args.remove(index);
        wasm_embed = true;
    }
    let mut enable_ssr = false;
    while let Some(index) = args.iter().position(|a| a == "--enable-ssr") {
        if enable_ssr {
            return Err("--enable-ssr must be supplied at most once".into());
        }
        args.remove(index);
        enable_ssr = true;
    }
    let mut minify_js_flag = false;
    while let Some(index) = args.iter().position(|a| a == "--minify-js") {
        if minify_js_flag {
            return Err("--minify-js must be supplied at most once".into());
        }
        args.remove(index);
        minify_js_flag = true;
    }
    let mut no_minify_js_flag = false;
    while let Some(index) = args.iter().position(|a| a == "--no-minify-js") {
        if no_minify_js_flag {
            return Err("--no-minify-js must be supplied at most once".into());
        }
        args.remove(index);
        no_minify_js_flag = true;
    }
    if minify_js_flag && no_minify_js_flag {
        return Err("--minify-js and --no-minify-js cannot be combined".into());
    }
    let minify_js = wodget::wasm::dom_shell::JS_MINIFICATION_AVAILABLE && !no_minify_js_flag;
    if args.iter().any(|a| a.starts_with("--per-actor-isolation=")) {
        return Err("--per-actor-isolation does not accept a value".into());
    }
    if args
        .iter()
        .any(|a| a.starts_with("--no-per-actor-isolation="))
    {
        return Err("--no-per-actor-isolation does not accept a value".into());
    }
    let mut per_actor_isolation_flag = false;
    while let Some(index) = args.iter().position(|a| a == "--per-actor-isolation") {
        if per_actor_isolation_flag {
            return Err("--per-actor-isolation must be supplied at most once".into());
        }
        args.remove(index);
        per_actor_isolation_flag = true;
    }
    let mut no_per_actor_isolation_flag = false;
    while let Some(index) = args.iter().position(|a| a == "--no-per-actor-isolation") {
        if no_per_actor_isolation_flag {
            return Err("--no-per-actor-isolation must be supplied at most once".into());
        }
        args.remove(index);
        no_per_actor_isolation_flag = true;
    }
    if per_actor_isolation_flag && no_per_actor_isolation_flag {
        return Err("--per-actor-isolation and --no-per-actor-isolation cannot be combined".into());
    }
    let per_actor_isolation = !no_per_actor_isolation_flag;
    let immediate_shell = if let Some(index) = args.iter().position(|a| a == "--immediate-shell") {
        args.remove(index);
        true
    } else {
        false
    };
    let runtime_dir = if let Some(index) = args.iter().position(|a| a.starts_with("--runtime-dir="))
    {
        let option = args.remove(index);
        Some(PathBuf::from(option.trim_start_matches("--runtime-dir=")))
    } else {
        None
    };
    let std_manifest = args
        .iter()
        .position(|a| a.starts_with("--std-manifest="))
        .map(|i| PathBuf::from(&args.remove(i)["--std-manifest=".len()..]));
    let provider_package = if let Some(index) = args
        .iter()
        .position(|a| a.starts_with("--provider-package="))
    {
        let option = args.remove(index);
        Some(PathBuf::from(
            option.trim_start_matches("--provider-package="),
        ))
    } else {
        None
    };
    let provider_approval = if let Some(index) = args
        .iter()
        .position(|a| a.starts_with("--provider-approval="))
    {
        let option = args.remove(index);
        Some(PathBuf::from(
            option.trim_start_matches("--provider-approval="),
        ))
    } else {
        None
    };
    if provider_package.is_some() != provider_approval.is_some() {
        return Err("--provider-package and --provider-approval must be supplied together".into());
    }
    let mut provider_plans: Vec<PathBuf> = Vec::new();
    while let Some(index) = args.iter().position(|a| a.starts_with("--provider-plan=")) {
        let option = args.remove(index);
        let raw = option.trim_start_matches("--provider-plan=");
        if raw.is_empty() {
            return Err("--provider-plan requires a file path".into());
        }
        provider_plans.push(PathBuf::from(raw));
    }
    let project_root = if args.first().is_some_and(|a| a == "--root") {
        if args.len() < 3 {
            return Err("--root requires a directory and command".into());
        }
        let root = PathBuf::from(args.remove(1));
        args.remove(0);
        Some(root)
    } else {
        None
    };
    let is_experimental_providers_compile = args
        .first()
        .is_some_and(|command| command == "providers-compile")
        && args.get(1).map(String::as_str) == Some("--experimental");
    let is_wasm_command = !is_experimental_providers_compile
        && args.first().is_some_and(|command| {
            command == "compile-wasm"
                || command == "compile-wasm-embed"
                || (target_wasm
                    && (command == "compile"
                        || command == "compile-web"
                        || command == "providers-compile"))
        });
    if std_manifest.is_some()
        && (!is_wasm_command
            || args[0] == "providers-compile"
            || !(wasm_embed || args[0] == "compile-wasm-embed")
            || provider_package.is_some()
            || !provider_plans.is_empty())
    {
        return Err("STD_TARGET: --std-manifest requires a WASM embed build without manual provider options".into());
    }
    if target_wasm && is_experimental_providers_compile {
        return Err(
            "--target=wasm is not supported with `providers-compile --experimental`; use `--target=wasm providers-compile SOURCE POLICY PACKAGE APPROVAL OUT`"
                .into(),
        );
    }
    if value_profile.is_some() && !is_wasm_command {
        return Err("--value-profile requires a WASM compile target".into());
    }
    if enable_ssr && !is_wasm_command {
        return Err("--enable-ssr requires a WASM compile target".into());
    }
    if immediate_shell && (!is_wasm_command || !per_actor_isolation) {
        return Err("--immediate-shell requires an isolated WASM target".into());
    }
    if (minify_js_flag || no_minify_js_flag) && !is_wasm_command {
        return Err("--minify-js and --no-minify-js require a WASM compile target".into());
    }
    if (per_actor_isolation_flag || no_per_actor_isolation_flag) && !is_wasm_command {
        return Err(
            "--per-actor-isolation and --no-per-actor-isolation require a WASM compile target"
                .into(),
        );
    }
    if minify_js_flag && !wodget::wasm::dom_shell::JS_MINIFICATION_AVAILABLE {
        return Err(
            "--minify-js requires the `minify-js` Cargo feature, which was disabled in this build"
                .into(),
        );
    }
    if (wasm_embed
        || runtime_dir.is_some()
        || provider_package.is_some()
        || !provider_plans.is_empty())
        && !is_wasm_command
    {
        return Err("--embed, --runtime-dir, --provider-package, --provider-approval and --provider-plan apply only to compile-wasm / compile-wasm-embed / --target=wasm".into());
    }
    if !provider_plans.is_empty()
        && !args.first().is_some_and(|c| c == "providers-compile")
        && provider_package.is_none()
    {
        return Err("--provider-plan requires --target=wasm providers-compile or --provider-package/--provider-approval".into());
    }
    if requested_target
        && !args.first().is_some_and(|command| {
            [
                "compile",
                "compile-web",
                "compile-wasm",
                "compile-wasm-embed",
                "providers-compile",
            ]
            .contains(&command.as_str())
        })
    {
        return Err(
            "--target applies only to compile, compile-web, compile-wasm, compile-wasm-embed and providers-compile"
                .into(),
        );
    }
    if application_base.as_str() != "/"
        && !args.first().is_some_and(|command| {
            [
                "compile",
                "compile-web",
                "compile-web-static",
                "compile-wasm",
                "compile-wasm-embed",
                "providers-compile",
            ]
            .contains(&command.as_str())
        })
    {
        return Err(
            "--application-base applies to compile, compile-web, compile-web-static, compile-wasm, compile-wasm-embed and providers-compile".into(),
        );
    }
    if has_limits
        && !args.first().is_some_and(|arg| {
            [
                "compile",
                "compile-web",
                "compile-web-static",
                "compile-wasm",
                "compile-wasm-embed",
                "check",
                "ir",
                "ast",
                "schema-policy",
                "providers-compile",
                "providers-check",
                "fmt",
                "migrate-labels",
                "format-data",
                "providers-schema",
                "flow-contract-schema",
            ]
            .contains(&arg.as_str())
        })
    {
        return Err("--limit applies to compiler commands and limits".into());
    }
    // A contract is never accepted and then left unchecked.
    let supports_flow_contract = args
        .first()
        .is_some_and(|command| matches!(command.as_str(), "check" | "compile" | "compile-web"))
        || is_wasm_command;
    if flow_contract.is_some() && !supports_flow_contract {
        return Err(
            "--flow-contract applies only to check, compile, compile-web, compile-wasm, compile-wasm-embed, and --target=wasm providers-compile".into(),
        );
    }
    if require_flow_contract && !supports_flow_contract {
        return Err(
            "--require-flow-contract applies only to check, compile, compile-web, compile-wasm, compile-wasm-embed, and --target=wasm providers-compile".into(),
        );
    }
    let supports_style_checks = supports_flow_contract
        || args
            .first()
            .is_some_and(|command| command == "compile-web-static");
    if strict_css && !supports_style_checks {
        return Err(
            "--strict-css applies only to check, compile, compile-web, compile-web-static, compile-wasm, compile-wasm-embed, and --target=wasm providers-compile".into(),
        );
    }
    if require_wcag_aa && !supports_style_checks {
        return Err(
            "--require-wcag-aa applies only to check, compile, compile-web, compile-web-static, compile-wasm, compile-wasm-embed, and --target=wasm providers-compile".into(),
        );
    }
    if a11y_report.is_some() && !supports_style_checks {
        return Err(
            "--a11y-report applies only to check, compile, compile-web, compile-web-static, compile-wasm, compile-wasm-embed, and --target=wasm providers-compile".into(),
        );
    }
    // All supported publishing commands take OUT last. Validate before
    // creating report directories or touching any previous build.
    if let Some(report) = a11y_report.as_deref()
        && let [command, .., out] = args.as_slice()
        && command != "check"
    {
        check_report_destination(report, Path::new(out))?;
    }
    // When `--a11y-report` is requested, collect the full ledger before failing
    // on `--require-wcag-aa` so CI always receives `wcag-ledger.json` even on failure.
    let deferred_require_wcag_aa = require_wcag_aa && a11y_report.is_none();
    let check_options = wodget::check::CheckOptions {
        strict_css,
        require_wcag_aa: deferred_require_wcag_aa,
    };
    if require_flow_contract && flow_contract.is_none() {
        let diagnostic = wodget::flow_contract::require_contract(None)
            .expect_err("missing required flow contract");
        return Err(diagnostic.to_string().into());
    }
    match args.as_slice() {
        [command, source, policy, package, approval, out]
            if command == "providers-compile" && target_wasm =>
        {
            use wodget::providers::neutral::{admission, files};
            let error = |e| format!("provider metadata rejected: {e:?}");
            let policy = admission::read_language_policy(&files::read(std::path::Path::new(policy))?)?;
            let inputs = admission::Inputs::parse(&files::read(std::path::Path::new(package))?).map_err(error)?;
            let approval = admission::parse_policy(&files::read(std::path::Path::new(approval))?).map_err(error)?;
            let neutral_plans = load_neutral_plans(&provider_plans)?;
            let linked = source_files::load(std::path::Path::new(source), project_root.as_deref())?;
            let parsed_contract = load_flow_contract(flow_contract, require_flow_contract)?;
            let contract_opts = parsed_contract
                .as_ref()
                .map(wodget::check::ContractOptions::new);
            let options = wodget::wasm::WasmEmitOptions {
                value_profile,
                base: application_base,
                embed: wasm_embed,
                runtime_dir,
                neutral_plans,
                enable_ssr,
                minify_js,
                per_actor_isolation,
                staged_isolation: !immediate_shell,
                strict_css,
                require_wcag_aa: deferred_require_wcag_aa,
                ..wodget::wasm::WasmEmitOptions::default()
            };
            let bundle = wodget::wasm::compile_wasm_neutral_linked_with_contract(
                &linked,
                &policy,
                profile,
                &inputs,
                &approval,
                contract_opts,
                &options,
            )
            .map_err(report_contract_failure)?;
            write_and_enforce_a11y_report(
                &bundle.a11y_ledger,
                a11y_report.as_deref(),
                require_wcag_aa,
            )?;
            let outcome = bundle.write_to_with_outcome(&PathBuf::from(out))?;
            report_wasm_publish_outcome(out, &outcome);
            for warning in &bundle.warnings {
                println!("warning: {warning}");
            }
            let fc = &bundle.manifest.flow_contract;
            let mode = if wasm_embed { "embed" } else { "standalone" };
            let isolation = bundle
                .manifest
                .actor_isolation
                .map(wodget::wasm::ActorIsolationMode::as_str)
                .unwrap_or("shared");
            println!(
                "Compiled provider-neutral WASM ({mode}, actor_isolation={isolation}, {} actors, {} slices, {} B WIR, 0 B app.js, 0 B ses.js) bundle into {out}; flow contract {}: {} ({} rules).",
                bundle.manifest.actor_count,
                bundle.wir_slice_count(),
                bundle.total_wir_bytes(),
                fc.contract_identity,
                fc.status,
                fc.rule_count
            );
        }
        [command, experimental, source, policy, package, approval, build, material_root, out] if command == "providers-compile" && experimental == "--experimental" && !target_wasm => {
            if requested_application_base {
                return Err("--application-base is not supported by provider-neutral module builds".into());
            }
            use wodget::providers::neutral::{admission,build::Plan,files};
            let error=|e| format!("provider metadata rejected: {e:?}");
            let policy=admission::read_language_policy(&files::read(std::path::Path::new(policy))?)?;
            let plan=Plan::parse(&files::read(std::path::Path::new(build))?).map_err(error)?;
            let inputs=admission::Inputs::parse(&files::read(std::path::Path::new(package))?).map_err(error)?;
            let approval=admission::parse_policy(&files::read(std::path::Path::new(approval))?).map_err(error)?;
            let linked=source_files::load(std::path::Path::new(source),project_root.as_deref())?;
            let checked=plan.admit(&linked.program,&policy,profile,&inputs,&approval)?;
            let materials=files::load_build_materials(std::path::Path::new(material_root),&plan,&checked)?;
            let mut artifacts=plan.emit(&checked,&materials)?;
            artifacts.files.insert("modules.json".into(),serde_json::to_string_pretty(&linked.manifest)?);
            artifacts.write_to(&PathBuf::from(out))?;
            for warning in artifacts.warnings { println!("warning: {warning}"); }
            // This command reads no flow contract, so it checks the empty one.
            println!("Compiled experimental PN2 module into {out}; flow contract {}: {}. No flow rule was checked. Host installation requires independent provider approval.",wodget::flow_contract::Contract::empty().identity(),wodget::flow_contract::ContractStatus::NotRequested.name());
        }
        [command,source,policy,package,approval,out] if command == "providers-check" => {
            use wodget::providers::neutral::{admission,files};
            let error=|e| format!("provider metadata rejected: {e:?}");
            let policy=admission::read_language_policy(&files::read(std::path::Path::new(policy))?)?;
            let inputs=admission::Inputs::parse(&files::read(std::path::Path::new(package))?).map_err(error)?;
            let approval=admission::parse_policy(&files::read(std::path::Path::new(approval))?).map_err(error)?;
            let linked=source_files::load(std::path::Path::new(source),project_root.as_deref())?;
            let checked=admission::check(&linked.program,&policy,profile,&inputs,&approval)?;
            let mut artifacts=checked.inspection_artifacts();
            artifacts.files.insert("modules.json".into(),serde_json::to_string_pretty(&linked.manifest)?);
            artifacts.write_to(&PathBuf::from(out))?;
            println!("Provider requirements and bindings admitted. Inspection artifacts only; runtime injection/bundling is not enabled by this command.");
        }
        [command,requirements,approval] if command == "providers-report" => {
            use wodget::providers::neutral::{admission,files};
            let error=|e| format!("provider metadata rejected: {e:?}");
            let requirements=admission::parse_requirements(&files::read(std::path::Path::new(requirements))?).map_err(error)?;
            let approval=admission::parse_policy(&files::read(std::path::Path::new(approval))?).map_err(error)?;
            let result=wodget::boundary::admission::compatible(&requirements,&approval);
            // No source program is read here, so no flow contract is checked:
            // the identity is the empty contract's and the status says so.
            println!("{}",serde_json::json!({"schema_version":2,"compatible":result.is_ok(),"rejection":result.err().map(|e|format!("{e:?}")),"approval":false,"contract_identity":wodget::flow_contract::Contract::empty().identity(),"status":wodget::flow_contract::ContractStatus::NotRequested.name()}));
            if result.is_err() {return Err("provider requirements are incompatible with independent policy".into());}
        }
        [command, out, zones @ ..] if command == "format-data" => {
            let tables=wodget::values::formatting::pinned::generate(zones)?;
            fs::write(out,tables.json()?)?;
            println!("Generated UIX-13.v1 en-US tables with {} named zones; SHA-256 {}",zones.len(),tables.digest()?);
        }
        [command, rest @ ..] if command == "fmt" => {
            wodget::format_files::run(rest, project_root.as_deref())?;
        }
        [command, ..] if command == "flow" => {
            return Err(format!("{}; `check --flow-contract=FILE SOURCE POLICY` reports each rule of a flow contract and the flow that violates it",wodget::removed::error_text("the `flow` command, with its exhaustive flow report,")).into());
        }
        [command, source, policy] if command == "ir" => {
            let policy=Policy::from_json(&fs::read_to_string(policy)?)?;
            let linked=source_files::load(std::path::Path::new(source),project_root.as_deref())?;let artifacts=linked.compile_profile_at(&policy,true,profile,&application_base)?;
            println!("{}", artifacts.files["ir.json"]);
        }
        [command, rest @ ..] if command == "migrate-labels" => {
            // The migration reads only the files it is named, as written: an
            // option of another command is refused, never accepted and
            // ignored.
            if project_root.is_some() || requested_profile {
                return Err(wodget::migration::files::global_option_refused().into());
            }
            wodget::migration::files::run(rest)?;
        }
        [command, source, policy] if command == "check" => {
            let policy=Policy::from_json(&fs::read_to_string(policy)?)?;
            let linked=source_files::load(std::path::Path::new(source),project_root.as_deref())?;
            let Some(path)=flow_contract else {
                let checked=linked.check_profile_with_options(&policy,profile,check_options)?;
                write_and_enforce_a11y_report(
                    checked.a11y_ledger(),
                    a11y_report.as_deref(),
                    require_wcag_aa,
                )?;
                for warning in &checked.warnings { println!("warning: {warning}"); }
                println!("Admitted program; {}.",contract_status(checked.flow_contract_identity(),checked.flow_contract()));
                return Ok(());
            };
            let contract=load_flow_contract(Some(path), require_flow_contract)?.expect("contract loaded");
            let checked=match linked.check_profile_with_contract_and_options(&policy,profile,wodget::check::ContractOptions::new(&contract),check_options) {
                Ok(checked) => checked,
                Err(failure) => {
                    let Some(report)=failure.report else { return Err(failure.diagnostic.into()); };
                    for diagnostic in &report.diagnostics {
                        eprintln!("{diagnostic}");
                        for related in &diagnostic.related {
                            eprintln!("  {}:{}:{}: {}",related.source.as_deref().unwrap_or("source"),related.line,related.column,related.message);
                        }
                    }
                    for rule in &report.rules {
                        print_rule_status(rule);
                    }
                    return Err("flow contract check failed".into());
                }
            };
            write_and_enforce_a11y_report(
                checked.a11y_ledger(),
                a11y_report.as_deref(),
                require_wcag_aa,
            )?;
            for warning in &checked.warnings { println!("warning: {warning}"); }
            let report=checked.flow_contract();
            for node in report.nodes.iter().filter(|node| !node.used) {
                println!("flow contract node {} has no occurrence in this program; a rule that uses it passes with no reachable flow",node.id);
            }
            println!("Admitted program; {}.",contract_status(checked.flow_contract_identity(),report));
        }
        [command, source] if command == "ast" => {
            let linked=source_files::load(std::path::Path::new(source),project_root.as_deref())?;let program=linked.program;
            println!("{}", serde_json::to_string_pretty(&program)?);
        }
        [command, source, policy, plan, rest @ ..] if
            (command=="transfer-requirements" && rest.is_empty()) ||
            (command=="transfer-check" && rest.len()==1) => {
            if profile!=wodget::web::profile::Profile::Uix1 {return Err("transfer design requires web-uix-1".into())}
            let linked=source_files::load(std::path::Path::new(source),project_root.as_deref())?;
            let policy=fs::read_to_string(policy)?;
            let plan=fs::read_to_string(plan)?;
            let report=if let [approval]=rest {
                wodget::language::transfer::check(&linked.program,&policy,&plan,&fs::read_to_string(approval)?)?
            } else {
                wodget::language::transfer::requirements(&linked.program,&policy,&plan)?
            };
            println!("{}",serde_json::to_string_pretty(&report)?);
        }
        [command, source] if command == "schema-policy" => {
            let linked=source_files::load(std::path::Path::new(source),project_root.as_deref())?;
            let schemas=wodget::language::schema_policy::inspect(&linked.program)?;
            println!("{}",serde_json::to_string_pretty(&schemas)?);
        }
        [command, source, policy, adapter, out] if command == "compile-web-static" => {
            let policy=Policy::from_json(&fs::read_to_string(policy)?)?;
            let linked=source_files::load(std::path::Path::new(source),project_root.as_deref())?;
            let checked=linked.check_profile_with_options(&policy,profile,check_options)?;
            write_and_enforce_a11y_report(checked.a11y_ledger(), a11y_report.as_deref(), require_wcag_aa)?;
            let bytes=if adapter=="-" {None}else{Some(fs::read_to_string(adapter)?)};
            wodget::web::static_execution::emit_at(&checked,bytes.as_deref(), &application_base)?.write_to(&PathBuf::from(out))?;
            println!("Compiled static checked web assets into {out}");
        }
        [command, source, policy, out]
            if command == "compile-wasm"
                || command == "compile-wasm-embed"
                || (target_wasm && (command == "compile" || command == "compile-web")) =>
        {
            let embed = wasm_embed || command == "compile-wasm-embed";
            let mut options = wodget::wasm::WasmEmitOptions {
                value_profile,
                base: application_base,
                embed,
                runtime_dir,
                enable_ssr,
                minify_js,
                per_actor_isolation,
                staged_isolation: !immediate_shell,
                strict_css,
                require_wcag_aa: deferred_require_wcag_aa,
                ..wodget::wasm::WasmEmitOptions::default()
            };
            let entry = std::path::Path::new(source);
            let root = project_root.as_deref();
            let (linked, policy, admission) = if let Some(path) = std_manifest {
                use std::io::Read;
                use wodget::language::stdlib;
                let mut bytes = Vec::new();
                fs::File::open(path)?
                    .take(stdlib::MANIFEST_BYTES as u64 + 1)
                    .read_to_end(&mut bytes)?;
                let policy = Policy::from_json(&fs::read_to_string(policy)?)?;
                let resolved = stdlib::load(entry, root, policy, &bytes)?;
                (resolved.linked, resolved.policy, resolved.admission)
            } else if let (Some(pkg_path), Some(app_path)) = (provider_package, provider_approval) {
                use wodget::providers::neutral::{admission, files};
                let error = |e| format!("provider metadata rejected: {e:?}");
                let policy =
                    admission::read_language_policy(&files::read(std::path::Path::new(policy))?)?;
                let inputs = admission::Inputs::parse(&files::read(&pkg_path)?).map_err(error)?;
                let approval = admission::parse_policy(&files::read(&app_path)?).map_err(error)?;
                options.neutral_plans = load_neutral_plans(&provider_plans)?;
                (source_files::load(entry, root)?, policy, Some((inputs, approval)))
            } else {
                let policy = Policy::from_json(&fs::read_to_string(policy)?)?;
                (source_files::load(entry, root)?, policy, None)
            };
            let parsed_contract = load_flow_contract(flow_contract, require_flow_contract)?;
            let contract_opts = parsed_contract.as_ref().map(wodget::check::ContractOptions::new);
            let bundle = if let Some((inputs, approval)) = admission {
                wodget::wasm::compile_wasm_neutral_linked_with_contract(
                    &linked, &policy, profile, &inputs, &approval, contract_opts, &options,
                )
            } else {
                wodget::wasm::compile_wasm_linked(
                    &linked, &policy, profile, contract_opts, &options,
                )
            }
            .map_err(report_contract_failure)?;
            write_and_enforce_a11y_report(
                &bundle.a11y_ledger,
                a11y_report.as_deref(),
                require_wcag_aa,
            )?;
            let outcome = bundle.write_to_with_outcome(&PathBuf::from(out))?;
            report_wasm_publish_outcome(out, &outcome);
            for warning in &bundle.warnings {
                println!("warning: {warning}");
            }
            let fc = &bundle.manifest.flow_contract;
            let mode = if embed { "embed" } else { "standalone" };
            let isolation = bundle
                .manifest
                .actor_isolation
                .map(wodget::wasm::ActorIsolationMode::as_str)
                .unwrap_or("shared");
            println!(
                "Compiled WASM ({mode}, actor_isolation={isolation}, {} actors, {} slices, {} B WIR, 0 B app.js, 0 B ses.js) bundle into {out}; flow contract {}: {} ({} rules).",
                bundle.manifest.actor_count,
                bundle.wir_slice_count(),
                bundle.total_wir_bytes(),
                fc.contract_identity,
                fc.status,
                fc.rule_count
            );
        }
        [command, source, policy, out] if command == "compile" || command == "compile-web" => {
            let policy=Policy::from_json(&fs::read_to_string(policy)?)?;
            let linked=source_files::load(std::path::Path::new(source),project_root.as_deref())?;
            let checked = if let Some(contract) = load_flow_contract(flow_contract, require_flow_contract)? {
                linked
                    .check_profile_with_contract_and_options(
                        &policy,
                        profile,
                        wodget::check::ContractOptions::new(&contract),
                        check_options,
                    )
                    .map_err(report_contract_failure)?
            } else {
                linked.check_profile_with_options(&policy, profile, check_options)?
            };
            write_and_enforce_a11y_report(
                checked.a11y_ledger(),
                a11y_report.as_deref(),
                require_wcag_aa,
            )?;
            let artifacts = linked.emit_checked_at(&checked, command == "compile", &application_base);
            artifacts.write_to(&PathBuf::from(out))?;
            for warning in artifacts.warnings { println!("warning: {warning}"); }
            println!(
                "Compiled HTML/CSS/JS + SES + AST + typed IR into {out}; {}.",
                contract_status(checked.flow_contract_identity(), checked.flow_contract())
            );
        }
        [command, out, port] if command == "serve-crm" || command == "serve-fixtures" => server::serve_crm(PathBuf::from(out),port.parse()?)?,
        [command, out, port] if command == "serve" => server::serve(PathBuf::from(out),port.parse()?)?,
        [command] if command == "registry-check" => {
            let registry: serde_json::Value=serde_json::from_str(&fs::read_to_string("docs/systems.json")?)?;
            let rows=registry["obligations"].as_array().ok_or("missing obligations")?;
            let mut ids=std::collections::BTreeSet::new();
            for row in rows {
                let id=row["id"].as_str().ok_or("missing id")?;
                if !ids.insert(id) || row["level"]!="C1" { return Err("invalid obligation id/level".into()); }
                for path in row["paths"].as_array().ok_or("missing paths")? {
                    if !PathBuf::from(path.as_str().ok_or("invalid path")?).is_file() { return Err(format!("missing source for {id}").into()); }
                }
            }
            let coverage_summary = wodget::boundary::catalog::validate_coverage_ledger_files(
                std::path::Path::new("docs/coverage-ledger.json"),
                std::path::Path::new("docs/flow-path-inventory.md"),
                Some(std::path::Path::new(".")),
            )?;
            println!(
                "{} C1 obligations: contracts and source paths valid; coverage ledger valid ({} boundaries, {} flow-path families); no proofs executed.",
                rows.len(),
                coverage_summary.boundaries,
                coverage_summary.flow_paths
            );
        }
        _ => return Err("Usage: wodget [--root DIRECTORY] [--limit=NAME=VALUE] [--target-profile=web-legacy|web-uix-1] [--target=web|wasm] [--embed] [--enable-ssr] [--minify-js|--no-minify-js] [--per-actor-isolation|--no-per-actor-isolation] [--immediate-shell] [--runtime-dir=DIR] [--value-profile=bounded|complete] [--provider-package=FILE --provider-approval=FILE] [--provider-plan=FILE] [--flow-contract=FILE] [--require-flow-contract] [--strict-css] [--require-wcag-aa] [--a11y-report=FILE] [--application-base=/apps/name/] fmt [--check|--write] FILE... | check SOURCE POLICY | migrate-labels [--check|--write] FILE... | ir SOURCE POLICY | ast SOURCE | schema-policy SOURCE | transfer-requirements SOURCE POLICY PLAN | transfer-check SOURCE POLICY PLAN APPROVAL | providers-compile --experimental SOURCE POLICY PACKAGE APPROVAL BUILD MATERIAL_ROOT OUT | providers-check SOURCE POLICY PACKAGE APPROVAL OUT | providers-report REQUIREMENTS APPROVAL | compile SOURCE POLICY OUT | compile-wasm SOURCE POLICY OUT | compile-wasm-embed SOURCE POLICY OUT | compile-web-static SOURCE POLICY ADAPTER_OR_DASH OUT | serve OUT PORT | lsp [--workspace DIR] | mcp --workspace DIR [--policy FILE] [--flow-contract FILE] [--readonly] [--enable-browser-preview] | limits | registry-check | format-data OUT [ZONE...]".into()),
    }
    Ok(())
}

// Resolve caller-selected aliases without creating missing directories.
// As with the bundle writers, the caller controls the parent directories
// throughout publication.
fn resolved_destination(path: &Path) -> std::io::Result<PathBuf> {
    use std::path::Component;
    let mut resolved = PathBuf::new();
    for part in std::path::absolute(path)?.components() {
        match part {
            Component::ParentDir => {
                resolved.pop();
            }
            Component::Normal(name) => {
                resolved.push(name);
                match fs::symlink_metadata(&resolved) {
                    Ok(_) => resolved = resolved.canonicalize()?,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => return Err(e),
                }
            }
            _ => resolved.push(part),
        }
    }
    #[cfg(windows)]
    let resolved = PathBuf::from(resolved.to_string_lossy().to_lowercase());
    Ok(resolved)
}

fn check_report_destination(report: &Path, out: &Path) -> std::io::Result<()> {
    let inside = std::path::absolute(report)?.starts_with(std::path::absolute(out)?);
    let output = resolved_destination(out)?;
    let report = resolved_destination(report)?;
    if inside || report.starts_with(&output) || output.starts_with(&report) {
        return Err(std::io::Error::other(
            "--a11y-report must be outside the bundle output directory",
        ));
    }
    Ok(())
}

// Replacing the directory entry avoids truncating a published artifact if
// the selected report happens to be a hard link to that artifact.
fn publish_report(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let previous = match fs::symlink_metadata(path) {
        Ok(m) if m.is_file() && !m.permissions().readonly() => Some(m.permissions()),
        Ok(_) => {
            return Err(std::io::Error::other(
                "--a11y-report requires a writable regular file",
            ));
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    let temporary = path.with_file_name(format!(".wodget-a11y-{}.tmp", std::process::id()));
    let mut file = fs::File::create_new(&temporary)?;
    let result = (|| {
        if let Some(permissions) = previous {
            file.set_permissions(permissions)?;
        }
        file.write_all(bytes)?;
        file.sync_all()
    })();
    drop(file);
    let result = result.and_then(|()| fs::rename(&temporary, path));
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}

fn write_and_enforce_a11y_report(
    ledger: &wodget::analysis::a11y::WcagLedger,
    report_path: Option<&std::path::Path>,
    require_wcag_aa: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let Some(report_path) = report_path else {
        return Ok(());
    };
    let mut out_ledger = ledger.clone();
    out_ledger.finalize_for_mode(require_wcag_aa);
    if let Some(parent) = report_path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    publish_report(report_path, &serde_json::to_vec_pretty(&out_ledger)?)?;
    if require_wcag_aa && out_ledger.tier1_static.violation_count > 0 {
        for finding in &out_ledger.tier1_static.diagnostics {
            eprintln!(
                "error: {}:{}:{}: {} [WCAG {}]: {} (fix: {})",
                finding.source.as_deref().unwrap_or("entry"),
                finding.line,
                finding.column,
                finding.code,
                finding.wcag_sc.join(", "),
                finding.message,
                finding.quick_fix
            );
        }
        return Err(format!(
            "WCAG 2.2 AA check failed with {} violation(s)",
            out_ledger.tier1_static.violation_count
        )
        .into());
    }
    Ok(())
}

fn report_wasm_publish_outcome(out: &str, outcome: &wodget::wasm::PublishOutcome) {
    if outcome.cleanup_warnings.is_empty() && outcome.pending_cleanup.is_empty() {
        return;
    }
    eprintln!(
        "warning: committed WASM bundle generation {} into {out}, but post-commit cleanup encountered {} issue(s) (committed bundle is live):",
        outcome.generation_id,
        outcome.cleanup_warnings.len()
    );
    for warning in &outcome.cleanup_warnings {
        eprintln!("  warning: {warning}");
    }
    if !outcome.pending_cleanup.is_empty() {
        let paths: Vec<&str> = outcome
            .pending_cleanup
            .iter()
            .map(|entry| entry.path.as_str())
            .collect();
        eprintln!(
            "  recovery: pending stale artifact(s) [{}] are persisted in {out}/{}/{} and will be retried automatically on the next rebuild once unlocked, or you can remove them manually.",
            paths.join(", "),
            wodget::wasm::GENERATIONS_DIR_NAME,
            wodget::wasm::GENERATION_STATE_FILE,
        );
    }
}

fn load_flow_contract(
    path: Option<PathBuf>,
    require_flow_contract: bool,
) -> Result<Option<wodget::flow_contract::Contract>, Box<dyn std::error::Error>> {
    match path {
        Some(path) => {
            let contract =
                wodget::flow_contract::Contract::from_boundary(Some(&fs::read_to_string(path)?))
                    .map_err(|error| error.to_string())?;
            if require_flow_contract {
                wodget::flow_contract::require_contract(Some(&contract))
                    .map_err(|diagnostic| diagnostic.to_string())?;
            }
            Ok(Some(contract))
        }
        None => {
            if require_flow_contract {
                let diagnostic = wodget::flow_contract::require_contract(None)
                    .expect_err("missing required flow contract");
                return Err(diagnostic.to_string().into());
            }
            Ok(None)
        }
    }
}

fn print_rule_status(rule: &wodget::flow_contract::analysis::RuleReport) {
    if rule.grouped {
        eprintln!(
            "rule {} (from {}): {}",
            rule.id,
            rule.from,
            rule.status.name()
        );
    } else {
        eprintln!("rule {}: {}", rule.id, rule.status.name());
    }
}

fn report_contract_failure(failure: wodget::check::ContractFailure) -> Box<dyn std::error::Error> {
    let Some(report) = failure.report else {
        return failure.diagnostic.into();
    };
    for diagnostic in &report.diagnostics {
        eprintln!("{diagnostic}");
        for related in &diagnostic.related {
            eprintln!(
                "  {}:{}:{}: {}",
                related.source.as_deref().unwrap_or("source"),
                related.line,
                related.column,
                related.message
            );
        }
    }
    for rule in &report.rules {
        print_rule_status(rule);
    }
    "flow contract check failed".into()
}

fn load_neutral_plans(
    paths: &[PathBuf],
) -> Result<
    std::collections::BTreeMap<String, wodget::providers::neutral::plans::CheckedPlan>,
    Box<dyn std::error::Error>,
> {
    use wodget::providers::neutral::{files, plans};
    let mut map = std::collections::BTreeMap::new();
    for path in paths {
        let raw = files::read(path)?;
        let checked = plans::parse(&raw)
            .map_err(|e| format!("provider plan `{}` rejected: {e:?}", path.display()))?;
        map.insert(checked.digest().to_owned(), checked);
    }
    Ok(map)
}
/// The contract part of a status line: the identity of the contract the
/// compilation was given and its status. `checked` says every rule of the
/// contract was checked against this source and policy and none failed.
fn contract_status(identity: &str, report: &wodget::flow_contract::analysis::Report) -> String {
    let status = report
        .status
        .map_or("failed", wodget::flow_contract::ContractStatus::name);
    let rules = report.rules.len();
    if rules == 0 {
        format!("flow contract {identity}: {status} (0 rules). No flow rule was checked")
    } else {
        format!("flow contract {identity}: {status} ({rules} rules)")
    }
}
fn main() -> ExitCode {
    // Windows main stacks are 1 MiB; unoptimized view checking uses about 64 KiB per
    // nesting level, so declared limits must not depend on the platform default.
    let (args, limits, has_limits) = match arguments() {
        Ok(args) => args,
        Err(error) => {
            eprintln!("{error}");
            return ExitCode::FAILURE;
        }
    };
    let stack_bytes = limits.run(wodget::limits::compiler_stack_bytes);
    let result = std::thread::Builder::new()
        .name("wodget".into())
        .stack_size(stack_bytes)
        .spawn(move || run(args, limits, has_limits).map_err(|e| e.to_string()))
        .map_err(|error| format!("could not start compiler worker: {error}"))
        .and_then(|thread| {
            thread
                .join()
                .map_err(|_| "compiler thread panicked".to_owned())
        })
        .and_then(|result| result);
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
