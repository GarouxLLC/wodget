//! Opt-in compiler observation. No IO, global recorder, alternate analysis or
//! proof-code generation. Export/replay are development evidence, not proofs.
mod codec;
pub(super) mod record;
mod reference_expand;
mod replay;
mod schema;
#[cfg(test)]
mod tests;
use crate::{ast, check, web::profile::Profile};
pub use codec::{MAX_BYTES, MAX_VALUES, decode, encode};
pub use record::program_metadata_from_source;
pub use reference_expand::expand_allow_only_reference;
pub use replay::{
    ExpectedGraphBinding, ExpectedProgramInputs, Replay, replay, replay_with_expected_inputs,
};
pub use schema::*;
use std::cell::{Cell, RefCell};

/// Aggregate deterministic replay work budget shared across metadata checks,
/// structural graph validation, reference expansion, and certificate replay.
pub(super) struct Budget(pub(super) u64);

impl Budget {
    pub(super) fn charge(&mut self, count: usize, width: usize) -> Result<(), String> {
        let cost = (count as u64)
            .checked_mul(width as u64)
            .ok_or("replay work overflow")?;
        self.0 = self
            .0
            .checked_sub(cost)
            .ok_or("aggregate replay work exhausted")?;
        Ok(())
    }
}

/// Caller-owned recorder for one compiler invocation at a time. The build ID
/// must be bound to the actual harness/compiler binary by the release driver.
pub struct Capture {
    build_id: String,
    active: Cell<bool>,
    failed: Cell<bool>,
    data: RefCell<Option<Evidence>>,
    retained: Cell<usize>,
    limit: Cell<usize>,
}

fn hash<T: serde::Serialize>(value: &T) -> Result<String, String> {
    canonical(value).map(|bytes| crate::artifacts::digest(&bytes))
}

pub fn canonical<T: serde::Serialize>(value: &T) -> Result<Vec<u8>, String> {
    fn sorted(value: serde_json::Value) -> serde_json::Value {
        match value {
            serde_json::Value::Object(values) => {
                let ordered: std::collections::BTreeMap<_, _> = values.into_iter().collect();
                serde_json::Value::Object(
                    ordered.into_iter().map(|(k, v)| (k, sorted(v))).collect(),
                )
            }
            serde_json::Value::Array(values) => {
                serde_json::Value::Array(values.into_iter().map(sorted).collect())
            }
            other => other,
        }
    }
    serde_json::to_vec(&sorted(
        serde_json::to_value(value).map_err(|e| e.to_string())?,
    ))
    .map_err(|e| e.to_string())
}

impl Capture {
    pub fn new(build_id: String) -> Self {
        Self {
            build_id,
            active: Cell::new(false),
            failed: Cell::new(false),
            data: RefCell::new(None),
            retained: Cell::new(0),
            limit: Cell::new(crate::limits::flow_evidence_bytes()),
        }
    }

