//! Rewrites 4 and 5 on one policy document.

use super::{
    DISCLOSURE_SETTINGS, Entry, Gate, Outcome, Positions, Report, apply, endpoint, failure, json,
    unplaced,
};
use crate::{Diagnostic, check::Policy};
use serde_json::Value;

/// The label members of the label-era policy: the policy map, the member, and
/// the name the report gives it. Each was required on every entry.
const LABEL_MEMBERS: [(&str, &str, &str); 4] = [
    ("operations", "accepts", "operation_accepts"),
    ("operations", "returns", "operation_returns"),
    ("data", "label", "data_label"),
    ("actors", "clearance", "actor_clearance"),
];

/// Migrate one policy document.
///
/// Fails, rewriting nothing, when the text is not a `schema_version` 1 or 2
/// policy that carries every label member the label era required, and when
/// what is left without them is not a policy this compiler reads. A
/// `schema_version` 3 policy is judged by the compiler's own reader of policy
/// text and returned unchanged when that reader accepts it. One that writes a
/// member twice fails with that reader's `POLICY` diagnostic; one that still
/// carries a label member fails with `LABEL_MIGRATION` and is to be edited by
/// hand; any other the compiler does not read fails with the compiler's own
/// diagnostic.
pub fn policy(text: &str) -> Result<Outcome, Diagnostic> {
    let value: Value = serde_json::from_str(text).map_err(|error| {
        failure(
            format!("policy is not JSON ({error}); nothing was rewritten"),
            error.line().max(1),
            error.column().max(1),
        )
    })?;
    match value.get("schema_version").and_then(Value::as_u64) {
        Some(3) => {
            // The value read above keeps the last of two equal keys; the
            // compiler's reader refuses a member written twice, so that no
            // first copy is read past unchecked.
            let value = crate::check::policy_value(text)?;
            // A version 3 policy that still carries a member of the label
            // system is neither label-era nor label-free. The compiler's
            // rejection of it names this command, which rewrites versions 1
            // and 2 only, so the advice here is a different one.
            if let Some(member) = crate::check::removed_policy_member(&value) {
                let message = format!(
                    "policy is schema_version 3 and still carries {}; this command rewrites only schema_version 1 and 2 policies, so remove that member by hand; nothing was rewritten",
                    member.construct()
                );
                let at = json::scan(text).ok().and_then(|root| {
                    let entry = &root.member(member.map)?.value.member(&member.entry)?.value;
                    let holder = if member.map == "providers" {
                        &entry.member("configuration")?.value
                    } else {
                        entry
                    };
                    Some(Positions::new(text).at(holder.member(member.member)?.start))
                });
                return Err(match at {
                    Some((line, column)) => failure(message, line, column),
                    None => unplaced(message),
                });
            }
            Policy::from_json(text)?;
            return Ok(Outcome {
                text: text.to_owned(),
                report: Report::default(),
            });
        }
        Some(1 | 2) => {}
        _ => {
            return Err(unplaced(
                "policy schema_version is not 1 or 2, the label-era versions, or 3; nothing was rewritten",
            ));
        }
    }
    let root = json::scan(text).map_err(|what| {
        unplaced(format!(
            "policy cannot be rewritten in place ({what}); nothing was rewritten"
        ))
    })?;
    let positions = Positions::new(text);
    let at = |offset| positions.at(offset);
    let mut expected = value.clone();
    let mut report = Report::default();
    let mut edits: Vec<(usize, usize, &str)> = vec![];

    for map in ["operations", "data", "actors"] {
        let Some(entries) = root.member(map) else {
            continue;
        };
        for entry in entries.value.members() {
            let mut doomed = vec![];
            for (_, member, construct) in LABEL_MEMBERS.iter().filter(|(of, ..)| *of == map) {
                let (line, column) = at(entry.start);
                let Some(index) = entry.value.members().iter().position(|m| m.key == *member)
                else {
                    return Err(failure(
                        format!(
                            "policy is neither label-era nor label-free: {map} entry `{}` has no `{member}` member; nothing was rewritten",
                            crate::removed::name(&entry.key)
                        ),
                        line,
                        column,
                    ));
                };
                let found = &entry.value.members()[index];
                let (line, column) = at(found.start);
                let label = value[map][&entry.key][*member].as_str();
                if !matches!(label, Some("public" | "private")) {
                    return Err(failure(
                        format!(
                            "the `{member}` member of policy {map} entry `{}` is not public or private; nothing was rewritten",
                            crate::removed::name(&entry.key)
                        ),
                        line,
                        column,
                    ));
                }
                let private = label == Some("private");
                let named = |construct| Entry {
                    line,
                    column,
                    construct,
                    name: entry.key.clone(),
                };
                report.removed.push(named(construct));
                match (*member, private) {
                    ("label", true) => report.private_sources.push(named("data_label")),
                    ("returns", true) => report.private_sources.push(named("operation_result")),
                    ("accepts", false) => {
                        let adapter = value[map][&entry.key]["binding"]
                            .as_str()
                            .and_then(|binding| value["providers"][binding]["adapter"].as_str());
                        let (endpoint, effect) = endpoint(adapter);
                        report.former_gates.push(Gate {
                            line,
                            column,
                            name: entry.key.clone(),
                            endpoint,
                            effect,
                        });
                    }
                    _ => {}
                }
                expected[map][&entry.key]
                    .as_object_mut()
                    .map(|object| object.remove(*member));
                doomed.push(index);
            }
            doomed.sort_unstable();
            edits.extend(
                json::deletions(&entry.value, &doomed)
                    .into_iter()
                    .map(|(start, end)| (start, end, "")),
            );
        }
    }

    // A capability that writes a store labeled `public` was a sink the label
    // system closed to private data.
    for capability in root
        .member("capabilities")
        .map_or(&[][..], |capabilities| capabilities.value.members())
    {
        let store = value["capabilities"][&capability.key]["store"].as_str();
        if store.is_some_and(|store| value["data"][store]["label"].as_str() == Some("public")) {
            let (line, column) = at(capability.start);
            report.former_gates.push(Gate {
                line,
                column,
                name: capability.key.clone(),
                endpoint: "capability_argument",
                effect: None,
            });
        }
    }

    // Rewrite 4. `disclosure` was a member of a host adapter configuration;
    // a member of that name on any other transport is not the label system's.
    for binding in root
        .member("providers")
        .map_or(&[][..], |providers| providers.value.members())
    {
        if value["providers"][&binding.key]["transport"].as_str() != Some("host") {
            continue;
        }
        let Some(index) = binding
            .value
            .members()
            .iter()
            .position(|member| member.key == "configuration")
        else {
            continue;
        };
        let configuration = &binding.value.members()[index];
        let Some(member) = configuration
            .value
            .members()
            .iter()
            .position(|member| member.key == "disclosure")
        else {
            continue;
        };
        let (line, column) = at(configuration.value.members()[member].start);
        let named = |construct| Entry {
            line,
            column,
            construct,
            name: binding.key.clone(),
        };
        let written = value["providers"][&binding.key]["configuration"]["disclosure"].as_str();
        let Some(setting) = DISCLOSURE_SETTINGS
            .iter()
            .find(|known| Some(**known) == written)
        else {
            return Err(failure(
                format!(
                    "the `disclosure` member of policy binding `{}` is not public_only, private_to_url or private_to_storage; nothing was rewritten",
                    crate::removed::name(&binding.key)
                ),
                line,
                column,
            ));
        };
        let object = expected["providers"][&binding.key].as_object_mut();
        if configuration.value.members().len() == 1 {
            // A configuration left with no member is deleted.
            object.map(|object| object.remove("configuration"));
            edits.extend(
                json::deletions(&binding.value, &[index])
                    .into_iter()
                    .map(|(start, end)| (start, end, "")),
            );
            report.removed.push(named("host_configuration"));
        } else {
            object
                .and_then(|object| object.get_mut("configuration"))
                .and_then(Value::as_object_mut)
                .map(|object| object.remove("disclosure"));
            edits.extend(
                json::deletions(&configuration.value, &[member])
                    .into_iter()
                    .map(|(start, end)| (start, end, "")),
            );
        }
        report.removed.push(named("host_disclosure"));
        if *setting != "public_only" {
            report.disclosure_settings.push(named(setting));
        }
    }

    let Some(version) = root.member("schema_version") else {
        return Err(unplaced(
            "internal error: the policy version was not found in the text; nothing was rewritten",
        ));
    };
    edits.push((version.value.start, version.value.end, "3"));
    expected["schema_version"] = Value::from(3);

    let out = apply(text, edits)?;
    // The rewritten text must be exactly the input without the removed
    // members, and a policy the compiler reads.
    if serde_json::from_str::<Value>(&out).ok().as_ref() != Some(&expected) {
        return Err(unplaced(
            "internal error: the rewritten policy is not the input without its label members; nothing was rewritten",
        ));
    }
    Policy::from_value(expected).map_err(|error| {
        unplaced(format!(
            "the policy without its label members is not one this compiler reads ({}: {}); nothing was rewritten",
            error.code,
            crate::removed::excerpt(&error.message)
        ))
    })?;
    report.removed.sort_by_key(|e| (e.line, e.column));
    report.private_sources.sort_by_key(|e| (e.line, e.column));
    report.former_gates.sort_by_key(|g| (g.line, g.column));
    report
        .disclosure_settings
        .sort_by_key(|e| (e.line, e.column));
    Ok(Outcome { text: out, report })
}
