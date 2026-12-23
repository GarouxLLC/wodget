//! Fast, non-Verus verification ledger and CI coverage check.
use crate::gate;
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};
type Error = Box<dyn std::error::Error>;

const ALLOWED_OBLIGATION_STATUSES: &[&str] = &[
    "verified",
    "verified_shared_core",
    "verified_reference_model",
    "pending",
    "conditional_unproved",
    "failed",
];

#[derive(Debug, Clone)]
pub struct LedgerSummary {
    pub families: usize,
    pub total_obligations: usize,
    pub verified_verus_obligations: u64,
    pub active_gates: usize,
    pub crates_checked: usize,
}

fn is_verified_status(status: &str) -> bool {
    matches!(
        status,
        "verified" | "verified_shared_core" | "verified_reference_model"
    )
}

fn require_non_empty_str<'a>(
    obj: &'a serde_json::Map<String, Value>,
    key: &str,
    ctx: &str,
) -> Result<&'a str, Error> {
    let val = obj
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("{ctx}: missing string field `{key}`"))?;
    if val.trim().is_empty() {
        return Err(format!("{ctx}: field `{key}` must be non-empty").into());
    }
    Ok(val)
}

fn validate_function_inventory(
    path: &Path,
    expected_crate_name: &str,
    expected_count: u64,
) -> Result<(), Error> {
    gate::ordinary_file(path)?;
    let raw: Value = serde_json::from_slice(&fs::read(path)?)?;
    let obj = raw
        .as_object()
        .ok_or_else(|| format!("{}: top-level must be an object", path.display()))?;
    if obj.get("schema_version").and_then(Value::as_u64) != Some(1) {
        return Err(format!("{}: schema_version must be 1", path.display()).into());
    }
    let project_fns = obj
        .get("project_functions")
        .and_then(Value::as_array)
        .ok_or_else(|| format!("{}: missing project_functions array", path.display()))?;
    if project_fns.is_empty() {
        return Err(format!("{}: project_functions must be non-empty", path.display()).into());
    }
    let prefix = format!("{expected_crate_name}::");
    for item in project_fns {
        let name = item
            .as_str()
            .ok_or_else(|| format!("{}: non-string project_functions entry", path.display()))?;
        if !name.starts_with(&prefix) {
            return Err(format!(
                "{}: project function `{name}` does not start with `{prefix}`",
                path.display()
            )
            .into());
        }
    }
    let imported_fns = obj
        .get("imported_functions")
        .and_then(Value::as_array)
        .ok_or_else(|| format!("{}: missing imported_functions array", path.display()))?;
    if imported_fns
        .iter()
        .any(|v| v.as_str().is_none_or(str::is_empty))
    {
        return Err(format!("{}: invalid imported_functions entry", path.display()).into());
    }
    let minimum = obj
        .get("minimum_verified_obligations")
        .and_then(Value::as_u64)
        .ok_or_else(|| {
            format!(
                "{}: missing minimum_verified_obligations integer",
                path.display()
            )
        })?;
    if minimum == 0 || minimum != expected_count {
        return Err(format!(
            "{}: minimum_verified_obligations ({minimum}) does not match theorems.json verified_obligation_count ({expected_count})",
            path.display()
        )
        .into());
    }
    Ok(())
}

