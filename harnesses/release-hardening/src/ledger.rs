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

const ALLOWED_THEOREM_VERIFIED_STATUSES: &[&str] = &[
    "verified",
    "verified_shared_core",
    "verified_shared_core_with_pending_stage0_extensions",
    "verified_reference_model",
    "verified_reference_model_with_reviewed_local_application_evidence",
];

const ALLOWED_THEOREM_PENDING_STATUSES: &[&str] = &["pending", "prospectively_registered_pending"];

#[derive(Debug, Clone)]
pub struct LedgerSummary {
    pub families: usize,
    pub total_obligations: usize,
    pub verified_verus_obligations: u64,
    pub active_gates: usize,
    pub crates_checked: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct FamilyReadmeSpec {
    crate_dirs: BTreeSet<String>,
    verified_count: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ObligationReadmeSpec {
    family: String,
    crate_dir: String,
    status: String,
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

fn validate_theorem_status(
    status: &str,
    has_verified: bool,
    has_failed: bool,
    verified_count: u64,
    ctx: &str,
) -> Result<(), Error> {
    if ALLOWED_THEOREM_VERIFIED_STATUSES.contains(&status) {
        if !has_verified || verified_count == 0 {
            return Err(format!(
                "{ctx}: top-level status `{status}` requires at least one verified obligation and verified_obligation_count > 0"
            )
            .into());
        }
        return Ok(());
    }
    if ALLOWED_THEOREM_PENDING_STATUSES.contains(&status) {
        if has_verified || verified_count != 0 {
            return Err(format!(
                "{ctx}: top-level pending status `{status}` disagrees with verified obligations/count"
            )
            .into());
        }
        return Ok(());
    }
    if status == "failed" {
        if !has_failed {
            return Err(format!(
                "{ctx}: top-level status `failed` requires at least one failed obligation"
            )
            .into());
        }
        return Ok(());
    }
    Err(format!("{ctx}: unknown top-level theorems.json status `{status}`").into())
}

fn validate_function_inventory(
    path: &Path,
    expected_crate_name: &str,
    expected_count: u64,
    required_functions: &[String],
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
    let mut project_names = Vec::with_capacity(project_fns.len());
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
        project_names.push(name);
    }
    for req in required_functions {
        let suffix = format!("::{req}");
        if !project_names.iter().any(|name| name.ends_with(&suffix)) {
            return Err(format!(
                "{}: gate.json required function `{req}` missing from project_functions",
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

fn is_separator_row(cells: &[&str]) -> bool {
    !cells.is_empty()
        && cells.iter().all(|c| {
            let trimmed = c.trim();
            !trimmed.is_empty() && trimmed.bytes().all(|b| matches!(b, b'-' | b':' | b' '))
        })
}

fn parse_crate_list(cell: &str, ctx: &str) -> Result<BTreeSet<String>, Error> {
    let mut set = BTreeSet::new();
    for raw in cell.split(',') {
        let item = raw.trim().trim_matches('`').trim();
        if item.is_empty() {
            return Err(format!("{ctx}: empty crate entry in `{cell}`").into());
        }
        if !set.insert(item.to_owned()) {
            return Err(format!("{ctx}: duplicate crate entry `{item}`").into());
        }
    }
    if set.is_empty() {
        return Err(format!("{ctx}: missing crate entry").into());
    }
    Ok(set)
}

fn validate_readme_ledger(
    readme: &str,
    families: &BTreeMap<String, FamilyReadmeSpec>,
    obligations: &BTreeMap<String, ObligationReadmeSpec>,
) -> Result<(), Error> {
    if readme.contains("46 obligations") {
        return Err("verification/README.md still contains stale `46 obligations` count".into());
    }
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Section {
        Other,
        FamilySummary,
        ObligationLedger,
    }
    let mut section = Section::Other;
    let mut saw_family_header = false;
    let mut saw_family_sep = false;
    let mut saw_obligation_header = false;
    let mut saw_obligation_sep = false;

    let mut parsed_families: BTreeMap<String, FamilyReadmeSpec> = BTreeMap::new();
    let mut parsed_obligations: BTreeMap<String, ObligationReadmeSpec> = BTreeMap::new();

    for line in readme.lines() {
        let trimmed = line.trim();
        if let Some(heading) = trimmed.strip_prefix("## ") {
            let heading = heading.trim();
            section = match heading {
                "Registered family summary" => Section::FamilySummary,
                "Registered obligation ledger" => Section::ObligationLedger,
                _ => Section::Other,
            };
            continue;
        }
        if section == Section::Other || !trimmed.starts_with('|') || !trimmed.ends_with('|') {
            continue;
        }
        let cells: Vec<&str> = trimmed
            .trim_matches('|')
            .split('|')
            .map(|c| c.trim().trim_matches('`'))
            .collect();
        match section {
            Section::FamilySummary => {
                if !saw_family_header {
                    if cells.len() < 3
                        || cells[0] != "Family"
                        || cells[1] != "Crate"
                        || cells[2] != "Verified Verus obligations"
                    {
                        return Err(
                            "verification/README.md `Registered family summary` table header mismatch"
                                .into(),
                        );
                    }
                    saw_family_header = true;
                    continue;
                }
                if !saw_family_sep {
                    if !is_separator_row(&cells) {
                        return Err(
                            "verification/README.md `Registered family summary` missing separator row"
                                .into(),
                        );
                    }
                    saw_family_sep = true;
                    continue;
                }
                if cells.len() < 3 {
                    return Err(
                        "verification/README.md `Registered family summary` row has too few columns"
                            .into(),
                    );
                }
                let family = cells[0].to_owned();
                let crate_dirs = parse_crate_list(
                    cells[1],
                    &format!("verification/README.md family `{family}`"),
                )?;
                let verified_count = cells[2].parse::<u64>().map_err(|_| {
                    format!(
                        "verification/README.md family `{family}` has invalid count `{}`",
                        cells[2]
                    )
                })?;
                if parsed_families
                    .insert(
                        family.clone(),
                        FamilyReadmeSpec {
                            crate_dirs,
                            verified_count,
                        },
                    )
                    .is_some()
                {
                    return Err(format!(
                        "verification/README.md lists family `{family}` more than once"
                    )
                    .into());
                }
            }
            Section::ObligationLedger => {
                if !saw_obligation_header {
                    if cells.len() < 4
                        || cells[0] != "ID"
                        || cells[1] != "Family"
                        || cells[2] != "Crate"
                        || cells[3] != "Status"
                    {
                        return Err(
                            "verification/README.md `Registered obligation ledger` table header must start with `| ID | Family | Crate | Status |`"
                                .into(),
                        );
                    }
                    saw_obligation_header = true;
                    continue;
                }
                if !saw_obligation_sep {
                    if !is_separator_row(&cells) {
                        return Err(
                            "verification/README.md `Registered obligation ledger` missing separator row"
                                .into(),
                        );
                    }
                    saw_obligation_sep = true;
                    continue;
                }
                if cells.len() < 4 {
                    return Err(
                        "verification/README.md `Registered obligation ledger` row has too few columns"
                            .into(),
                    );
                }
                let id = cells[0].to_owned();
                let family = cells[1].to_owned();
                let crate_dir = cells[2].to_owned();
                let status = cells[3].to_owned();
                if parsed_obligations
                    .insert(
                        id.clone(),
                        ObligationReadmeSpec {
                            family,
                            crate_dir,
                            status,
                        },
                    )
                    .is_some()
                {
                    return Err(format!(
                        "verification/README.md lists obligation `{id}` more than once in ledger table"
                    )
                    .into());
                }
            }
            Section::Other => {}
        }
    }

    if !saw_family_header || !saw_family_sep {
        return Err("verification/README.md missing `## Registered family summary` table".into());
    }
    if !saw_obligation_header || !saw_obligation_sep {
        return Err(
            "verification/README.md missing `## Registered obligation ledger` table".into(),
        );
    }

    for family in parsed_families.keys() {
        if !families.contains_key(family) {
            return Err(
                format!("verification/README.md lists unknown/phantom family `{family}`").into(),
            );
        }
    }
    for (family, expected) in families {
        let Some(actual) = parsed_families.get(family) else {
            return Err(format!(
                "verification/README.md family ledger missing verified obligation count for `{family}`"
            )
            .into());
        };
        if actual.verified_count != expected.verified_count {
            return Err(format!(
                "verification/README.md verified obligation count mismatch for `{family}`: expected {}, found {}",
                expected.verified_count, actual.verified_count
            )
            .into());
        }
        if actual.crate_dirs != expected.crate_dirs {
            return Err(format!(
                "verification/README.md crate column mismatch for `{family}`: expected {:?}, found {:?}",
                expected.crate_dirs, actual.crate_dirs
            )
            .into());
        }
    }

    for id in parsed_obligations.keys() {
        if !obligations.contains_key(id) {
            return Err(
                format!("verification/README.md lists unknown/phantom obligation `{id}`").into(),
            );
        }
    }
    for (id, expected) in obligations {
        let Some(actual) = parsed_obligations.get(id) else {
            return Err(format!(
                "verification/README.md obligation ledger missing `{id}` ({})",
                expected.family
            )
            .into());
        };
        if actual.family != expected.family {
            return Err(format!(
                "verification/README.md family mismatch for `{id}`: expected `{}`, found `{}`",
                expected.family, actual.family
            )
            .into());
        }
        if actual.crate_dir != expected.crate_dir {
            return Err(format!(
                "verification/README.md crate mismatch for `{id}`: expected `{}`, found `{}`",
                expected.crate_dir, actual.crate_dir
            )
            .into());
        }
        if actual.status != expected.status {
            return Err(format!(
                "verification/README.md status mismatch for `{id}`: expected `{}`, found `{}`",
                expected.status, actual.status
            )
            .into());
        }
    }

    Ok(())
}

fn strip_yaml_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.lines() {
        let mut in_single = false;
        let mut in_double = false;
        let mut escaped = false;
        let mut end = line.len();
        for (idx, ch) in line.char_indices() {
            if in_double {
                if escaped {
                    escaped = false;
                } else if ch == '\\' {
                    escaped = true;
                } else if ch == '"' {
                    in_double = false;
                }
            } else if in_single {
                if ch == '\'' {
                    in_single = false;
                }
            } else {
                match ch {
                    '\'' => in_single = true,
                    '"' => in_double = true,
                    '#' => {
                        end = idx;
                        break;
                    }
                    _ => {}
                }
            }
        }
        out.push_str(&line[..end]);
        out.push('\n');
    }
    out
}

fn contains_manifest_entry(section: &str, manifest: &str) -> bool {
    let single = format!("'{manifest}'");
    let double = format!("\"{manifest}\"");
    if section.contains(&single) || section.contains(&double) {
        return true;
    }
    for line in section.lines() {
        let tokens: Vec<&str> = line.split_whitespace().collect();
        for pair in tokens.windows(2) {
            if pair[0] == "--manifest-path"
                && pair[1].trim_matches(|c| c == '\'' || c == '"') == manifest
            {
                return true;
            }
        }
    }
    false
}

fn contains_ledger_check_invocation(section: &str) -> bool {
    section.lines().any(|line| {
        let tokens: Vec<&str> = line.split_whitespace().collect();
        let has_manifest = tokens.iter().any(|t| {
            t.trim_matches(|c| c == '\'' || c == '"') == "harnesses/release-hardening/Cargo.toml"
        });
        let has_subcommand = tokens
            .windows(2)
            .any(|w| w[0] == "--" && w[1] == "ledger-check");
        has_manifest && has_subcommand
    })
}

fn parse_formal_matrix_targets(formal_section: &str) -> Result<BTreeSet<String>, Error> {
    let lines: Vec<&str> = formal_section.lines().collect();
    let mut targets = BTreeSet::new();
    let mut found = false;
    let mut idx = 0;
    while idx < lines.len() {
        let trimmed = lines[idx].trim();
        if let Some(rest) = trimmed.strip_prefix("target:") {
            let rest = rest.trim();
            found = true;
            if let Some(inner) = rest.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
                for raw in inner.split(',') {
                    let item = raw.trim().trim_matches(|c| c == '\'' || c == '"').trim();
                    if item.is_empty() {
                        return Err(
                            ".github/workflows/ci.yml formal matrix has empty target".into()
                        );
                    }
                    if !targets.insert(item.to_owned()) {
                        return Err(format!(
                            ".github/workflows/ci.yml formal matrix duplicates target `{item}`"
                        )
                        .into());
                    }
                }
            } else if rest.is_empty() {
                let target_indent = lines[idx].len() - lines[idx].trim_start().len();
                idx += 1;
                while idx < lines.len() {
                    let next = lines[idx];
                    if next.trim().is_empty() {
                        idx += 1;
                        continue;
                    }
                    let indent = next.len() - next.trim_start().len();
                    if indent <= target_indent {
                        break;
                    }
                    let Some(raw) = next.trim().strip_prefix('-') else {
                        break;
                    };
                    let item = raw.trim().trim_matches(|c| c == '\'' || c == '"').trim();
                    if item.is_empty() {
                        return Err(
                            ".github/workflows/ci.yml formal matrix has empty target".into()
                        );
                    }
                    if !targets.insert(item.to_owned()) {
                        return Err(format!(
                            ".github/workflows/ci.yml formal matrix duplicates target `{item}`"
                        )
                        .into());
                    }
                    idx += 1;
                }
                continue;
            } else {
                return Err(
                    ".github/workflows/ci.yml formal matrix `target:` must be a YAML sequence"
                        .into(),
                );
            }
            break;
        }
        idx += 1;
    }
    if !found || targets.is_empty() {
        return Err(".github/workflows/ci.yml formal job missing `target:` matrix list".into());
    }
    Ok(targets)
}

fn validate_ci_coverage_text(
    ci_raw: &str,
    setup_raw: &str,
    crate_manifests: &[String],
    active_gate_families: &[String],
) -> Result<(), Error> {
    let ci_text = strip_yaml_comments(ci_raw);
    let setup_text = strip_yaml_comments(setup_raw);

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

    for manifest in crate_manifests {
        if !contains_manifest_entry(lint_section, manifest) {
            return Err(format!(
                ".github/workflows/ci.yml Format and lint step missing `{manifest}`"
            )
            .into());
        }
        if !contains_manifest_entry(test_section, manifest) {
            return Err(
                format!(".github/workflows/ci.yml Native tests step missing `{manifest}`").into(),
            );
        }
        if !contains_manifest_entry(&setup_text, manifest) {
            return Err(format!(".github/actions/setup/action.yml missing `{manifest}`").into());
        }
    }

    if !contains_ledger_check_invocation(test_section) {
        return Err(
            ".github/workflows/ci.yml rust job missing `release-hardening ledger-check`".into(),
        );
    }

    let mut formal_start = None;
    let mut offset = 0;
    for line in ci_text.split_inclusive('\n') {
        if line.trim() == "formal:" {
            formal_start = Some(offset);
            break;
        }
        offset += line.len();
    }
    let formal_idx = formal_start.ok_or(".github/workflows/ci.yml missing formal job")?;
    let formal_section = &ci_text[formal_idx..];
    if !formal_section.contains("formal --target") {
        return Err(
            ".github/workflows/ci.yml formal job must invoke `formal --target` matrix".into(),
        );
    }
    let matrix_targets = parse_formal_matrix_targets(formal_section)?;
    let expected_targets: BTreeSet<String> = active_gate_families.iter().cloned().collect();
    for family in &expected_targets {
        if !matrix_targets.contains(family) {
            return Err(format!(
                ".github/workflows/ci.yml formal matrix missing active gate target `{family}`"
            )
            .into());
        }
    }
    for target in &matrix_targets {
        if !expected_targets.contains(target) {
            return Err(format!(
                ".github/workflows/ci.yml formal matrix lists unknown target `{target}`"
            )
            .into());
        }
    }
    Ok(())
}

fn validate_ci_coverage(root: &Path, active_gate_families: &[String]) -> Result<usize, Error> {
    let ci_path = root.join(".github/workflows/ci.yml");
    let setup_path = root.join(".github/actions/setup/action.yml");
    gate::ordinary_file(&ci_path)?;
    gate::ordinary_file(&setup_path)?;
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
    validate_ci_coverage_text(
        &ci_text,
        &setup_text,
        &crate_manifests,
        active_gate_families,
    )?;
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
    let mut premises_by_file: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut related_premise_refs: Vec<(String, String, String)> = Vec::new();
    let mut obligation_premise_refs: Vec<(String, String, Vec<String>, String)> = Vec::new();
    let mut obligation_specs: BTreeMap<String, ObligationReadmeSpec> = BTreeMap::new();
    let mut family_specs: BTreeMap<String, FamilyReadmeSpec> = BTreeMap::new();
    let mut active_gate_families: Vec<String> = Vec::new();
    let mut total_verified_verus: u64 = 0;

    for family in &families {
        let family_dir = verification_dir.join(family);

        // 1. Validate trusted-assumptions.json
        let assumptions_rel = format!("verification/{family}/trusted-assumptions.json");
        let assumptions_path = family_dir.join("trusted-assumptions.json");
        gate::ordinary_file(&assumptions_path)?;
        let assumptions_val: Value = serde_json::from_slice(&fs::read(&assumptions_path)?)?;
        let assumptions_obj = assumptions_val
            .as_object()
            .ok_or_else(|| format!("{assumptions_rel}: top-level must be object"))?;
        if assumptions_obj
            .get("schema_version")
            .and_then(Value::as_u64)
            != Some(1)
        {
            return Err(format!("{assumptions_rel}: schema_version must be 1").into());
        }
        require_non_empty_str(assumptions_obj, "status", &assumptions_rel)?;
        require_non_empty_str(assumptions_obj, "scope", &assumptions_rel)?;
        let premises = assumptions_obj
            .get("premises")
            .and_then(Value::as_object)
            .ok_or_else(|| format!("{assumptions_rel}: missing premises object"))?;
        if premises.is_empty() {
            return Err(format!("{assumptions_rel}: premises must be non-empty").into());
        }
        let mut file_premises = BTreeSet::new();
        for (pid, pval) in premises {
            let pobj = pval
                .as_object()
                .ok_or_else(|| format!("{assumptions_rel}: premise `{pid}` must be object"))?;
            let ctx = format!("{assumptions_rel}[{pid}]");
            require_non_empty_str(pobj, "statement", &ctx)?;
            require_non_empty_str(pobj, "limitation", &ctx)?;
            if !all_premises.insert(pid.clone()) {
                return Err(format!("duplicate trusted assumption ID `{pid}`").into());
            }
            file_premises.insert(pid.clone());
        }
        premises_by_file.insert(assumptions_rel.clone(), file_premises);

        let mut family_related_files = Vec::new();
        if let Some(related) = assumptions_obj
            .get("related_assumption_sets")
            .and_then(Value::as_object)
        {
            for (rname, rval) in related {
                let robj = rval.as_object().ok_or_else(|| {
                    format!("{assumptions_rel}: related set `{rname}` must be object")
                })?;
                let rctx = format!("{assumptions_rel}[{rname}]");
                let file = require_non_empty_str(robj, "file", &rctx)?;
                gate::validate_confined_relative_path(file, Some("verification/"), &rctx)?;
                let full_related = root.join(file);
                gate::ordinary_file(&full_related)?;
                if !full_related.is_file() {
                    return Err(format!("{rctx}: related file `{file}` does not exist").into());
                }
                family_related_files.push(file.to_owned());
                let ref_list = robj
                    .get("premises")
                    .and_then(Value::as_array)
                    .ok_or_else(|| format!("{rctx}: missing premises array"))?;
                if ref_list.is_empty() {
                    return Err(format!("{rctx}: premises array must be non-empty").into());
                }
                for item in ref_list {
                    let pid = item.as_str().ok_or("non-string related premise ID")?;
                    related_premise_refs.push((rctx.clone(), file.to_owned(), pid.to_owned()));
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
        let top_status = require_non_empty_str(theorems_obj, "status", &tctx)?;
        require_non_empty_str(theorems_obj, "scope", &tctx)?;
        let crate_dir = require_non_empty_str(theorems_obj, "crate_dir", &tctx)?;
        gate::validate_crate_dir(crate_dir, &format!("{tctx}.crate_dir"))?;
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
        let mut has_failed_obligation = false;
        let mut family_crates = BTreeSet::from([crate_dir.to_owned()]);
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
            let ob_crate_dir = if oobj.contains_key("crate_dir") {
                let custom = require_non_empty_str(oobj, "crate_dir", &octx)?;
                gate::validate_crate_dir(custom, &format!("{octx}.crate_dir"))?;
                custom.to_owned()
            } else {
                crate_dir.to_owned()
            };
            family_crates.insert(ob_crate_dir.clone());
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
                    obligation_premise_refs.push((
                        octx.clone(),
                        assumptions_rel.clone(),
                        family_related_files.clone(),
                        pid.to_owned(),
                    ));
                }
            }
            if is_verified_status(status) {
                has_verified_obligation = true;
            }
            if status == "failed" {
                has_failed_obligation = true;
            }
            if obligation_specs
                .insert(
                    oid.clone(),
                    ObligationReadmeSpec {
                        family: family.clone(),
                        crate_dir: ob_crate_dir,
                        status: status.to_owned(),
                    },
                )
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
        validate_theorem_status(
            top_status,
            has_verified_obligation,
            has_failed_obligation,
            verified_count,
            &tctx,
        )?;
        family_specs.insert(
            family.clone(),
            FamilyReadmeSpec {
                crate_dirs: family_crates,
                verified_count,
            },
        );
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
            let manifest_path = root.join(config.crate_manifest());
            let lib_path = root.join(config.crate_src()).join("lib.rs");
            gate::ordinary_file(&manifest_path)?;
            gate::ordinary_file(&lib_path)?;
            if !manifest_path.is_file() || !lib_path.is_file() {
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
                &config.required_functions,
            )?;
            let gate_theorems = root.join(&config.theorems);
            let gate_assumptions = root.join(&config.trusted_assumptions);
            gate::ordinary_file(&gate_theorems)?;
            gate::ordinary_file(&gate_assumptions)?;
            if !gate_theorems.is_file() || !gate_assumptions.is_file() {
                return Err(format!(
                    "verification/{family}/gate.json references missing ledger file"
                )
                .into());
            }
            for mutation in &config.negative_mutations {
                let target_src = root.join(config.crate_src()).join(&mutation.file);
                gate::ordinary_file(&target_src)?;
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

    for (ctx, target_file, pid) in related_premise_refs {
        let Some(file_premises) = premises_by_file.get(&target_file) else {
            return Err(format!(
                "{ctx}: related file `{target_file}` is not a registered trusted-assumptions.json ledger"
            )
            .into());
        };
        if !file_premises.contains(&pid) {
            return Err(format!(
                "{ctx}: assumption `{pid}` is not defined in referenced file `{target_file}`"
            )
            .into());
        }
    }

    for (ctx, family_file, related_files, pid) in obligation_premise_refs {
        let in_family = premises_by_file
            .get(&family_file)
            .is_some_and(|set| set.contains(&pid));
        let in_related = related_files.iter().any(|rf| {
            premises_by_file
                .get(rf)
                .is_some_and(|set| set.contains(&pid))
        });
        if !in_family && !in_related {
            return Err(format!("{ctx}: references unknown assumption `{pid}`").into());
        }
    }

    // 4. Cross-check verification/README.md
    let readme_path = verification_dir.join("README.md");
    gate::ordinary_file(&readme_path)?;
    let readme = fs::read_to_string(&readme_path)?;
    validate_readme_ledger(&readme, &family_specs, &obligation_specs)?;

    // 5. Cross-check CI coverage
    let crates_checked = validate_ci_coverage(&root, &active_gate_families)?;

    Ok(LedgerSummary {
        families: families.len(),
        total_obligations: obligation_specs.len(),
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

    fn temp_workspace(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "wodget-ledger-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    #[test]
    fn repository_ledger_and_ci_coverage_pass() {
        let summary = run(&repo_root()).unwrap();
        assert_eq!(summary.families, 4);
        assert_eq!(summary.active_gates, 4);
        assert_eq!(summary.verified_verus_obligations, 833);
        assert!(summary.crates_checked >= 10);
    }

    #[test]
    fn readme_ledger_rejects_drift_phantom_rows_duplicates_and_crate_mismatch() {
        let families = BTreeMap::from([(
            "actor-fetch".to_owned(),
            FamilyReadmeSpec {
                crate_dirs: BTreeSet::from([
                    "crates/fetch-boundary-checked".to_owned(),
                    "crates/actor-broker-checked".to_owned(),
                ]),
                verified_count: 56,
            },
        )]);
        let obligations = BTreeMap::from([
            (
                "FM-01".to_owned(),
                ObligationReadmeSpec {
                    family: "actor-fetch".to_owned(),
                    crate_dir: "crates/fetch-boundary-checked".to_owned(),
                    status: "verified_reference_model".to_owned(),
                },
            ),
            (
                "FM-06".to_owned(),
                ObligationReadmeSpec {
                    family: "actor-fetch".to_owned(),
                    crate_dir: "crates/actor-broker-checked".to_owned(),
                    status: "pending".to_owned(),
                },
            ),
        ]);
        let good = "\
## Registered family summary

| Family | Crate | Verified Verus obligations |
| --- | --- | --- |
| `actor-fetch` | `crates/fetch-boundary-checked`, `crates/actor-broker-checked` | 56 |

## Registered obligation ledger

| ID | Family | Crate | Status | Scope |
| --- | --- | --- | --- | --- |
| `FM-01` | `actor-fetch` | `crates/fetch-boundary-checked` | `verified_reference_model` | s1 |
| `FM-06` | `actor-fetch` | `crates/actor-broker-checked` | `pending` | s2 |

## Completion ledger

| Requirement | Status |
| --- | --- |
| Anything | Recorded |
";
        assert!(validate_readme_ledger(good, &families, &obligations).is_ok());

        let stale_46 = format!("{good}\nOlder note: 46 obligations.\n");
        assert!(validate_readme_ledger(&stale_46, &families, &obligations).is_err());

        let wrong_count = good.replace("| 56 |", "| 46 |");
        assert!(validate_readme_ledger(&wrong_count, &families, &obligations).is_err());

        let wrong_family_crate = good.replace(
            "`crates/fetch-boundary-checked`, `crates/actor-broker-checked`",
            "`crates/fetch-boundary-checked`",
        );
        assert!(validate_readme_ledger(&wrong_family_crate, &families, &obligations).is_err());

        let wrong_ob_crate = good.replace(
            "| `FM-06` | `actor-fetch` | `crates/actor-broker-checked` |",
            "| `FM-06` | `actor-fetch` | `crates/fetch-boundary-checked` |",
        );
        assert!(validate_readme_ledger(&wrong_ob_crate, &families, &obligations).is_err());

        let pending_claimed_verified = good.replace("`pending`", "`verified_reference_model`");
        assert!(
            validate_readme_ledger(&pending_claimed_verified, &families, &obligations).is_err()
        );

        let missing_id = good.replace(
            "| `FM-06` | `actor-fetch` | `crates/actor-broker-checked` | `pending` | s2 |\n",
            "",
        );
        assert!(validate_readme_ledger(&missing_id, &families, &obligations).is_err());

        let phantom_obligation = good.replace(
            "| `FM-06` | `actor-fetch` | `crates/actor-broker-checked` | `pending` | s2 |\n",
            "| `FM-06` | `actor-fetch` | `crates/actor-broker-checked` | `pending` | s2 |\n| `FM-99` | `actor-fetch` | `crates/fetch-boundary-checked` | `verified` | phantom |\n",
        );
        assert!(validate_readme_ledger(&phantom_obligation, &families, &obligations).is_err());

        let phantom_family = good.replace(
            "| `actor-fetch` | `crates/fetch-boundary-checked`, `crates/actor-broker-checked` | 56 |\n",
            "| `actor-fetch` | `crates/fetch-boundary-checked`, `crates/actor-broker-checked` | 56 |\n| `phantom` | `crates/phantom` | 0 |\n",
        );
        assert!(validate_readme_ledger(&phantom_family, &families, &obligations).is_err());

        let duplicate_family = good.replace(
            "| `actor-fetch` | `crates/fetch-boundary-checked`, `crates/actor-broker-checked` | 56 |\n",
            "| `actor-fetch` | `crates/fetch-boundary-checked`, `crates/actor-broker-checked` | 56 |\n| `actor-fetch` | `crates/fetch-boundary-checked`, `crates/actor-broker-checked` | 56 |\n",
        );
        assert!(validate_readme_ledger(&duplicate_family, &families, &obligations).is_err());

        let duplicate_obligation = good.replace(
            "| `FM-06` | `actor-fetch` | `crates/actor-broker-checked` | `pending` | s2 |\n",
            "| `FM-06` | `actor-fetch` | `crates/actor-broker-checked` | `pending` | s2 |\n| `FM-06` | `actor-fetch` | `crates/actor-broker-checked` | `pending` | s2 |\n",
        );
        assert!(validate_readme_ledger(&duplicate_obligation, &families, &obligations).is_err());
    }

    #[test]
    fn ci_coverage_strips_comments_and_requires_exact_entries() {
        let manifests = vec!["crates/demo/Cargo.toml".to_owned()];
        let active = vec!["flow-kernel".to_owned(), "actor-fetch".to_owned()];
        let setup = "$manifests = @('crates/demo/Cargo.toml')\n";
        let good_ci = "\
      - name: Format and lint public compiler/tooling
        run: |
          $manifests = @('crates/demo/Cargo.toml')
      - name: Native tests and explicit evidence-feature regression
        run: |
          foreach ($m in @('crates/demo/Cargo.toml')) { cargo test --manifest-path $m }
          cargo run --locked --manifest-path harnesses/release-hardening/Cargo.toml -- ledger-check
      - name: Browser compiler and website build
  formal:
    strategy:
      matrix:
        target: [flow-kernel, actor-fetch]
    steps:
      - run: cargo run -- formal --target ${{ matrix.target }}
";
        assert!(validate_ci_coverage_text(good_ci, setup, &manifests, &active).is_ok());

        // Block-style YAML sequence also accepted.
        let block_ci = good_ci.replace(
            "target: [flow-kernel, actor-fetch]",
            "target:\n          - flow-kernel\n          - actor-fetch",
        );
        assert!(validate_ci_coverage_text(&block_ci, setup, &manifests, &active).is_ok());

        // Commented-out manifest must fail.
        let commented_manifest = good_ci.replace(
            "$manifests = @('crates/demo/Cargo.toml')",
            "# $manifests = @('crates/demo/Cargo.toml')",
        );
        assert!(
            validate_ci_coverage_text(&commented_manifest, setup, &manifests, &active).is_err()
        );

        // Commented-out setup manifest must fail.
        let commented_setup = "# 'crates/demo/Cargo.toml'\n";
        assert!(validate_ci_coverage_text(good_ci, commented_setup, &manifests, &active).is_err());

        // Prefix substring must not match exact manifest entry.
        let substring_manifest =
            good_ci.replace("'crates/demo/Cargo.toml'", "'crates/demo/Cargo.toml.bak'");
        assert!(
            validate_ci_coverage_text(&substring_manifest, setup, &manifests, &active).is_err()
        );

        // Commented-out ledger-check must fail.
        let commented_ledger = good_ci.replace(
            "cargo run --locked --manifest-path harnesses/release-hardening/Cargo.toml -- ledger-check",
            "# cargo run --locked --manifest-path harnesses/release-hardening/Cargo.toml -- ledger-check",
        );
        assert!(validate_ci_coverage_text(&commented_ledger, setup, &manifests, &active).is_err());

        // Commented-out target or phantom target must fail.
        let commented_target = good_ci.replace(
            "target: [flow-kernel, actor-fetch]",
            "target: [flow-kernel] # actor-fetch",
        );
        assert!(validate_ci_coverage_text(&commented_target, setup, &manifests, &active).is_err());

        let phantom_target = good_ci.replace(
            "target: [flow-kernel, actor-fetch]",
            "target: [flow-kernel, actor-fetch, phantom]",
        );
        assert!(validate_ci_coverage_text(&phantom_target, setup, &manifests, &active).is_err());
    }

    #[test]
    fn temp_workspace_validates_cross_checks_and_per_obligation_crates() {
        let tmp = temp_workspace("cross");
        fs::create_dir_all(tmp.join("verification/alpha")).unwrap();
        fs::create_dir_all(tmp.join("verification/beta")).unwrap();
        fs::create_dir_all(tmp.join("crates/alpha-checked/src")).unwrap();
        fs::create_dir_all(tmp.join(".github/workflows")).unwrap();
        fs::create_dir_all(tmp.join(".github/actions/setup")).unwrap();

        fs::write(
            tmp.join("crates/alpha-checked/Cargo.toml"),
            "[package]\nname='alpha-checked'\n",
        )
        .unwrap();
        fs::write(
            tmp.join("crates/alpha-checked/src/lib.rs"),
            "pub fn check() -> bool { true }\n",
        )
        .unwrap();
        fs::write(
            tmp.join("verification/alpha/trusted-assumptions.json"),
            r#"{"schema_version":1,"status":"unproved","scope":"alpha","premises":{"A-1":{"statement":"s","limitation":"l"}},"related_assumption_sets":{"beta":{"file":"verification/beta/trusted-assumptions.json","premises":["B-1"]}}}"#,
        )
        .unwrap();
        fs::write(
            tmp.join("verification/beta/trusted-assumptions.json"),
            r#"{"schema_version":1,"status":"unproved","scope":"beta","premises":{"B-1":{"statement":"s","limitation":"l"}}}"#,
        )
        .unwrap();
        fs::write(
            tmp.join("verification/alpha/theorems.json"),
            r#"{"schema_version":1,"model":"alpha","status":"verified_shared_core","crate_dir":"crates/alpha-checked","scope":"alpha","verified_obligation_count":1,"obligations":{"A-01":{"status":"verified","statement":"s"},"A-02":{"status":"pending","crate_dir":"crates/beta-checked","statement":"s2"}}}"#,
        )
        .unwrap();
        fs::write(
            tmp.join("verification/beta/theorems.json"),
            r#"{"schema_version":1,"model":"beta","status":"prospectively_registered_pending","crate_dir":"crates/beta-checked","scope":"beta","verified_obligation_count":0,"obligations":{"B-01":{"status":"pending","statement":"s"}}}"#,
        )
        .unwrap();
        fs::write(
            tmp.join("verification/alpha/gate.json"),
            r#"{"schema_version":1,"family":"alpha","package_name":"alpha-checked","crate_name":"alpha_checked","crate_dir":"crates/alpha-checked","root_dependency":false,"report_status":"verified","function_inventory":"verification/alpha/function-inventory.json","theorems":"verification/alpha/theorems.json","trusted_assumptions":"verification/alpha/trusted-assumptions.json","correspondence_suite":null,"required_functions":["check"],"limitations":["Not acceptance"],"negative_mutations":[{"name":"m1","file":"lib.rs","needle":"true","replacement":"false"}]}"#,
        )
        .unwrap();
        fs::write(
            tmp.join("verification/alpha/function-inventory.json"),
            r#"{"schema_version":1,"project_functions":["alpha_checked::check"],"imported_functions":[],"minimum_verified_obligations":1}"#,
        )
        .unwrap();
        fs::write(
            tmp.join("verification/README.md"),
            "\
## Registered family summary

| Family | Crate | Verified Verus obligations |
| --- | --- | --- |
| `alpha` | `crates/alpha-checked`, `crates/beta-checked` | 1 |
| `beta` | `crates/beta-checked` | 0 |

## Registered obligation ledger

| ID | Family | Crate | Status | Scope |
| --- | --- | --- | --- | --- |
| `A-01` | `alpha` | `crates/alpha-checked` | `verified` | s |
| `A-02` | `alpha` | `crates/beta-checked` | `pending` | s2 |
| `B-01` | `beta` | `crates/beta-checked` | `pending` | s |
",
        )
        .unwrap();
        fs::write(
            tmp.join(".github/actions/setup/action.yml"),
            "$manifests = @('crates/alpha-checked/Cargo.toml')\n",
        )
        .unwrap();
        fs::write(
            tmp.join(".github/workflows/ci.yml"),
            "\
Format and lint public compiler/tooling
'crates/alpha-checked/Cargo.toml'
Native tests and explicit evidence-feature regression
'crates/alpha-checked/Cargo.toml'
cargo run --locked --manifest-path harnesses/release-hardening/Cargo.toml -- ledger-check
Browser compiler and website build
formal:
  target: [alpha]
  formal --target
",
        )
        .unwrap();

        assert!(run(&tmp).is_ok());

        // 1. gate.json required_functions missing from function-inventory.json must fail.
        fs::write(
            tmp.join("verification/alpha/function-inventory.json"),
            r#"{"schema_version":1,"project_functions":["alpha_checked::other"],"imported_functions":[],"minimum_verified_obligations":1}"#,
        )
        .unwrap();
        assert!(run(&tmp).is_err());
        fs::write(
            tmp.join("verification/alpha/function-inventory.json"),
            r#"{"schema_version":1,"project_functions":["alpha_checked::check"],"imported_functions":[],"minimum_verified_obligations":1}"#,
        )
        .unwrap();

        // 2. Unknown or inconsistent top-level theorems.json status must fail.
        fs::write(
            tmp.join("verification/beta/theorems.json"),
            r#"{"schema_version":1,"model":"beta","status":"verified","crate_dir":"crates/beta-checked","scope":"beta","verified_obligation_count":0,"obligations":{"B-01":{"status":"pending","statement":"s"}}}"#,
        )
        .unwrap();
        assert!(run(&tmp).is_err());
        fs::write(
            tmp.join("verification/beta/theorems.json"),
            r#"{"schema_version":1,"model":"beta","status":"bogus_status","crate_dir":"crates/beta-checked","scope":"beta","verified_obligation_count":0,"obligations":{"B-01":{"status":"pending","statement":"s"}}}"#,
        )
        .unwrap();
        assert!(run(&tmp).is_err());
        fs::write(
            tmp.join("verification/beta/theorems.json"),
            r#"{"schema_version":1,"model":"beta","status":"prospectively_registered_pending","crate_dir":"crates/beta-checked","scope":"beta","verified_obligation_count":0,"obligations":{"B-01":{"status":"pending","statement":"s"}}}"#,
        )
        .unwrap();

        // 3. related_assumption_sets referencing a premise NOT in the specified file must fail.
        fs::write(
            tmp.join("verification/alpha/trusted-assumptions.json"),
            r#"{"schema_version":1,"status":"unproved","scope":"alpha","premises":{"A-1":{"statement":"s","limitation":"l"}},"related_assumption_sets":{"beta":{"file":"verification/beta/trusted-assumptions.json","premises":["A-1"]}}}"#,
        )
        .unwrap();
        assert!(run(&tmp).is_err());

        fs::remove_dir_all(&tmp).unwrap();
    }
}
