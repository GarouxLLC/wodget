//! Pure bridge from the checked language model to independently approved
//! provider requirements. No filesystem access, source evaluation or registry IO.
use super::{
    Error, Result,
    binding::{self, CheckedBinding, Manifest},
    contract::{self, CheckedContract, Contract, Definition, Kind, Type},
};
use crate::{
    Diagnostic, ast,
    boundary::admission::{self as boundary, OperationRequirement, Requirements},
    check::{Checked, Policy},
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub const MAX_PACKAGE_BYTES: usize = crate::limits::DEFAULT.provider_package_bytes;
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Package {
    pub schema_version: u32,
    pub contracts: BTreeMap<String, Contract>,
    pub bindings: BTreeMap<String, Manifest>,
}
pub struct Inputs {
    pub(crate) contracts: BTreeMap<String, CheckedContract>,
    pub(crate) bindings: BTreeMap<String, CheckedBinding>,
}
impl Inputs {
    pub fn parse(raw: &str) -> Result<Self> {
        if raw.len() > crate::limits::provider_package_bytes() {
            return Err(Error::Budget);
        }
        let json = super::parse_tree(
            raw,
            crate::limits::provider_package_nodes(),
            crate::limits::provider_schema_work(),
        )?;
        // A `pn1` contract or binding inside the package is a version error,
        // decided before typed decoding rejects its removed members.
        for group in ["contracts", "bindings"] {
            if let Some(entries) = json.get(group).and_then(serde_json::Value::as_object) {
                for entry in entries.values() {
                    super::expect_abi(entry)?;
                    if group == "bindings" {
                        binding::expect_wasm_fields(entry)?;
                    }
                }
            }
        }
        Self::validate(serde_json::from_value(json).map_err(|_| Error::Schema)?)
    }
    pub fn validate(package: Package) -> Result<Self> {
        if package.schema_version != 1 {
            return Err(Error::Version);
        }
        if package.contracts.len() > crate::limits::provider_declarations()
            || package.bindings.len() > crate::limits::provider_declarations()
        {
            return Err(Error::Budget);
        }
        let mut bytes = 0usize;
        let mut contracts = BTreeMap::new();
        for (id, raw) in package.contracts {
            let checked = contract::validate(raw)?;
            if id != checked.digest() {
                return Err(Error::Identity);
            }
            bytes = bytes.saturating_add(checked.canonical_bytes().len());
            if bytes > crate::limits::provider_package_bytes() {
                return Err(Error::Budget);
            }
            contracts.insert(id, checked);
        }
        let mut bindings = BTreeMap::new();
        for (id, raw) in package.bindings {
            if id != raw.id {
                return Err(Error::Identity);
            }
            let checked = binding::validate(raw, &contracts)?;
            bytes = bytes.saturating_add(
                serde_json::to_vec(checked.manifest())
                    .map_err(|_| Error::Encoding)?
                    .len(),
            );
            if bytes > crate::limits::provider_package_bytes() {
                return Err(Error::Budget);
            }
            bindings.insert(id, checked);
        }
        Ok(Self {
            contracts,
            bindings,
        })
    }
}

pub fn parse_policy(raw: &str) -> Result<boundary::Policy> {
    if raw.len() > crate::limits::provider_package_bytes() {
        return Err(Error::Budget);
    }
    let value = super::parse_tree(
        raw,
        crate::limits::provider_package_nodes(),
        crate::limits::provider_schema_work(),
    )?;
    // A version 1 approval is a version error, decided before typed decoding
    // rejects its removed members.
    super::expect_version(&value, boundary::SCHEMA_VERSION)?;
    let policy: boundary::Policy = serde_json::from_value(value).map_err(|_| Error::Schema)?;
    if policy.schema_version != boundary::SCHEMA_VERSION {
        return Err(Error::Version);
    }
    Ok(policy)
}
pub fn parse_requirements(raw: &str) -> Result<Requirements> {
    if raw.len() > crate::limits::provider_package_bytes() {
        return Err(Error::Budget);
    }
    let value = super::parse_tree(
        raw,
        crate::limits::provider_package_nodes(),
        crate::limits::provider_schema_work(),
    )?;
    super::expect_version(&value, boundary::SCHEMA_VERSION)?;
    let requirements: Requirements = serde_json::from_value(value).map_err(|_| Error::Schema)?;
    if requirements.schema_version != boundary::SCHEMA_VERSION {
        return Err(Error::Version);
    }
    Ok(requirements)
}
/// Why [`read_language_policy`] read no policy. Either way nothing is
/// admitted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LanguagePolicyError {
    /// The document exceeds a bound, is not JSON this reader takes, or is not
    /// a policy.
    Metadata(Error),
    /// The document is a label-era policy (`POLICY_VERSION`) or carries a
    /// member of the removed label system (`LABEL_REMOVED`). The diagnostic
    /// is the one every other reader of a policy reports, and names the
    /// migration command.
    Removed(Diagnostic),
}