    pub(crate) fn begin(
        &self,
        program: &ast::Program,
        policy: &check::Policy,
        profile: Profile,
        options: check::ContractOptions<'_>,
    ) -> Observation<'_> {
        if self.active.replace(true) {
            self.failed.set(true);
            return Observation {
                capture: self,
                owns: false,
                finished: false,
            };
        }
        self.failed.set(false);
        self.retained.set(0);
        *self.data.borrow_mut() = None;
        let prepared = (|| -> Result<Evidence, String> {
            if self.build_id.len() != 64
                || !self
                    .build_id
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            {
                return Err("invalid build identity".into());
            }
            Ok(Evidence {
                schema: "flow-kernel-evidence-v1".into(),
                model: "flow-kernel-model-v1".into(),
                build_id: self.build_id.clone(),
                implementation: record::implementation(),
                profile,
                asset_files: true,
                sources: program
                    .sources
                    .values()
                    .map(|s| Source {
                        path: s.path().into(),
                        sha256: s.digest().into(),
                    })
                    .collect(),
                source_ast_sha256: hash(program)?,
                policy_sha256: hash(policy)?,
                contract_sha256: options.contract.identity(),
                contract: String::from_utf8(options.contract.canonical_bytes())
                    .map_err(|e| e.to_string())?,
                asset_sha256: program
                    .asset_snapshots
                    .iter()
                    .map(|(name, bytes)| Source {
                        path: name.clone(),
                        sha256: crate::artifacts::digest(bytes),
                    })
                    .collect(),
                graph_edges_limit: options.limits.graph_edges,
                solve_steps_limit: options.limits.solve_steps,
                context: None,
                graph: None,
                numeric_graph: None,
                places: vec![],
                capabilities: vec![],
                program_metadata: None,
                program_metadata_sha256: None,
                lowering: None,
                resolutions: vec![],
                restriction_expansions: vec![],
                runs: vec![],
                status: Status::Incomplete,
                diagnostic: None,
                nodes: vec![],
                rules: vec![],
                work: None,
            })
        })();
        match prepared {
            Ok(data) => {
                if self.reserve(&data, 1) {
                    *self.data.borrow_mut() = Some(data);
                }
            }
            Err(_) => {
                self.failed.set(true);
                *self.data.borrow_mut() = None;
            }
        }
        Observation {
            capture: self,
            owns: true,
            finished: false,
        }
    }

    pub(crate) fn update(&self, f: impl FnOnce(&mut Evidence)) {
        if self.failed.get() || !self.active.get() {
            return;
        }
        if let Some(data) = self.data.borrow_mut().as_mut() {
            f(data);
        }
    }

    /// Reserve before copying a producer's already-held data. Capture failure
    /// invalidates the artifact only; it never changes the compiler's decision.
    pub(crate) fn reserve<T: serde::Serialize>(&self, value: &T, copies: usize) -> bool {
        if self.failed.get() || !self.active.get() {
            return false;
        }
        let amount = codec::size(value).ok().and_then(|n| n.checked_mul(copies));
        self.reserve_bytes(amount.unwrap_or(usize::MAX))
    }

    pub(crate) fn reserve_bytes(&self, amount: usize) -> bool {
        if self.failed.get() || !self.active.get() {
            return false;
        }
        let next = amount
            .checked_add(self.retained.get())
            .filter(|n| *n <= self.limit.get());
        match next {
            Some(n) => {
                self.retained.set(n);
                true
            }
            None => {
                self.failed.set(true);
                false
            }
        }
    }

    pub fn snapshot(&self) -> Result<Evidence, String> {
        if self.active.get() || self.failed.get() {
            return Err("evidence capture is incomplete or reentrant".into());
        }
        let data = self.data.borrow();
        let data = data
            .as_ref()
            .ok_or_else(|| "no compiler invocation was recorded".to_owned())?;
        codec::size(data)?;
        Ok(data.clone())
    }
}

pub(crate) struct Observation<'a> {
    capture: &'a Capture,
    owns: bool,
    finished: bool,
}
impl Observation<'_> {
    pub(crate) fn finish(mut self, result: &Result<check::Checked<'_>, check::ContractFailure>) {
        if self.owns {
            self.capture.update(|data| {
                let report = match result {
                    Ok(checked) => Some(checked.flow_contract()),
                    Err(failure) => {
                        data.diagnostic = Some(failure.diagnostic.code.clone());
                        failure.report.as_deref()
                    }
                };
                if let Some(report) = report {
                    let allow_bytes: usize = report
                        .rules
                        .iter()
                        .filter_map(|r| r.allow.as_deref())
                        .map(|a| {
                            a.iter()
                                .map(|s| s.len().saturating_mul(6).saturating_add(16))
                                .sum::<usize>()
                        })
                        .sum();
                    let bytes = report
                        .nodes
                        .len()
                        .saturating_mul(2048)
                        .saturating_add(report.rules.len().saturating_mul(4096))
                        .saturating_add(allow_bytes)
                        .saturating_add(1024);
                    if !self.capture.reserve_bytes(bytes) {
                        return;
                    }
                    data.status = match report.status {
                        Some(super::ContractStatus::Checked) => Status::Checked,
                        Some(super::ContractStatus::NotRequested) => Status::NotRequested,
                        None => Status::RuleFailure,
                    };
                    data.nodes = report
                        .nodes
                        .iter()
                        .map(|n| NodeResult {
                            id: n.id.clone(),
                            used: n.used,
                            unresolved: n.unresolved.map(|r| r.name().into()),
                        })
                        .collect();
                    data.rules = report
                        .rules
                        .iter()
                        .map(|r| RuleResult {
                            id: r.id.clone(),
                            from: r.from.clone(),
                            to: r.to.clone(),
                            allow: r.allow.as_deref().map(|a| a.to_vec()),
                            status: r.status.name().into(),
                            dependency: r.dependency.map(|d| d.name().into()),
                        })
                        .collect();
                    let w = report.work;
                    data.work = Some(Work {
                        graph_nodes: w.graph_nodes,
                        graph_edges: w.graph_edges,
                        propagations: w.propagations,
                        slice_nodes: w.slice_nodes,
                        visited_nodes: w.visited_nodes,
                        facts: w.facts,
                        applications: w.applications,
                    });
                }
            });
            self.finished = true;
        }
    }
}
impl Drop for Observation<'_> {
    fn drop(&mut self) {
        if self.owns {
            if !self.finished {
                self.capture.failed.set(true);
            }
            self.capture.active.set(false);
        }
    }
}
