use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, fs, path::Path};
use wodget::{
    boundary::catalog::{self, CoverageError},
    check::Policy,
    modules,
    providers::{Transport, host::HostAdapter},
    source_files, web,
};

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

#[test]
fn catalog_covers_documented_boundaries_and_source_paths() {
    let doc = include_str!("../docs/actor-capability-boundary-inventory.md");
    let required: Vec<_> = doc
        .lines()
        .filter_map(|line| {
            let row = line.strip_prefix("| B")?;
            let (number, _) = row.split_once(" — ")?;
            Some(format!("B{number}"))
        })
        .collect();
    assert_eq!(required.len(), 34);
    let ids: Vec<_> = required.iter().map(String::as_str).collect();
    catalog::check_coverage(catalog::ALL, &ids).unwrap();
    assert_eq!(catalog::ALL.len(), required.len());
    for entry in catalog::ALL {
        for path in entry.sources {
            assert!(Path::new(path).is_file(), "{}: missing {path}", entry.id);
        }
        for path in entry.assessment.evidence {
            assert!(
                Path::new(path).is_file(),
                "{}: missing evidence {path}",
                entry.id
            );
        }
    }
}

#[test]
fn closed_transports_and_real_host_dispatch_have_catalog_entries() {
    for name in ["wire", "host", "json", "ndjson", "neutral"] {
        let transport: Transport = serde_json::from_value(name.into()).unwrap();
        catalog::check_coverage(catalog::ALL, catalog::transport_boundaries(&transport)).unwrap();
    }
    for adapter in HostAdapter::ALL {
        assert_eq!(HostAdapter::parse(adapter.name()), Some(*adapter));
        catalog::check_coverage(catalog::ALL, adapter.boundaries()).unwrap();
    }
    assert_eq!(HostAdapter::ALL.len(), 29);
    assert_eq!(HostAdapter::parse("custom_unapproved"), None);
    assert!(serde_json::from_str::<Transport>("\"unclassified\"").is_err());
}

#[test]
fn omitted_or_unclassified_native_and_loader_effects_fail_coverage() {
    let incomplete: Vec<_> = catalog::ALL
        .iter()
        .copied()
        .filter(|row| row.id != "B01")
        .collect();
    assert_eq!(
        catalog::check_coverage(&incomplete, &["B01"]),
        Err(CoverageError::Unknown("B01".into()))
    );
    assert_eq!(
        catalog::check_coverage(catalog::ALL, &["native.unclassified"]),
        Err(CoverageError::Unknown("native.unclassified".into()))
    );
    let duplicate = [catalog::ALL[0], catalog::ALL[0]];
    assert!(matches!(
        catalog::check_coverage(&duplicate, &[]),
        Err(CoverageError::Duplicate(_))
    ));
    let mut row = catalog::ALL[0];
    row.ports = &[];
    assert!(matches!(
        catalog::check_coverage(&[row], &[]),
        Err(CoverageError::Incomplete(_))
    ));
    let mut row = catalog::ALL[0];
    row.assessment.evidence_owner = "";
    assert!(matches!(
        catalog::check_coverage(&[row], &[]),
        Err(CoverageError::Incomplete(_))
    ));
    let mut row = catalog::ALL[0];
    row.assessment.limitations = &[];
    assert!(matches!(
        catalog::check_coverage(&[row], &[]),
        Err(CoverageError::Incomplete(_))
    ));
}