impl std::fmt::Display for LanguagePolicyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Metadata(error) => write!(f, "provider metadata rejected: {error:?}"),
            Self::Removed(diagnostic) => diagnostic.fmt(f),
        }
    }
}
impl std::error::Error for LanguagePolicyError {}

/// Read a language policy, keeping the language's diagnostic for a label-era
/// policy and for a removed label member.
pub fn read_language_policy(raw: &str) -> std::result::Result<Policy, LanguagePolicyError> {
    use LanguagePolicyError::{Metadata, Removed};
    if raw.len() > crate::limits::provider_package_bytes() {
        return Err(Metadata(Error::Budget));
    }
    let value = super::parse_tree(
        raw,
        crate::limits::provider_package_nodes(),
        crate::limits::provider_schema_work(),
    )
    .map_err(Metadata)?;
    Policy::from_value(value).map_err(|diagnostic| {
        if diagnostic.code == "POLICY_VERSION" || diagnostic.code == crate::removed::CODE {
            Removed(diagnostic)
        } else {
            Metadata(Error::Schema)
        }
    })
}

/// As [`read_language_policy`], with every rejection of the policy itself
/// reported as [`Error::Schema`].
pub fn parse_language_policy(raw: &str) -> Result<Policy> {
    read_language_policy(raw).map_err(|error| match error {
        LanguagePolicyError::Metadata(error) => error,
        LanguagePolicyError::Removed(_) => Error::Schema,
    })
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Selection {
    pub binding: String,
    pub export: String,
}
pub fn selection(binding: &crate::providers::Binding) -> Result<Selection> {
    if !binding.path.is_empty() || binding.adapter.is_some() {
        return Err(Error::Schema);
    }
    serde_json::from_value(binding.configuration.clone().ok_or(Error::Schema)?)
        .map_err(|_| Error::Schema)
}

#[derive(Clone, Debug, Serialize)]
pub struct Resolution {
    pub binding: String,
    pub binding_digest: String,
    pub export: String,
    pub contract_digest: String,
    pub operation: String,
}

pub(crate) struct Approved {
    pub value_profile: super::build::ValueProfile,
    pub approval_digest: String,
    pub requirements: Requirements,
    pub resolutions: BTreeMap<String, Resolution>,
    pub bindings: BTreeMap<String, CheckedBinding>,
    pub contracts: BTreeMap<String, CheckedContract>,
    pub late_relays: BTreeSet<String>,
    pub fetch_effects: super::fetch_effects::CheckedEffects,
}

fn diagnostic(error: impl std::fmt::Debug) -> Diagnostic {
    Diagnostic::new(
        "PN_ADMISSION",
        format!("provider admission rejected: {error:?}"),
        0,
        0,
    )
}
fn kind(kind: ast::OperationKind) -> Result<Kind> {
    match kind {
        ast::OperationKind::Query => Ok(Kind::Query),
        ast::OperationKind::Mutation => Ok(Kind::Mutation),
        ast::OperationKind::Stream => Ok(Kind::Stream),
        _ => Err(Error::Schema),
    }
}
fn type_in_source(names: &BTreeMap<String, String>, ty: &Type) -> ast::Type {
    match ty {
        Type::Named { name } => {
            ast::Type::Record(names.get(name).cloned().unwrap_or_else(|| name.clone()))
        }
        Type::List { item } => ast::Type::List(Box::new(type_in_source(names, item))),
        Type::Option { item } => ast::Type::Option(Box::new(type_in_source(names, item))),
        Type::Patch { record } => ast::Type::Patch(Box::new(type_in_source(
            names,
            &Type::Named {
                name: record.clone(),
            },
        ))),
        _ => ty.to_language(),
    }
}
struct SchemaMatches {
    names: BTreeMap<String, String>,
    seen: BTreeSet<(String, String)>,
    identities: BTreeMap<String, String>,
    records: BTreeMap<String, usize>,
    unions: BTreeMap<String, usize>,
    work: usize,
}
impl SchemaMatches {
    fn new(program: &ast::Program) -> Self {
        Self {
            names: crate::language::schema_policy::names(program),
            seen: BTreeSet::new(),
            identities: BTreeMap::new(),
            records: program
                .records
                .iter()
                .enumerate()
                .map(|(i, r)| (r.name.clone(), i))
                .collect(),
            unions: program
                .unions
                .iter()
                .enumerate()
                .map(|(i, u)| (u.name.clone(), i))
                .collect(),
            work: 0,
        }
    }
    fn step(&mut self) -> Result<()> {
        self.work += 1;
        if self.work > crate::limits::provider_schema_work() {
            Err(Error::Budget)
        } else {
            Ok(())
        }
    }
}
fn schemas_match(
    program: &ast::Program,
    contract: &CheckedContract,
    roots: &[&Type],
    memo: &mut SchemaMatches,
) -> Result<()> {
    fn visit(
        program: &ast::Program,
        c: &CheckedContract,
        ty: &Type,
        digest: &str,
        memo: &mut SchemaMatches,
    ) -> Result<()> {
        memo.step()?;
        match ty {
            Type::List { item } | Type::Option { item } => visit(program, c, item, digest, memo),
            Type::Named { name } | Type::Patch { record: name } => {
                if !memo.seen.insert((digest.into(), name.clone())) {
                    return Ok(());
                }
                let identity = memo.names.get(name).unwrap_or(name).clone();
                if memo
                    .identities
                    .get(&identity)
                    .is_some_and(|previous| previous != name)
                {
                    return Err(Error::Schema);
                }
                memo.identities.insert(identity.clone(), name.clone());
                match c.contract().schemas.get(name).ok_or(Error::Schema)? {
                    Definition::Scalar { scalar } => {
                        if program.scalars.get(&identity) == Some(scalar) {
                            Ok(())
                        } else {
                            Err(Error::Schema)
                        }
                    }
                    Definition::Record { fields } => {
                        let actual =
                            &program.records[*memo.records.get(&identity).ok_or(Error::Schema)?];
                        if fields.len() != actual.fields.len() {
                            return Err(Error::Schema);
                        }
                        for field in &actual.fields {
                            let ty = fields.get(&field.name).ok_or(Error::Schema)?;
                            if type_in_source(&memo.names, ty) != field.ty {
                                return Err(Error::Schema);
                            }
                            visit(program, c, ty, digest, memo)?;
                        }
                        Ok(())
                    }
                    Definition::Union { variants } => {
                        let actual =
                            &program.unions[*memo.unions.get(&identity).ok_or(Error::Schema)?];
                        if variants.len() != actual.variants.len() {
                            return Err(Error::Schema);
                        }
                        for (name, actual_ty) in &actual.variants {
                            memo.step()?;
                            let expected = variants.get(name).ok_or(Error::Schema)?;
                            if expected.as_ref().map(|ty| type_in_source(&memo.names, ty))
                                != *actual_ty
                            {
                                return Err(Error::Schema);
                            }
                            if let Some(ty) = expected {
                                visit(program, c, ty, digest, memo)?;
                            }
                        }
                        Ok(())
                    }
                }
            }
            _ => Ok(()),
        }
    }
    let digest = contract.digest();
    for root in roots {
        visit(program, contract, root, &digest, memo)?;
    }
    Ok(())
}

pub(crate) fn admit(
    program: &ast::Program,
    policy: &Policy,
    inventory: &crate::analysis::inventory::Inventory,
    inputs: &Inputs,
    approval: &boundary::Policy,
) -> std::result::Result<Approved, Diagnostic> {
    // Secret custody, in every compilation. Binding validation applies the
    // same rule; this site does not rely on how the inputs were produced. The
    // operator stays responsible for supplying deployment constants and never
    // tokens or credentials: this reads the declared member, not the value.
    if inputs
        .bindings
        .values()
        .any(|binding| !binding::browser_custody(&binding.manifest().configuration))
    {
        return Err(diagnostic(Error::Value));
    }
    let mut requirements = Requirements {
        schema_version: boundary::SCHEMA_VERSION,
        operations: vec![],
        relays: super::relays::collect(program, policy, inventory).map_err(diagnostic)?,
    };
    let mut resolutions = BTreeMap::new();
    let mut bindings = BTreeMap::new();
    let mut contracts = BTreeMap::new();
    let mut schema_matches = SchemaMatches::new(program);
    let sinks: BTreeMap<_, _> = inventory
        .nodes
        .iter()
        .filter(|n| n.kind == "capability")
        .map(|n| ((n.actor.clone(), n.name.clone()), n.id))
        .collect();
    for operation in &program.operations {
        let op_policy = &policy.operations[&operation.name];
        let source_binding = &policy.providers[&op_policy.binding];
        if source_binding.transport != crate::providers::Transport::Neutral {
            continue;
        }
        let selected = selection(source_binding).map_err(diagnostic)?;
        let binding = inputs
            .bindings
            .get(&selected.binding)
            .ok_or_else(|| diagnostic(Error::Identity))?;
        let manifest = binding.manifest();
        let export = manifest
            .exports
            .get(&selected.export)
            .ok_or_else(|| diagnostic(Error::Identity))?;
        let contract = &inputs.contracts[&export.contract_digest];
        let signature = &contract.contract().operations[&export.operation];
        if kind(operation.kind).map_err(diagnostic)? != signature.kind
            || type_in_source(&schema_matches.names, &signature.input) != operation.input
            || type_in_source(&schema_matches.names, &signature.output) != operation.output
        {
            return Err(diagnostic(Error::Schema).with_fallback_span(operation.span));
        }
        schemas_match(
            program,
            contract,
            &[&signature.input, &signature.output],
            &mut schema_matches,
        )
        .map_err(diagnostic)?;
        // An unused declaration confers no authority and installs no factory.
        if !program
            .actors
            .iter()
            .any(|a| a.uses.contains(&operation.name))
        {
            continue;
        }
        for actor in &program.actors {
            if !actor.uses.contains(&operation.name) {
                continue;
            }
            let sink = *sinks
                .get(&(actor.name.clone(), operation.name.clone()))
                .ok_or_else(|| diagnostic(Error::Schema))?;
            requirements.operations.push(OperationRequirement {
                origin: boundary::Origin {
                    file: operation.span.file,
                    line: operation.span.line,
                    column: operation.span.column,
                },
                sink,
                trigger: boundary::Trigger::ActorInvocation,
                lifetime: super::abi::InstanceScope::Invocation,
                actor: actor.name.clone(),
                capability: operation.name.clone(),
                binding: selected.binding.clone(),
                binding_digest: binding.digest().into(),
                export: selected.export.clone(),
                contract_digest: export.contract_digest.clone(),
                operation: export.operation.clone(),
                kind: signature.kind,
                delivery: manifest.delivery,
                trust: manifest.trust,
                limits: signature.limits,
                ports: export.ports.clone(),
                input_sources: BTreeSet::new(),
                control_sources: BTreeSet::new(),
            });
        }
        resolutions.insert(
            operation.name.clone(),
            Resolution {
                binding: selected.binding.clone(),
                binding_digest: binding.digest().into(),
                export: selected.export,
                contract_digest: export.contract_digest.clone(),
                operation: export.operation.clone(),
            },
        );
        if let std::collections::btree_map::Entry::Vacant(entry) = bindings.entry(selected.binding)
        {
            // Preserve the pinned manifest unchanged and include its complete
            // contract closure. Extra exports remain inert: only requirements
            // and resolutions select actor authority.
            for id in manifest
                .exports
                .values()
                .map(|e| &e.contract_digest)
                .chain(std::iter::once(&manifest.configuration.contract_digest))
            {
                contracts
                    .entry(id.clone())
                    .or_insert_with(|| inputs.contracts[id].clone());
            }
            entry.insert(binding.clone());
        }
    }
    boundary::compatible(&requirements, approval).map_err(diagnostic)?;
    let fetch_effects = super::fetch_effects::check(&requirements, approval).map_err(diagnostic)?;
    let used: BTreeSet<_> = requirements
        .relays
        .iter()
        .map(|r| r.location.id())
        .collect();
    // Only an observed transport can support receipt-based late invalidation.
    for relay in approval
        .relays
        .iter()
        .filter(|r| r.late_receipt && used.contains(&r.location.id()))
    {
        let crate::boundary::relay::Location::Invalidation { mutation, .. } = &relay.location
        else {
            return Err(diagnostic(Error::Schema));
        };
        let resolution = resolutions
            .get(mutation)
            .ok_or_else(|| diagnostic(Error::Schema))?;
        if !bindings[&resolution.binding].manifest().exports[&resolution.export]
            .ports
            .values()
            .any(|p| p.family == super::contract::EffectFamily::Transport)
        {
            return Err(diagnostic(Error::Schema));
        }
    }
    let late_relays = approval
        .relays
        .iter()
        .filter(|r| r.late_receipt)
        .map(|r| r.location.id())
        .filter(|id| used.contains(id))
        .collect();
    Ok(Approved {
        value_profile: super::build::ValueProfile::Bounded,
        approval_digest: crate::artifacts::digest(
            &super::canonical(approval).expect("policy serialization"),
        ),
        requirements,
        resolutions,
        bindings,
        contracts,
        late_relays,
        fetch_effects,
    })
}

/// Sealed checked-AST handoff for PN. Legacy emitters cannot consume it; the
/// generic provider backend is added in PN04–05. Inspection emits no executable JS.
pub struct ProviderChecked<'a> {
    pub(crate) checked: Checked<'a>,
}
pub fn check<'a>(
    program: &ast::Program,
    policy: &'a Policy,
    profile: crate::web::profile::Profile,
    inputs: &Inputs,
    approval: &boundary::Policy,
) -> std::result::Result<ProviderChecked<'a>, Diagnostic> {
    check_with_delivery(
        program,
        policy,
        profile,
        inputs,
        approval,
        crate::web::embed::AssetDelivery::Files,
    )
}