fn validate_readme_ledger(
    readme: &str,
    family_counts: &BTreeMap<String, u64>,
    obligation_statuses: &BTreeMap<String, (String, String)>,
) -> Result<(), Error> {
    if readme.contains("46 obligations") {
        return Err("verification/README.md still contains stale `46 obligations` count".into());
    }
    let mut parsed_obligations: BTreeMap<String, (String, String)> = BTreeMap::new();
    let mut parsed_family_counts: BTreeMap<String, u64> = BTreeMap::new();

    for line in readme.lines() {
        let trimmed = line.trim();
        if !trimmed.starts_with('|') || !trimmed.ends_with('|') {
            continue;
        }
        let cells: Vec<&str> = trimmed
            .trim_matches('|')
            .split('|')
            .map(|c| c.trim().trim_matches('`'))
            .collect();
        // Match rows in the obligation ledger table: | ID | Family | Status | ... |
        if cells.len() >= 3 && obligation_statuses.contains_key(cells[0]) {
            let id = cells[0].to_owned();
            let family = cells[1].to_owned();
            let status = cells[2].to_owned();
            if parsed_obligations
                .insert(id.clone(), (family, status))
                .is_some()
            {
                return Err(format!(
                    "verification/README.md lists obligation `{id}` more than once in ledger table"
                )
                .into());
            }
        }
        // Match rows in the family summary table: | Family | Crate | Verified Verus obligations | ... |
        if cells.len() >= 3 && family_counts.contains_key(cells[0]) {
            if let Ok(count) = cells[2].parse::<u64>() {
                parsed_family_counts.insert(cells[0].to_owned(), count);
            }
        }
    }

    for (id, (expected_family, expected_status)) in obligation_statuses {
        let Some((readme_family, readme_status)) = parsed_obligations.get(id) else {
            return Err(format!(
                "verification/README.md obligation ledger missing `{id}` ({expected_family})"
            )
            .into());
        };
        if readme_family != expected_family {
            return Err(format!(
                "verification/README.md family mismatch for `{id}`: expected `{expected_family}`, found `{readme_family}`"
            )
            .into());
        }
        if readme_status != expected_status {
            return Err(format!(
                "verification/README.md status mismatch for `{id}`: expected `{expected_status}`, found `{readme_status}`"
            )
            .into());
        }
    }

    for (family, expected_count) in family_counts {
        let Some(readme_count) = parsed_family_counts.get(family) else {
            return Err(format!(
                "verification/README.md family ledger missing verified obligation count for `{family}`"
            )
            .into());
        };
        if readme_count != expected_count {
            return Err(format!(
                "verification/README.md verified obligation count mismatch for `{family}`: expected {expected_count}, found {readme_count}"
            )
            .into());
        }
    }

    Ok(())
}

fn validate_ci_coverage(root: &Path, active_gate_families: &[String]) -> Result<usize, Error> {
    let ci_path = root.join(".github/workflows/ci.yml");
    let setup_path = root.join(".github/actions/setup/action.yml");
    let ci_text = fs::read_to_string(&ci_path)?;
    let setup_text = fs::read_to_string(&setup_path)?;

    let crates_dir = root.join("crates");
    let mut crate_manifests = Vec::new();
    for entry in fs::read_dir(&crates_dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.is_dir() && path.join("Cargo.toml").is_file() {
            let name = entry
                .file_name()
                .into_string()
                .map_err(|_| "non-UTF8 crate directory name")?;
            crate_manifests.push(format!("crates/{name}/Cargo.toml"));
        }
    }
    crate_manifests.sort();
    if crate_manifests.is_empty() {
        return Err("no crate Cargo.toml files found under crates/".into());
    }

    // Split ci.yml into lint section and test section to verify every crate is
    // covered by BOTH formatting/clippy and native test steps.
    let lint_idx = ci_text
        .find("Format and lint public compiler/tooling")
        .ok_or(".github/workflows/ci.yml missing Format and lint step")?;
    let test_idx = ci_text
        .find("Native tests and explicit evidence-feature regression")
        .ok_or(".github/workflows/ci.yml missing Native tests step")?;
    let browser_idx = ci_text
        .find("Browser compiler and website build")
        .ok_or(".github/workflows/ci.yml missing Browser compiler build step")?;
    if !(lint_idx < test_idx && test_idx < browser_idx) {
        return Err(".github/workflows/ci.yml job step ordering unexpected".into());
    }
    let lint_section = &ci_text[lint_idx..test_idx];
    let test_section = &ci_text[test_idx..browser_idx];

    for manifest in &crate_manifests {
        if !lint_section.contains(manifest.as_str()) {
            return Err(format!(
                ".github/workflows/ci.yml Format and lint step missing `{manifest}`"
            )
            .into());
        }
        if !test_section.contains(manifest.as_str()) {
            return Err(
                format!(".github/workflows/ci.yml Native tests step missing `{manifest}`").into(),
            );
        }
        if !setup_text.contains(manifest.as_str()) {
            return Err(format!(".github/actions/setup/action.yml missing `{manifest}`").into());
        }
    }

    if !test_section.contains("ledger-check") {
        return Err(
            ".github/workflows/ci.yml rust job missing `release-hardening ledger-check`".into(),
        );
    }

    let formal_idx = ci_text
        .find("formal:")
        .ok_or(".github/workflows/ci.yml missing formal job")?;
    let formal_section = &ci_text[formal_idx..];
    if !formal_section.contains("formal --target") {
        return Err(
            ".github/workflows/ci.yml formal job must invoke `formal --target` matrix".into(),
        );
    }
    for family in active_gate_families {
        if !formal_section.contains(family.as_str()) {
            return Err(format!(
                ".github/workflows/ci.yml formal matrix missing active gate target `{family}`"
            )
            .into());
        }
    }

    Ok(crate_manifests.len())
}

