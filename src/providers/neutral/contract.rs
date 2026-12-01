//! Closed PN2 operation contracts; declarations request authority, never grant it.
use super::{Error, Result};
use crate::{ast, values::Scalar};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// `pn1` carried the removed label members and is rejected as a version error.
pub const ABI: &str = "pn2";
pub const CODEC: &str = "pn_value1";
pub const MAX_CONTRACT_BYTES: usize = crate::limits::DEFAULT.provider_contract_bytes;
pub const MAX_SCHEMA_WORK: usize = crate::limits::DEFAULT.provider_schema_work;
pub const MAX_DECLARATIONS: usize = crate::limits::DEFAULT.provider_declarations;
pub const MAX_METADATA_NODES: usize = crate::limits::DEFAULT.provider_metadata_nodes;

pub use crate::boundary::model::Kind;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Type {
    Text,
    Number,
    Bool,
    Named { name: String },
    List { item: Box<Type> },
    Option { item: Box<Type> },
    Patch { record: String },
}

impl Type {
    pub fn from_language(ty: &ast::Type) -> Result<Self> {
        Ok(match ty {
            ast::Type::Text => Self::Text,
            ast::Type::Number => Self::Number,
            ast::Type::Bool => Self::Bool,
            ast::Type::Record(name) => Self::Named { name: name.clone() },
            ast::Type::List(item) => Self::List {
                item: Box::new(Self::from_language(item)?),
            },
            ast::Type::Option(item) if !matches!(item.as_ref(), ast::Type::Option(_)) => {
                Self::Option {
                    item: Box::new(Self::from_language(item)?),
                }
            }
            ast::Type::Patch(item) => match item.as_ref() {
                ast::Type::Record(record) => Self::Patch {
                    record: record.clone(),
                },
                _ => return Err(Error::Schema),
            },
            _ => return Err(Error::Schema),
        })
    }