pub fn check_with_contract<'a>(
    program: &ast::Program,
    policy: &'a Policy,
    profile: crate::web::profile::Profile,
    inputs: &Inputs,
    approval: &boundary::Policy,
    contract: crate::check::ContractOptions<'_>,
) -> std::result::Result<ProviderChecked<'a>, crate::check::ContractFailure> {
    Ok(ProviderChecked {
        checked: crate::check::check_provider_inputs_with_contract(
            program, policy, profile, inputs, approval, contract,
        )?,
    })
}

pub(crate) fn check_with_delivery<'a>(
    program: &ast::Program,
    policy: &'a Policy,
    profile: crate::web::profile::Profile,
    inputs: &Inputs,
    approval: &boundary::Policy,
    delivery: crate::web::embed::AssetDelivery,
) -> std::result::Result<ProviderChecked<'a>, Diagnostic> {
    Ok(ProviderChecked {
        checked: crate::check::check_provider_inputs(
            program, policy, profile, inputs, approval, delivery,
        )?,
    })
}
impl ProviderChecked<'_> {
    /// Read-only access to the underlying checked language model.
    pub fn checked(&self) -> &Checked<'_> {
        &self.checked
    }

    /// Identity of the approval consumed by successful compiler admission.
    /// Retain this compiler-issued value with authenticated artifacts. Reading the
    /// same string from an untrusted bundle does not establish host authorization.
    pub fn approval_digest(&self) -> &str {
        &self
            .checked
            .neutral
            .as_ref()
            .expect("PN checked wrapper")
            .approval_digest
    }

    /// Admitted provider bindings keyed by binding id (read-only).
    pub fn bindings(&self) -> &BTreeMap<String, CheckedBinding> {
        &self
            .checked
            .neutral
            .as_ref()
            .expect("PN checked wrapper")
            .bindings
    }

    /// `capabilities.compatibility.json`, version 2. The contract members
    /// mirror `flow-contract.evidence.json`. `status` keeps its existing
    /// meaning here, so the contract status has its own member name.
    /// Inspection writes the document with `runtime_available: false`. A
    /// compiled bundle (`backends::web::embed`) writes the same document and
    /// changes only the runtime and mounting members.
    pub(crate) fn compatibility(&self, compiled: bool) -> String {
        let contract_status = self
            .checked
            .flow_contract()
            .status
            .expect("a checked program has a flow contract status")
            .name();
        let mut document = serde_json::json!({"schema_version":2,"compatible":true,"contract_identity":self.checked.flow_contract_identity(),"contract_status":contract_status,"approval_source":"independent_operator_input","runtime_available":false,"status":"experimental_inspection_only"});
        if compiled {
            document["runtime_available"] = true.into();
            document["status"] = "experimental_pn2".into();
            document["host_admission"] = "required_at_mount".into();
        }
        document.to_string()
    }

    pub fn inspection_artifacts(&self) -> crate::artifacts::Artifacts {
        let approved = self.checked.neutral.as_ref().expect("PN checked wrapper");
        let manifests: BTreeMap<_, _> = approved
            .bindings
            .iter()
            .map(|(id, b)| (id, b.manifest()))
            .collect();
        let contracts: BTreeMap<_, _> = approved
            .contracts
            .iter()
            .map(|(id, c)| (id, c.contract()))
            .collect();
        let relays:Vec<_>=approved.requirements.relays.iter().map(|r|serde_json::json!({"id":r.location.id(),"location":r.location,"writers":r.writers,"readers":r.readers})).collect();
        let mut files=BTreeMap::from([
            ("capabilities.requirements.json".into(),serde_json::to_string_pretty(&approved.requirements).unwrap()),
            ("capabilities.fetch-plan.json".into(),serde_json::to_string_pretty(&approved.fetch_effects).unwrap()),
            ("capabilities.bindings.json".into(),serde_json::to_string_pretty(&serde_json::json!({"schema_version":1,"abi":contract::ABI,"approval_digest":approved.approval_digest,"resolutions":approved.resolutions,"bindings":manifests,"contracts":contracts,"relays":relays,"late_relays":approved.late_relays})).unwrap()),
            ("capabilities.compatibility.json".into(),self.compatibility(false)),
            ("ir.json".into(),serde_json::to_string_pretty(&self.checked.ir).unwrap()),
            ("ast.json".into(),serde_json::to_string_pretty(&self.checked.program).unwrap()),
        ]);
        crate::web::insert_flow_evidence(&self.checked, &mut files);
        crate::artifacts::Artifacts {
            limits: self.checked.limits.clone(),
            files,
            binary_files: BTreeMap::new(),
            warnings: self.checked.warnings.clone(),
        }
    }
}