pub fn run(root: &Path) -> Result<LedgerSummary, Error> {
    let root = root.canonicalize()?;
    let verification_dir = root.join("verification");
    gate::ordinary_file(&verification_dir)?;

    let mut families = Vec::new();
    for entry in fs::read_dir(&verification_dir)? {
        let entry = entry?;
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| "non-UTF8 verification family directory")?;
        if name.starts_with('.') {
            continue;
        }
        families.push(name);
    }
    families.sort();
    if families.is_empty() {
        return Err("no verification families found under verification/".into());
    }

    let mut all_premises: BTreeSet<String> = BTreeSet::new();
    let mut referenced_premises: Vec<(String, String)> = Vec::new();
    let mut obligation_statuses: BTreeMap<String, (String, String)> = BTreeMap::new();
    let mut family_counts: BTreeMap<String, u64> = BTreeMap::new();
    let mut active_gate_families: Vec<String> = Vec::new();
    let mut total_verified_verus: u64 = 0;

    for family in &families {
        let family_dir = verification_dir.join(family);

        // 1. Validate trusted-assumptions.json
        let assumptions_path = family_dir.join("trusted-assumptions.json");
        gate::ordinary_file(&assumptions_path)?;
        let assumptions_val: Value = serde_json::from_slice(&fs::read(&assumptions_path)?)?;
        let assumptions_obj = assumptions_val.as_object().ok_or_else(|| {
            format!("verification/{family}/trusted-assumptions.json: top-level must be object")
        })?;
        if assumptions_obj
            .get("schema_version")
            .and_then(Value::as_u64)
            != Some(1)
        {
            return Err(format!(
                "verification/{family}/trusted-assumptions.json: schema_version must be 1"
            )
            .into());
        }
        require_non_empty_str(
            assumptions_obj,
            "status",
            &format!("verification/{family}/trusted-assumptions.json"),
        )?;
        require_non_empty_str(
            assumptions_obj,
            "scope",
            &format!("verification/{family}/trusted-assumptions.json"),
        )?;
        let premises = assumptions_obj
            .get("premises")
            .and_then(Value::as_object)
            .ok_or_else(|| {
                format!("verification/{family}/trusted-assumptions.json: missing premises object")
            })?;
        if premises.is_empty() {
            return Err(format!(
                "verification/{family}/trusted-assumptions.json: premises must be non-empty"
            )
            .into());
        }
        for (pid, pval) in premises {
            let pobj = pval.as_object().ok_or_else(|| {
                format!(
                    "verification/{family}/trusted-assumptions.json: premise `{pid}` must be object"
                )
            })?;
            let ctx = format!("verification/{family}/trusted-assumptions.json[{pid}]");
            require_non_empty_str(pobj, "statement", &ctx)?;
            require_non_empty_str(pobj, "limitation", &ctx)?;
            if !all_premises.insert(pid.clone()) {
                return Err(format!("duplicate trusted assumption ID `{pid}`").into());
            }
        }
        if let Some(related) = assumptions_obj
            .get("related_assumption_sets")
            .and_then(Value::as_object)
        {
            for (rname, rval) in related {
                let robj = rval.as_object().ok_or_else(|| {
                    format!(
                        "verification/{family}/trusted-assumptions.json: related set `{rname}` must be object"
                    )
                })?;
                let file = require_non_empty_str(
                    robj,
                    "file",
                    &format!("verification/{family}/trusted-assumptions.json[{rname}]"),
                )?;
                if !root.join(file).is_file() {
                    return Err(format!(
                        "verification/{family}/trusted-assumptions.json: related file `{file}` does not exist"
                    )
                    .into());
                }
                let ref_list = robj
                    .get("premises")
                    .and_then(Value::as_array)
                    .ok_or_else(|| {
                        format!(
                            "verification/{family}/trusted-assumptions.json: related set `{rname}` missing premises array"
                        )
                    })?;
                for item in ref_list {
                    let pid = item.as_str().ok_or("non-string related premise ID")?;
                    referenced_premises.push((
                        format!("verification/{family}/trusted-assumptions.json[{rname}]"),
                        pid.to_owned(),
                    ));
                }
            }
        }

        // 2. Validate theorems.json
        let theorems_path = family_dir.join("theorems.json");
        gate::ordinary_file(&theorems_path)?;
        let theorems_val: Value = serde_json::from_slice(&fs::read(&theorems_path)?)?;
        let theorems_obj = theorems_val.as_object().ok_or_else(|| {
            format!("verification/{family}/theorems.json: top-level must be object")
        })?;
        let tctx = format!("verification/{family}/theorems.json");
        if theorems_obj.get("schema_version").and_then(Value::as_u64) != Some(1) {
            return Err(format!("{tctx}: schema_version must be 1").into());
        }
        require_non_empty_str(theorems_obj, "model", &tctx)?;
        require_non_empty_str(theorems_obj, "status", &tctx)?;
        require_non_empty_str(theorems_obj, "scope", &tctx)?;
        let crate_dir = require_non_empty_str(theorems_obj, "crate_dir", &tctx)?;
        let verified_count = theorems_obj
            .get("verified_obligation_count")
            .and_then(Value::as_u64)
            .ok_or_else(|| format!("{tctx}: missing verified_obligation_count integer"))?;

        let obligations = theorems_obj
            .get("obligations")
            .and_then(Value::as_object)
            .ok_or_else(|| format!("{tctx}: missing obligations object"))?;
        if obligations.is_empty() {
            return Err(format!("{tctx}: obligations must be non-empty").into());
        }
        let mut has_verified_obligation = false;
        for (oid, oval) in obligations {
            let oobj = oval
                .as_object()
                .ok_or_else(|| format!("{tctx}[{oid}]: obligation must be object"))?;
            let octx = format!("{tctx}[{oid}]");
            let status = require_non_empty_str(oobj, "status", &octx)?;
            if !ALLOWED_OBLIGATION_STATUSES.contains(&status) {
                return Err(format!("{octx}: unknown obligation status `{status}`").into());
            }
            require_non_empty_str(oobj, "statement", &octx)?;
            if status == "conditional_unproved" {
                let prem = oobj
                    .get("premises")
                    .and_then(Value::as_array)
                    .ok_or_else(|| format!("{octx}: conditional_unproved requires premises"))?;
                if prem.is_empty() {
                    return Err(format!("{octx}: premises must be non-empty").into());
                }
                for p in prem {
                    let pid = p.as_str().ok_or("non-string premise ID")?;
                    referenced_premises.push((octx.clone(), pid.to_owned()));
                }
            }
            if is_verified_status(status) {
                has_verified_obligation = true;
            }
            if obligation_statuses
                .insert(oid.clone(), (family.clone(), status.to_owned()))
                .is_some()
            {
                return Err(format!("duplicate obligation ID `{oid}` across families").into());
            }
        }
        if has_verified_obligation && verified_count == 0 {
            return Err(format!(
                "{tctx}: verified obligations require verified_obligation_count > 0"
            )
            .into());
        }
        if !has_verified_obligation && verified_count != 0 {
            return Err(format!(
                "{tctx}: non-zero verified_obligation_count with no verified obligations"
            )
            .into());
        }
        family_counts.insert(family.clone(), verified_count);
        total_verified_verus += verified_count;

        // 3. Validate gate.json + function-inventory.json when crate exists or gate exists
        let crate_exists = root.join(crate_dir).is_dir();
        let gate_exists = family_dir.join("gate.json").exists();
        if crate_exists || gate_exists || has_verified_obligation {
            let config = gate::GateConfig::load(&root, family)?;
            if config.crate_dir != crate_dir {
                return Err(format!(
                    "verification/{family}/gate.json crate_dir `{}` disagrees with theorems.json `{crate_dir}`",
                    config.crate_dir
                )
                .into());
            }
            if !root.join(config.crate_manifest()).is_file()
                || !root.join(config.crate_src()).join("lib.rs").is_file()
            {
                return Err(format!(
                    "verification/{family}/gate.json points to missing crate `{}`",
                    config.crate_dir
                )
                .into());
            }
            validate_function_inventory(
                &root.join(&config.function_inventory),
                &config.crate_name,
                verified_count,
            )?;
            if !root.join(&config.theorems).is_file()
                || !root.join(&config.trusted_assumptions).is_file()
            {
                return Err(format!(
                    "verification/{family}/gate.json references missing ledger file"
                )
                .into());
            }
            for mutation in &config.negative_mutations {
                let target_src = root.join(config.crate_src()).join(&mutation.file);
                let normalized = fs::read_to_string(&target_src)?.replace("\r\n", "\n");
                let matches = normalized.matches(&mutation.needle).count();
                if matches != 1 {
                    return Err(format!(
                        "verification/{family}/gate.json mutation `{}` matched {matches} times in `{}` (expected 1)",
                        mutation.name, mutation.file
                    )
                    .into());
                }
            }
            active_gate_families.push(family.clone());
        }
    }

    for (ctx, pid) in referenced_premises {
        if !all_premises.contains(&pid) {
            return Err(format!("{ctx}: references unknown assumption `{pid}`").into());
        }
    }

    // 4. Cross-check verification/README.md
    let readme = fs::read_to_string(verification_dir.join("README.md"))?;
    validate_readme_ledger(&readme, &family_counts, &obligation_statuses)?;

    // 5. Cross-check CI coverage
    let crates_checked = validate_ci_coverage(&root, &active_gate_families)?;

    Ok(LedgerSummary {
        families: families.len(),
        total_obligations: obligation_statuses.len(),
        verified_verus_obligations: total_verified_verus,
        active_gates: active_gate_families.len(),
        crates_checked,
    })
}

