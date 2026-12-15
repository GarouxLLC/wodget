//! Pure PN2 ABI admission. JavaScript object inspection and all IO belong to the
//! later runtime host. Member descriptions are facts supplied by that host, not
//! provider-supplied assertions that a method is callable.
use super::{
    Error, Result, codec,
    contract::{CheckedContract, Kind, Limits, Type},
};
use crate::{
    ast::Value,
    boundary::model::{FailureCode, Invocation},
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Delivery {
    Runtime,
    Bundled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Trust {
    TrustedHost,
    ConfinedAdapter,
    ConfinedWasm,
}

impl Trust {
    /// Returns true if this trust mode requires pinned source or `.wasm` module
    /// bytes (`source_digest`) independent of delivery mode.
    pub const fn requires_source_digest(self) -> bool {
        matches!(self, Self::ConfinedAdapter | Self::ConfinedWasm)
    }

    /// Returns true if this trust mode is a confined WebAssembly capability.
    pub const fn is_confined_wasm(self) -> bool {
        matches!(self, Self::ConfinedWasm)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstanceScope {
    Invocation,
}

pub struct Member<'a> {
    pub name: &'a str,
    pub callable: bool,
}

fn methods(members: &[Member<'_>], expected: &[&str]) -> Result<()> {
    let names: BTreeSet<_> = members.iter().map(|m| m.name).collect();
    if members.len() != expected.len()
        || names.len() != expected.len()
        || members.iter().any(|m| !m.callable)
        || expected.iter().any(|n| !names.contains(n))
    {
        return Err(Error::Schema);
    }
    Ok(())
}

pub fn factory(members: &[Member<'_>]) -> Result<()> {
    methods(members, &["create"])
}
pub fn instance(kind: Kind, members: &[Member<'_>]) -> Result<()> {
    methods(
        members,
        &[
            if kind == Kind::Stream {
                "subscribe"
            } else {
                "invoke"
            },
            "dispose",
        ],
    )
}

#[derive(Clone, Debug)]
pub enum Completion {
    Ok(Value),
    End,
    Failed(FailureCode),
}

/// Closed failure/terminal parsing, with value admission in the same bounded
/// tree. There is no second JSON parse and no document Markdown conversion.
pub fn completion(
    contract: &CheckedContract,
    kind: Kind,
    output: &Type,
    raw: &str,
    limits: Limits,
) -> Result<Completion> {
    let limits = limits.effective(contract.contract().schema_version)?;
    if raw.len() > limits.bytes {
        return Err(Error::Budget);
    }
    let node = super::parse_tree(
        raw,
        limits.nodes.saturating_mul(8).saturating_add(4),
        limits.items.max(2),
    )?;
    let obj = node.as_object().ok_or(Error::Value)?;
    let tag = obj
        .get("tag")
        .and_then(|v| v.as_str())
        .ok_or(Error::Value)?;
    match tag {
        "ok" if kind != Kind::Stream && obj.len() == 2 && obj.contains_key("value") => {
            Ok(Completion::Ok(codec::decode_node(
                contract,
                output,
                &node["value"],
                limits,
            )?))
        }
        "end" if kind == Kind::Stream && obj.len() == 1 => Ok(Completion::End),
        "failed" if obj.len() == 2 && obj.contains_key("code") => Ok(Completion::Failed(
            serde_json::from_value(node["code"].clone()).map_err(|_| Error::Value)?,
        )),
        _ => Err(Error::Value),
    }
}

/// Detached response data visible to a decoder; never dispatch/refusal evidence.
/// Body is raw bytes, not lossy UTF-8. Header names are normalized and unique.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TransportOffer {
    pub status: u16,
    pub headers: BTreeMap<String, String>,
    pub body: Vec<u8>,
}

/// pn_stream1 read data. The callable reader and receipt custody are host facets,
/// not values that can be supplied by deserializing an adapter's JSON.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "tag", rename_all = "snake_case", deny_unknown_fields)]
pub enum StreamRead {
    Chunk { bytes: Vec<u8> },
    Eof {},
}
impl StreamRead {
    pub fn validate(&self, chunk_limit: usize) -> Result<()> {
        if chunk_limit == 0 || chunk_limit > Limits::default().bytes {
            return Err(Error::Budget);
        }
        match self {
            Self::Chunk { bytes } if bytes.is_empty() => Err(Error::Value),
            Self::Chunk { bytes } if bytes.len() > chunk_limit => Err(Error::Budget),
            _ => Ok(()),
        }
    }
}
impl TransportOffer {
    pub fn validate(&self, byte_limit: usize) -> Result<()> {
        if byte_limit == 0 || byte_limit > Limits::default().bytes {
            return Err(Error::Budget);
        }
        self.validate_effective(byte_limit)
    }

    pub(crate) fn validate_effective(&self, byte_limit: usize) -> Result<()> {
        if !(100..=599).contains(&self.status) {
            return Err(Error::Value);
        }
        if byte_limit == 0 || self.headers.len() > crate::limits::provider_headers() {
            return Err(Error::Budget);
        }
        let mut bytes = self.body.len();
        for (name, value) in &self.headers {
            if name.is_empty()
                || !name.bytes().all(|b| {
                    b.is_ascii_lowercase() || b.is_ascii_digit() || b"!#$%&'*+-.^_`|~".contains(&b)
                })
                || value.bytes().any(|b| b == 0 || b == b'\r' || b == b'\n')
            {
                return Err(Error::Value);
            }
            bytes = bytes.saturating_add(name.len()).saturating_add(value.len());
        }
        if bytes > byte_limit {
            return Err(Error::Budget);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransportCompletion {
    Response,
    Failed(FailureCode),
    Cancelled,
}

/// Host custody, deliberately no Deserialize implementation. Construction is a
/// trusted host obligation; accepting an adapter's copy here would violate it.
#[derive(Clone, Debug)]
pub struct RetainedReceipt {
    pub invocation: Invocation,
    pub completion: TransportCompletion,
    pub offer: Option<TransportOffer>,
}
impl RetainedReceipt {
    pub fn validate(&self, expected: &Invocation, byte_limit: usize) -> Result<()> {
        if &self.invocation != expected {
            return Err(Error::Identity);
        }
        match (&self.completion, &self.offer) {
            (TransportCompletion::Response, Some(offer)) => offer.validate(byte_limit),
            (TransportCompletion::Failed(_) | TransportCompletion::Cancelled, None) => Ok(()),
            _ => Err(Error::Value),
        }
    }
}

/// Runtime hosts bound asynchronous disposal and revoke facets independently.
/// A deadline is a host input; this pure module does not own a timer.
pub const DISPOSE_TIMEOUT_MS: u32 = crate::limits::DEFAULT.provider_dispose_ms as u32;