/// Portable artifacts from the pre-PN runtime. Changes require explicit review
/// and a reason in docs/provider-neutral-capabilities-implementation.md.
/// Reconstruct the legacy fixture filenames and title after the example migration:
/// this checks existing .ifc inputs, not artifacts from newly named modules.
/// Canonical examples are covered independently by their maintained example tests.
fn legacy_artifacts() -> BTreeMap<&'static str, BTreeMap<String, String>> {
    let mut actual = BTreeMap::new();
    for (name, source, policy_path, profile, mode) in [
        (
            "tutorial-ses",
            "examples/developer-guide/app.wodget",
            "examples/developer-guide/policy.json",
            web::profile::Profile::Legacy,
            "ses",
        ),
        (
            "tutorial-static",
            "examples/developer-guide/app.wodget",
            "examples/developer-guide/policy.json",
            web::profile::Profile::Legacy,
            "static",
        ),
        (
            "crm-ses",
            "examples/crm/app.wodget",
            "examples/crm/policy.json",
            web::profile::Profile::Legacy,
            "ses",
        ),
        (
            "chat-ses",
            "fixtures/provider-neutral/legacy-sources/chat.ifc",
            "fixtures/provider-neutral/legacy-sources/chat-policy.json",
            web::profile::Profile::Legacy,
            "ses",
        ),
        (
            "map-ses",
            "examples/map.wodget",
            "examples/map-policy.json",
            web::profile::Profile::Legacy,
            "ses",
        ),
        (
            "editor-static",
            "fixtures/provider-neutral/legacy-sources/uix-document-editor.ifc",
            "fixtures/provider-neutral/legacy-sources/uix-document-editor-policy.json",
            web::profile::Profile::Uix1,
            "static",
        ),
    ] {
        let acquired = source_files::load(Path::new(source), None).unwrap();
        assert!(
            acquired.asset_bundle().unwrap().manifest.assets.is_empty(),
            "Add binary acquisition to the baseline before introducing assets"
        );
        // Normalize source bytes before linking, not just emitted text: source
        // hashes/byte offsets in IR must also be independent of checkout EOLs.
        let root = Path::new(source).parent().unwrap();
        let sources = acquired
            .manifest
            .files
            .iter()
            .map(|file| {
                (
                    file.path.replace(".wodget", ".ifc"),
                    fs::read_to_string(root.join(&file.path))
                        .unwrap()
                        .replace("\r\n", "\n")
                        .replace(".wodget", ".ifc")
                        .replace("CRM · Wodget workspace", "CRM · Interface workspace")
                        .replace("<h2>Wodget CRM</h2>", "<h2>Interface CRM</h2>"),
                )
            })
            .collect();
        let linked = modules::link(
            &acquired.manifest.entry.replace(".wodget", ".ifc"),
            &sources,
        )
        .unwrap();
        let policy: Policy = serde_json::from_str(
            &fs::read_to_string(policy_path)
                .unwrap()
                .replace(".wodget", ".ifc"),
        )
        .unwrap();
        let checked = linked.check_profile(&policy, profile).unwrap();
        let out = match mode {
            "static" => web::static_execution::emit(&checked, None).unwrap(),
            _ => web::emit(&checked),
        };
        let hashes: BTreeMap<_, _> = out
            .files
            .iter()
            .filter(|(path, _)| {
                !path.ends_with(".svg") && !path.ends_with(".json")
                    || [
                        "ir.json",
                        "flow-contract.evidence.json",
                        "features.json",
                        "routes.json",
                        "ui/requirements.json",
                    ]
                    .contains(&path.as_str())
            })
            .map(|(path, contents)| {
                (
                    path.clone(),
                    digest(contents.replace("\r\n", "\n").as_bytes()),
                )
            })
            .collect();
        actual.insert(name, hashes);
    }
    actual
}

#[test]
fn legacy_artifact_baseline() {
    let actual = legacy_artifacts();
    let baseline = Path::new("fixtures/provider-neutral/legacy-artifacts.json");
    let expected: BTreeMap<String, BTreeMap<String, String>> =
        serde_json::from_str(&fs::read_to_string(baseline).unwrap()).unwrap();
    assert_eq!(
        serde_json::to_value(actual).unwrap(),
        serde_json::to_value(expected).unwrap(),
        "Legacy output changed: inspect and record intentional differences before recapturing"
    );
}

#[test]
#[ignore = "explicit recapture only after reviewing and recording intentional changes"]
fn capture_legacy_artifact_baseline() {
    let baseline = Path::new("fixtures/provider-neutral/legacy-artifacts.json");
    fs::create_dir_all(baseline.parent().unwrap()).unwrap();
    fs::write(
        baseline,
        format!(
            "{}\n",
            serde_json::to_string_pretty(&legacy_artifacts()).unwrap()
        ),
    )
    .unwrap();
}

#[test]
fn unknown_host_adapter_cannot_enter_the_checked_program() {
    let linked = source_files::load(Path::new("examples/map.wodget"), None).unwrap();
    let mut policy: Policy =
        serde_json::from_str(include_str!("../examples/map-policy.json")).unwrap();
    let binding = policy
        .providers
        .values_mut()
        .find(|binding| binding.adapter.as_deref() == Some("canvas_points"))
        .unwrap();
    binding.adapter = Some("custom_unapproved".into());
    assert_eq!(
        linked.check(&policy).err().unwrap().code,
        "PROVIDER_BINDING"
    );
}