    pub fn to_language(&self) -> ast::Type {
        match self {
            Self::Text => ast::Type::Text,
            Self::Number => ast::Type::Number,
            Self::Bool => ast::Type::Bool,
            Self::Named { name } => ast::Type::Record(name.clone()),
            Self::List { item } => ast::Type::List(Box::new(item.to_language())),
            Self::Option { item } => ast::Type::Option(Box::new(item.to_language())),
            Self::Patch { record } => ast::Type::Patch(Box::new(ast::Type::Record(record.clone()))),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Definition {
    Record {
        fields: BTreeMap<String, Type>,
    },
    Union {
        variants: BTreeMap<String, Option<Type>>,
    },
    Scalar {
        scalar: Scalar,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Limits {
    pub bytes: usize,
    pub nodes: usize,
    pub depth: usize,
    pub items: usize,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            bytes: crate::limits::provider_value_bytes(),
            nodes: crate::limits::provider_value_nodes(),
            depth: crate::limits::provider_value_depth(),
            items: crate::limits::provider_value_items(),
        }
    }
}
impl Limits {
    /// Revision 2 uses zero for an absent data-volume bound. Structural depth
    /// remains explicit. Legacy revision 1 keeps its original admission rules.
    pub(crate) fn effective(self, revision: u32) -> Result<Self> {
        if revision == 1 {
            self.validate()?;
            return Ok(self);
        }
        if revision != 2
            || self.depth == 0
            || self.depth > crate::limits::provider_value_depth()
            || [self.bytes, self.nodes, self.items]
                .iter()
                .any(|n| *n as u64 > 9_007_199_254_740_991)
        {
            return Err(Error::Budget);
        }
        let unbounded = |n| if n == 0 { usize::MAX } else { n };
        Ok(Self {
            bytes: unbounded(self.bytes),
            nodes: unbounded(self.nodes),
            items: unbounded(self.items),
            depth: self.depth,
        })
    }
    pub fn validate(self) -> Result<()> {
        let ceiling = Self::default();
        if self.bytes == 0
            || self.bytes > ceiling.bytes
            || self.nodes == 0
            || self.nodes > ceiling.nodes
            || self.depth == 0
            || self.depth > ceiling.depth
            || self.items == 0
            || self.items > ceiling.items
        {
            return Err(Error::Budget);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    Ingress,
    Egress,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EffectFamily {
    Transport,
    Clock,
    Identity,
    Session,
    Completion,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Port {
    pub id: String,
    pub direction: Direction,
    pub family: EffectFamily,
    pub schema: Type,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Operation {
    pub kind: Kind,
    pub input: Type,
    pub output: Type,
    pub ports: Vec<Port>,
    pub limits: Limits,
    /// Exactly one supported error/outcome table; not an adapter-selected retry.
    pub errors: String,
    pub retry: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Contract {
    pub schema_version: u32,
    pub abi: String,
    pub codec: String,
    pub schemas: BTreeMap<String, Definition>,
    pub operations: BTreeMap<String, Operation>,
}

#[derive(Clone, Debug)]
pub struct CheckedContract {
    contract: Contract,
    schema_work: usize,
    canonical: Vec<u8>,
    digest: String,
    heights: BTreeMap<String, usize>,
}
impl CheckedContract {
    /// Deterministic graph-visit count for headroom/complexity evidence.
    pub fn schema_work(&self) -> usize {
        self.schema_work
    }
    pub fn contract(&self) -> &Contract {
        &self.contract
    }
    pub fn canonical_bytes(&self) -> &[u8] {
        &self.canonical
    }
    pub fn digest(&self) -> String {
        self.digest.clone()
    }
    /// Additional signature/configuration types resolve against the same checked
    /// nominal graph without traversing that graph again.
    pub fn validate_type(&self, ty: &Type) -> Result<()> {
        fn visit(c: &CheckedContract, ty: &Type, depth: usize) -> Result<()> {
            if depth > crate::limits::provider_schema_depth() {
                return Err(Error::Budget);
            }
            let named = |name: &str| match c.heights.get(name) {
                None => Err(Error::Schema),
                Some(height)
                    if depth.saturating_add(*height)
                        > crate::limits::provider_schema_depth().saturating_add(1) =>
                {
                    Err(Error::Budget)
                }
                Some(_) => Ok(()),
            };
            match ty {
                Type::Bool | Type::Text | Type::Number => Ok(()),
                Type::Named { name } => named(name),
                Type::Patch { record }
                    if matches!(
                        c.contract.schemas.get(record),
                        Some(Definition::Record { .. })
                    ) =>
                {
                    named(record)
                }
                Type::Patch { .. } => Err(Error::Schema),
                Type::Option { item } if matches!(item.as_ref(), Type::Option { .. }) => {
                    Err(Error::Schema)
                }
                Type::Option { item } | Type::List { item } => visit(c, item, depth + 1),
            }
        }
        visit(self, ty, 0)
    }
}

pub fn parse(raw: &str) -> Result<CheckedContract> {
    if raw.len() > crate::limits::provider_contract_bytes() {
        return Err(Error::Budget);
    }
    // Shared duplicate-rejecting parser, with a distinct metadata budget.
    let json = super::parse_tree(
        raw,
        crate::limits::provider_metadata_nodes(),
        crate::limits::provider_schema_work(),
    )?;
    super::expect_abi(&json)?;
    validate(serde_json::from_value(json).map_err(|_| Error::Schema)?)
}

pub(crate) fn identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= crate::limits::provider_identifier_bytes()
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-/.:$<> ,".contains(&b))
}

/// Synthetic return destinations live outside the provider port namespace.
pub(crate) fn port_identifier(value: &str) -> bool {
    value != "$result" && identifier(value)
}

pub fn validate(contract: Contract) -> Result<CheckedContract> {
    if !matches!(contract.schema_version, 1 | 2) || contract.abi != ABI || contract.codec != CODEC {
        return Err(Error::Version);
    }
    if contract.operations.is_empty()
        || contract.operations.len() > crate::limits::provider_declarations()
        || contract.schemas.len() > crate::limits::provider_declarations()
    {
        return Err(Error::Budget);
    }
    let mut validator = Validator {
        extended: contract.schema_version == 2,
        schemas: &contract.schemas,
        heights: BTreeMap::new(),
        visiting: BTreeSet::new(),
        work: 0,
    };
    for name in contract.schemas.keys() {
        validator.named(name, 0)?;
    }
    for (name, operation) in &contract.operations {
        if !identifier(name)
            || operation.errors != "host_failure1"
            || operation.retry != "no_automatic_retry"
        {
            return Err(Error::Schema);
        }
        operation.limits.effective(contract.schema_version)?;
        if operation.kind == Kind::Stream {
            operation.limits.validate()?;
        }
        if operation.ports.len() > crate::limits::provider_schema_work() {
            return Err(Error::Budget);
        }
        validator.ty(&operation.input, 0)?;
        validator.ty(&operation.output, 0)?;
        let mut ids = BTreeSet::new();
        for port in &operation.ports {
            if !port_identifier(&port.id) || !ids.insert(&port.id) {
                return Err(Error::Schema);
            }
            validator.ty(&port.schema, 0)?;
        }
    }
    let schema_work = validator.work;
    let heights = validator.heights;
    // Cache canonical bytes once. Both typed and textual admission enforce the
    // same normalized-byte ceiling; a checked contract reparses under PN2 limits.
    let canonical = super::canonical(&contract)?;
    if canonical.len() > crate::limits::provider_contract_bytes() {
        return Err(Error::Budget);
    }
    Ok(CheckedContract {
        contract,
        schema_work,
        digest: crate::artifacts::digest(&canonical),
        heights,
        canonical,
    })
}

struct Validator<'a> {
    extended: bool,
    schemas: &'a BTreeMap<String, Definition>,
    heights: BTreeMap<String, usize>,
    visiting: BTreeSet<String>,
    work: usize,
}
impl Validator<'_> {
    fn step(&mut self, depth: usize) -> Result<()> {
        self.work += 1;
        if self.work > crate::limits::provider_schema_work()
            || depth > crate::limits::provider_schema_depth()
        {
            Err(Error::Budget)
        } else {
            Ok(())
        }
    }
    fn named(&mut self, name: &str, depth: usize) -> Result<usize> {
        self.step(depth)?;
        if let Some(height) = self.heights.get(name) {
            return if depth.saturating_add(*height)
                <= crate::limits::provider_schema_depth().saturating_add(1)
            {
                Ok(*height)
            } else {
                Err(Error::Budget)
            };
        }
        if !identifier(name) || !self.visiting.insert(name.into()) {
            return Err(Error::Schema);
        }
        let definition = self.schemas.get(name).ok_or(Error::Schema)?;
        let mut height = 1;
        match definition {
            Definition::Scalar { scalar } => {
                if !scalar.valid()
                    || !self.extended
                        && (matches!(scalar, Scalar::Json)
                            || matches!(scalar, Scalar::Decimal { precision, .. } if *precision > 38))
                {
                    return Err(Error::Schema);
                }
                if let Scalar::Enum { values } = scalar {
                    for _ in values {
                        self.step(depth)?;
                    }
                }
            }
            Definition::Record { fields } => {
                for (field, ty) in fields {
                    if !identifier(field) {
                        return Err(Error::Schema);
                    }
                    height = height.max(1 + self.ty(ty, depth + 1)?);
                }
            }
            Definition::Union { variants } => {
                if variants.is_empty() {
                    return Err(Error::Schema);
                }
                for (variant, ty) in variants {
                    self.step(depth)?;
                    if variant == "_" || !identifier(variant) {
                        return Err(Error::Schema);
                    }
                    if let Some(ty) = ty {
                        height = height.max(1 + self.ty(ty, depth + 1)?);
                    }
                }
            }
        }
        self.visiting.remove(name);
        self.heights.insert(name.into(), height);
        if depth.saturating_add(height) > crate::limits::provider_schema_depth().saturating_add(1) {
            return Err(Error::Budget);
        }
        Ok(height)
    }
    fn ty(&mut self, ty: &Type, depth: usize) -> Result<usize> {
        self.step(depth)?;
        match ty {
            Type::Text | Type::Number | Type::Bool => Ok(1),
            Type::Named { name } => self.named(name, depth),
            Type::Patch { record } => {
                if !matches!(self.schemas.get(record), Some(Definition::Record { .. })) {
                    return Err(Error::Schema);
                }
                self.named(record, depth)
            }
            Type::Option { item } if matches!(item.as_ref(), Type::Option { .. }) => {
                Err(Error::Schema)
            }
            Type::Option { item } | Type::List { item } => Ok(1 + self.ty(item, depth + 1)?),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aggregate_graph_work_budget_includes_cached_and_primitive_visits() {
        let schemas = BTreeMap::new();
        let mut validator = Validator {
            extended: false,
            schemas: &schemas,
            heights: BTreeMap::new(),
            visiting: BTreeSet::new(),
            work: 0,
        };
        for _ in 0..crate::limits::provider_schema_work() {
            validator.ty(&Type::Bool, 0).unwrap();
        }
        assert_eq!(validator.ty(&Type::Bool, 0), Err(Error::Budget));
    }
}
