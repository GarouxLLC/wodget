//! Closed design inputs. Nothing here creates an installed binding or Checked.
use super::{
    flow,
    ports::{self, Policy},
    transport::Protocol,
};
use crate::{Diagnostic, ast::Program, check::err};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Plan {
    schema_version: u32,
    pub local: Local,
    pub network: BTreeMap<String, Remote>,
    #[serde(skip_serializing_if = "Option::is_none")]
    network_limits: Option<NetworkLimits>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Remote {
    pub actor: String,
    pub purpose: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub picker: Option<String>,
    pub protocol: Protocol,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct NetworkLimits {
    actor: Budget,
    mount: Budget,
    max_grant_seconds: u32,
    attempt_timeout_seconds: u32,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Budget {
    max_live_grants: u32,
    max_concurrent_puts: u32,
    max_attempted_bytes: u32,
    max_pending_controls: u32,
    max_pending_reservations: u32,
    max_dispatches: u32,
}

impl Budget {
    fn fits(&self, limit: &Self) -> bool {
        let pairs = [
            (self.max_live_grants, limit.max_live_grants),
            (self.max_concurrent_puts, limit.max_concurrent_puts),
            (self.max_attempted_bytes, limit.max_attempted_bytes),
            (self.max_pending_controls, limit.max_pending_controls),
            (
                self.max_pending_reservations,
                limit.max_pending_reservations,
            ),
            (self.max_dispatches, limit.max_dispatches),
        ];
        pairs.into_iter().all(|(n, max)| (1..=max).contains(&n))
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Local {
    schema_version: u32,
    mount_limits: Mount,
    pub profiles: Vec<Profile>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Mount {
    max_pickers: u32,
    max_held_files: u32,
    max_held_bytes: u32,
    max_read_bytes: u32,
    max_concurrent_reads: u32,
    max_urls: u32,
    max_save_bytes: u32,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "profile", deny_unknown_fields)]
pub(super) enum Profile {
    #[serde(rename = "selection-v1")]
    Selection {
        actor: String,
        purpose: String,
        picker: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        release: Option<String>,
        multiple: bool,
        media_types: Vec<String>,
        limits: SelectionLimits,
    },
    #[serde(rename = "read-utf8-v1")]
    Read {
        actor: String,
        purpose: String,
        picker: String,
        read: String,
        text_type: String,
        limits: ReadLimits,
    },
    #[serde(rename = "save-text-v1")]
    Save {
        actor: String,
        purpose: String,
        save: String,
        text_type: String,
        limits: SaveLimits,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SelectionLimits {
    max_held_files: u32,
    max_held_bytes: u32,
    pub max_file_bytes: u32,
    picker_timeout_seconds: u32,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ReadLimits {
    pub max_file_bytes: u32,
    max_read_bytes: u32,
    max_concurrent_reads: u32,
    read_timeout_seconds: u32,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SaveLimits {
    pub max_save_bytes: u32,
    max_urls: u32,
    cleanup_seconds: u32,
}

fn valid_media(media: &str) -> bool {
    media.len() <= 127
        && media.split_once('/').is_some_and(|(a, b)| {
            [a, b].iter().all(|part| {
                !part.is_empty()
                    && part.bytes().all(|c| {
                        c.is_ascii_lowercase() || c.is_ascii_digit() || b".+-".contains(&c)
                    })
            })
        })
}

impl Plan {
    fn validate(&self) -> Result<(), Diagnostic> {
        let bad = || {
            err(
                "TRANSFER_PLAN",
                "expected transfer plan 3 with bounded local profiles 1 and exact network budgets",
            )
        };
        let m = &self.local.mount_limits;
        if self.schema_version != 3
            || self.local.schema_version != 1
            || self.local.profiles.is_empty()
            || self.local.profiles.len() > 3
            || m.max_pickers != 1
            || !(1..=8).contains(&m.max_held_files)
            || !(1..=41_943_040).contains(&m.max_held_bytes)
            || !(1..=41_943_040).contains(&m.max_read_bytes)
            || !(1..=8).contains(&m.max_concurrent_reads)
            || !(1..=8).contains(&m.max_urls)
            || !(1..=10_485_760).contains(&m.max_save_bytes)
        {
            return Err(bad());
        }
        for profile in &self.local.profiles {
            let ok = match profile {
                Profile::Selection {
                    media_types,
                    limits: l,
                    ..
                } => {
                    (1..=16).contains(&media_types.len())
                        && media_types.iter().all(|s| valid_media(s))
                        && media_types.iter().collect::<BTreeSet<_>>().len() == media_types.len()
                        && (1..=m.max_held_files).contains(&l.max_held_files)
                        && (1..=m.max_held_bytes).contains(&l.max_held_bytes)
                        && (1..=l.max_held_bytes.min(10_485_760)).contains(&l.max_file_bytes)
                        && (1..=120).contains(&l.picker_timeout_seconds)
                }
                Profile::Read { limits: l, .. } => {
                    (1..=m.max_read_bytes).contains(&l.max_read_bytes)
                        && (1..=l.max_read_bytes).contains(&l.max_file_bytes)
                        && (1..=m.max_concurrent_reads).contains(&l.max_concurrent_reads)
                        && (1..=30).contains(&l.read_timeout_seconds)
                }
                Profile::Save { limits: l, .. } => {
                    (1..=m.max_save_bytes).contains(&l.max_save_bytes)
                        && (1..=m.max_urls).contains(&l.max_urls)
                        && (1..=120).contains(&l.cleanup_seconds)
                }
            };
            if !ok {
                return Err(bad());
            }
        }
        if self.network.is_empty() != self.network_limits.is_none() {
            return Err(bad());
        }
        if let Some(l) = &self.network_limits {
            let maximum = Budget {
                max_live_grants: 8,
                max_concurrent_puts: 3,
                max_attempted_bytes: 83_886_080,
                max_pending_controls: 8,
                max_pending_reservations: 16,
                max_dispatches: 64,
            };
            if !l.actor.fits(&l.mount)
                || !l.mount.fits(&maximum)
                || !(1..=300).contains(&l.max_grant_seconds)
                || !(1..=120).contains(&l.attempt_timeout_seconds)
            {
                return Err(bad());
            }
        }
        Ok(())
    }
}

/// Sanitized, deterministic review surface. Never a provider handle.
#[derive(Serialize)]
pub struct Requirements {
    schema_version: u32,
    feature: &'static str,
    policy: Policy,
    plan_sha256: String,
    plan: Plan,
    connect_src: BTreeSet<String>,
    flows: Vec<flow::Sink>,
    actions: BTreeMap<String, BTreeSet<String>>,
}

const MAX_BYTES: usize = 1_048_576;
fn parse<T: serde::de::DeserializeOwned>(raw: &str, code: &str) -> Result<T, Diagnostic> {
    let bad = || {
        err(
            code,
            "invalid or oversized transfer document, duplicate key or unexpected field",
        )
    };
    if raw.len() > MAX_BYTES {
        return Err(bad());
    }
    let value = crate::values::wire::parse_bounded(raw, 50_000, 8_192).map_err(|_| bad())?;
    serde_json::from_value(value).map_err(|_| bad())
}

/// Describe every required effect without granting any of them.
pub fn requirements(
    program: &Program,
    policy: &str,
    plan: &str,
) -> Result<Requirements, Diagnostic> {
    let policy: Policy = parse(policy, "TRANSFER_POLICY")?;
    let plan: Plan = parse(plan, "TRANSFER_PLAN")?;
    plan.validate()?;
    let resolved = ports::resolve(program, &policy, &plan)?;
    let mut actions = BTreeMap::new();
    let flows = flow::analyze(&resolved, &policy, &plan, &mut actions)?;
    let connect_src = plan
        .network
        .values()
        .flat_map(|binding| binding.protocol.origins())
        .collect();
    let bytes =
        serde_json::to_vec(&plan).map_err(|_| err("TRANSFER_PLAN", "unable to normalize plan"))?;
    let report = Requirements {
        schema_version: 3,
        feature: "transfer.local.v1",
        policy,
        plan_sha256: format!("{:x}", Sha256::digest(bytes)),
        plan,
        connect_src,
        flows,
        actions,
    };
    let json = serde_json::to_string(&report)
        .map_err(|_| err("TRANSFER_PLAN", "unable to normalize requirements"))?;
    parse::<serde_json::Value>(&json, "TRANSFER_REPORT_LIMIT")?;
    Ok(report)
}

/// Build pure simulation inputs only after checking the independent approval.
/// A requirements report alone never installs any capability.
pub fn reviewed_binding(
    program: &Program,
    policy: &str,
    plan: &str,
    approval: &str,
) -> Result<transfer_core::Binding, Diagnostic> {
    let report = check(program, policy, plan, approval)?;
    model::lower(report)
}

mod model;

/// Resolved input to the opt-in renderer. The private transfer checker uses
/// explicit operation grants and currently installs no neutral resolutions.
pub struct ReviewedProgram {
    pub binding: transfer_core::Binding,
    pub routes: BTreeMap<String, Vec<super::transport::ReviewedRoute>>,
    pub schema_version: u32,
    pub actions: Vec<crate::ir::Action>,
    pub views: Vec<crate::ir::Node>,
}

pub fn reviewed_program(
    program: &Program,
    policy: &str,
    plan: &str,
    approval: &str,
) -> Result<ReviewedProgram, Diagnostic> {
    let report = check(program, policy, plan, approval)?;
    let ir = ports::resolve(program, &report.policy, &report.plan)?;
    if !ir.derived.is_empty() {
        return Err(err(
            "TRANSFER_PAIRING",
            "derived fields are outside the transfer execution profile",
        ));
    }
    Ok(ReviewedProgram {
        routes: report
            .plan
            .network
            .iter()
            .map(|(operation, remote)| (operation.clone(), remote.protocol.routes()))
            .collect(),
        binding: model::lower(report)?,
        schema_version: crate::ir::TRANSFER_SCHEMA_VERSION,
        actions: ir.actions,
        views: ir.views,
    })
}

/// The operator supplies the complete reviewed manifest separately. Exact
/// comparison also rejects additional permissions, destinations and flow edges.
pub fn check(
    program: &Program,
    policy: &str,
    plan: &str,
    approval: &str,
) -> Result<Requirements, Diagnostic> {
    let report = requirements(program, policy, plan)?;
    let approved: serde_json::Value = parse(approval, "TRANSFER_APPROVAL")?;
    if serde_json::to_value(&report).ok().as_ref() != Some(&approved) {
        return Err(err(
            "TRANSFER_APPROVAL",
            "independent approval differs from required ports, installed plan or flows",
        ));
    }
    Ok(report)
}
