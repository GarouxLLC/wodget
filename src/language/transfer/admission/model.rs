//! Project reviewed data into bounded machine inputs. There is no second
//! parser here and no emission or provider installation path.
use super::{Budget, Profile, Requirements};
use crate::{
    Diagnostic, ast::OperationKind, check::err, language::transfer::ports::Kind, values::Scalar,
};
use sha2::{Digest, Sha256};
use transfer_core::{Binding, Limits, PickerRule, TextRule};

fn network(b: &Budget, l: &mut Limits) {
    l.controls = b.max_pending_controls;
    l.reservations = b.max_pending_reservations;
    l.grants = b.max_live_grants;
    l.bodies = b.max_concurrent_puts;
    l.dispatches = b.max_dispatches;
    l.attempted_bytes = b.max_attempted_bytes;
}

pub(super) fn lower(r: Requirements) -> Result<Binding, Diagnostic> {
    let plan = &r.plan;
    let m = &plan.local.mount_limits;
    let invalid = || err("TRANSFER_PLAN", "cannot lower reviewed transfer profile");
    let mut binding = Binding {
        actor: r.policy.actor.clone(),
        purpose: r.policy.purpose.clone(),
        plan: Sha256::digest(serde_json::to_vec(plan).map_err(|_| invalid())?).into(),
        mount: Limits {
            files: m.max_held_files,
            bytes: m.max_held_bytes,
            read_bytes: m.max_read_bytes,
            reads: m.max_concurrent_reads,
            urls: m.max_urls,
            save_bytes: m.max_save_bytes,
            ..Default::default()
        },
        limits: Limits::default(),
        picker: None,
        read: None,
        release: None,
        save: None,
        network: Default::default(),
        actions: r
            .actions
            .into_iter()
            .map(|(name, set)| (name, set.into_iter().collect()))
            .collect(),
        attempt_seconds: 120,
        grant_seconds: 0,
    };
    let text = |operation: &str, ty: &str, file_bytes: u32, timeout: u32| {
        let Some(Scalar::Text {
            max_utf8_bytes,
            max_utf16_units,
        }) = r.policy.scalars.get(ty)
        else {
            return Err(invalid());
        };
        Ok(TextRule {
            file_bytes,
            operation: operation.into(),
            max_bytes: u32::try_from(*max_utf8_bytes).map_err(|_| invalid())?,
            max_units: max_utf16_units
                .map(u32::try_from)
                .transpose()
                .map_err(|_| invalid())?,
            timeout,
        })
    };
    for profile in &plan.local.profiles {
        match profile {
            Profile::Selection {
                picker,
                multiple,
                media_types,
                limits,
                release,
                ..
            } => {
                let output = &r.policy.ports[picker].output;
                let Kind::Select { file, .. } = &r.policy.ports[picker].kind else {
                    return Err(invalid());
                };
                let row = output
                    .strip_prefix("list<")
                    .and_then(|n| n.strip_suffix('>'))
                    .unwrap_or(output);
                binding.picker = Some(PickerRule {
                    file_field: file.clone(),
                    name: r.policy.records[row]
                        .get("name")
                        .is_some_and(|s| s == "text"),
                    size: r.policy.records[row]
                        .get("size")
                        .is_some_and(|s| s == "number"),
                    media: r.policy.records[row]
                        .get("media_type")
                        .is_some_and(|s| s == "text"),
                    operation: picker.clone(),
                    multiple: *multiple,
                    media_types: media_types.clone(),
                    file_bytes: limits.max_file_bytes,
                    timeout: limits.picker_timeout_seconds,
                    row_ids: r.policy.records[row]
                        .get("selection_id")
                        .is_some_and(|ty| ty == "text"),
                });
                binding.limits.files = limits.max_held_files;
                binding.limits.bytes = limits.max_held_bytes;
                binding.release = release.clone();
            }
            Profile::Read {
                read,
                text_type,
                limits,
                ..
            } => {
                binding.read = Some(text(
                    read,
                    text_type,
                    limits.max_file_bytes,
                    limits.read_timeout_seconds,
                )?);
                binding.limits.read_bytes = limits.max_read_bytes;
                binding.limits.reads = limits.max_concurrent_reads;
            }
            Profile::Save {
                save,
                text_type,
                limits,
                ..
            } => {
                binding.save = Some(text(
                    save,
                    text_type,
                    limits.max_save_bytes,
                    limits.cleanup_seconds,
                )?);
                binding.limits.save_bytes = limits.max_save_bytes;
                binding.limits.urls = limits.max_urls;
            }
        }
    }
    if let Some(l) = &plan.network_limits {
        network(&l.mount, &mut binding.mount);
        network(&l.actor, &mut binding.limits);
        binding.attempt_seconds = l.attempt_timeout_seconds;
        binding.grant_seconds = l.max_grant_seconds;
    }
    for (name, remote) in &plan.network {
        let query = matches!(
            r.policy.ports[name].kind,
            Kind::Control(OperationKind::Query)
        );
        binding
            .network
            .insert(name.clone(), remote.protocol.decisions(query)?);
    }
    Ok(binding)
}