pub fn check(root: &Path) -> Result<(), Error> {
    let summary = run(root)?;
    println!(
        "ledger-check passed: {} families, {} registered obligations ({} verified Verus obligations across {} active gates), {} crates covered in CI",
        summary.families,
        summary.total_obligations,
        summary.verified_verus_obligations,
        summary.active_gates,
        summary.crates_checked
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn repo_root() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .to_path_buf()
    }

    #[test]
    fn repository_ledger_and_ci_coverage_pass() {
        let summary = run(&repo_root()).unwrap();
        assert_eq!(summary.families, 4);
        assert_eq!(summary.active_gates, 2);
        assert_eq!(summary.verified_verus_obligations, 111);
        assert!(summary.crates_checked >= 8);
    }

    #[test]
    fn readme_ledger_rejects_drift_and_status_mismatch() {
        let counts = BTreeMap::from([("actor-fetch".to_owned(), 56)]);
        let obligations = BTreeMap::from([
            (
                "FM-01".to_owned(),
                (
                    "actor-fetch".to_owned(),
                    "verified_reference_model".to_owned(),
                ),
            ),
            (
                "FM-04".to_owned(),
                ("actor-fetch".to_owned(), "pending".to_owned()),
            ),
        ]);
        let good = "\
| Family | Crate | Verified Verus obligations |
| --- | --- | --- |
| `actor-fetch` | `crates/fetch-boundary-checked` | 56 |

| ID | Family | Status |
| --- | --- | --- |
| `FM-01` | `actor-fetch` | `verified_reference_model` |
| `FM-04` | `actor-fetch` | `pending` |
";
        assert!(validate_readme_ledger(good, &counts, &obligations).is_ok());

        let stale_46 = format!("{good}\nOlder note: 46 obligations.\n");
        assert!(validate_readme_ledger(&stale_46, &counts, &obligations).is_err());

        let wrong_count = good.replace("| 56 |", "| 46 |");
        assert!(validate_readme_ledger(&wrong_count, &counts, &obligations).is_err());

        let pending_claimed_verified = good.replace("`pending`", "`verified_reference_model`");
        assert!(validate_readme_ledger(&pending_claimed_verified, &counts, &obligations).is_err());

        let missing_id = good.replace("| `FM-04` | `actor-fetch` | `pending` |\n", "");
        assert!(validate_readme_ledger(&missing_id, &counts, &obligations).is_err());
    }

    #[test]
    fn temp_workspace_detects_missing_ci_crate_and_bad_schema() {
        let tmp = std::env::temp_dir().join(format!(
            "wodget-ledger-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(tmp.join("verification/demo")).unwrap();
        fs::create_dir_all(tmp.join("crates/demo-crate")).unwrap();
        fs::create_dir_all(tmp.join(".github/workflows")).unwrap();
        fs::create_dir_all(tmp.join(".github/actions/setup")).unwrap();
        fs::write(
            tmp.join("crates/demo-crate/Cargo.toml"),
            "[package]\nname='demo'\n",
        )
        .unwrap();
        fs::write(
            tmp.join("verification/demo/trusted-assumptions.json"),
            r#"{"schema_version":1,"status":"unproved","scope":"demo","premises":{"D-A1":{"statement":"s","limitation":"l"}}}"#,
        )
        .unwrap();
        fs::write(
            tmp.join("verification/demo/theorems.json"),
            r#"{"schema_version":1,"model":"demo","status":"pending","crate_dir":"crates/not-yet","scope":"demo","verified_obligation_count":0,"obligations":{"DM-01":{"status":"pending","statement":"s"}}}"#,
        )
        .unwrap();
        fs::write(
            tmp.join("verification/README.md"),
            "| `demo` | `crates/not-yet` | 0 |\n| `DM-01` | `demo` | `pending` |\n",
        )
        .unwrap();
        fs::write(
            tmp.join(".github/actions/setup/action.yml"),
            "crates/demo-crate/Cargo.toml\n",
        )
        .unwrap();
        // Missing crates/demo-crate/Cargo.toml in ci.yml should fail.
        fs::write(
            tmp.join(".github/workflows/ci.yml"),
            "Format and lint public compiler/tooling\nNative tests and explicit evidence-feature regression\nledger-check\nBrowser compiler and website build\nformal:\nformal --target\n",
        )
        .unwrap();
        assert!(run(&tmp).is_err());

        // Adding crate manifest to both sections makes it pass.
        fs::write(
            tmp.join(".github/workflows/ci.yml"),
            "Format and lint public compiler/tooling\ncrates/demo-crate/Cargo.toml\nNative tests and explicit evidence-feature regression\ncrates/demo-crate/Cargo.toml\nledger-check\nBrowser compiler and website build\nformal:\nformal --target\n",
        )
        .unwrap();
        assert!(run(&tmp).is_ok());
        fs::remove_dir_all(&tmp).unwrap();
    }
}
