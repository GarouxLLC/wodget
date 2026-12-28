//! Flow contract (IFC-FLOW1, LAB-040; IFC-FLOW2, LAB-041; IFC-FLOW3,
//! LAB-042).
//!
//! An optional, author-declared list of prohibited flows from a user input or
//! capability result to a capability argument or compiler-owned host effect.
//!
//! The frozen serialized form: the strict structural parser, canonical bytes
//! and identity, the closed vocabularies and the published JSON Schemas
//! (`docs/flow-contract-freeze.md`).
//!
//! The analysis: input-site declarations (`sites`), lowering of a checked
//! program to a flow graph (`lower`), the graph kernel (`kernel`) and
//! contract resolution and rule checking (`analysis`). Only
//! `check::check_profile_with_contract` and the CLI `check` command read a
//! contract (`docs/flow-contract-analysis.md`).
//!
//! The public/private label system is removed (LAB-043); the contract is the
//! only statement of a flow rule. Tests are test evidence, not proofs.
pub mod analysis;
pub mod contract;
#[cfg(feature = "release-evidence")]
pub mod evidence;
pub mod kernel;
pub mod lower;
mod parse;
pub mod records;
pub mod schema;
pub mod sites;
mod verified_bridge;
pub mod vocabulary;

pub use contract::{
    AllowList, Contract, ContractError, Edge, EffectiveRestriction, Endpoint, Node, NodeKind,
    OwnerKind, Restriction, RestrictionAllow, RestrictionFrom, ResultPort, Segment,
};
pub use parse::parse;
pub use vocabulary::{
    AdapterEffect, Code, ContractStatus, HostEffect, InvalidReason, LifecyclePort, OperationKind,
    PortRole, RuleStatus, UnresolvedReason, host_adapter_effect, port_role,
};

/// Fail-closed check used by `--require-flow-contract` and programmatic callers
/// that require a non-empty flow contract before admission/compilation.
pub fn require_contract(contract: Option<&Contract>) -> Result<&Contract, crate::Diagnostic> {
    match contract {
        None => Err(crate::Diagnostic::new(
            Code::Required.name(),
            "a flow contract is required (--require-flow-contract), but no --flow-contract=FILE was supplied",
            0,
            0,
        )),
        Some(c) if !c.requests_analysis() => Err(crate::Diagnostic::new(
            Code::Required.name(),
            "a flow contract is required (--require-flow-contract), but the supplied contract declares no rules",
            0,
            0,
        )),
        Some(c) => Ok(c),
    }
}
