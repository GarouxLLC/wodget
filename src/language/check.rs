use crate::{Diagnostic, ast::*};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[doc(hidden)]
pub use super::resolver::prop_formatting_analysis_visits;

/// Declaration bound, independent of per-actor syntax/value and aggregate work.
/// Large applications can compartmentalize by responsibility without the former
/// exploratory sixteen-actor ceiling.
pub const MAX_ACTORS: usize = crate::limits::DEFAULT.actors;

/// The policy schema this compiler reads. Versions 1 and 2 carried the removed
/// label system and are rejected with `POLICY_VERSION`.
pub const POLICY_SCHEMA_VERSION: u32 = 3;

/// Members of the removed label system, by the policy map that held them.
const REMOVED_POLICY_MEMBERS: [(&str, &[&str]); 3] = [
    ("operations", &["accepts", "returns"]),
    ("data", &["label"]),
    ("actors", &["clearance"]),
];

/// A member of the removed label system written in a policy document.
pub(crate) struct RemovedMember {
    /// The policy map that holds the entry: `operations`, `data`, `actors` or
    /// `providers`.
    pub map: &'static str,
    /// The name of the entry, as written.
    pub entry: String,
    /// The member. `disclosure` is a member of the entry's `configuration`.
    pub member: &'static str,
}

impl RemovedMember {
    /// The noun phrase a diagnostic names the member by. The entry name is
    /// the input's, so it is shown through [`crate::removed::name`].
    pub(crate) fn construct(&self) -> String {
        let entry = crate::removed::name(&self.entry);
        if self.map == "providers" {
            format!(
                "the `{}` member of the configuration of policy providers entry `{entry}`",
                self.member
            )
        } else {
            format!(
                "the `{}` member of policy {} entry `{entry}`",
                self.member, self.map
            )
        }
    }
}

/// The first member of the removed label system in a policy document:
/// operation `accepts` and `returns`, data `label`, actor `clearance`, and the
/// `disclosure` member of a host binding's configuration. `disclosure` was the
/// label system's approval for a private value to reach a URL or browser
/// storage; a member of that name on another transport is not the label
/// system's.
pub(crate) fn removed_policy_member(value: &serde_json::Value) -> Option<RemovedMember> {
    use serde_json::Value;
    let policy = value.as_object()?;
    for (map, members) in REMOVED_POLICY_MEMBERS {
        let Some(entries) = policy.get(map).and_then(Value::as_object) else {
            continue;
        };
        for (name, entry) in entries {
            for member in members {
                if entry.get(member).is_some() {
                    return Some(RemovedMember {
                        map,
                        entry: name.clone(),
                        member,
                    });
                }
            }
        }
    }
    policy
        .get("providers")
        .and_then(Value::as_object)?
        .iter()
        .find(|(_, binding)| {
            binding.get("transport").and_then(Value::as_str) == Some("host")
                && binding
                    .get("configuration")
                    .and_then(Value::as_object)
                    .is_some_and(|members| members.contains_key("disclosure"))
        })
        .map(|(name, _)| RemovedMember {
            map: "providers",
            entry: name.clone(),
            member: "disclosure",
        })
}

/// Reject a policy of another schema version, and a removed label-system
/// member in a current one, before the generic member check can name either.
/// Removed means rejected: no version accepts a classification and ignores it.
fn policy_shape(value: &serde_json::Value) -> Result<(), Diagnostic> {
    let Some(policy) = value.as_object() else {
        return Ok(());
    };
    if policy
        .get("schema_version")
        .and_then(serde_json::Value::as_u64)
        != Some(POLICY_SCHEMA_VERSION.into())
    {
        return Err(err(
            "POLICY_VERSION",
            format!(
                "unsupported policy schema; this compiler reads schema_version {POLICY_SCHEMA_VERSION}, and `{}` rewrites a label-era policy of schema_version 1 or 2",
                crate::removed::MIGRATION_COMMAND
            ),
        ));
    }
    match removed_policy_member(value) {
        Some(member) => Err(err(
            crate::removed::CODE,
            crate::removed::message(&member.construct()),
        )),
        None => Ok(()),
    }
}

/// A `POLICY` rejection carrying the JSON reader's message. The message may
/// quote member names of the policy, so each name it quotes is shown as
/// [`crate::removed::name`] shows one and the rest as an excerpt. The line
/// and column the reader gave follow, never cut.
fn unreadable(error: serde_json::Error) -> Diagnostic {
    let full = error.to_string();
    let position = if error.line() > 0 {
        format!(" at line {} column {}", error.line(), error.column())
    } else {
        String::new()
    };
    let message = full.strip_suffix(position.as_str()).unwrap_or(&full);
    let shown = match input_name(message) {
        Some((before, name, after)) => {
            format!("{before}{}`{}", crate::removed::name(name), quoted(after))
        }
        None => quoted(message),
    };
    err(
        "POLICY",
        format!("{}{position}", crate::removed::excerpt(&shown)),
    )
}

/// The name a reader's message quotes from the input, the text before it
/// (through its opening quote) and the text after its closing quote. The
/// input's name is the one quoted text that can hold a backtick, so it runs
/// to the last closing quote the reader can have written after it.
fn input_name(message: &str) -> Option<(&str, &str, &str)> {
    for prefix in ["unknown field `", "unknown variant `", "duplicate field `"] {
        let Some(rest) = message.strip_prefix(prefix) else {
            continue;
        };
        let end = ["`, expected", "`, there are no"]
            .iter()
            .filter_map(|tail| rest.rfind(tail))
            .max()
            .or_else(|| rest.strip_suffix('`').map(str::len))?;
        return Some((&message[..prefix.len()], &rest[..end], &rest[end + 1..]));
    }
    None
}

/// A reader's message with each text it quotes shown as a name and the rest
/// as an excerpt.
fn quoted(message: &str) -> String {
    let mut shown = String::new();
    for (index, part) in message.split('`').enumerate() {
        if index % 2 == 1 {
            shown.push('`');
            shown.push_str(&crate::removed::name(part));
            shown.push('`');
        } else {
            shown.push_str(&crate::removed::excerpt(part));
        }
    }
    shown
}

/// The name under which `serde_json`, built with `arbitrary_precision`,
/// presents a number to a visitor: a map of one member holding its digits.
const ARBITRARY_PRECISION_NUMBER: &str = "$serde_json::private::Number";

/// A JSON value read so that an object member written twice is refused.
/// `serde_json::Value` keeps the last of two equal keys, so the first copy
/// of a member would be parsed and then dropped unread: a removed member
/// written there would be neither rejected nor used.
struct Unique(serde_json::Value);

impl<'de> Deserialize<'de> for Unique {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(UniqueVisitor).map(Unique)
    }
}

struct UniqueVisitor;

impl<'de> serde::de::Visitor<'de> for UniqueVisitor {
    type Value = serde_json::Value;
    fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("a JSON value")
    }
    fn visit_bool<E>(self, value: bool) -> Result<Self::Value, E> {
        Ok(value.into())
    }
    fn visit_i64<E>(self, value: i64) -> Result<Self::Value, E> {
        Ok(value.into())
    }
    fn visit_u64<E>(self, value: u64) -> Result<Self::Value, E> {
        Ok(value.into())
    }
    fn visit_f64<E>(self, value: f64) -> Result<Self::Value, E> {
        Ok(serde_json::Number::from_f64(value)
            .map_or(serde_json::Value::Null, serde_json::Value::Number))
    }
    fn visit_str<E>(self, value: &str) -> Result<Self::Value, E> {
        Ok(value.into())
    }
    fn visit_string<E>(self, value: String) -> Result<Self::Value, E> {
        Ok(value.into())
    }
    fn visit_unit<E>(self) -> Result<Self::Value, E> {
        Ok(serde_json::Value::Null)
    }
    fn visit_none<E>(self) -> Result<Self::Value, E> {
        Ok(serde_json::Value::Null)
    }
    fn visit_some<D: serde::Deserializer<'de>>(
        self,
        deserializer: D,
    ) -> Result<Self::Value, D::Error> {
        Unique::deserialize(deserializer).map(|Unique(value)| value)
    }
    fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        let mut items = vec![];
        while let Some(Unique(item)) = seq.next_element()? {
            items.push(item);
        }
        Ok(serde_json::Value::Array(items))
    }
    fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        use serde::de::Error;
        let mut object = serde_json::Map::new();
        while let Some(key) = map.next_key::<String>()? {
            if object.is_empty() && key == ARBITRARY_PRECISION_NUMBER {
                let digits: String = map.next_value()?;
                return digits
                    .parse()
                    .map(serde_json::Value::Number)
                    .map_err(A::Error::custom);
            }
            if object.contains_key(&key) {
                // The reader that raised this appends the line and column.
                return Err(A::Error::custom(format_args!("duplicate field `{key}`")));
            }
            let Unique(value) = map.next_value()?;
            object.insert(key, value);
        }
        Ok(serde_json::Value::Object(object))
    }
}

/// A policy text as a JSON value, refusing a member written twice in any
/// object at any depth with `POLICY` at the second copy.
pub(crate) fn policy_value(text: &str) -> Result<serde_json::Value, Diagnostic> {
    serde_json::from_str::<Unique>(text)
        .map(|Unique(value)| value)
        .map_err(unreadable)
}

impl Policy {
    /// Read a policy document. A label-era version is `POLICY_VERSION` and a
    /// removed member is `LABEL_REMOVED`; a member written twice in any
    /// object, and any other malformed document, is `POLICY`.
    pub fn from_json(text: &str) -> Result<Self, Diagnostic> {
        let value = policy_value(text)?;
        policy_shape(&value)?;
        // The typed reader takes the text, not the value read above, so that
        // its rejection carries the line and column of the member it rejects.
        serde_json::from_str::<PolicyDocument>(text)
            .map(Policy::from)
            .map_err(unreadable)
    }
    /// As [`Policy::from_json`], for a document already parsed.
    pub fn from_value(value: serde_json::Value) -> Result<Self, Diagnostic> {
        policy_shape(&value)?;
        PolicyDocument::deserialize(value)
            .map(Policy::from)
            .map_err(unreadable)
    }
}

/// Every deserializer runs the version and removed-member checks, so no
/// reader of a policy can skip them, and refuses a member written twice in
/// any object. The error text carries the code.
impl<'de> Deserialize<'de> for Policy {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        let Unique(value) = Unique::deserialize(deserializer)?;
        policy_shape(&value).map_err(|d| D::Error::custom(format!("{}: {}", d.code, d.message)))?;
        PolicyDocument::deserialize(value)
            .map(Policy::from)
            .map_err(D::Error::custom)
    }
}

/// The derived reader behind [`Policy`]'s checked one.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PolicyDocument {
    #[serde(default)]
    formatting: Option<super::formatting::Policy>,
    #[serde(default)]
    scalars: BTreeMap<String, crate::values::Scalar>,
    #[serde(default)]
    unions: BTreeMap<String, BTreeMap<String, Option<Type>>>,
    schema_version: u32,
    data: BTreeMap<String, DataPolicy>,
    capabilities: BTreeMap<String, CapPolicy>,
    actors: BTreeMap<String, ActorPolicy>,
    #[serde(default)]
    operations: BTreeMap<String, OperationPolicy>,
    #[serde(default)]
    records: BTreeMap<String, BTreeMap<String, Type>>,
    #[serde(default)]
    providers: BTreeMap<String, crate::providers::Binding>,
}
impl From<PolicyDocument> for Policy {
    fn from(d: PolicyDocument) -> Self {
        Self {
            formatting: d.formatting,
            scalars: d.scalars,
            unions: d.unions,
            schema_version: d.schema_version,
            data: d.data,
            capabilities: d.capabilities,
            actors: d.actors,
            operations: d.operations,
            records: d.records,
            providers: d.providers,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct Policy {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub formatting: Option<super::formatting::Policy>,
    #[serde(default)]
    pub scalars: BTreeMap<String, crate::values::Scalar>,
    #[serde(default)]
    pub unions: BTreeMap<String, BTreeMap<String, Option<Type>>>,
    pub schema_version: u32,
    pub data: BTreeMap<String, DataPolicy>,
    pub capabilities: BTreeMap<String, CapPolicy>,
    pub actors: BTreeMap<String, ActorPolicy>,
    #[serde(default)]
    pub operations: BTreeMap<String, OperationPolicy>,
    #[serde(default)]
    pub records: BTreeMap<String, BTreeMap<String, Type>>,
    #[serde(default)]
    pub providers: BTreeMap<String, crate::providers::Binding>,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OperationPolicy {
    #[serde(default)]
    pub invalidates: Vec<Invalidation>,
    pub kind: OperationKind,
    pub input: Type,
    pub output: Type,
    pub binding: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DataPolicy {
    pub fields: BTreeMap<String, Type>,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CapPolicy {
    pub store: String,
    pub field: String,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActorPolicy {
    pub reads: Vec<String>,
    pub uses: Vec<String>,
}

/// Checked owns its profile-normalized source and borrows the operator policy.
/// No deserializer or public constructor can substitute either after checking.
pub struct Checked<'a> {
    pub(crate) limits: crate::limits::CompilerLimits,
    pub(crate) neutral: Option<crate::providers::neutral::admission::Approved>,
    pub(crate) assets: crate::assets::bundle::AssetBundle,
    pub(crate) formatting: Option<std::sync::Arc<crate::values::formatting::pinned::Artifact>>,
    pub(crate) features: crate::backends::web::profile::Features,
    pub(crate) authority: super::authority::Authority<'a>,
    pub(crate) deployment: crate::providers::Deployment,
    pub(crate) schemas: BTreeMap<String, BTreeMap<String, Type>>,
    pub(crate) unions: BTreeMap<String, BTreeMap<String, Type>>,
    pub(crate) program: Program,
    pub warnings: Vec<crate::Diagnostic>,
    pub(crate) ir: crate::ir::Program,
    pub(crate) a11y_ledger: crate::analysis::a11y::WcagLedger,
    pub(crate) check_options: CheckOptions,
    pub(crate) flow_contract: crate::flow_contract::analysis::Report,
    pub(crate) flow_contract_identity: String,
}

/// Optional compile-time CSS security and WCAG 2.2 AA enforcement toggles.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CheckOptions {
    pub strict_css: bool,
    pub require_wcag_aa: bool,
}

/// A flow contract to check in one compilation, with the analysis bounds.
#[derive(Clone, Copy)]
pub struct ContractOptions<'c> {
    pub contract: &'c crate::flow_contract::Contract,
    pub limits: crate::flow_contract::analysis::Limits,
}

impl<'c> ContractOptions<'c> {
    pub fn new(contract: &'c crate::flow_contract::Contract) -> Self {
        Self {
            contract,
            limits: crate::flow_contract::analysis::Limits::default(),
        }
    }
}

/// Fail-closed programmatic check for `--require-flow-contract`: rejects
/// missing contracts and contracts that declare no rules (`FLOW_CONTRACT_REQUIRED`).
pub fn require_flow_contract<'c>(
    contract: Option<ContractOptions<'c>>,
) -> Result<ContractOptions<'c>, ContractFailure> {
    let Some(options) = contract else {
        let diagnostic = crate::flow_contract::require_contract(None)
            .expect_err("missing contract fails closed");
        return Err(ContractFailure {
            diagnostic,
            report: None,
        });
    };
    if let Err(diagnostic) = crate::flow_contract::require_contract(Some(options.contract)) {
        return Err(ContractFailure {
            diagnostic,
            report: None,
        });
    }
    Ok(options)
}

/// A failed compilation that was given a flow contract.
#[derive(Debug)]
pub struct ContractFailure {
    /// The diagnostic the compilation failed with.
    pub diagnostic: Diagnostic,
    /// Every rule's status and every contract diagnostic, when the program
    /// passed all other checks and a rule did not pass. `None` for any other
    /// failure, including an incomplete analysis.
    pub report: Option<Box<crate::flow_contract::analysis::Report>>,
}

struct ContractRequest<'c> {
    options: ContractOptions<'c>,
    failed: &'c mut Option<crate::flow_contract::analysis::Report>,
    #[cfg(feature = "release-evidence")]
    capture: Option<&'c crate::flow_contract::evidence::Capture>,
}

impl Checked<'_> {
    /// The flow contract result of this compilation. `not_requested` when no
    /// contract, or a contract without rules, was supplied.
    pub fn flow_contract(&self) -> &crate::flow_contract::analysis::Report {
        &self.flow_contract
    }

    /// The identity of the contract this compilation was given: the
    /// canonical empty contract's when none was.
    pub fn flow_contract_identity(&self) -> &str {
        &self.flow_contract_identity
    }

    /// The deterministic 3-tier WCAG 2.2 AA compliance ledger produced for this
    /// checked program.
    pub fn a11y_ledger(&self) -> &crate::analysis::a11y::WcagLedger {
        &self.a11y_ledger
    }
}

pub(crate) fn err(code: &str, text: impl Into<String>) -> Diagnostic {
    Diagnostic::new(code, text, 1, 1)
}
pub(crate) fn unique<'a>(
    items: impl Iterator<Item = &'a str>,
    what: &str,
) -> Result<(), Diagnostic> {
    let mut seen = BTreeSet::new();
    for item in items {
        if !seen.insert(item) {
            return Err(err("DUPLICATE", format!("duplicate {what}: {item}")));
        }
    }
    Ok(())
}
fn field_valid(program: &Program, field: &Field) -> Result<(), Diagnostic> {
    field_valid_inner(program, field).map_err(|error| error.with_fallback_span(field.span))
}
fn field_valid_inner(program: &Program, field: &Field) -> Result<(), Diagnostic> {
    if !crate::types::value_matches(program, &field.initial, &field.ty, 0) {
        return Err(err(
            "TYPE",
            format!("initializer type does not match {}", field.name),
        ));
    }
    if let Value::Text(s) = &field.initial
        && field.ty == Type::Text
    {
        match s.len() {
            n if n <= crate::limits::text_bytes() => {}
            _ => {
                return Err(err(
                    "VALUE_SIZE",
                    "text exceeds prototype's 4096 UTF-8 byte bound",
                ));
            }
        }
    }
    if matches!(field.initial, Value::Number(n) if !n.is_finite()) {
        return Err(err("TYPE", "number must be finite"));
    }
    Ok(())
}

pub fn check<'a>(program: &'a Program, policy: &'a Policy) -> Result<Checked<'a>, Diagnostic> {
    check_profile(
        program,
        policy,
        crate::backends::web::profile::Profile::default(),
    )
}
pub fn check_profile<'a>(
    program: &'a Program,
    policy: &'a Policy,
    profile: crate::backends::web::profile::Profile,
) -> Result<Checked<'a>, Diagnostic> {
    check_profile_with_options(program, policy, profile, CheckOptions::default())
}

pub fn check_profile_with_options<'a>(
    program: &'a Program,
    policy: &'a Policy,
    profile: crate::backends::web::profile::Profile,
    options: CheckOptions,
) -> Result<Checked<'a>, Diagnostic> {
    check_target(
        program.clone(),
        policy,
        match profile {
            crate::backends::web::profile::Profile::Legacy => {
                &crate::backends::web::admission::TARGET
            }
            crate::backends::web::profile::Profile::Uix1 => &crate::backends::web::native::TARGET,
        },
        None,
        crate::web::embed::AssetDelivery::Files,
        None,
        options,
    )
    .map_err(|error| {
        error
            .with_fallback_span(program.span)
            .locate(&program.sources)
    })
}
/// Check `program` and the flow contract in `contract` against it.
///
/// Every other check runs first and fails for its own reason; the contract is
/// analysed only for a program those checks admit, and grants nothing. A
/// compilation given no contract checks the canonical empty one: no flow rule
/// is checked and the report says `not_requested`.
pub fn check_profile_with_contract<'a>(
    program: &'a Program,
    policy: &'a Policy,
    profile: crate::backends::web::profile::Profile,
    contract: ContractOptions<'_>,
) -> Result<Checked<'a>, ContractFailure> {
    check_profile_with_contract_and_options(
        program,
        policy,
        profile,
        contract,
        CheckOptions::default(),
    )
}

pub fn check_profile_with_contract_and_options<'a>(
    program: &'a Program,
    policy: &'a Policy,
    profile: crate::backends::web::profile::Profile,
    contract: ContractOptions<'_>,
    options: CheckOptions,
) -> Result<Checked<'a>, ContractFailure> {
    check_contract_impl(
        program,
        policy,
        profile,
        contract,
        options,
        #[cfg(feature = "release-evidence")]
        None,
    )
}

/// Opt-in observation of the ordinary compiler path; no separate solver/checker.
#[cfg(feature = "release-evidence")]
pub fn check_profile_with_evidence<'a>(
    program: &'a Program,
    policy: &'a Policy,
    profile: crate::backends::web::profile::Profile,
    contract: ContractOptions<'_>,
    capture: &crate::flow_contract::evidence::Capture,
) -> Result<Checked<'a>, ContractFailure> {
    check_contract_impl(
        program,
        policy,
        profile,
        contract,
        CheckOptions::default(),
        Some(capture),
    )
}

fn check_contract_impl<'a>(
    program: &'a Program,
    policy: &'a Policy,
    profile: crate::backends::web::profile::Profile,
    contract: ContractOptions<'_>,
    options: CheckOptions,
    #[cfg(feature = "release-evidence")] capture: Option<&crate::flow_contract::evidence::Capture>,
) -> Result<Checked<'a>, ContractFailure> {
    #[cfg(feature = "release-evidence")]
    let observation = capture.map(|capture| capture.begin(program, policy, profile, contract));
    let mut failed = None;
    let result = check_target(
        program.clone(),
        policy,
        match profile {
            crate::backends::web::profile::Profile::Legacy => {
                &crate::backends::web::admission::TARGET
            }
            crate::backends::web::profile::Profile::Uix1 => &crate::backends::web::native::TARGET,
        },
        None,
        crate::web::embed::AssetDelivery::Files,
        Some(ContractRequest {
            options: contract,
            failed: &mut failed,
            #[cfg(feature = "release-evidence")]
            capture,
        }),
        options,
    );
    let result = result.map_err(|error| {
        let place = |diagnostic: Diagnostic| {
            diagnostic
                .with_fallback_span(program.span)
                .locate(&program.sources)
        };
        ContractFailure {
            diagnostic: place(error),
            report: failed.map(|mut report| {
                report.diagnostics = report.diagnostics.into_iter().map(place).collect();
                Box::new(report)
            }),
        }
    });
    #[cfg(feature = "release-evidence")]
    if let Some(observation) = observation {
        observation.finish(&result);
    }
    result
}
pub(crate) fn check_provider_inputs<'a>(
    program: &Program,
    policy: &'a Policy,
    profile: crate::web::profile::Profile,
    inputs: &crate::providers::neutral::admission::Inputs,
    approval: &crate::boundary::admission::Policy,
    delivery: crate::web::embed::AssetDelivery,
) -> Result<Checked<'a>, Diagnostic> {
    let target = match profile {
        crate::web::profile::Profile::Legacy => &crate::backends::web::admission::TARGET,
        crate::web::profile::Profile::Uix1 => &crate::backends::web::native::TARGET,
    };
    check_target(
        program.clone(),
        policy,
        target,
        Some((inputs, approval)),
        delivery,
        None,
        CheckOptions::default(),
    )
    .map_err(|error| {
        error
            .with_fallback_span(program.span)
            .locate(&program.sources)
    })
}

pub(crate) fn check_provider_inputs_with_contract<'a>(
    program: &Program,
    policy: &'a Policy,
    profile: crate::web::profile::Profile,
    inputs: &crate::providers::neutral::admission::Inputs,
    approval: &crate::boundary::admission::Policy,
    contract: ContractOptions<'_>,
) -> Result<Checked<'a>, ContractFailure> {
    let target = match profile {
        crate::web::profile::Profile::Legacy => &crate::backends::web::admission::TARGET,
        crate::web::profile::Profile::Uix1 => &crate::backends::web::native::TARGET,
    };
    let mut failed = None;
    check_target(
        program.clone(),
        policy,
        target,
        Some((inputs, approval)),
        crate::web::embed::AssetDelivery::Files,
        Some(ContractRequest {
            options: contract,
            failed: &mut failed,
            #[cfg(feature = "release-evidence")]
            capture: None,
        }),
        CheckOptions::default(),
    )
    .map_err(|error| {
        let place = |diagnostic: Diagnostic| {
            diagnostic
                .with_fallback_span(program.span)
                .locate(&program.sources)
        };
        ContractFailure {
            diagnostic: place(error),
            report: failed.map(|mut report| {
                report.diagnostics = report.diagnostics.into_iter().map(place).collect();
                Box::new(report)
            }),
        }
    })
}

fn check_target<'a>(
    mut source: Program,
    policy: &'a Policy,
    target: &'static super::target::Target,
    pn: Option<(
        &crate::providers::neutral::admission::Inputs,
        &crate::boundary::admission::Policy,
    )>,
    delivery: crate::web::embed::AssetDelivery,
    contract: Option<ContractRequest<'_>>,
    options: CheckOptions,
) -> Result<Checked<'a>, Diagnostic> {
    // Input-site names are validated and removed in every compilation, so
    // that naming a site changes no later check and no emitted artifact.
    let sites = crate::flow_contract::sites::collect(&mut source)?;
    // A host contract states which host mounts the document. Only a mounted
    // neutral web-uix-1 build has the handshake that can require it of a host;
    // it says nothing about what the document displays or how assets load.
    if let Some(contract) = source.host_contract
        && (pn.is_none() || target.profile != crate::web::profile::Profile::Uix1)
    {
        let rejection = err(
            "UIX_PROFILE",
            format!(
                "browser host contract {} requires neutral mounted web-uix-1 admission",
                contract.name()
            ),
        );
        return Err(match source.host_contract_span {
            Some(span) => rejection.at_span(span),
            None => rejection,
        });
    }
    if source.actors.is_empty() || source.actors.len() > crate::limits::actors() {
        return Err(err(
            "ACTORS",
            format!("expected 1..{} actors", crate::limits::actors()),
        ));
    }
    if pn.is_none()
        && policy
            .providers
            .values()
            .any(|b| b.transport == crate::providers::Transport::Neutral)
    {
        return Err(Diagnostic::new(
            "PN_INPUTS",
            "neutral bindings require separate provider inputs and operator approval",
            0,
            0,
        ));
    }
    source.native_profile = target.profile == crate::web::profile::Profile::Uix1;
    let mut warnings = vec![];
    let generic_feature = super::generics::present(&source);
    if generic_feature {
        if !source.native_profile {
            return Err(err("UIX_PROFILE", "generic declarations require web-uix-1"));
        }
        let (concrete, mut abstract_bodies) = super::generics::expand(&source)?;
        super::formatting::prepare(&mut abstract_bodies, policy.formatting.as_ref())?;
        warnings.extend(super::generics::check_bodies(&abstract_bodies, target)?);
        source = super::behaviors::lower(concrete)?;
    }
    super::formatting::prepare(&mut source, policy.formatting.as_ref())?;
    let formatting_calls = super::formatting::used_calls(&mut source);
    struct Folds(bool);
    impl super::source_visit::Visitor for Folds {
        fn span(&mut self, _: &mut crate::ast::Span) {}
        fn expression(&mut self, e: &mut crate::ast::Expr) {
            self.0 |= matches!(&e.kind, crate::ast::ExprKind::Fold { .. })
                || matches!(&e.kind, crate::ast::ExprKind::Call(n, _) if n == "join");
        }
    }
    let mut folds = Folds(false);
    super::source_visit::program(&mut source, &mut folds);
    crate::css::scoped::lower_program(&mut source)?;
    let program = &source;
    if (!program.assets.is_empty() || !program.fonts.is_empty()) && !program.native_profile {
        return Err(err("UIX_PROFILE", "bundled assets require web-uix-1"));
    }
    let assets = crate::assets::source::package(program)?;
    super::references::declarations(program)?;
    let reference_syntax = program.actors.iter().any(|a| !a.references.is_empty())
        || super::references::uses_syntax(program)
        || program
            .components
            .iter()
            .any(|c| !c.references.is_empty() || !c.exported_references.is_empty());
    if reference_syntax && !program.native_profile {
        return Err(err(
            "UIX_PROFILE",
            "element references require the web-uix-1 target profile",
        ));
    }
    super::outputs::validate_source(program)?;
    let configuration = policy;
    if program.actors.iter().any(|a| !a.behavior_uses.is_empty()) {
        return Err(err(
            "BEHAVIOR",
            "behavior instances must be specialized by parser/module linker before checking",
        ));
    }
    let mut authority = super::authority::Authority::from(configuration);
    super::schema_policy::normalize_authority(program, &mut authority)?;
    let policy = &authority;
    let (references, asset_types, formatting_types, _document_feature, _editor_feature) =
        super::schemas::validate_program(program, configuration, &authority, target)?;
    let references = references || reference_syntax;
    let asset_feature = asset_types || !program.assets.is_empty();
    let formatting_feature = program.native_profile && (formatting_types || formatting_calls);
    let mut approved_schemas = BTreeSet::new();
    crate::language::components::validate(program)?;
    if program
        .records
        .iter()
        .any(|r| crate::language::builtins::records_for(program).contains_key(&r.name))
    {
        return Err(err("TYPE", "interaction record names are reserved"));
    }
    if policy.schema_version != POLICY_SCHEMA_VERSION {
        return Err(err("POLICY_VERSION", "unsupported policy schema"));
    }
    unique(
        program.data.iter().map(|s| s.name.as_str()),
        "data compartment",
    )?;
    unique(
        program.capabilities.iter().map(|s| s.name.as_str()),
        "capability",
    )?;
    unique(program.actors.iter().map(|s| s.name.as_str()), "actor")?;
    validate_layout_and_slots(program)?;
    unique(program.records.iter().map(|r| r.name.as_str()), "record")?;
    unique(
        program
            .records
            .iter()
            .map(|r| r.name.as_str())
            .chain(program.unions.iter().map(|u| u.name.as_str())),
        "type",
    )?;
    for u in &program.unions {
        if crate::language::builtins::records_for(program).contains_key(&u.name)
            || ["text", "bool", "number", "list", "option"].contains(&u.name.as_str())
        {
            return Err(err("TYPE", "reserved type name"));
        }
    }
    unique(
        program.functions.iter().map(|f| f.name.as_str()),
        "function",
    )?;
    let mut resolution_work = super::resolver::WorkBudget::default();
    let mut has_default_match = false;
    for f in &program.functions {
        (|| -> Result<(), Diagnostic> {
            if [
                "changes",
                "patch_empty",
                "checked_add",
                "compare",
                "trim",
                "lower_ascii",
                "upper_ascii",
                "substring",
                "split",
                "take",
                "chunk",
                "sort_by",
                "sort_desc_by",
                "distinct_by",
                "length",
                "value_or",
                "has_value",
                "range_anchor",
                "key_anchor",
                "selection_anchor",
                "contains",
                "reverse",
                "append",
                "round",
                "abs",
                "floor",
                "ceil",
                "min",
                "max",
                "clamp",
                "sqrt",
                "pow",
                "log",
                "log10",
                "exp",
                "sin",
                "cos",
                "tan",
                "atan2",
                "pi",
                "text",
                "map",
                "filter",
                "take_while",
                "fold",
                "join",
                "drop_while",
                "any",
                "all",
                "find",
                "match",
                "if",
                "true",
                "false",
                "null",
            ]
            .contains(&f.name.as_str())
                || crate::forms::language::BUILTINS.contains(&f.name.as_str())
                || (program.native_profile
                    && super::formatting::FUNCTIONS.contains(&f.name.as_str()))
            {
                return Err(err("FUNCTION", "reserved function name"));
            }
            unique(f.parameters.iter().map(|p| p.name.as_str()), "parameter")?;
            Ok(())
        })()
        .map_err(|error| error.with_fallback_span(f.span))?;
    }
    let live_plan = plan_live_shared_functions(program)?;
    type SharedVariantKey = (usize, Vec<(String, String)>);
    type SharedMap = BTreeMap<String, std::sync::Arc<super::resolver::SharedFunction>>;
    fn collect_callee_env(
        root: usize,
        program: &Program,
        fn_eligible_callees: &[BTreeSet<usize>],
        available: &SharedMap,
    ) -> SharedMap {
        let mut env = BTreeMap::new();
        let mut visited = BTreeSet::new();
        let mut stack: Vec<usize> = fn_eligible_callees[root].iter().copied().collect();
        while let Some(callee_idx) = stack.pop() {
            if !visited.insert(callee_idx) {
                continue;
            }
            let callee_name = &program.functions[callee_idx].name;
            if let Some(callee_shared) = available.get(callee_name) {
                env.insert(callee_name.clone(), std::sync::Arc::clone(callee_shared));
            } else {
                // Callee will be inlined when resolving `root`, so any shared function
                // reachable through it at an eligible call site must also be present
                // in `env` and in the variant key.
                for &nested in &fn_eligible_callees[callee_idx] {
                    if !visited.contains(&nested) {
                        stack.push(nested);
                    }
                }
            }
        }
        env
    }
    struct VariantStore<'a> {
        program: &'a Program,
        policy: &'a super::authority::Authority<'a>,
        target: &'static super::target::Target,
        fn_info: &'a super::resolver::ProgramFunctionInfo,
        cache: BTreeMap<SharedVariantKey, std::sync::Arc<super::resolver::SharedFunction>>,
        promoted_live: BTreeMap<SharedVariantKey, std::sync::Arc<super::resolver::SharedFunction>>,
        live_variants: Vec<std::sync::Arc<super::resolver::SharedFunction>>,
        live_by_ir_name: SharedMap,
        canonical_live: SharedMap,
        compile_shared: SharedMap,
        variant_counts: BTreeMap<usize, usize>,
        checked_fns: BTreeSet<usize>,
        resolution_work: &'a mut super::resolver::WorkBudget,
        warnings: &'a mut Vec<Diagnostic>,
        has_default_match: &'a mut bool,
    }
    impl<'a> VariantStore<'a> {
        fn get_or_build(
            &mut self,
            idx: usize,
            call_depth: usize,
            callee_env: SharedMap,
            promote_live: bool,
        ) -> Result<Option<std::sync::Arc<super::resolver::SharedFunction>>, Diagnostic> {
            let fn_name = &self.program.functions[idx].name;
            let key = (
                idx,
                callee_env
                    .iter()
                    .map(|(src, s)| (src.clone(), s.emitted_name.clone()))
                    .collect::<Vec<_>>(),
            );
            if promote_live && let Some(live) = self.promoted_live.get(&key) {
                return Ok(Some(std::sync::Arc::clone(live)));
            }
            if let Some(cached) = self.cache.get(&key) {
                let reused = std::sync::Arc::clone(cached);
                if !promote_live {
                    return Ok(Some(reused));
                }
                let count = self.variant_counts.entry(idx).or_insert(0);
                let live_name = if *count == 0 {
                    fn_name.clone()
                } else {
                    format!("{fn_name}${count}")
                };
                *count += 1;
                let live = if reused.emitted_name == live_name {
                    reused
                } else {
                    let mut renamed = (*reused).clone();
                    renamed.emitted_name = live_name;
                    std::sync::Arc::new(renamed)
                };
                self.promoted_live.insert(key, std::sync::Arc::clone(&live));
                self.live_by_ir_name
                    .insert(live.emitted_name.clone(), std::sync::Arc::clone(&live));
                self.live_variants.push(std::sync::Arc::clone(&live));
                self.canonical_live
                    .entry(fn_name.clone())
                    .or_insert_with(|| std::sync::Arc::clone(&live));
                return Ok(Some(live));
            }
            let ir_name = if promote_live {
                let count = *self.variant_counts.get(&idx).unwrap_or(&0);
                if count == 0 {
                    Some(fn_name.clone())
                } else {
                    Some(format!("{fn_name}${count}"))
                }
            } else {
                None
            };
            let Some((shared, (budget_res, fn_budget, fn_warnings, fn_default_match))) =
                precheck_shared_function(
                    self.program,
                    idx,
                    call_depth,
                    ir_name,
                    self.policy,
                    self.target,
                    &callee_env,
                    Some(&self.compile_shared),
                    Some(self.fn_info),
                )
            else {
                return Ok(None);
            };
            let span = self.program.functions[idx].span;
            budget_res.map_err(|error| error.with_fallback_span(span))?;
            self.resolution_work
                .merge_budget(&fn_budget)
                .map_err(|error| error.with_fallback_span(span))?;
            if self.checked_fns.insert(idx) {
                self.warnings.extend(fn_warnings);
            }
            *self.has_default_match |= fn_default_match;
            let shared = std::sync::Arc::new(shared);
            self.cache
                .insert(key.clone(), std::sync::Arc::clone(&shared));
            if promote_live {
                *self.variant_counts.entry(idx).or_insert(0) += 1;
                self.promoted_live
                    .insert(key, std::sync::Arc::clone(&shared));
                self.live_by_ir_name
                    .insert(shared.emitted_name.clone(), std::sync::Arc::clone(&shared));
                self.live_variants.push(std::sync::Arc::clone(&shared));
                self.canonical_live
                    .entry(fn_name.clone())
                    .or_insert_with(|| std::sync::Arc::clone(&shared));
            } else {
                self.compile_shared
                    .insert(fn_name.clone(), std::sync::Arc::clone(&shared));
            }
            Ok(Some(shared))
        }
    }

    let mut store = VariantStore {
        program,
        policy,
        target,
        fn_info: &live_plan.fn_info,
        cache: BTreeMap::new(),
        promoted_live: BTreeMap::new(),
        live_variants: Vec::new(),
        live_by_ir_name: BTreeMap::new(),
        canonical_live: BTreeMap::new(),
        compile_shared: BTreeMap::new(),
        variant_counts: BTreeMap::new(),
        checked_fns: BTreeSet::new(),
        resolution_work: &mut resolution_work,
        warnings: &mut warnings,
        has_default_match: &mut has_default_match,
    };

    let compile_plan = plan_compile_shared_functions(program)?.order;
    for &(idx, call_depth) in &compile_plan {
        let callee_env = collect_callee_env(
            idx,
            program,
            &live_plan.fn_eligible_callees,
            &store.compile_shared,
        );
        store.get_or_build(idx, call_depth, callee_env, false)?;
    }

    let mut actor_shared_envs: Vec<
        BTreeMap<String, std::sync::Arc<super::resolver::SharedFunction>>,
    > = Vec::with_capacity(program.actors.len());

    for actor_set in &live_plan.per_actor {
        let mut actor_env: BTreeMap<String, std::sync::Arc<super::resolver::SharedFunction>> =
            BTreeMap::new();
        if !actor_set.is_empty() {
            for &(idx, call_depth) in &live_plan.order {
                let fn_name = &program.functions[idx].name;
                if !actor_set.contains(fn_name) {
                    continue;
                }
                let callee_env =
                    collect_callee_env(idx, program, &live_plan.fn_eligible_callees, &actor_env);
                if let Some(shared) = store.get_or_build(idx, call_depth, callee_env, true)? {
                    actor_env.insert(fn_name.clone(), shared);
                }
            }
        }
        actor_shared_envs.push(actor_env);
    }

    for (name, shared) in &store.canonical_live {
        store
            .compile_shared
            .entry(name.clone())
            .or_insert_with(|| std::sync::Arc::clone(shared));
    }
    let live_variants = store.live_variants;
    let live_by_ir_name = store.live_by_ir_name;
    let canonical_live_shared = store.canonical_live;
    let compile_shared_functions = store.compile_shared;
    let checked_fns = store.checked_fns;
    for (idx, f) in program.functions.iter().enumerate() {
        (|| -> Result<(), Diagnostic> {
            if checked_fns.contains(&idx) {
                return Ok(());
            }
            let mut resolver = crate::ir::Resolver::in_environment(
                program,
                super::environment::Environment::function(f),
                policy,
                target,
            )?
            .with_shared_functions(&compile_shared_functions)
            .with_compile_shared_functions(&compile_shared_functions)
            .with_function_info(&live_plan.fn_info);
            for parameter in &f.parameters {
                resolver.locals.insert(
                    parameter.name.clone(),
                    crate::actions::local(
                        &parameter.name,
                        parameter.ty.clone(),
                        format!("parameter:{}", parameter.name),
                        parameter.span,
                    ),
                );
            }
            resolver.function_stack.push(f.name.clone());
            let body = resolver.expression_expected(&f.body, &f.result)?;
            if !crate::types::assignable(&body.ty, &f.result) {
                return Err(err("TYPE", "function result type mismatch"));
            }
            resolution_work.retain(&resolver)?;
            warnings.extend(resolver.warnings);
            has_default_match |= resolver.has_default_match;
            Ok(())
        })()
        .map_err(|error| error.with_fallback_span(f.span))?;
    }
    unique(
        program
            .operations
            .iter()
            .map(|o| o.name.as_str())
            .chain(program.capabilities.iter().map(|c| c.name.as_str())),
        "capability",
    )?;
    for record in &program.records {
        if ["text", "number", "bool", "list", "option"].contains(&record.name.as_str()) {
            return Err(err("TYPE", "record name cannot shadow a built-in type"));
        }
    }
    for op in &program.operations {
        (|| -> Result<(), Diagnostic> {
            schema_authority(program, policy, &op.input, &mut approved_schemas)?;
            schema_authority(program, policy, &op.output, &mut approved_schemas)?;
            let p = policy
                .operations
                .get(&op.name)
                .ok_or_else(|| err("CAP_AUTHORITY", format!("unapproved operation {}", op.name)))?;
            if p.kind != op.kind
                || p.input != op.input
                || p.output != op.output
                || p.invalidates != op.invalidates
            {
                return Err(err(
                    "CAP_AUTHORITY",
                    "operation signature or invalidation effects differ from policy",
                ));
            }
            if let Some(host) = &op.host {
                let expected = crate::providers::host::source_binding(host)?;
                let actual = configuration
                    .operations
                    .get(&op.name)
                    .and_then(|operation| configuration.providers.get(&operation.binding));
                if actual.is_none_or(|binding| {
                    binding.transport != expected.transport
                        || binding.path != expected.path
                        || binding.adapter != expected.adapter
                        || binding.configuration != expected.configuration
                }) {
                    return Err(err(
                        "HOST_AUTHORITY",
                        "source-owned host declaration differs from policy binding",
                    )
                    .at_span(host.span));
                }
            }
            Ok(())
        })()
        .map_err(|error| error.with_fallback_span(op.span))?;
    }
    super::invalidation::validate(program, policy)?;
    (target.styles)(program)?;
    if options.strict_css {
        crate::css::strict::validate_program(program)?;
    }
    for store in &program.data {
        (|| -> Result<(), Diagnostic> {
            let p = policy.data.get(&store.name).ok_or_else(|| {
                err(
                    "DATA_AUTHORITY",
                    format!("unapproved data compartment {}", store.name),
                )
            })?;
            unique(store.fields.iter().map(|f| f.name.as_str()), "data field")?;
            for f in &store.fields {
                field_valid(program, f)?;
                schema_authority(program, policy, &f.ty, &mut approved_schemas)
                    .map_err(|error| error.with_fallback_span(f.span))?;
                if p.fields.get(&f.name) != Some(&f.ty) {
                    return Err(err(
                        "DATA_AUTHORITY",
                        format!("unapproved data field {}.{}", store.name, f.name),
                    ));
                }
            }
            Ok(())
        })()
        .map_err(|error| error.with_fallback_span(store.span))?;
    }
    for cap in &program.capabilities {
        (|| -> Result<(), Diagnostic> {
            let p = policy
                .capabilities
                .get(&cap.name)
                .ok_or_else(|| err("CAP_AUTHORITY", "unapproved capability"))?;
            if p.store != cap.store || p.field != cap.field {
                return Err(err(
                    "CAP_AUTHORITY",
                    "capability target differs from policy",
                ));
            }
            data_type(program, &cap.store, &cap.field)?;
            Ok(())
        })()
        .map_err(|error| error.with_fallback_span(cap.span))?;
    }
    let mut components = crate::language::components::check_templates_with_warnings(
        program,
        policy,
        target,
        Some(&canonical_live_shared),
        Some(&compile_shared_functions),
        Some(&live_plan),
        Some(&live_plan.fn_info),
        &mut resolution_work,
        &mut warnings,
        &mut has_default_match,
    )?;
    drop(canonical_live_shared);
    let mut typed_actors = vec![];
    for (actor_idx, actor) in program.actors.iter().enumerate() {
        (|| -> Result<(), Diagnostic> {
            let p = policy.actors.get(&actor.name).ok_or_else(|| {
                err(
                    "ACTOR_AUTHORITY",
                    format!("unapproved actor {}", actor.name),
                )
            })?;
            if actor
                .resources
                .iter()
                .map(|r| r.options.family.as_ref().map_or(1, |f| f.max_instances))
                .fold(0usize, usize::saturating_add)
                > crate::limits::resource_instances()
            {
                return Err(err("QUERY", "actor resource capacity exceeds 64 instances"));
            }
            if actor
                .resources
                .iter()
                .map(|r| r.options.cache.as_ref().map_or(0, |c| c.entries))
                .fold(0usize, usize::saturating_add)
                > crate::limits::resource_cache_entries()
            {
                return Err(err("QUERY", "actor cache capacity exceeds 64 entries"));
            }
            unique(actor.reads.iter().map(String::as_str), "read")?;
            unique(actor.uses.iter().map(String::as_str), "capability use")?;
            unique(
                actor
                    .state
                    .iter()
                    .map(|s| s.field.name.as_str())
                    .chain(actor.derived.iter().map(|d| d.name.as_str())),
                "local/computed field",
            )?;
            unique(
                actor
                    .actions
                    .iter()
                    .map(|s| s.name.as_str())
                    .chain(actor.resources.iter().map(|r| r.name.as_str()))
                    .chain(actor.interactions.iter().map(|r| r.name.as_str()))
                    .chain(actor.state.iter().map(|s| s.field.name.as_str()))
                    .chain(actor.derived.iter().map(|d| d.name.as_str()))
                    .chain(program.data.iter().map(|d| d.name.as_str())),
                "actor member",
            )?;
            for read in &actor.reads {
                if !program.data.iter().any(|d| &d.name == read) {
                    return Err(err("UNKNOWN_DATA", read));
                }
                if !p.reads.contains(read) {
                    return Err(err(
                        "READ_DENIED",
                        format!("{} cannot read {read}", actor.name),
                    ));
                }
            }
            for name in &actor.uses {
                if !p.uses.contains(name)
                    || !(program.capabilities.iter().any(|c| &c.name == name)
                        || program.operations.iter().any(|o| &o.name == name))
                {
                    return Err(err(
                        "CAP_DENIED",
                        format!("{} cannot use {name}", actor.name),
                    ));
                }
            }
            for state in &actor.state {
                field_valid(program, &state.field)?;
            }
            let mut resolver = crate::ir::Resolver::new(program, actor, policy, target)?
                .with_shared_functions(&actor_shared_envs[actor_idx])
                .with_compile_shared_functions(&compile_shared_functions)
                .with_function_info(&live_plan.fn_info);
            resolver.composition_work = live_plan.actor_work[actor_idx];
            let derived = resolver.definitions()?;
            let resources = crate::actions::resources(&mut resolver)?;
            let mut actions = vec![];
            for action in &actor.actions {
                actions.push(crate::actions::compile(&mut resolver, action)?);
            }
            let view = nodes(&mut resolver, &actor.view, false)?;
            let mut surfaces = Vec::with_capacity(actor.surfaces.len());
            for surface in &actor.surfaces {
                let surface_view = nodes(&mut resolver, &surface.view, false)
                    .map_err(|error| error.with_fallback_span(surface.span))?;
                crate::backends::web::admission::check_svg_structure(&surface_view)
                    .map_err(|error| error.with_fallback_span(surface.span))?;
                surfaces.push(crate::ir::SurfaceView {
                    span: surface.span,
                    slot: surface.slot.clone(),
                    view: surface_view,
                });
            }
            let mut all_ir_views: Vec<&[crate::ir::Node]> = Vec::new();
            if !view.is_empty() {
                all_ir_views.push(&view);
            }
            for surface in &surfaces {
                all_ir_views.push(&surface.view);
            }
            let interactions = super::drag::compile(&mut resolver, &all_ir_views)?;
            if actor.surfaces.is_empty() {
                (target.check_ids)(&actor.view)?;
            } else {
                for surface in &actor.surfaces {
                    (target.check_ids)(&surface.view)
                        .map_err(|error| error.with_fallback_span(surface.span))?;
                }
            }
            crate::backends::web::admission::check_svg_structure(&view)?;
            resolution_work.retain(&resolver)?;
            warnings.extend(resolver.warnings);
            has_default_match |= resolver.has_default_match;
            actions.extend(resolver.component_actions);
            let mut scope_references: BTreeMap<usize, BTreeMap<usize, Reference>> = BTreeMap::new();
            for (scope, index, reference) in resolver.scoped_references.into_values() {
                scope_references
                    .entry(scope.0)
                    .or_default()
                    .insert(index, reference);
            }
            let mut state = actor.state.clone();
            let mut scope_fields: BTreeMap<usize, Vec<State>> = BTreeMap::new();
            for (scope, field) in resolver.scoped_states.into_values() {
                state.push(field.clone());
                scope_fields.entry(scope.0).or_default().push(field);
            }
            fn scopes(nodes: &[crate::ir::Node], out: &mut BTreeMap<usize, Vec<State>>) {
                for n in nodes {
                    match n {
                        crate::ir::Node::Scope {
                            instance, children, ..
                        } => {
                            out.entry(instance.0).or_default();
                            scopes(children, out);
                        }
                        crate::ir::Node::Element { children, .. }
                        | crate::ir::Node::Fragment { children, .. }
                        | crate::ir::Node::Each { children, .. } => scopes(children, out),
                        crate::ir::Node::If { yes, no, .. } => {
                            scopes(yes, out);
                            scopes(no, out);
                        }
                        _ => (),
                    }
                }
            }
            scopes(&view, &mut scope_fields);
            for surface in &surfaces {
                scopes(&surface.view, &mut scope_fields);
            }
            let mut reactivity = if surfaces.is_empty() {
                crate::analysis::dependencies::reactivity(&view, &resources, &actions)?
            } else {
                let combined_ir_views: Vec<crate::ir::Node> = surfaces
                    .iter()
                    .flat_map(|s| s.view.iter().cloned())
                    .collect();
                crate::analysis::dependencies::reactivity(&combined_ir_views, &resources, &actions)?
            };
            for i in &interactions {
                crate::analysis::dependencies::reads(&i.accept, &mut reactivity.view);
            }
            typed_actors.push(crate::ir::Actor {
                span: actor.span,
                references: actor.references.clone(),
                scope_references,
                behavior_scopes: actor.behavior_scopes.clone(),
                interactions,
                scope_fields,
                name: actor.name.clone(),
                reads: actor.reads.clone(),
                uses: actor.uses.clone(),
                state,
                derived,
                actions,
                reactivity,
                resources,
                view,
                headless: actor.headless,
                surfaces,
            });
            Ok(())
        })()
        .map_err(|error| error.with_fallback_span(actor.span))?;
    }
    drop(actor_shared_envs);
    let event_policies = typed_actors
        .iter()
        .any(|a| a.all_views().any(crate::language::events::has_policies));
    let defaults = program.components.iter().any(|c| !c.defaults.is_empty());
    let slots = program.native_profile && program.components.iter().any(|c| !c.slots.is_empty());
    let outputs = program
        .components
        .iter()
        .any(crate::language::outputs::extended);
    let scroll_feature = program.native_profile
        && configuration.operations.values().any(|op| {
            configuration
                .providers
                .get(&op.binding)
                .is_some_and(|b| (target.scroll_service)(b, op.kind))
        });
    let activation_operations: BTreeMap<_, _> = configuration
        .operations
        .iter()
        .filter_map(|(name, op)| {
            configuration
                .providers
                .get(&op.binding)
                .and_then(|b| (target.activation_service)(b, op.kind))
                .map(|document| (name.clone(), document))
        })
        .collect();
    let mut activated = BTreeSet::new();
    for actor in &typed_actors {
        for view in actor.all_views() {
            super::activation::operations(view, &mut activated);
        }
    }
    if let Some(operation) = activated
        .iter()
        .find(|op| !activation_operations.contains_key(*op))
    {
        return Err(Diagnostic::new(
            "UIX_ACTIVATION",
            "activation binding requires a registered activation service",
            0,
            0,
        )
        .at_span(
            program
                .operations
                .iter()
                .find(|op| &op.name == operation)
                .expect("resolved activation operation")
                .span,
        ));
    }
    let activation_feature = program.native_profile && !activation_operations.is_empty();
    let key_time_feature = program.native_profile
        && typed_actors
            .iter()
            .any(|actor| actor.all_views().any(super::events::has_keyboard));
    let text_key_feature = program.native_profile
        && typed_actors
            .iter()
            .any(|actor| actor.all_views().any(super::events::has_text_keyboard));
    let observer_feature = program.native_profile
        && typed_actors
            .iter()
            .any(|actor| actor.all_views().any(super::events::has_observers));
    let pointer_boundary_feature = program.native_profile
        && typed_actors
            .iter()
            .any(|actor| actor.all_views().any(super::events::has_pointer_boundaries));
    let countdown_feature = program.native_profile
        && configuration.operations.values().any(|op| {
            configuration
                .providers
                .get(&op.binding)
                .is_some_and(|b| (target.countdown_service)(b, op.kind))
        });
    let editor_operations: BTreeSet<_> = configuration
        .operations
        .iter()
        .filter_map(|(name, op)| {
            configuration
                .providers
                .get(&op.binding)
                .filter(|b| b.adapter.as_deref() == Some("document_editor"))
                .map(|_| name.clone())
        })
        .collect();
    let editor_feature = !editor_operations.is_empty();
    fn host_references(
        nodes: &[crate::ir::Node],
        editors: &BTreeSet<String>,
    ) -> Result<bool, Diagnostic> {
        use crate::ir::Node;
        let mut present = false;
        for node in nodes {
            match node {
                Node::Host {
                    operation,
                    reference: Some(reference),
                    ..
                } if reference.ty == Type::ElementRef(crate::values::references::Kind::Editor)
                    && !editors.contains(operation) =>
                {
                    return Err(err(
                        "REFERENCE_TYPE",
                        "editor refs attach only to registered document_editor views",
                    )
                    .at_span(reference.span));
                }
                Node::Element { children, .. }
                | Node::Each { children, .. }
                | Node::Scope { children, .. }
                | Node::Fragment { children, .. } => present |= host_references(children, editors)?,
                Node::If { yes, no, .. } => {
                    present |= host_references(yes, editors)?;
                    present |= host_references(no, editors)?;
                }
                Node::Host {
                    reference: Some(_), ..
                } => present = true,
                _ => (),
            }
        }
        Ok(present)
    }
    let mut host_reference_feature = false;
    for actor in &typed_actors {
        super::anchors::validate_cycles(actor.all_views())?;
        for view in actor.all_views() {
            host_reference_feature |= host_references(view, &editor_operations)?;
        }
    }
    fn new_elements(nodes: &[crate::ir::Node]) -> bool {
        nodes.iter().any(|n| match n {
            crate::ir::Node::Element { tag, children, .. } => {
                matches!(tag.as_str(), "s" | "del" | "ins" | "kbd") || new_elements(children)
            }
            crate::ir::Node::Fragment { children, .. }
            | crate::ir::Node::Scope { children, .. }
            | crate::ir::Node::Each { children, .. } => new_elements(children),
            crate::ir::Node::Slot { fallback, .. } => new_elements(fallback),
            crate::ir::Node::If { yes, no, .. } => new_elements(yes) || new_elements(no),
            _ => false,
        })
    }
    let motion_feature = crate::web::styles::animations::geometric(&program.styles);
    let anchor_feature = typed_actors
        .iter()
        .any(|a| a.all_views().any(super::anchors::present));
    let refusal_feature = typed_actors
        .iter()
        .any(|a| a.all_views().any(crate::web::control_invalid::present));
    let interaction_feature = typed_actors
        .iter()
        .any(|a| a.all_views().any(crate::web::control_invalid::present))
        || program
            .styles
            .iter()
            .any(|s| s.parameter.is_some() || crate::web::styles::animations::new_rule(s))
        || typed_actors.iter().any(|a| a.all_views().any(new_elements));
    let base_schema = if anchor_feature {
        crate::ir::ANCHOR_SCHEMA_VERSION
    } else if motion_feature || refusal_feature {
        crate::ir::UI_EXTENSION_SCHEMA_VERSION
    } else if interaction_feature {
        crate::ir::INTERACTION_SCHEMA_VERSION
    } else if resolution_work.collection_feature {
        crate::ir::COLLECTION_SCHEMA_VERSION
    } else if folds.0 {
        crate::ir::FOLD_SCHEMA_VERSION
    } else if has_default_match {
        crate::ir::MATCH_SCHEMA_VERSION
    } else {
        crate::ir::SCHEMA_VERSION
    };
    if target.profile == crate::web::profile::Profile::Uix1 {
        for component in &components {
            crate::web::native::definition_content(&component.view)?;
            crate::web::native_selection::validate(program, &component.view)?;
        }
        for actor in &typed_actors {
            for view in actor.all_views() {
                crate::web::native::content(view, None, false)?;
                crate::web::native_selection::validate(program, view)?;
                crate::web::native::warnings(view, &mut warnings);
            }
        }
    }
    let mut dropped_components: BTreeSet<usize> = components
        .iter()
        .filter(|component| {
            !live_plan.live_components.contains(&component.id.0)
                && component_has_non_live_user_call(component, &live_by_ir_name)
        })
        .map(|component| component.id.0)
        .collect();
    if !dropped_components.is_empty() {
        loop {
            let mut changed = false;
            for component in &components {
                if !dropped_components.contains(&component.id.0)
                    && component_references_dropped_scope(&component.view, &dropped_components)
                {
                    dropped_components.insert(component.id.0);
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        components.retain(|component| !dropped_components.contains(&component.id.0));
    }
    drop(live_by_ir_name);
    drop(live_plan);
    let ir_functions = retain_reachable_shared_functions(
        live_variants,
        compile_shared_functions,
        &components,
        &typed_actors,
    );
    let mut ir = crate::ir::Program {
        provider_bindings: BTreeMap::new(),
        runtime_limits: crate::limits::CompilerLimits::current().runtime_overrides(),
        functions: ir_functions,
        layout_nodes: program.layout_nodes.clone(),
        span: program.span,
        sources: program.sources.clone(),
        scalars: program.scalars.clone(),
        // Defaults select their aware-consumer schema; other programs keep
        // the FLOW4 versions. Provider-neutral resolutions select the paired
        // version below. Host declarations alone select no version.
        schema_version: base_schema,
        base_schema_version: base_schema,
        components,
        actors: typed_actors,
    };
    verify_ir_references(&ir)?;
    let inventory = crate::analysis::inventory::collect(program, policy, &ir)?;
    let deployment = crate::providers::admit(program, configuration, target.host_binding)?;
    let neutral = pn
        .map(|(inputs, approval)| {
            crate::providers::neutral::admission::admit(
                program,
                configuration,
                &inventory,
                inputs,
                approval,
            )
        })
        .transpose()?;
    if let Some(approved) = &neutral
        && !approved.resolutions.is_empty()
    {
        ir.schema_version = if anchor_feature {
            crate::ir::PN_ANCHOR_SCHEMA_VERSION
        } else if motion_feature || refusal_feature {
            crate::ir::PN_UI_EXTENSION_SCHEMA_VERSION
        } else if interaction_feature {
            crate::ir::PN_INTERACTION_SCHEMA_VERSION
        } else if resolution_work.collection_feature {
            crate::ir::PN_COLLECTION_SCHEMA_VERSION
        } else if folds.0 {
            crate::ir::PN_FOLD_SCHEMA_VERSION
        } else if has_default_match {
            crate::ir::PN_MATCH_SCHEMA_VERSION
        } else {
            crate::ir::PN_SCHEMA_VERSION
        };
        ir.base_schema_version = ir.schema_version;
        ir.provider_bindings = approved.resolutions.clone();
    }
    if !ir.runtime_limits.is_empty() {
        ir.schema_version = if ir.provider_bindings.is_empty() {
            crate::ir::LIMITS_SCHEMA_VERSION
        } else {
            crate::ir::PN_LIMITS_SCHEMA_VERSION
        };
    }
    if ir_uses_let(&ir) {
        ir.schema_version = if ir.provider_bindings.is_empty() {
            crate::ir::LET_SCHEMA_VERSION
        } else {
            crate::ir::PN_LET_SCHEMA_VERSION
        };
    }
    if !ir.functions.is_empty() {
        ir.schema_version = if ir.provider_bindings.is_empty() {
            crate::ir::FUNCTION_SCHEMA_VERSION
        } else {
            crate::ir::PN_FUNCTION_SCHEMA_VERSION
        };
    }
    if ir_uses_conversion(&ir) {
        ir.schema_version = if ir.provider_bindings.is_empty() {
            crate::ir::CONVERSION_SCHEMA_VERSION
        } else {
            crate::ir::PN_CONVERSION_SCHEMA_VERSION
        };
    }
    if !ir.layout_nodes.is_empty()
        || ir
            .actors
            .iter()
            .any(|a| a.headless || !a.surfaces.is_empty())
    {
        ir.schema_version = if ir.provider_bindings.is_empty() {
            crate::ir::LAYOUT_SCHEMA_VERSION
        } else {
            crate::ir::PN_LAYOUT_SCHEMA_VERSION
        };
    }
    (target.links)(program, configuration)?;
    let mut schemas = crate::language::builtins::records_for(program);
    if !asset_feature && !program_or_ir_uses_type(program, &ir, "ImageEvent") {
        schemas.remove("ImageEvent");
    }
    if !formatting_feature {
        for name in super::formatting::records().keys() {
            schemas.remove(name);
        }
    }
    if let Some(fields) = super::builtins::fallback_record(program, "DateParts")
        && program_or_ir_uses_type(program, &ir, "DateParts")
    {
        schemas.insert("DateParts".into(), fields);
    }
    for r in &program.records {
        schemas.insert(
            r.name.clone(),
            r.fields
                .iter()
                .map(|f| (f.name.clone(), f.ty.clone()))
                .collect(),
        );
    }
    // The contract is read last: every check above has already decided the
    // program for its own reason, and nothing below changes what is emitted.
    let flow_contract_identity = contract.as_ref().map_or_else(
        || crate::flow_contract::Contract::empty().identity(),
        |request| request.options.contract.identity(),
    );
    let flow_contract = match contract {
        None => crate::flow_contract::analysis::Report::not_requested(),
        Some(request) => {
            let reader = |binding: &crate::providers::Binding, kind: OperationKind| {
                let effects = (target.document_effects)(binding, kind);
                crate::flow_contract::lower::DocumentUse {
                    links: effects.reader_links,
                    images: effects.images,
                }
            };
            let report = crate::flow_contract::analysis::analyse(
                &crate::flow_contract::analysis::Inputs {
                    contract: request.options.contract,
                    source: program,
                    ir: &ir,
                    policy: configuration,
                    bindings: &deployment.operations,
                    schemas: &schemas,
                    sites: &sites,
                    reader: &reader,
                    asset_files: delivery == crate::web::embed::AssetDelivery::Files,
                    #[cfg(feature = "release-evidence")]
                    capture: request.capture,
                },
                request.options.limits,
            )?;
            if let Some(first) = report.diagnostics.first().cloned() {
                *request.failed = Some(report);
                return Err(first);
            }
            report
        }
    };
    // Static Tier 1 WCAG 2.2 AA analysis across every view branch, layout, and design tokens.
    let locale = configuration
        .formatting
        .as_ref()
        .map(|f| f.locale.as_str())
        .unwrap_or("en");
    let (a11y_diagnostics, a11y_ledger) =
        crate::analysis::a11y::analyse_ir(program, &ir, locale, options.require_wcag_aa);
    if options.require_wcag_aa
        && let Some(first_error) = a11y_diagnostics.first()
    {
        return Err(first_error.clone());
    }
    warnings.extend(a11y_diagnostics);

    // Inlining can encounter the same source arm repeatedly. Warn once per
    // source location and diagnostic, including unused checked definitions.
    let mut warning_sites = BTreeSet::new();
    let warnings = warnings
        .into_iter()
        .filter(|warning| {
            warning.code != "MATCH_UNREACHABLE"
                || warning_sites.insert((
                    warning.file,
                    warning.range.map(|r| (r.start, r.end)),
                    warning.line,
                    warning.column,
                ))
        })
        .map(|warning| warning.locate(&program.sources))
        .collect();
    Ok(Checked {
        limits: crate::limits::CompilerLimits::current(),
        neutral,
        formatting: if formatting_feature {
            program
                .formatting
                .as_ref()
                .map(|prepared| prepared.artifact.clone())
        } else {
            None
        },
        assets,
        features: crate::backends::web::profile::Features::checked(
            target.profile,
            event_policies,
            defaults,
            slots,
            outputs,
            references,
            asset_feature,
        )
        .with_scroll(scroll_feature)
        .with_activation(activation_feature)
        .with_generics(generic_feature)
        .with_key_time(key_time_feature)
        .with_text_key(text_key_feature)
        .with_observers(observer_feature)
        .with_pointer_boundaries(pointer_boundary_feature)
        .with_countdown(countdown_feature)
        .with_motion_and_refusal(motion_feature, refusal_feature)
        .with_graphics(crate::web::styles::graphics::present(&program.styles))
        .with_anchors(anchor_feature)
        .with_document_editor(editor_feature)
        .with_host_references(host_reference_feature)
        .with_trusted_document_host(program.host_contract.is_some())
        .with_formatting(if formatting_feature {
            program
                .formatting
                .as_ref()
                .map(|prepared| prepared.artifact.as_ref())
        } else {
            None
        }),
        unions: program
            .unions
            .iter()
            .map(|u| {
                (
                    u.name.clone(),
                    u.variants
                        .iter()
                        .map(|(n, t)| (n.clone(), t.clone().unwrap_or(Type::Null)))
                        .collect(),
                )
            })
            .chain(if formatting_feature {
                super::formatting::variants(program, "FractionRule").map(|variants| {
                    (
                        "FractionRule".into(),
                        variants
                            .into_iter()
                            .map(|(name, ty)| (name, ty.unwrap_or(Type::Null)))
                            .collect(),
                    )
                })
            } else {
                None
            })
            .collect(),
        authority,
        deployment,
        schemas,
        program: source,
        warnings,
        ir,
        a11y_ledger,
        check_options: options,
        flow_contract,
        flow_contract_identity,
    })
}

fn data_type(p: &Program, store: &str, field: &str) -> Result<Type, Diagnostic> {
    let d = p
        .data
        .iter()
        .find(|d| d.name == store)
        .ok_or_else(|| err("UNKNOWN_DATA", store))?;
    let f = d
        .fields
        .iter()
        .find(|f| f.name == field)
        .ok_or_else(|| err("UNKNOWN_FIELD", format!("{store}.{field}")))?;
    Ok(f.ty.clone())
}
pub use crate::backends::web::admission::TAGS;
pub use crate::css::property as css_property;
pub(crate) use crate::language::template::static_attr;

fn schema_authority(
    program: &Program,
    policy: &super::authority::Authority<'_>,
    ty: &Type,
    approved: &mut BTreeSet<String>,
) -> Result<(), Diagnostic> {
    match ty {
        Type::Record(name) => {
            if super::builtins::scalars_for(program).contains_key(name)
                || super::builtins::fallback_scalar(program, name).is_some()
                || super::builtins::fallback_record(program, name).is_some()
                || (program.native_profile && super::formatting::type_name(name))
                || ["HostProblem", "RequestReceipt"].contains(&name.as_str())
            {
                return Ok(());
            }
            if approved.contains(name) {
                return Ok(());
            }
            if let Some(s) = program.scalars.get(name) {
                if policy.scalars.get(name) != Some(s) {
                    return Err(err(
                        "SCHEMA_AUTHORITY",
                        "scalar differs from operator schema",
                    ));
                }
                approved.insert(name.clone());
                return Ok(());
            }
            if let Some(u) = program.unions.iter().find(|u| &u.name == name) {
                let variants = u.variants.iter().cloned().collect();
                if policy.unions.get(name) != Some(&variants) {
                    return Err(err(
                        "SCHEMA_AUTHORITY",
                        "union differs from operator schema",
                    ));
                }
                for t in variants.values().flatten() {
                    schema_authority(program, policy, t, approved)?;
                }
                approved.insert(name.clone());
                return Ok(());
            }
            let builtin = crate::language::builtins::record_for(program, name);
            let record = program
                .records
                .iter()
                .find(|r| &r.name == name)
                .or(builtin.as_ref())
                .ok_or_else(|| err("UNKNOWN_TYPE", name))?;
            let fields: BTreeMap<_, _> = record
                .fields
                .iter()
                .map(|f| (f.name.clone(), f.ty.clone()))
                .collect();
            if policy.records.get(name) != Some(&fields) {
                return Err(err(
                    "SCHEMA_AUTHORITY",
                    format!("operation record {name} differs from operator schema"),
                ));
            }
            for field in fields.values() {
                schema_authority(program, policy, field, approved)?;
            }
            approved.insert(name.clone());
        }
        Type::List(t) | Type::Option(t) | Type::Patch(t) | Type::Outcome(t) => {
            schema_authority(program, policy, t, approved)?
        }
        Type::Form(_)
        | Type::Submission(_)
        | Type::Flags(_)
        | Type::Issue(_)
        | Type::Snapshot(_)
        | Type::QueryEntry(_) => {
            return Err(err(
                "FORM_LOCAL",
                "form coordination types cannot cross a capability or shared store boundary",
            ));
        }
        _ => (),
    }
    Ok(())
}

pub(crate) use crate::language::views::nodes;

fn expr_uses_let(e: &crate::ir::Expr) -> bool {
    use crate::ir::ExprKind;
    match &e.kind {
        ExprKind::Let { .. } => true,
        ExprKind::PairTransform {
            items, other, body, ..
        } => {
            expr_uses_let(items)
                || other.as_deref().is_some_and(expr_uses_let)
                || expr_uses_let(body)
        }
        ExprKind::Fold {
            items,
            initial,
            body,
            ..
        } => expr_uses_let(items) || expr_uses_let(initial) || expr_uses_let(body),
        ExprKind::Reference { owner, key, .. } => {
            owner.as_deref().is_some_and(expr_uses_let) || key.as_deref().is_some_and(expr_uses_let)
        }
        ExprKind::Transform { items, body, .. } | ExprKind::Binary(_, items, body) => {
            expr_uses_let(items) || expr_uses_let(body)
        }
        ExprKind::Match { value, arms } => {
            expr_uses_let(value) || arms.iter().any(|arm| expr_uses_let(&arm.body))
        }
        ExprKind::Unary(_, a) | ExprKind::Length(a) | ExprKind::Field(a, _) => expr_uses_let(a),
        ExprKind::If(a, b, c) => expr_uses_let(a) || expr_uses_let(b) || expr_uses_let(c),
        ExprKind::Record(fields) => fields.iter().any(|(_, v)| expr_uses_let(v)),
        ExprKind::List(items)
        | ExprKind::Call(_, items)
        | ExprKind::UserCall {
            arguments: items, ..
        } => items.iter().any(expr_uses_let),
        ExprKind::Literal(_) | ExprKind::Source(_) | ExprKind::Derived { .. } => false,
    }
}

fn statements_use_let(stmts: &[crate::ir::Statement]) -> bool {
    use crate::ir::Statement as S;
    stmts.iter().any(|s| match s {
        S::Emit {
            argument,
            arguments,
            ..
        } => expr_uses_let(argument) || arguments.iter().any(expr_uses_let),
        S::For { items, body, .. } => expr_uses_let(items) || statements_use_let(body),
        S::ResourceCommand { key, .. } => key.as_ref().is_some_and(expr_uses_let),
        S::Invalidate { predicate, .. } => expr_uses_let(predicate),
        S::InvokeUpdate { current, value, .. } | S::Update { current, value, .. } => {
            expr_uses_let(current) || expr_uses_let(value)
        }
        S::Set { value, .. } => expr_uses_let(value),
        S::Invoke { argument, .. } | S::Await { argument, .. } => expr_uses_let(argument),
        S::Match { value, arms, .. } => {
            expr_uses_let(value) || arms.iter().any(|arm| statements_use_let(&arm.body))
        }
        S::If {
            condition, yes, no, ..
        } => expr_uses_let(condition) || statements_use_let(yes) || statements_use_let(no),
        S::Refresh(_, _) | S::Cancel(_, _) | S::CancelAction(_, _) => false,
    })
}

fn event_uses_let(event: &crate::ir::Event) -> bool {
    event
        .activation
        .as_ref()
        .is_some_and(|a| expr_uses_let(&a.argument))
        || event
            .policy
            .as_ref()
            .is_some_and(|p| p.iter().any(expr_uses_let))
        || event.arguments.iter().any(expr_uses_let)
}

fn nodes_use_let(nodes: &[crate::ir::Node]) -> bool {
    use crate::ir::Node;
    nodes.iter().any(|n| match n {
        Node::Fragment { children, .. } => nodes_use_let(children),
        Node::Host {
            argument,
            event,
            reference,
            ..
        } => {
            expr_uses_let(argument)
                || event_uses_let(event)
                || reference.as_ref().is_some_and(expr_uses_let)
        }
        Node::Slot {
            arguments,
            fallback,
            ..
        } => arguments.values().any(expr_uses_let) || nodes_use_let(fallback),
        Node::Scope {
            props,
            reference_aliases,
            children,
            ..
        } => {
            props.values().any(expr_uses_let)
                || reference_aliases
                    .iter()
                    .any(|a| expr_uses_let(&a.consumer) || expr_uses_let(&a.exported))
                || nodes_use_let(children)
        }
        Node::If {
            condition, yes, no, ..
        } => expr_uses_let(condition) || nodes_use_let(yes) || nodes_use_let(no),
        Node::Each {
            items,
            key,
            children,
            ..
        } => expr_uses_let(items) || expr_uses_let(key) || nodes_use_let(children),
        Node::Text { value } => expr_uses_let(value),
        Node::Element {
            binding,
            events,
            dynamic,
            children,
            ..
        } => {
            binding.as_ref().is_some_and(|b| expr_uses_let(&b.value))
                || events.values().any(event_uses_let)
                || dynamic.values().any(expr_uses_let)
                || nodes_use_let(children)
        }
    })
}

fn ir_uses_let(ir: &crate::ir::Program) -> bool {
    ir.functions.iter().any(|f| expr_uses_let(&f.body))
        || ir.components.iter().any(|c| {
            c.actions.iter().any(|a| statements_use_let(&a.body)) || nodes_use_let(&c.view)
        })
        || ir.actors.iter().any(|a| {
            a.derived.iter().any(|d| expr_uses_let(&d.value))
                || a.interactions
                    .iter()
                    .any(|i| expr_uses_let(&i.accept) || i.arguments.iter().any(expr_uses_let))
                || a.resources.iter().any(|r| {
                    expr_uses_let(&r.argument)
                        || r.when.as_ref().is_some_and(expr_uses_let)
                        || r.watch.as_ref().is_some_and(expr_uses_let)
                })
                || a.actions.iter().any(|act| statements_use_let(&act.body))
                || a.all_views().any(nodes_use_let)
        })
}

fn is_conversion_call_name(name: &str) -> bool {
    matches!(
        name,
        "trunc"
            | "format_number"
            | "$parse_number"
            | "$to_number"
            | "$exact_number"
            | "$approx_number"
            | "$parse_bool"
            | "$to_fixed"
            | "$try_text"
            | "$epoch_ms"
            | "$date_parts"
            | "$format_radix"
            | "$code_point_at"
            | "$from_code_point"
            | "$decode_json"
    ) || [
        "$from_number:",
        "$conv_int:",
        "$int_to_dec:",
        "$widen_dec:",
        "$dec_from_number:",
        "$dec_rescale:",
        "$int_from_dec:",
        "$parse_int:",
        "$parse_dec:",
        "$parse_dec_rounded:",
        "$from_epoch_ms:",
        "$date_utc:",
        "$date_zone:",
        "$instant_utc:",
        "$instant_zone:",
        "$date_from_parts:",
        "$parse_radix:",
        "$encode_json:",
    ]
    .iter()
    .any(|prefix| name.starts_with(prefix))
}

fn ir_any_expr(ir: &crate::ir::Program, pred: &impl Fn(&crate::ir::Expr) -> bool) -> bool {
    fn visit_expr(e: &crate::ir::Expr, pred: &impl Fn(&crate::ir::Expr) -> bool) -> bool {
        use crate::ir::ExprKind;
        if pred(e) {
            return true;
        }
        match &e.kind {
            ExprKind::Let { bindings, body } => {
                bindings.iter().any(|(_, v)| visit_expr(v, pred)) || visit_expr(body, pred)
            }
            ExprKind::PairTransform {
                items, other, body, ..
            } => {
                visit_expr(items, pred)
                    || other.as_deref().is_some_and(|o| visit_expr(o, pred))
                    || visit_expr(body, pred)
            }
            ExprKind::Fold {
                items,
                initial,
                body,
                ..
            } => visit_expr(items, pred) || visit_expr(initial, pred) || visit_expr(body, pred),
            ExprKind::Reference { owner, key, .. } => {
                owner.as_deref().is_some_and(|o| visit_expr(o, pred))
                    || key.as_deref().is_some_and(|k| visit_expr(k, pred))
            }
            ExprKind::Transform { items, body, .. } | ExprKind::Binary(_, items, body) => {
                visit_expr(items, pred) || visit_expr(body, pred)
            }
            ExprKind::Match { value, arms } => {
                visit_expr(value, pred) || arms.iter().any(|arm| visit_expr(&arm.body, pred))
            }
            ExprKind::Unary(_, a) | ExprKind::Length(a) | ExprKind::Field(a, _) => {
                visit_expr(a, pred)
            }
            ExprKind::If(a, b, c) => {
                visit_expr(a, pred) || visit_expr(b, pred) || visit_expr(c, pred)
            }
            ExprKind::Record(fields) => fields.iter().any(|(_, v)| visit_expr(v, pred)),
            ExprKind::List(items)
            | ExprKind::Call(_, items)
            | ExprKind::UserCall {
                arguments: items, ..
            } => items.iter().any(|v| visit_expr(v, pred)),
            ExprKind::Literal(_) | ExprKind::Source(_) | ExprKind::Derived { .. } => false,
        }
    }
    fn visit_stmts(
        stmts: &[crate::ir::Statement],
        pred: &impl Fn(&crate::ir::Expr) -> bool,
    ) -> bool {
        use crate::ir::Statement as S;
        stmts.iter().any(|s| match s {
            S::Emit {
                argument,
                arguments,
                ..
            } => visit_expr(argument, pred) || arguments.iter().any(|a| visit_expr(a, pred)),
            S::For { items, body, .. } => visit_expr(items, pred) || visit_stmts(body, pred),
            S::ResourceCommand { key, .. } => key.as_ref().is_some_and(|k| visit_expr(k, pred)),
            S::Invalidate { predicate, .. } => visit_expr(predicate, pred),
            S::InvokeUpdate { current, value, .. } | S::Update { current, value, .. } => {
                visit_expr(current, pred) || visit_expr(value, pred)
            }
            S::Set { value, .. } => visit_expr(value, pred),
            S::Invoke { argument, .. } | S::Await { argument, .. } => visit_expr(argument, pred),
            S::Match { value, arms, .. } => {
                visit_expr(value, pred) || arms.iter().any(|arm| visit_stmts(&arm.body, pred))
            }
            S::If {
                condition, yes, no, ..
            } => visit_expr(condition, pred) || visit_stmts(yes, pred) || visit_stmts(no, pred),
            S::Refresh(_, _) | S::Cancel(_, _) | S::CancelAction(_, _) => false,
        })
    }
    fn visit_event(event: &crate::ir::Event, pred: &impl Fn(&crate::ir::Expr) -> bool) -> bool {
        event
            .activation
            .as_ref()
            .is_some_and(|a| visit_expr(&a.argument, pred))
            || event
                .policy
                .as_ref()
                .is_some_and(|p| p.iter().any(|e| visit_expr(e, pred)))
            || event.arguments.iter().any(|e| visit_expr(e, pred))
    }
    fn visit_nodes(nodes: &[crate::ir::Node], pred: &impl Fn(&crate::ir::Expr) -> bool) -> bool {
        use crate::ir::Node;
        nodes.iter().any(|n| match n {
            Node::Fragment { children, .. } => visit_nodes(children, pred),
            Node::Host {
                argument,
                event,
                reference,
                ..
            } => {
                visit_expr(argument, pred)
                    || visit_event(event, pred)
                    || reference.as_ref().is_some_and(|r| visit_expr(r, pred))
            }
            Node::Slot {
                arguments,
                fallback,
                ..
            } => arguments.values().any(|e| visit_expr(e, pred)) || visit_nodes(fallback, pred),
            Node::Scope {
                props,
                reference_aliases,
                children,
                ..
            } => {
                props.values().any(|e| visit_expr(e, pred))
                    || reference_aliases
                        .iter()
                        .any(|a| visit_expr(&a.consumer, pred) || visit_expr(&a.exported, pred))
                    || visit_nodes(children, pred)
            }
            Node::If {
                condition, yes, no, ..
            } => visit_expr(condition, pred) || visit_nodes(yes, pred) || visit_nodes(no, pred),
            Node::Each {
                items,
                key,
                children,
                ..
            } => visit_expr(items, pred) || visit_expr(key, pred) || visit_nodes(children, pred),
            Node::Text { value } => visit_expr(value, pred),
            Node::Element {
                binding,
                events,
                dynamic,
                children,
                ..
            } => {
                binding.as_ref().is_some_and(|b| visit_expr(&b.value, pred))
                    || events.values().any(|e| visit_event(e, pred))
                    || dynamic.values().any(|e| visit_expr(e, pred))
                    || visit_nodes(children, pred)
            }
        })
    }
    ir.functions.iter().any(|f| visit_expr(&f.body, pred))
        || ir.components.iter().any(|c| {
            c.actions.iter().any(|a| visit_stmts(&a.body, pred)) || visit_nodes(&c.view, pred)
        })
        || ir.actors.iter().any(|a| {
            a.derived.iter().any(|d| visit_expr(&d.value, pred))
                || a.interactions.iter().any(|i| {
                    visit_expr(&i.accept, pred) || i.arguments.iter().any(|e| visit_expr(e, pred))
                })
                || a.resources.iter().any(|r| {
                    visit_expr(&r.argument, pred)
                        || r.when.as_ref().is_some_and(|e| visit_expr(e, pred))
                        || r.watch.as_ref().is_some_and(|e| visit_expr(e, pred))
                })
                || a.actions.iter().any(|act| visit_stmts(&act.body, pred))
                || a.all_views().any(|v| visit_nodes(v, pred))
        })
}

fn ir_uses_conversion(ir: &crate::ir::Program) -> bool {
    ir_any_expr(
        ir,
        &|e| matches!(&e.kind, crate::ir::ExprKind::Call(name, _) if is_conversion_call_name(name)),
    )
}

fn type_mentions_name(ty: &Type, target: &str) -> bool {
    match ty {
        Type::Record(n) => n == target,
        Type::List(inner)
        | Type::Option(inner)
        | Type::Patch(inner)
        | Type::Outcome(inner)
        | Type::Form(inner)
        | Type::Submission(inner)
        | Type::Issue(inner)
        | Type::Flags(inner)
        | Type::Snapshot(inner)
        | Type::QueryEntry(inner) => type_mentions_name(inner, target),
        Type::Application(app) => {
            app.name == target || app.arguments.iter().any(|a| type_mentions_name(a, target))
        }
        _ => false,
    }
}

fn program_or_ir_uses_type(program: &Program, ir: &crate::ir::Program, target: &str) -> bool {
    let in_decls = program
        .records
        .iter()
        .flat_map(|r| &r.fields)
        .any(|f| type_mentions_name(&f.ty, target))
        || program
            .unions
            .iter()
            .flat_map(|u| &u.variants)
            .any(|(_, t)| t.as_ref().is_some_and(|t| type_mentions_name(t, target)))
        || program
            .data
            .iter()
            .flat_map(|d| &d.fields)
            .any(|f| type_mentions_name(&f.ty, target))
        || program
            .queries
            .iter()
            .any(|q| type_mentions_name(&q.input, target) || type_mentions_name(&q.output, target))
        || program.operations.iter().any(|op| {
            type_mentions_name(&op.input, target) || type_mentions_name(&op.output, target)
        })
        || program.functions.iter().any(|f| {
            type_mentions_name(&f.result, target)
                || f.parameters
                    .iter()
                    .any(|p| type_mentions_name(&p.ty, target))
        })
        || program.actors.iter().any(|a| {
            a.state
                .iter()
                .any(|s| type_mentions_name(&s.field.ty, target))
                || a.derived.iter().any(|d| type_mentions_name(&d.ty, target))
                || a.resources
                    .iter()
                    .any(|r| type_mentions_name(&r.ty, target))
                || a.actions
                    .iter()
                    .flat_map(|act| &act.parameters)
                    .any(|p| type_mentions_name(&p.ty, target))
                || a.interactions.iter().any(|i| {
                    type_mentions_name(&i.source, target) || type_mentions_name(&i.target, target)
                })
        })
        || program.components.iter().any(|c| {
            c.props.iter().any(|p| type_mentions_name(&p.ty, target))
                || c.events.iter().any(|p| type_mentions_name(&p.ty, target))
                || c.slots
                    .iter()
                    .flat_map(|s| &s.parameters)
                    .any(|p| type_mentions_name(&p.ty, target))
                || c.state
                    .iter()
                    .any(|s| type_mentions_name(&s.field.ty, target))
                || c.actions
                    .iter()
                    .flat_map(|act| &act.parameters)
                    .any(|p| type_mentions_name(&p.ty, target))
        });
    in_decls || ir_any_expr(ir, &|e| type_mentions_name(&e.ty, target))
}

fn ast_calls_anchor_builtin(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Call(name, args) => {
            matches!(
                name.as_str(),
                "range_anchor" | "key_anchor" | "selection_anchor"
            ) || args.iter().any(ast_calls_anchor_builtin)
        }
        ExprKind::PairTransform {
            items, other, body, ..
        } => {
            ast_calls_anchor_builtin(items)
                || other.as_deref().is_some_and(ast_calls_anchor_builtin)
                || ast_calls_anchor_builtin(body)
        }
        ExprKind::Fold {
            items,
            initial,
            body,
            ..
        } => {
            ast_calls_anchor_builtin(items)
                || ast_calls_anchor_builtin(initial)
                || ast_calls_anchor_builtin(body)
        }
        ExprKind::Transform { items, body, .. }
        | ExprKind::Binary(_, items, body)
        | ExprKind::Index(items, body) => {
            ast_calls_anchor_builtin(items) || ast_calls_anchor_builtin(body)
        }
        ExprKind::Variant { value, .. } => value.as_deref().is_some_and(ast_calls_anchor_builtin),
        ExprKind::Match { value, arms } => {
            ast_calls_anchor_builtin(value)
                || arms.iter().any(|a| ast_calls_anchor_builtin(&a.body))
        }
        ExprKind::If(a, b, c) => {
            ast_calls_anchor_builtin(a)
                || ast_calls_anchor_builtin(b)
                || ast_calls_anchor_builtin(c)
        }
        ExprKind::Unary(_, a) | ExprKind::Length(a) | ExprKind::Field(a, _) => {
            ast_calls_anchor_builtin(a)
        }
        ExprKind::Record(_, fields) | ExprKind::Patch(_, fields) => {
            fields.iter().any(|(_, v)| ast_calls_anchor_builtin(v))
        }
        ExprKind::List(items)
        | ExprKind::AssociatedCall {
            arguments: items, ..
        } => items.iter().any(ast_calls_anchor_builtin),
        ExprKind::Literal(_) | ExprKind::Name(_) | ExprKind::Data(_, _) => false,
    }
}

pub(super) struct LiveSharedPlan {
    pub component_work: Vec<usize>,
    pub actor_work: Vec<usize>,
    pub order: Vec<(usize, usize)>,
    pub per_actor: Vec<BTreeSet<String>>,
    pub live_components: BTreeSet<usize>,
    pub active_components: BTreeSet<usize>,
    pub active_slot_fallbacks: BTreeSet<(usize, String)>,
    pub fn_eligible_callees: Vec<BTreeSet<usize>>,
    pub fn_info: super::resolver::ProgramFunctionInfo,
    pub estimator_visits: usize,
    pub planner_node_visits: usize,
    pub prop_fmt_visits: usize,
}

#[doc(hidden)]
pub fn shared_planner_estimator_visits(program: &Program) -> usize {
    plan_live_shared_functions(program).map_or(usize::MAX, |plan| plan.estimator_visits)
}

/// Returns `(planner_node_visits, prop_fmt_visits)` from the production shared-function
/// planner for deterministic bounded-work regression tests. An admission failure
/// returns maximum counts, so a bounded-work assertion also requires admission.
#[doc(hidden)]
pub fn shared_planner_work_counts(program: &Program) -> (usize, usize) {
    plan_live_shared_functions(program).map_or((usize::MAX, usize::MAX), |plan| {
        (plan.planner_node_visits, plan.prop_fmt_visits)
    })
}

pub(super) fn plan_compile_shared_functions(
    program: &Program,
) -> Result<LiveSharedPlan, Diagnostic> {
    plan_shared_functions_core(program, true)
}

fn plan_live_shared_functions(program: &Program) -> Result<LiveSharedPlan, Diagnostic> {
    plan_shared_functions_core(program, false)
}

fn plan_shared_functions_core(
    program: &Program,
    include_all_roots: bool,
) -> Result<LiveSharedPlan, Diagnostic> {
    const MAX_CALL_COUNT: usize = 100_000;
    const MAX_EST_BYTES: usize = 1_000_000;
    // Fixed per-actor JS overhead for `$cb`, `$run`, `$call`, and `const $fn=harden({...});`.
    const ACTOR_WRAPPER_BYTES: usize = 316;

    if program.functions.is_empty() {
        return Ok(LiveSharedPlan {
            component_work: if include_all_roots {
                Vec::new()
            } else {
                vec![0; program.components.len()]
            },
            actor_work: if include_all_roots {
                Vec::new()
            } else {
                vec![0; program.actors.len()]
            },
            order: Vec::new(),
            per_actor: vec![BTreeSet::new(); program.actors.len()],
            live_components: BTreeSet::new(),
            active_components: BTreeSet::new(),
            active_slot_fallbacks: BTreeSet::new(),
            fn_eligible_callees: Vec::new(),
            fn_info: super::resolver::ProgramFunctionInfo {
                summaries: BTreeMap::new(),
                format_number_shadowed: program.scalars.contains_key("format_number"),
            },
            estimator_visits: 0,
            planner_node_visits: 0,
            prop_fmt_visits: 0,
        });
    }
    let fn_index: BTreeMap<&str, usize> = program
        .functions
        .iter()
        .enumerate()
        .map(|(i, f)| (f.name.as_str(), i))
        .collect();
    let comp_index: BTreeMap<&str, usize> = program
        .components
        .iter()
        .enumerate()
        .map(|(i, c)| (c.name.as_str(), i))
        .collect();

    fn collect_ast_callees(e: &Expr, fn_index: &BTreeMap<&str, usize>, out: &mut BTreeSet<usize>) {
        match &e.kind {
            ExprKind::Call(name, args) => {
                if let Some(&callee) = fn_index.get(name.as_str()) {
                    out.insert(callee);
                }
                for arg in args {
                    collect_ast_callees(arg, fn_index, out);
                }
            }
            ExprKind::Fold {
                items,
                initial,
                body,
                ..
            } => {
                collect_ast_callees(items, fn_index, out);
                collect_ast_callees(initial, fn_index, out);
                collect_ast_callees(body, fn_index, out);
            }
            ExprKind::PairTransform {
                items, other, body, ..
            } => {
                collect_ast_callees(items, fn_index, out);
                if let Some(other) = other {
                    collect_ast_callees(other, fn_index, out);
                }
                collect_ast_callees(body, fn_index, out);
            }
            ExprKind::Transform { items, body, .. }
            | ExprKind::Binary(_, items, body)
            | ExprKind::Index(items, body) => {
                collect_ast_callees(items, fn_index, out);
                collect_ast_callees(body, fn_index, out);
            }
            ExprKind::Variant { value, .. } => {
                if let Some(value) = value {
                    collect_ast_callees(value, fn_index, out);
                }
            }
            ExprKind::Match { value, arms } => {
                collect_ast_callees(value, fn_index, out);
                for arm in arms {
                    collect_ast_callees(&arm.body, fn_index, out);
                }
            }
            ExprKind::If(a, b, c) => {
                collect_ast_callees(a, fn_index, out);
                collect_ast_callees(b, fn_index, out);
                collect_ast_callees(c, fn_index, out);
            }
            ExprKind::Unary(_, a) | ExprKind::Length(a) | ExprKind::Field(a, _) => {
                collect_ast_callees(a, fn_index, out);
            }
            ExprKind::Record(_, fields) | ExprKind::Patch(_, fields) => {
                for (_, v) in fields {
                    collect_ast_callees(v, fn_index, out);
                }
            }
            ExprKind::List(items)
            | ExprKind::AssociatedCall {
                arguments: items, ..
            } => {
                for item in items {
                    collect_ast_callees(item, fn_index, out);
                }
            }
            ExprKind::Literal(_) | ExprKind::Name(_) | ExprKind::Data(_, _) => (),
        }
    }

    type Counts = BTreeMap<usize, usize>;
    type Fills<'a> = BTreeMap<&'a str, super::slots::SelectedFill<'a>>;

    #[derive(Default)]
    struct PlannerWork {
        owner: usize,
        total: usize,
        span: Span,
    }

    impl PlannerWork {
        fn start(&mut self, span: Span) {
            self.owner = 0;
            self.span = span;
        }

        fn remaining(&self) -> usize {
            crate::limits::composition_work()
                .saturating_sub(self.owner)
                .min(crate::limits::composition_total_work().saturating_sub(self.total))
        }

        fn charge(&mut self, units: usize) -> Result<(), Diagnostic> {
            if units > self.remaining() {
                return Err(super::slots::error(
                    "shared-function planning exceeds the composition work budget",
                )
                .at_span(self.span));
            }
            self.owner += units;
            self.total += units;
            Ok(())
        }

        fn merge(
            &mut self,
            dest: &mut Counts,
            counts: &Counts,
            mult: usize,
        ) -> Result<(), Diagnostic> {
            self.charge(counts.len())?;
            add_scaled(dest, counts, mult);
            Ok(())
        }
    }

    fn add_scaled(dest: &mut Counts, counts: &Counts, mult: usize) {
        for (&id, &count) in counts {
            let entry = dest.entry(id).or_default();
            *entry = entry
                .saturating_add(count.saturating_mul(mult))
                .min(MAX_CALL_COUNT);
        }
    }

    // Formatting determines whether the calls in an outlet binding can be shared.
    // Keep these counts conditional until the actor supplies the outermost fills.
    enum SlotCalls<'a> {
        Binding {
            slot: Option<&'a str>,
            param: &'a str,
            fallback: &'a [Node],
            calls: Counts,
        },
        Prop {
            component: &'a Component,
            prop: &'a str,
            calls: Counts,
        },
        Mount {
            site: &'a Node,
            component: &'a Component,
            cid: usize,
            fills: Fills<'a>,
            children: Counts,
        },
    }

    struct SlotCallGraph<'a> {
        nodes: Vec<SlotCalls<'a>>,
        components: Vec<Counts>,
    }

    impl<'a> SlotCallGraph<'a> {
        fn insert(
            &mut self,
            node: SlotCalls<'a>,
            work: &mut PlannerWork,
        ) -> Result<usize, Diagnostic> {
            work.charge(1)?;
            let id = self.nodes.len();
            self.nodes.push(node);
            Ok(id)
        }

        fn resolve(
            &self,
            roots: &Counts,
            fmt: &mut super::resolver::PropFmtCtx<'a>,
            visits: &mut usize,
        ) -> Result<Counts, Diagnostic> {
            // Child nodes are registered before the mounts that use them. Descending
            // order combines all paths to a node with the same fill demand before
            // processing it, including diamonds and repeated outlets.
            fmt.charge(roots.len())?;
            let mut pending: BTreeMap<_, _> =
                roots.iter().map(|(&id, &count)| ((id, 0), count)).collect();
            let mut total = Counts::new();
            while let Some(((id, frame), mult)) = pending.pop_last() {
                fmt.charge(1)?;
                *visits = visits.saturating_add(1);
                match &self.nodes[id] {
                    SlotCalls::Binding {
                        slot,
                        param,
                        fallback,
                        calls,
                    } => {
                        let formatting = slot
                            .and_then(|name| fmt.fill_param_formats(frame, name, param))
                            .unwrap_or_else(|| fmt.nodes(fallback, param, frame));
                        fmt.charge(if formatting { 0 } else { calls.len() })?;
                        if !formatting {
                            add_scaled(&mut total, calls, mult);
                        }
                    }
                    SlotCalls::Prop {
                        component,
                        prop,
                        calls,
                    } => {
                        let formatting = fmt.component_prop(component, prop, frame);
                        fmt.charge(if formatting { 0 } else { calls.len() })?;
                        if !formatting {
                            add_scaled(&mut total, calls, mult);
                        }
                    }
                    SlotCalls::Mount {
                        site,
                        component,
                        cid,
                        fills,
                        children,
                    } => {
                        let child_frame = fmt.fill_context(site, fills, frame, component);
                        let template_roots = &self.components[*cid];
                        fmt.charge(children.len().saturating_add(template_roots.len()))?;
                        for (&child, &count) in children.iter().chain(template_roots) {
                            let entry = pending.entry((child, child_frame)).or_default();
                            *entry = entry
                                .saturating_add(count.saturating_mul(mult))
                                .min(MAX_CALL_COUNT);
                        }
                    }
                }
            }
            Ok(total)
        }
    }

    struct CompSlot<'a> {
        owner_cid: usize,
        name: &'a str,
        multiplicity: usize,
        binding_calls: Counts,
        fallback_slot_calls: Counts,
        fallback_fn_calls: BTreeMap<usize, usize>,
        fallback_child_uses: BTreeMap<usize, usize>,
        fallback_active_slots: BTreeSet<(usize, &'a str)>,
        nested_slots: Vec<CompSlot<'a>>,
    }

    impl<'a> CompSlot<'a> {
        fn scale_multiplicity(
            &mut self,
            mult: usize,
            work: &mut PlannerWork,
        ) -> Result<(), Diagnostic> {
            work.charge(1)?;
            self.multiplicity = self.multiplicity.saturating_mul(mult).min(MAX_CALL_COUNT);
            for nested in &mut self.nested_slots {
                nested.scale_multiplicity(mult, work)?;
            }
            Ok(())
        }
    }

    #[derive(Default)]
    struct VisitState<'a> {
        fn_calls: BTreeMap<usize, usize>,
        slot_calls: Counts,
        comp_uses: BTreeMap<usize, usize>,
        active_fallbacks: BTreeSet<(usize, &'a str)>,
        slots: Vec<CompSlot<'a>>,
    }

    struct VisitCtx<'a> {
        work: PlannerWork,
        slot_graph: SlotCallGraph<'a>,
        program: &'a Program,
        fn_index: &'a BTreeMap<&'a str, usize>,
        param_feeds_fmt: &'a [Vec<bool>],
        param_used: &'a [Vec<bool>],
        comp_index: &'a BTreeMap<&'a str, usize>,
        default_calls: Vec<Vec<(&'a str, usize)>>,
        skip_discarded: bool,
        node_visits: usize,
    }

    impl<'a> VisitCtx<'a> {
        fn count_omitted_defaults(
            &mut self,
            cid: usize,
            attributes: &[Attribute],
            prop_calls: &mut Counts,
        ) -> Result<(), Diagnostic> {
            let defaults = &self.default_calls[cid];
            if defaults.is_empty() {
                return Ok(());
            }
            self.work
                .charge(attributes.len().saturating_add(defaults.len()))?;
            let supplied: BTreeSet<&str> = attributes
                .iter()
                .filter_map(|attr| match attr {
                    Attribute::Static { name, .. } | Attribute::Dynamic { name, .. } => {
                        Some(name.as_str())
                    }
                    _ => None,
                })
                .collect();
            for &(name, id) in defaults {
                if !supplied.contains(name) {
                    prop_calls.insert(id, 1);
                }
            }
            Ok(())
        }

        fn expr(
            &self,
            e: &Expr,
            in_fold: bool,
            in_formatting: bool,
            non_fold_calls: &mut BTreeMap<usize, usize>,
        ) {
            match &e.kind {
                ExprKind::Call(name, args) => {
                    let callee_idx = self.fn_index.get(name.as_str()).copied();
                    if let Some(callee) = callee_idx
                        && !in_fold
                        && !in_formatting
                    {
                        let entry = non_fold_calls.entry(callee).or_insert(0);
                        *entry = entry.saturating_add(1).min(MAX_CALL_COUNT);
                    }
                    let call_all_fmt = super::formatting::FUNCTIONS.contains(&name.as_str())
                        || (name == "format_number"
                            && callee_idx.is_none()
                            && !self.program.scalars.contains_key("format_number"))
                        || super::formatting::type_name(name);
                    for (arg_idx, arg) in args.iter().enumerate() {
                        if self.skip_discarded
                            && callee_idx.is_some_and(|c| {
                                !self.param_used[c].get(arg_idx).copied().unwrap_or(true)
                            })
                        {
                            continue;
                        }
                        let arg_fmt = in_formatting
                            || call_all_fmt
                            || callee_idx.is_some_and(|c| {
                                self.param_feeds_fmt[c]
                                    .get(arg_idx)
                                    .copied()
                                    .unwrap_or(false)
                            });
                        self.expr(arg, in_fold, arg_fmt, non_fold_calls);
                    }
                }
                ExprKind::Fold {
                    items,
                    initial,
                    body,
                    ..
                } => {
                    self.expr(items, in_fold, in_formatting, non_fold_calls);
                    self.expr(initial, in_fold, in_formatting, non_fold_calls);
                    self.expr(body, true, in_formatting, non_fold_calls);
                }
                ExprKind::PairTransform {
                    items, other, body, ..
                } => {
                    self.expr(items, in_fold, in_formatting, non_fold_calls);
                    if let Some(other) = other {
                        self.expr(other, in_fold, in_formatting, non_fold_calls);
                    }
                    self.expr(body, in_fold, in_formatting, non_fold_calls);
                }
                ExprKind::Transform { items, body, .. }
                | ExprKind::Binary(_, items, body)
                | ExprKind::Index(items, body) => {
                    self.expr(items, in_fold, in_formatting, non_fold_calls);
                    self.expr(body, in_fold, in_formatting, non_fold_calls);
                }
                ExprKind::Variant { union, value, .. } => {
                    if let Some(value) = value {
                        self.expr(
                            value,
                            in_fold,
                            in_formatting || super::formatting::type_name(union),
                            non_fold_calls,
                        );
                    }
                }
                ExprKind::AssociatedCall {
                    target, arguments, ..
                } => {
                    let fmt = in_formatting || super::formatting::type_name(target);
                    for arg in arguments {
                        self.expr(arg, in_fold, fmt, non_fold_calls);
                    }
                }
                ExprKind::Match { value, arms } => {
                    self.expr(value, in_fold, in_formatting, non_fold_calls);
                    for arm in arms {
                        self.expr(&arm.body, in_fold, in_formatting, non_fold_calls);
                    }
                }
                ExprKind::If(a, b, c) => {
                    self.expr(a, in_fold, in_formatting, non_fold_calls);
                    self.expr(b, in_fold, in_formatting, non_fold_calls);
                    self.expr(c, in_fold, in_formatting, non_fold_calls);
                }
                ExprKind::Unary(_, a) | ExprKind::Length(a) | ExprKind::Field(a, _) => {
                    self.expr(a, in_fold, in_formatting, non_fold_calls);
                }
                ExprKind::Record(name, fields) | ExprKind::Patch(name, fields) => {
                    let fmt = in_formatting || super::formatting::type_name(name);
                    for (_, v) in fields {
                        self.expr(v, in_fold, fmt, non_fold_calls);
                    }
                }
                ExprKind::List(items) => {
                    for item in items {
                        self.expr(item, in_fold, in_formatting, non_fold_calls);
                    }
                }
                ExprKind::Literal(_) | ExprKind::Name(_) | ExprKind::Data(_, _) => (),
            }
        }

        fn statements(&self, stmts: &[Statement], non_fold_calls: &mut BTreeMap<usize, usize>) {
            for s in stmts {
                match s {
                    Statement::Emit { argument, .. }
                    | Statement::Invoke { argument, .. }
                    | Statement::Await { argument, .. } => {
                        self.expr(argument, false, false, non_fold_calls);
                    }
                    Statement::Deliver {
                        argument,
                        arguments,
                        ..
                    } => {
                        self.expr(argument, false, false, non_fold_calls);
                        for a in arguments {
                            self.expr(a, false, false, non_fold_calls);
                        }
                    }
                    Statement::For { items, body, .. } => {
                        self.expr(items, false, false, non_fold_calls);
                        self.statements(body, non_fold_calls);
                    }
                    Statement::ResourceCommand { key: Some(key), .. } => {
                        self.expr(key, false, false, non_fold_calls);
                    }
                    Statement::ResourceCommand { key: None, .. }
                    | Statement::Refresh(_, _)
                    | Statement::Cancel(_, _)
                    | Statement::CancelAction(_, _) => (),
                    Statement::Invalidate { predicate, .. } => {
                        self.expr(predicate, false, false, non_fold_calls);
                    }
                    Statement::InvokeUpdate { value, .. }
                    | Statement::Update { value, .. }
                    | Statement::Set { value, .. } => {
                        self.expr(value, false, false, non_fold_calls);
                    }
                    Statement::Match { value, arms, .. } => {
                        self.expr(value, false, false, non_fold_calls);
                        for arm in arms {
                            self.statements(&arm.body, non_fold_calls);
                        }
                    }
                    Statement::If {
                        condition, yes, no, ..
                    } => {
                        self.expr(condition, false, false, non_fold_calls);
                        self.statements(yes, non_fold_calls);
                        self.statements(no, non_fold_calls);
                    }
                }
            }
        }

        fn nodes(
            &mut self,
            nodes: &'a [Node],
            comp_slots: &[Vec<CompSlot<'a>>],
            state: &mut VisitState<'a>,
            collect_owner_cid: Option<usize>,
        ) -> Result<(), Diagnostic> {
            for node in nodes {
                self.node(node, comp_slots, state, collect_owner_cid)?;
            }
            Ok(())
        }

        fn node_refs(
            &mut self,
            nodes: &[&'a Node],
            comp_slots: &[Vec<CompSlot<'a>>],
            state: &mut VisitState<'a>,
            collect_owner_cid: Option<usize>,
        ) -> Result<(), Diagnostic> {
            for node in nodes {
                self.node(node, comp_slots, state, collect_owner_cid)?;
            }
            Ok(())
        }

        fn apply_slots(
            &mut self,
            slots: &[CompSlot<'a>],
            fills: &Fills<'a>,
            comp_slots: &[Vec<CompSlot<'a>>],
            state: &mut VisitState<'a>,
            collect_owner_cid: Option<usize>,
        ) -> Result<Counts, Diagnostic> {
            fn walk_outlets<'a>(
                work: &mut PlannerWork,
                slots: &[CompSlot<'a>],
                fills: &Fills<'a>,
                fill_outlet_counts: &mut BTreeMap<&'a str, usize>,
                callee_slot_calls: &mut Counts,
                state: &mut VisitState<'a>,
            ) -> Result<(), Diagnostic> {
                work.charge(slots.len())?;
                for slot in slots {
                    let mult = slot.multiplicity;
                    work.merge(callee_slot_calls, &slot.binding_calls, mult)?;
                    if fills.contains_key(slot.name) {
                        let count = fill_outlet_counts.entry(slot.name).or_default();
                        *count = count.saturating_add(mult).min(MAX_CALL_COUNT);
                    } else {
                        work.charge(slot.fallback_active_slots.len())?;
                        state.active_fallbacks.insert((slot.owner_cid, slot.name));
                        state
                            .active_fallbacks
                            .extend(slot.fallback_active_slots.iter().copied());
                        work.merge(&mut state.fn_calls, &slot.fallback_fn_calls, mult)?;
                        work.merge(&mut state.comp_uses, &slot.fallback_child_uses, mult)?;
                        work.merge(callee_slot_calls, &slot.fallback_slot_calls, mult)?;
                        walk_outlets(
                            work,
                            &slot.nested_slots,
                            fills,
                            fill_outlet_counts,
                            callee_slot_calls,
                            state,
                        )?;
                    }
                }
                Ok(())
            }

            let mut fill_outlet_counts = BTreeMap::new();
            let mut callee_slot_calls = Counts::new();
            walk_outlets(
                &mut self.work,
                slots,
                fills,
                &mut fill_outlet_counts,
                &mut callee_slot_calls,
                state,
            )?;

            // Summarize each selected fill body once and scale by total outlet multiplicity
            // using saturating arithmetic so nested multi-outlet components stay linear.
            for (slot_name, mult) in fill_outlet_counts {
                if mult == 0 {
                    continue;
                }
                let fill = &fills[slot_name];
                let mut fill_state = VisitState::default();
                self.node_refs(&fill.body, comp_slots, &mut fill_state, collect_owner_cid)?;
                self.work
                    .merge(&mut state.fn_calls, &fill_state.fn_calls, mult)?;
                self.work
                    .merge(&mut state.comp_uses, &fill_state.comp_uses, mult)?;
                self.work
                    .merge(&mut state.slot_calls, &fill_state.slot_calls, mult)?;
                self.work.charge(fill_state.active_fallbacks.len())?;
                state.active_fallbacks.extend(fill_state.active_fallbacks);
                if collect_owner_cid.is_some() {
                    for mut s in fill_state.slots {
                        s.scale_multiplicity(mult, &mut self.work)?;
                        state.slots.push(s);
                    }
                }
            }
            Ok(callee_slot_calls)
        }

        fn slot_binding(
            &mut self,
            expr: &Expr,
            slot: Option<&'a str>,
            param: &'a str,
            fallback: &'a [Node],
            bindings: &mut Counts,
        ) -> Result<(), Diagnostic> {
            self.work.charge(ast_expr_size(expr))?;
            let mut calls = Counts::new();
            self.expr(expr, false, false, &mut calls);
            if !calls.is_empty() {
                let id = self.slot_graph.insert(
                    SlotCalls::Binding {
                        slot,
                        param,
                        fallback,
                        calls,
                    },
                    &mut self.work,
                )?;
                bindings.insert(id, 1);
            }
            Ok(())
        }

        fn node(
            &mut self,
            node: &'a Node,
            comp_slots: &[Vec<CompSlot<'a>>],
            state: &mut VisitState<'a>,
            collect_owner_cid: Option<usize>,
        ) -> Result<(), Diagnostic> {
            self.work.charge(1)?;
            self.node_visits = self.node_visits.saturating_add(1);
            match node {
                Node::Outlet {
                    bindings, children, ..
                } => {
                    for (p, v) in bindings {
                        self.slot_binding(v, None, &p.name, children, &mut state.slot_calls)?;
                    }
                    self.nodes(children, comp_slots, state, collect_owner_cid)?;
                }
                Node::If {
                    condition, yes, no, ..
                } => {
                    self.expr(condition, false, false, &mut state.fn_calls);
                    self.nodes(yes, comp_slots, state, collect_owner_cid)?;
                    self.nodes(no, comp_slots, state, collect_owner_cid)?;
                }
                Node::Each {
                    items,
                    key,
                    children,
                    ..
                } => {
                    self.expr(items, false, false, &mut state.fn_calls);
                    self.expr(key, false, false, &mut state.fn_calls);
                    self.nodes(children, comp_slots, state, collect_owner_cid)?;
                }
                Node::Element {
                    tag,
                    attributes,
                    children,
                    ..
                } => {
                    self.work.charge(attributes.len())?;
                    if tag == "slot"
                        && let Some(owner_cid) = collect_owner_cid
                    {
                        let slot_name = attributes
                            .iter()
                            .find_map(|attr| match attr {
                                Attribute::Static { name, value, .. } if name == "name" => {
                                    Some(value.as_str())
                                }
                                _ => None,
                            })
                            .unwrap_or("children");
                        let mut binding_calls = Counts::new();
                        for attr in attributes {
                            if let Attribute::Dynamic { name, value, .. } = attr {
                                self.slot_binding(
                                    value,
                                    Some(slot_name),
                                    name,
                                    children,
                                    &mut binding_calls,
                                )?;
                            }
                        }
                        let mut fb_state = VisitState::default();
                        self.nodes(children, comp_slots, &mut fb_state, Some(owner_cid))?;
                        state.slots.push(CompSlot {
                            owner_cid,
                            name: slot_name,
                            multiplicity: 1,
                            binding_calls,
                            fallback_slot_calls: fb_state.slot_calls,
                            fallback_fn_calls: fb_state.fn_calls,
                            fallback_child_uses: fb_state.comp_uses,
                            fallback_active_slots: fb_state.active_fallbacks,
                            nested_slots: fb_state.slots,
                        });
                        return Ok(());
                    }
                    let comp_id = self.comp_index.get(tag.as_str()).copied();
                    let mut prop_calls = Counts::new();
                    if let Some(cid) = comp_id {
                        let entry = state.comp_uses.entry(cid).or_insert(0);
                        *entry = entry.saturating_add(1).min(MAX_CALL_COUNT);
                        self.count_omitted_defaults(cid, attributes, &mut prop_calls)?;
                    }
                    for attr in attributes {
                        match attr {
                            Attribute::Dynamic { name, value, .. } => {
                                if tag == "slot" {
                                    self.slot_binding(
                                        value,
                                        None,
                                        name,
                                        children,
                                        &mut state.slot_calls,
                                    )?;
                                } else if let Some(cid) = comp_id {
                                    self.work.charge(ast_expr_size(value))?;
                                    let mut calls = Counts::new();
                                    self.expr(value, false, false, &mut calls);
                                    if !calls.is_empty() {
                                        let id = self.slot_graph.insert(
                                            SlotCalls::Prop {
                                                component: &self.program.components[cid],
                                                prop: name,
                                                calls,
                                            },
                                            &mut self.work,
                                        )?;
                                        prop_calls.insert(id, 1);
                                    }
                                } else {
                                    self.expr(value, false, false, &mut state.fn_calls);
                                }
                            }
                            Attribute::Event { arguments, .. } => {
                                for a in arguments {
                                    self.expr(a, false, false, &mut state.fn_calls);
                                }
                            }
                            Attribute::Types { .. }
                            | Attribute::Static { .. }
                            | Attribute::Bind { .. } => (),
                        }
                    }
                    if let Some(cid) = comp_id {
                        self.work.charge(children.len())?;
                        for child in children {
                            if let Node::Element {
                                tag,
                                attributes,
                                children,
                                ..
                            } = child
                                && tag == "fill"
                            {
                                self.work
                                    .charge(attributes.len().saturating_add(children.len()))?;
                            }
                        }
                        let fills = super::slots::select_fills(children);
                        let mut callee_calls = self.apply_slots(
                            &comp_slots[cid],
                            &fills,
                            comp_slots,
                            state,
                            collect_owner_cid,
                        )?;
                        self.work.merge(&mut callee_calls, &prop_calls, 1)?;
                        if !callee_calls.is_empty() || !self.slot_graph.components[cid].is_empty() {
                            let id = self.slot_graph.insert(
                                SlotCalls::Mount {
                                    site: node,
                                    component: &self.program.components[cid],
                                    cid,
                                    fills,
                                    children: callee_calls,
                                },
                                &mut self.work,
                            )?;
                            state.slot_calls.insert(id, 1);
                        }
                    } else {
                        self.nodes(children, comp_slots, state, collect_owner_cid)?;
                    }
                }
                Node::Text { value } => {
                    self.expr(value, false, false, &mut state.fn_calls);
                }
            }
            Ok(())
        }
    }

    let n_fns = program.functions.len();
    let mut fn_all_callees = vec![BTreeSet::new(); n_fns];
    for (i, f) in program.functions.iter().enumerate() {
        collect_ast_callees(&f.body, &fn_index, &mut fn_all_callees[i]);
    }

    // Iterative post-order DFS to detect cycles and compute topological order + call_depth.
    let mut state = vec![0_u8; n_fns]; // 0=unvisited, 1=visiting, 2=valid, 3=cyclic
    let mut call_depth = vec![1_usize; n_fns];
    let mut topo = Vec::with_capacity(n_fns);
    for root in 0..n_fns {
        if state[root] != 0 {
            continue;
        }
        let mut stack = vec![(root, false)];
        while let Some((u, done)) = stack.pop() {
            if done {
                let mut cyclic = false;
                let mut max_callee = 0_usize;
                for &v in &fn_all_callees[u] {
                    if state[v] != 2 {
                        cyclic = true;
                        break;
                    }
                    max_callee = max_callee.max(call_depth[v]);
                }
                if cyclic {
                    state[u] = 3;
                } else {
                    state[u] = 2;
                    call_depth[u] = 1 + max_callee;
                    topo.push(u);
                }
                continue;
            }
            if state[u] == 2 || state[u] == 3 {
                continue;
            }
            if state[u] == 1 {
                state[u] = 3;
                continue;
            }
            state[u] = 1;
            stack.push((u, true));
            for &v in fn_all_callees[u].iter().rev() {
                if state[v] == 1 {
                    state[v] = 3;
                } else if state[v] == 0 {
                    stack.push((v, false));
                }
            }
        }
    }

    // Compute which parameters survive in each function's body iteratively in
    // topological call-graph order so both formatting-sensitivity analysis and
    // the size estimator skip discarded arguments passed to inlined helpers
    // (e.g. `first(x, "<long literal>")`).
    fn collect_used_ast_names<'a>(
        e: &'a Expr,
        fn_index: &BTreeMap<&str, usize>,
        param_used: &[Vec<bool>],
        shadowed: &mut BTreeSet<&'a str>,
        out: &mut BTreeSet<&'a str>,
    ) {
        match &e.kind {
            ExprKind::Name(n) => {
                if !shadowed.contains(n.as_str()) {
                    out.insert(n.as_str());
                }
            }
            ExprKind::Call(callee, args) => {
                if let Some(&v) = fn_index.get(callee.as_str()) {
                    for (idx, arg) in args.iter().enumerate() {
                        if param_used[v].get(idx).copied().unwrap_or(true) {
                            collect_used_ast_names(arg, fn_index, param_used, shadowed, out);
                        }
                    }
                } else {
                    for arg in args {
                        collect_used_ast_names(arg, fn_index, param_used, shadowed, out);
                    }
                }
            }
            ExprKind::Transform {
                items,
                binding,
                body,
                ..
            } => {
                collect_used_ast_names(items, fn_index, param_used, shadowed, out);
                let added = shadowed.insert(binding.as_str());
                collect_used_ast_names(body, fn_index, param_used, shadowed, out);
                if added {
                    shadowed.remove(binding.as_str());
                }
            }
            ExprKind::PairTransform {
                items,
                other,
                first,
                second,
                body,
                ..
            } => {
                collect_used_ast_names(items, fn_index, param_used, shadowed, out);
                if let Some(other) = other {
                    collect_used_ast_names(other, fn_index, param_used, shadowed, out);
                }
                let a1 = shadowed.insert(first.as_str());
                let a2 = shadowed.insert(second.as_str());
                collect_used_ast_names(body, fn_index, param_used, shadowed, out);
                if a2 {
                    shadowed.remove(second.as_str());
                }
                if a1 {
                    shadowed.remove(first.as_str());
                }
            }
            ExprKind::Fold {
                items,
                initial,
                accumulator,
                binding,
                body,
            } => {
                collect_used_ast_names(items, fn_index, param_used, shadowed, out);
                collect_used_ast_names(initial, fn_index, param_used, shadowed, out);
                let a1 = shadowed.insert(accumulator.as_str());
                let a2 = shadowed.insert(binding.as_str());
                collect_used_ast_names(body, fn_index, param_used, shadowed, out);
                if a2 {
                    shadowed.remove(binding.as_str());
                }
                if a1 {
                    shadowed.remove(accumulator.as_str());
                }
            }
            ExprKind::Match { value, arms } => {
                collect_used_ast_names(value, fn_index, param_used, shadowed, out);
                for arm in arms {
                    let added = arm.binding.as_deref().is_some_and(|b| shadowed.insert(b));
                    collect_used_ast_names(&arm.body, fn_index, param_used, shadowed, out);
                    if added && let Some(b) = arm.binding.as_deref() {
                        shadowed.remove(b);
                    }
                }
            }
            ExprKind::If(a, b, c) => {
                collect_used_ast_names(a, fn_index, param_used, shadowed, out);
                collect_used_ast_names(b, fn_index, param_used, shadowed, out);
                collect_used_ast_names(c, fn_index, param_used, shadowed, out);
            }
            ExprKind::Binary(_, a, b) | ExprKind::Index(a, b) => {
                collect_used_ast_names(a, fn_index, param_used, shadowed, out);
                collect_used_ast_names(b, fn_index, param_used, shadowed, out);
            }
            ExprKind::Unary(_, a) | ExprKind::Length(a) | ExprKind::Field(a, _) => {
                collect_used_ast_names(a, fn_index, param_used, shadowed, out);
            }
            ExprKind::Variant { value, .. } => {
                if let Some(value) = value {
                    collect_used_ast_names(value, fn_index, param_used, shadowed, out);
                }
            }
            ExprKind::Record(_, fields) | ExprKind::Patch(_, fields) => {
                for (_, v) in fields {
                    collect_used_ast_names(v, fn_index, param_used, shadowed, out);
                }
            }
            ExprKind::List(items)
            | ExprKind::AssociatedCall {
                arguments: items, ..
            } => {
                for item in items {
                    collect_used_ast_names(item, fn_index, param_used, shadowed, out);
                }
            }
            ExprKind::Literal(_) | ExprKind::Data(_, _) => (),
        }
    }
    let mut param_used_ast: Vec<Vec<bool>> = program
        .functions
        .iter()
        .map(|f| vec![true; f.parameters.len()])
        .collect();
    for &fid in &topo {
        let f = &program.functions[fid];
        let mut shadowed = BTreeSet::new();
        let mut used = BTreeSet::new();
        collect_used_ast_names(
            &f.body,
            &fn_index,
            &param_used_ast,
            &mut shadowed,
            &mut used,
        );
        param_used_ast[fid] = f
            .parameters
            .iter()
            .map(|p| used.contains(p.name.as_str()))
            .collect();
    }

    // Compute per-parameter formatting sensitivity iteratively in topological call-graph
    // order (callees before callers) so deep acyclic chains cannot overflow the stack.
    let mut param_feeds_fmt: Vec<Vec<bool>> = program
        .functions
        .iter()
        .map(|f| vec![false; f.parameters.len()])
        .collect();
    for &fid in &topo {
        param_feeds_fmt[fid] = super::resolver::ast_param_feeds_formatting_step(
            program,
            &program.functions[fid],
            &fn_index,
            &param_feeds_fmt,
            &param_used_ast,
        );
    }

    let fn_info = super::resolver::ProgramFunctionInfo {
        summaries: program
            .functions
            .iter()
            .enumerate()
            .map(|(i, f)| {
                let params: Vec<super::resolver::ParamUsage> = (0..f.parameters.len())
                    .map(|p_idx| super::resolver::ParamUsage {
                        runtime_used: param_used_ast[i].get(p_idx).copied().unwrap_or(true),
                        feeds_formatting: param_feeds_fmt[i].get(p_idx).copied().unwrap_or(false),
                    })
                    .collect();
                (f.name.clone(), super::resolver::FunctionSummary { params })
            })
            .collect(),
        format_number_shadowed: program.scalars.contains_key("format_number")
            || program.functions.iter().any(|f| f.name == "format_number"),
    };

    let mut visit_ctx = VisitCtx {
        work: PlannerWork::default(),
        slot_graph: SlotCallGraph {
            nodes: Vec::new(),
            components: Vec::new(),
        },
        program,
        fn_index: &fn_index,
        param_feeds_fmt: &param_feeds_fmt,
        param_used: &param_used_ast,
        comp_index: &comp_index,
        default_calls: Vec::new(),
        skip_discarded: !include_all_roots,
        node_visits: 0,
    };

    let mut fn_non_fold_calls = vec![BTreeMap::new(); n_fns];
    for (i, f) in program.functions.iter().enumerate() {
        visit_ctx.expr(&f.body, false, false, &mut fn_non_fold_calls[i]);
    }

    fn collect_comp_edges(
        nodes: &[Node],
        comp_index: &BTreeMap<&str, usize>,
        out: &mut BTreeSet<usize>,
    ) {
        for node in nodes {
            match node {
                Node::Outlet { children, .. } | Node::Each { children, .. } => {
                    collect_comp_edges(children, comp_index, out);
                }
                Node::If { yes, no, .. } => {
                    collect_comp_edges(yes, comp_index, out);
                    collect_comp_edges(no, comp_index, out);
                }
                Node::Element { tag, children, .. } => {
                    if let Some(&cid) = comp_index.get(tag.as_str()) {
                        out.insert(cid);
                    }
                    collect_comp_edges(children, comp_index, out);
                }
                Node::Text { .. } => (),
            }
        }
    }

    fn ast_expr_size(e: &Expr) -> usize {
        1 + match &e.kind {
            ExprKind::Literal(_) | ExprKind::Name(_) | ExprKind::Data(_, _) => 0,
            ExprKind::Unary(_, a) | ExprKind::Length(a) | ExprKind::Field(a, _) => ast_expr_size(a),
            ExprKind::Binary(_, a, b)
            | ExprKind::Index(a, b)
            | ExprKind::Transform {
                items: a, body: b, ..
            } => ast_expr_size(a) + ast_expr_size(b),
            ExprKind::If(a, b, c)
            | ExprKind::Fold {
                items: a,
                initial: b,
                body: c,
                ..
            } => ast_expr_size(a) + ast_expr_size(b) + ast_expr_size(c),
            ExprKind::PairTransform {
                items, other, body, ..
            } => {
                ast_expr_size(items)
                    + other.as_deref().map_or(0, ast_expr_size)
                    + ast_expr_size(body)
            }
            ExprKind::Variant { value, .. } => value.as_deref().map_or(0, ast_expr_size),
            ExprKind::Record(_, fields) | ExprKind::Patch(_, fields) => {
                fields.iter().map(|(_, v)| ast_expr_size(v)).sum()
            }
            ExprKind::List(items)
            | ExprKind::Call(_, items)
            | ExprKind::AssociatedCall {
                arguments: items, ..
            } => items.iter().map(ast_expr_size).sum(),
            ExprKind::Match { value, arms } => {
                ast_expr_size(value) + arms.iter().map(|a| ast_expr_size(&a.body)).sum::<usize>()
            }
        }
    }

    struct EstCtx<'a> {
        fn_index: &'a BTreeMap<&'a str, usize>,
        param_used: &'a [Vec<bool>],
        shared_ids: &'a BTreeSet<usize>,
        effective_inline_bytes: &'a [usize],
        effective_shared_bytes: &'a [usize],
        params: &'a BTreeSet<&'a str>,
    }

    impl<'a> EstCtx<'a> {
        fn est(
            &self,
            e: &'a Expr,
            seen_params: &mut BTreeSet<&'a str>,
            visits: &mut usize,
        ) -> (usize, usize) {
            *visits = visits.saturating_add(1);
            let add_pair = |(a1, a2): (usize, usize), (b1, b2): (usize, usize)| {
                (a1.saturating_add(b1), a2.saturating_add(b2))
            };
            let add_both =
                |(a1, a2): (usize, usize), k: usize| (a1.saturating_add(k), a2.saturating_add(k));
            let (inline_raw, shared_raw) = match &e.kind {
                ExprKind::Literal(crate::ast::Value::Text(s)) => {
                    let k = s.len().saturating_add(2);
                    (k, k)
                }
                ExprKind::Literal(_) => (4, 4),
                ExprKind::Name(n) => {
                    let shared = n.len().saturating_add(10);
                    let inline = if self.params.contains(n.as_str()) {
                        // The first use of a formal parameter substitutes the actual argument
                        // expression, which is also emitted once at a shared $call site (0 extra
                        // bytes). Subsequent uses reference a Let local (~12 bytes).
                        if seen_params.insert(n.as_str()) {
                            0
                        } else {
                            12
                        }
                    } else {
                        shared
                    };
                    (inline, shared)
                }
                ExprKind::Data(s, f) => {
                    let k = s.len().saturating_add(f.len()).saturating_add(22);
                    (k, k)
                }
                ExprKind::Field(a, f) => {
                    add_both(self.est(a, seen_params, visits), f.len().saturating_add(4))
                }
                ExprKind::Unary(_, a) => add_both(self.est(a, seen_params, visits), 4),
                ExprKind::Length(a) => add_both(self.est(a, seen_params, visits), 8),
                ExprKind::Binary(crate::ast::BinaryOp::Add, a, b) => add_both(
                    add_pair(
                        self.est(a, seen_params, visits),
                        self.est(b, seen_params, visits),
                    ),
                    8,
                ),
                ExprKind::Binary(_, a, b) => add_both(
                    add_pair(
                        self.est(a, seen_params, visits),
                        self.est(b, seen_params, visits),
                    ),
                    6,
                ),
                ExprKind::Index(a, b) => add_both(
                    add_pair(
                        self.est(a, seen_params, visits),
                        self.est(b, seen_params, visits),
                    ),
                    4,
                ),
                ExprKind::If(c, y, n) => add_both(
                    add_pair(
                        add_pair(
                            self.est(c, seen_params, visits),
                            self.est(y, seen_params, visits),
                        ),
                        self.est(n, seen_params, visits),
                    ),
                    6,
                ),
                ExprKind::Record(_, fields) | ExprKind::Patch(_, fields) => {
                    fields.iter().fold((12_usize, 12_usize), |acc, (k, v)| {
                        add_pair(
                            add_both(acc, k.len().saturating_add(4)),
                            self.est(v, seen_params, visits),
                        )
                    })
                }
                ExprKind::List(items) => items.iter().fold((10_usize, 10_usize), |acc, v| {
                    add_pair(add_both(acc, 1), self.est(v, seen_params, visits))
                }),
                ExprKind::Variant { variant, value, .. } => add_both(
                    value
                        .as_deref()
                        .map_or((0, 0), |v| self.est(v, seen_params, visits)),
                    variant.len().saturating_add(26),
                ),
                ExprKind::AssociatedCall {
                    method, arguments, ..
                } => {
                    let args_bytes = arguments.iter().fold((0_usize, 0_usize), |acc, a| {
                        add_pair(add_both(acc, 1), self.est(a, seen_params, visits))
                    });
                    add_both(args_bytes, 20_usize.saturating_add(method.len()))
                }
                ExprKind::Match { value, arms } => {
                    let base = add_both(self.est(value, seen_params, visits), 32);
                    arms.iter().fold(base, |acc, arm| {
                        add_pair(add_both(acc, 24), self.est(&arm.body, seen_params, visits))
                    })
                }
                ExprKind::Transform { items, body, .. } => add_both(
                    add_pair(
                        self.est(items, seen_params, visits),
                        self.est(body, seen_params, visits),
                    ),
                    80,
                ),
                ExprKind::PairTransform {
                    items, other, body, ..
                } => add_both(
                    add_pair(
                        add_pair(
                            self.est(items, seen_params, visits),
                            other
                                .as_deref()
                                .map_or((0, 0), |o| self.est(o, seen_params, visits)),
                        ),
                        self.est(body, seen_params, visits),
                    ),
                    160,
                ),
                ExprKind::Fold {
                    items,
                    initial,
                    body,
                    ..
                } => add_both(
                    add_pair(
                        add_pair(
                            self.est(items, seen_params, visits),
                            self.est(initial, seen_params, visits),
                        ),
                        self.est(body, seen_params, visits),
                    ),
                    280,
                ),
                ExprKind::Call(callee, args) => {
                    if let Some(&v) = self.fn_index.get(callee.as_str()) {
                        let shared = self.shared_ids.contains(&v);
                        let args_bytes =
                            args.iter()
                                .enumerate()
                                .fold((0_usize, 0_usize), |acc, (i, a)| {
                                    if self.param_used[v].get(i).copied().unwrap_or(true) {
                                        let sep = usize::from(shared);
                                        add_pair(
                                            add_both(acc, sep),
                                            self.est(a, seen_params, visits),
                                        )
                                    } else {
                                        acc
                                    }
                                });
                        if shared {
                            add_both(args_bytes, 14_usize.saturating_add(callee.len()))
                        } else {
                            (
                                self.effective_inline_bytes[v].saturating_add(args_bytes.0),
                                self.effective_shared_bytes[v].saturating_add(args_bytes.1),
                            )
                        }
                    } else {
                        let args_bytes = args.iter().fold((0_usize, 0_usize), |acc, a| {
                            add_pair(add_both(acc, 1), self.est(a, seen_params, visits))
                        });
                        add_both(args_bytes, 20_usize.saturating_add(callee.len()))
                    }
                }
            };
            (inline_raw.min(MAX_EST_BYTES), shared_raw.min(MAX_EST_BYTES))
        }
    }

    let fn_eligible_callees: Vec<BTreeSet<usize>> = fn_non_fold_calls
        .iter()
        .map(|calls| calls.keys().copied().collect())
        .collect();

    let eligible_base: Vec<bool> = (0..n_fns)
        .map(|i| {
            let f = &program.functions[i];
            let mut visited_fmt = BTreeSet::from([f.name.clone()]);
            state[i] == 2
                && call_depth[i] <= crate::limits::function_depth()
                && f.type_parameters.is_empty()
                && !super::resolver::type_contains_ref_or_anchor(program, &f.result)
                && !super::resolver::type_contains_formatting_option(program, &f.result)
                && f.parameters.iter().all(|p| {
                    !super::resolver::type_contains_ref_or_anchor(program, &p.ty)
                        && !super::resolver::type_contains_formatting_option(program, &p.ty)
                        && super::resolver::count_parameter_uses(&f.body, &p.name) >= 1
                })
                && !ast_calls_anchor_builtin(&f.body)
                && !super::resolver::ast_calls_formatting(program, &f.body, &mut visited_fmt)
        })
        .collect();

    if include_all_roots {
        // Compile-only sharing for checking all declared functions (including unused
        // diamond call graphs) without polluting emitted component or actor IR.
        let mut fn_counts = vec![0_usize; n_fns];
        for &fid in topo.iter().rev() {
            let mult = fn_counts[fid].max(1);
            for (&callee, &count) in &fn_non_fold_calls[fid] {
                fn_counts[callee] = fn_counts[callee]
                    .saturating_add(mult.saturating_mul(count))
                    .min(MAX_CALL_COUNT);
            }
        }
        let order = topo
            .into_iter()
            .filter_map(|i| {
                let f = &program.functions[i];
                let nontrivial = !fn_all_callees[i].is_empty() || ast_expr_size(&f.body) >= 4;
                (eligible_base[i] && nontrivial && fn_counts[i] >= 2).then_some((i, call_depth[i]))
            })
            .collect();
        let planner_node_visits = visit_ctx.node_visits;
        drop(visit_ctx);
        return Ok(LiveSharedPlan {
            component_work: Vec::new(),
            actor_work: Vec::new(),
            order,
            per_actor: vec![BTreeSet::new(); program.actors.len()],
            live_components: BTreeSet::new(),
            active_components: BTreeSet::new(),
            active_slot_fallbacks: BTreeSet::new(),
            fn_eligible_callees,
            fn_info,
            estimator_visits: 0,
            planner_node_visits,
            prop_fmt_visits: 0,
        });
    }

    let n_comps = program.components.len();
    visit_ctx
        .slot_graph
        .components
        .resize_with(n_comps, Counts::new);
    visit_ctx.default_calls.resize_with(n_comps, Vec::new);
    let mut component_work = vec![0; n_comps];
    let mut comp_edges = vec![BTreeSet::new(); n_comps];
    for (i, c) in program.components.iter().enumerate() {
        collect_comp_edges(&c.view, &comp_index, &mut comp_edges[i]);
    }

    let mut comp_state = vec![0_u8; n_comps];
    let mut comp_topo = Vec::with_capacity(n_comps);
    for root in 0..n_comps {
        if comp_state[root] != 0 {
            continue;
        }
        let mut stack = vec![(root, false)];
        while let Some((u, done)) = stack.pop() {
            if done {
                if comp_edges[u].iter().all(|&v| comp_state[v] == 2) {
                    comp_state[u] = 2;
                    comp_topo.push(u);
                } else {
                    comp_state[u] = 3;
                }
                continue;
            }
            if comp_state[u] >= 2 {
                continue;
            }
            if comp_state[u] == 1 {
                comp_state[u] = 3;
                continue;
            }
            comp_state[u] = 1;
            stack.push((u, true));
            for &v in comp_edges[u].iter().rev() {
                if comp_state[v] == 1 {
                    comp_state[v] = 3;
                } else if comp_state[v] == 0 {
                    stack.push((v, false));
                }
            }
        }
    }

    let mut comp_fn_calls = vec![BTreeMap::new(); n_comps];
    let mut comp_child_uses = vec![BTreeMap::new(); n_comps];
    let mut comp_active_fallbacks = vec![BTreeSet::new(); n_comps];
    let mut comp_slots: Vec<Vec<CompSlot<'_>>> = (0..n_comps).map(|_| Vec::new()).collect();
    for &i in &comp_topo {
        let c = &program.components[i];
        visit_ctx.work.start(c.span);
        visit_ctx.work.charge(c.defaults.len())?;
        let mut defaults = Vec::new();
        for (prop, expr) in &c.defaults {
            visit_ctx.work.charge(ast_expr_size(expr))?;
            let mut calls = BTreeMap::new();
            visit_ctx.expr(expr, false, false, &mut calls);
            if !calls.is_empty() {
                let id = visit_ctx.slot_graph.insert(
                    SlotCalls::Prop {
                        component: c,
                        prop,
                        calls,
                    },
                    &mut visit_ctx.work,
                )?;
                defaults.push((prop.as_str(), id));
            }
        }
        visit_ctx.default_calls[i] = defaults;
        let mut comp_state = VisitState::default();
        for action in &c.actions {
            visit_ctx.statements(&action.body, &mut comp_state.fn_calls);
        }
        visit_ctx.nodes(&c.view, &comp_slots, &mut comp_state, Some(i))?;
        component_work[i] = visit_ctx.work.owner;
        comp_fn_calls[i] = comp_state.fn_calls;
        comp_child_uses[i] = comp_state.comp_uses;
        comp_active_fallbacks[i] = comp_state.active_fallbacks;
        comp_slots[i] = comp_state.slots;
        visit_ctx.slot_graph.components[i] = comp_state.slot_calls;
    }

    let mut per_actor = Vec::with_capacity(program.actors.len());
    let mut live_union = BTreeSet::new();
    let mut active_components = BTreeSet::new();
    let mut active_slot_fallbacks = BTreeSet::new();
    // Compute serialized component reachability from actors independently of
    // bundle-savings call counts so a mounted component's serialized fallback
    // children are never pruned out from under it.
    let mut live_components = BTreeSet::new();
    {
        let mut queue = Vec::new();
        for actor in &program.actors {
            let mut roots = BTreeSet::new();
            for view in actor.all_views() {
                collect_comp_edges(view, &comp_index, &mut roots);
            }
            for cid in roots {
                if live_components.insert(cid) {
                    queue.push(cid);
                }
            }
        }
        while let Some(cid) = queue.pop() {
            for &child in &comp_edges[cid] {
                if live_components.insert(child) {
                    queue.push(child);
                }
            }
        }
    }
    let mut estimator_visits = 0_usize;

    let fn_overhead = |fid: usize| -> (usize, usize) {
        let f = &program.functions[fid];
        let mut kept_count = 0_usize;
        let mut kept_param_bytes = 0_usize;
        for (i, p) in f.parameters.iter().enumerate() {
            if param_used_ast[fid].get(i).copied().unwrap_or(true) {
                kept_count += 1;
                kept_param_bytes = kept_param_bytes.saturating_add(p.name.len() + 9);
            }
        }
        let entry_overhead = 42_usize
            .saturating_add(f.name.len())
            .saturating_add(kept_param_bytes);
        let call_site_overhead = 14_usize
            .saturating_add(f.name.len())
            .saturating_add(kept_count);
        (entry_overhead, call_site_overhead)
    };

    let mut prop_fmt_visits = 0_usize;
    let mut actor_work = Vec::with_capacity(program.actors.len());
    let template_query_count = visit_ctx.slot_graph.nodes.len();
    for actor in &program.actors {
        visit_ctx.work.start(actor.span);
        let mut actor_state = VisitState::default();
        for use_ in &actor.behavior_uses {
            for arg in &use_.arguments {
                visit_ctx.expr(arg, false, false, &mut actor_state.fn_calls);
            }
        }
        for d in &actor.derived {
            visit_ctx.expr(&d.value, false, false, &mut actor_state.fn_calls);
        }
        for r in &actor.resources {
            visit_ctx.expr(&r.argument, false, false, &mut actor_state.fn_calls);
            for opt in [&r.when, &r.watch].into_iter().flatten() {
                visit_ctx.expr(opt, false, false, &mut actor_state.fn_calls);
            }
        }
        for i in &actor.interactions {
            if let Some((_, _, accept)) = &i.accept {
                visit_ctx.expr(accept, false, false, &mut actor_state.fn_calls);
            }
        }
        for a in &actor.actions {
            visit_ctx.statements(&a.body, &mut actor_state.fn_calls);
        }
        for view in actor.all_views() {
            visit_ctx.nodes(view, &comp_slots, &mut actor_state, None)?;
        }
        if !actor_state.slot_calls.is_empty() {
            let mut fmt = super::resolver::PropFmtCtx::with_work_limit(
                program,
                Some(&fn_info),
                visit_ctx.work.remaining(),
            );
            let conditional_calls = visit_ctx
                .slot_graph
                .resolve(
                    &actor_state.slot_calls,
                    &mut fmt,
                    &mut visit_ctx.node_visits,
                )
                .map_err(|error| error.with_fallback_span(actor.span))?;
            prop_fmt_visits = prop_fmt_visits.saturating_add(fmt.visits);
            visit_ctx.work.charge(fmt.work())?;
            visit_ctx
                .work
                .merge(&mut actor_state.fn_calls, &conditional_calls, 1)?;
        }
        visit_ctx.slot_graph.nodes.truncate(template_query_count);
        visit_ctx.work.charge(actor_state.active_fallbacks.len())?;
        active_slot_fallbacks.extend(actor_state.active_fallbacks);

        if actor_state.fn_calls.is_empty() && actor_state.comp_uses.is_empty() {
            actor_work.push(visit_ctx.work.owner);
            per_actor.push(BTreeSet::new());
            continue;
        }

        let mut comp_counts = vec![0_usize; n_comps];
        for (cid, count) in actor_state.comp_uses {
            comp_counts[cid] = comp_counts[cid].saturating_add(count).min(MAX_CALL_COUNT);
        }
        let mut direct_fn_counts = vec![0_usize; n_fns];
        for (fid, count) in actor_state.fn_calls {
            direct_fn_counts[fid] = direct_fn_counts[fid]
                .saturating_add(count)
                .min(MAX_CALL_COUNT);
        }

        for &cid in comp_topo.iter().rev() {
            let mult = comp_counts[cid];
            if mult == 0 {
                continue;
            }
            visit_ctx.work.charge(
                comp_active_fallbacks[cid]
                    .len()
                    .saturating_add(comp_child_uses[cid].len())
                    .saturating_add(comp_fn_calls[cid].len()),
            )?;
            active_components.insert(cid);
            active_slot_fallbacks.extend(comp_active_fallbacks[cid].iter().copied());
            for (&child_c, &count) in &comp_child_uses[cid] {
                comp_counts[child_c] = comp_counts[child_c]
                    .saturating_add(mult.saturating_mul(count))
                    .min(MAX_CALL_COUNT);
            }
            for (&fid, &count) in &comp_fn_calls[cid] {
                direct_fn_counts[fid] = direct_fn_counts[fid]
                    .saturating_add(mult.saturating_mul(count))
                    .min(MAX_CALL_COUNT);
            }
        }
        actor_work.push(visit_ctx.work.owner);

        let mut reachable = vec![false; n_fns];
        let mut expanded_counts = direct_fn_counts.clone();
        for &fid in topo.iter().rev() {
            if direct_fn_counts[fid] > 0 {
                reachable[fid] = true;
            }
            if reachable[fid] {
                for &callee in &fn_all_callees[fid] {
                    reachable[callee] = true;
                }
            }
            let mult = expanded_counts[fid];
            if mult == 0 {
                continue;
            }
            for (&callee, &count) in &fn_non_fold_calls[fid] {
                expanded_counts[callee] = expanded_counts[callee]
                    .saturating_add(mult.saturating_mul(count))
                    .min(MAX_CALL_COUNT);
            }
        }

        if !reachable.iter().any(|&r| r) {
            per_actor.push(BTreeSet::new());
            continue;
        }

        let mut actor_shared_ids = BTreeSet::new();
        let mut effective_inline_bytes = vec![0_usize; n_fns];
        let mut effective_shared_bytes = vec![0_usize; n_fns];
        for &fid in &topo {
            if !reachable[fid] {
                continue;
            }
            let f = &program.functions[fid];
            let params: BTreeSet<&str> = f.parameters.iter().map(|p| p.name.as_str()).collect();
            let mut seen_params = BTreeSet::new();
            let (inline_bytes, shared_bytes) = EstCtx {
                fn_index: &fn_index,
                param_used: &param_used_ast,
                shared_ids: &actor_shared_ids,
                effective_inline_bytes: &effective_inline_bytes,
                effective_shared_bytes: &effective_shared_bytes,
                params: &params,
            }
            .est(&f.body, &mut seen_params, &mut estimator_visits);
            effective_inline_bytes[fid] = inline_bytes;
            effective_shared_bytes[fid] = shared_bytes;
            let calls = expanded_counts[fid];
            if !eligible_base[fid] || calls < 2 {
                continue;
            }
            let (entry_overhead, call_site_overhead) = fn_overhead(fid);
            let inline_cost = calls.saturating_mul(inline_bytes);
            let shared_cost = entry_overhead
                .saturating_add(shared_bytes)
                .saturating_add(calls.saturating_mul(call_site_overhead));
            if inline_cost > shared_cost {
                actor_shared_ids.insert(fid);
            }
        }

        // Reassess candidate shared functions using the call sites that actually survive
        // once callers are shared (a shared caller emits its body once rather than per call).
        let mut surviving_calls = vec![0_usize; n_fns];
        while !actor_shared_ids.is_empty() {
            surviving_calls.clone_from(&direct_fn_counts);
            for &fid in topo.iter().rev() {
                let mult = if actor_shared_ids.contains(&fid) {
                    1
                } else {
                    surviving_calls[fid]
                };
                if mult == 0 {
                    continue;
                }
                for (&callee, &count) in &fn_non_fold_calls[fid] {
                    surviving_calls[callee] = surviving_calls[callee]
                        .saturating_add(mult.saturating_mul(count))
                        .min(MAX_CALL_COUNT);
                }
            }
            let mut changed = false;
            for &fid in &topo {
                if !reachable[fid] {
                    continue;
                }
                let f = &program.functions[fid];
                let params: BTreeSet<&str> = f.parameters.iter().map(|p| p.name.as_str()).collect();
                let mut seen_params = BTreeSet::new();
                let (inline_bytes, shared_bytes) = EstCtx {
                    fn_index: &fn_index,
                    param_used: &param_used_ast,
                    shared_ids: &actor_shared_ids,
                    effective_inline_bytes: &effective_inline_bytes,
                    effective_shared_bytes: &effective_shared_bytes,
                    params: &params,
                }
                .est(&f.body, &mut seen_params, &mut estimator_visits);
                effective_inline_bytes[fid] = inline_bytes;
                effective_shared_bytes[fid] = shared_bytes;
                if !actor_shared_ids.contains(&fid) {
                    continue;
                }
                let calls = surviving_calls[fid];
                let (entry_overhead, call_site_overhead) = fn_overhead(fid);
                let inline_cost = calls.saturating_mul(inline_bytes);
                let shared_cost = entry_overhead
                    .saturating_add(shared_bytes)
                    .saturating_add(calls.saturating_mul(call_site_overhead));
                if calls < 2 || inline_cost <= shared_cost {
                    actor_shared_ids.remove(&fid);
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }

        let mut actor_total_savings = 0_usize;
        for &fid in &actor_shared_ids {
            let calls = surviving_calls[fid];
            let inline_bytes = effective_inline_bytes[fid];
            let shared_bytes = effective_shared_bytes[fid];
            let (entry_overhead, call_site_overhead) = fn_overhead(fid);
            let inline_cost = calls.saturating_mul(inline_bytes);
            let shared_cost = entry_overhead
                .saturating_add(shared_bytes)
                .saturating_add(calls.saturating_mul(call_site_overhead));
            actor_total_savings =
                actor_total_savings.saturating_add(inline_cost.saturating_sub(shared_cost));
        }

        if actor_total_savings > ACTOR_WRAPPER_BYTES {
            let names: BTreeSet<String> = actor_shared_ids
                .iter()
                .map(|&fid| program.functions[fid].name.clone())
                .collect();
            live_union.extend(actor_shared_ids);
            per_actor.push(names);
        } else {
            per_actor.push(BTreeSet::new());
        }
    }

    let planner_node_visits = visit_ctx.node_visits;
    drop(visit_ctx);
    let order = topo
        .into_iter()
        .filter(|i| live_union.contains(i))
        .map(|i| (i, call_depth[i]))
        .collect();
    Ok(LiveSharedPlan {
        component_work,
        actor_work,
        order,
        per_actor,
        live_components,
        active_components,
        active_slot_fallbacks: active_slot_fallbacks
            .into_iter()
            .map(|(id, name)| (id, name.to_owned()))
            .collect(),
        fn_eligible_callees,
        fn_info,
        estimator_visits,
        planner_node_visits,
        prop_fmt_visits,
    })
}

pub(super) type PrecheckedEntry = (
    Result<(), Diagnostic>,
    super::resolver::WorkBudget,
    Vec<Diagnostic>,
    bool,
);

#[allow(clippy::too_many_arguments)]
pub(super) fn precheck_shared_function(
    program: &Program,
    idx: usize,
    call_depth: usize,
    ir_name: Option<String>,
    policy: &super::authority::Authority<'_>,
    target: &'static super::target::Target,
    existing: &BTreeMap<String, std::sync::Arc<super::resolver::SharedFunction>>,
    compile_fallback: Option<&BTreeMap<String, std::sync::Arc<super::resolver::SharedFunction>>>,
    fn_info: Option<&super::resolver::ProgramFunctionInfo>,
) -> Option<(super::resolver::SharedFunction, PrecheckedEntry)> {
    let f = &program.functions[idx];
    let base = crate::ir::Resolver::in_environment(
        program,
        super::environment::Environment::function(f),
        policy,
        target,
    )
    .ok()?;
    let mut resolver = base.with_shared_functions(existing);
    if let Some(fallback) = compile_fallback {
        resolver = resolver.with_compile_shared_functions(fallback);
    }
    if let Some(info) = fn_info {
        resolver = resolver.with_function_info(info);
    }
    for parameter in &f.parameters {
        resolver.locals.insert(
            parameter.name.clone(),
            crate::actions::local(
                &parameter.name,
                parameter.ty.clone(),
                format!("parameter:{}", parameter.name),
                parameter.span,
            ),
        );
    }
    resolver.function_stack.push(f.name.clone());
    let mut body = resolver.expression_expected(&f.body, &f.result).ok()?;
    if !crate::types::assignable(&body.ty, &f.result) {
        return None;
    }
    let mut param_used = Vec::with_capacity(f.parameters.len());
    let mut param_control = Vec::with_capacity(f.parameters.len());
    let mut ir_parameters = Vec::with_capacity(f.parameters.len());
    let mut param_eval_depth = Vec::with_capacity(f.parameters.len());
    for p in &f.parameters {
        if let Some(dep) = body.dependencies.remove(&format!("parameter:{}", p.name)) {
            param_used.push(true);
            param_control.push(dep.control);
            ir_parameters.push(p.clone());
            param_eval_depth.push(super::resolver::compute_param_eval_depth(
                &body, &p.name, existing,
            ));
        } else {
            param_used.push(false);
            param_control.push(false);
        }
    }
    let base_eval_depth = body.evaluation_depth as usize;
    body.ty = f.result.clone();
    let emitted_name = ir_name.unwrap_or_else(|| f.name.clone());
    let shared = super::resolver::SharedFunction {
        emitted_name: emitted_name.clone(),
        ir: std::sync::Arc::new(crate::ir::Function {
            span: f.span,
            name: emitted_name,
            parameters: ir_parameters,
            result: f.result.clone(),
            body,
        }),
        param_used,
        param_control,
        base_eval_depth,
        param_eval_depth,
        call_depth,
        collection_feature: resolver.collection_feature,
        has_default_match: resolver.has_default_match,
    };
    let mut fn_budget = super::resolver::WorkBudget::default();
    let budget_res = fn_budget.retain(&resolver);
    let fn_warnings = resolver.warnings;
    let fn_default_match = resolver.has_default_match;
    Some((
        shared,
        (budget_res, fn_budget, fn_warnings, fn_default_match),
    ))
}

fn component_references_dropped_scope(
    nodes: &[crate::ir::Node],
    dropped: &BTreeSet<usize>,
) -> bool {
    use crate::ir::Node as N;
    nodes.iter().any(|n| match n {
        N::Scope {
            definition,
            children,
            ..
        } => {
            dropped.contains(&definition.0) || component_references_dropped_scope(children, dropped)
        }
        N::Element { children, .. } | N::Each { children, .. } | N::Fragment { children, .. } => {
            component_references_dropped_scope(children, dropped)
        }
        N::If { yes, no, .. } => {
            component_references_dropped_scope(yes, dropped)
                || component_references_dropped_scope(no, dropped)
        }
        N::Slot { fallback, .. } => component_references_dropped_scope(fallback, dropped),
        N::Text { .. } | N::Host { .. } => false,
    })
}

fn component_has_non_live_user_call(
    component: &crate::ir::Component,
    live_shared_functions: &BTreeMap<String, std::sync::Arc<super::resolver::SharedFunction>>,
) -> bool {
    let mut used = BTreeSet::new();
    for a in &component.actions {
        ir_stmt_user_calls(&a.body, &mut used);
    }
    ir_node_user_calls(&component.view, &mut used);
    used.iter()
        .any(|name| !live_shared_functions.contains_key(*name))
}

fn ir_expr_user_calls<'a>(e: &'a crate::ir::Expr, out: &mut BTreeSet<&'a str>) {
    use crate::ir::ExprKind as K;
    match &e.kind {
        K::UserCall { name, arguments } => {
            out.insert(name.as_str());
            for a in arguments {
                ir_expr_user_calls(a, out);
            }
        }
        K::Let { bindings, body } => {
            for (_, v) in bindings {
                ir_expr_user_calls(v, out);
            }
            ir_expr_user_calls(body, out);
        }
        K::PairTransform {
            items, other, body, ..
        } => {
            ir_expr_user_calls(items, out);
            if let Some(other) = other {
                ir_expr_user_calls(other, out);
            }
            ir_expr_user_calls(body, out);
        }
        K::Fold {
            items,
            initial,
            body,
            ..
        } => {
            ir_expr_user_calls(items, out);
            ir_expr_user_calls(initial, out);
            ir_expr_user_calls(body, out);
        }
        K::Reference { owner, key, .. } => {
            for sub in [owner.as_deref(), key.as_deref()].into_iter().flatten() {
                ir_expr_user_calls(sub, out);
            }
        }
        K::Transform { items, body, .. } | K::Binary(_, items, body) => {
            ir_expr_user_calls(items, out);
            ir_expr_user_calls(body, out);
        }
        K::Match { value, arms } => {
            ir_expr_user_calls(value, out);
            for arm in arms {
                ir_expr_user_calls(&arm.body, out);
            }
        }
        K::Unary(_, a) | K::Length(a) | K::Field(a, _) => ir_expr_user_calls(a, out),
        K::If(a, b, c) => {
            ir_expr_user_calls(a, out);
            ir_expr_user_calls(b, out);
            ir_expr_user_calls(c, out);
        }
        K::Record(fields) => {
            for (_, v) in fields {
                ir_expr_user_calls(v, out);
            }
        }
        K::List(items) | K::Call(_, items) => {
            for v in items {
                ir_expr_user_calls(v, out);
            }
        }
        K::Literal(_) | K::Source(_) | K::Derived { .. } => (),
    }
}

fn ir_stmt_user_calls<'a>(stmts: &'a [crate::ir::Statement], out: &mut BTreeSet<&'a str>) {
    use crate::ir::Statement as S;
    for s in stmts {
        match s {
            S::Emit {
                argument,
                arguments,
                ..
            } => {
                ir_expr_user_calls(argument, out);
                for a in arguments {
                    ir_expr_user_calls(a, out);
                }
            }
            S::For { items, body, .. } => {
                ir_expr_user_calls(items, out);
                ir_stmt_user_calls(body, out);
            }
            S::ResourceCommand { key: Some(key), .. } => ir_expr_user_calls(key, out),
            S::ResourceCommand { key: None, .. }
            | S::Refresh(_, _)
            | S::Cancel(_, _)
            | S::CancelAction(_, _) => (),
            S::Invalidate { predicate, .. } => ir_expr_user_calls(predicate, out),
            S::InvokeUpdate { current, value, .. } | S::Update { current, value, .. } => {
                ir_expr_user_calls(current, out);
                ir_expr_user_calls(value, out);
            }
            S::Set { value, .. }
            | S::Invoke {
                argument: value, ..
            }
            | S::Await {
                argument: value, ..
            } => ir_expr_user_calls(value, out),
            S::Match { value, arms, .. } => {
                ir_expr_user_calls(value, out);
                for arm in arms {
                    ir_stmt_user_calls(&arm.body, out);
                }
            }
            S::If {
                condition, yes, no, ..
            } => {
                ir_expr_user_calls(condition, out);
                ir_stmt_user_calls(yes, out);
                ir_stmt_user_calls(no, out);
            }
        }
    }
}

fn ir_node_user_calls<'a>(nodes: &'a [crate::ir::Node], out: &mut BTreeSet<&'a str>) {
    use crate::ir::Node as N;
    for n in nodes {
        match n {
            N::Fragment { children, .. } => ir_node_user_calls(children, out),
            N::Host {
                argument,
                event,
                reference,
                ..
            } => {
                ir_expr_user_calls(argument, out);
                if let Some(a) = &event.activation {
                    ir_expr_user_calls(&a.argument, out);
                }
                if let Some(p) = &event.policy {
                    for e in p.iter() {
                        ir_expr_user_calls(e, out);
                    }
                }
                for a in &event.arguments {
                    ir_expr_user_calls(a, out);
                }
                if let Some(r) = reference {
                    ir_expr_user_calls(r, out);
                }
            }
            N::Slot {
                arguments,
                fallback,
                ..
            } => {
                for v in arguments.values() {
                    ir_expr_user_calls(v, out);
                }
                ir_node_user_calls(fallback, out);
            }
            N::Scope {
                props,
                reference_aliases,
                children,
                ..
            } => {
                for v in props.values() {
                    ir_expr_user_calls(v, out);
                }
                for alias in reference_aliases {
                    ir_expr_user_calls(&alias.consumer, out);
                    ir_expr_user_calls(&alias.exported, out);
                }
                ir_node_user_calls(children, out);
            }
            N::If {
                condition, yes, no, ..
            } => {
                ir_expr_user_calls(condition, out);
                ir_node_user_calls(yes, out);
                ir_node_user_calls(no, out);
            }
            N::Each {
                items,
                key,
                children,
                ..
            } => {
                ir_expr_user_calls(items, out);
                ir_expr_user_calls(key, out);
                ir_node_user_calls(children, out);
            }
            N::Text { value } => ir_expr_user_calls(value, out),
            N::Element {
                binding,
                events,
                dynamic,
                children,
                ..
            } => {
                if let Some(b) = binding {
                    ir_expr_user_calls(&b.value, out);
                }
                for ev in events.values() {
                    if let Some(a) = &ev.activation {
                        ir_expr_user_calls(&a.argument, out);
                    }
                    if let Some(p) = &ev.policy {
                        for e in p.iter() {
                            ir_expr_user_calls(e, out);
                        }
                    }
                    for a in &ev.arguments {
                        ir_expr_user_calls(a, out);
                    }
                }
                for v in dynamic.values() {
                    ir_expr_user_calls(v, out);
                }
                ir_node_user_calls(children, out);
            }
        }
    }
}

fn retain_reachable_shared_functions(
    live_variants: Vec<std::sync::Arc<super::resolver::SharedFunction>>,
    compile_shared: BTreeMap<String, std::sync::Arc<super::resolver::SharedFunction>>,
    components: &[crate::ir::Component],
    actors: &[crate::ir::Actor],
) -> Vec<crate::ir::Function> {
    if live_variants.is_empty() && compile_shared.is_empty() {
        return Vec::new();
    }
    let mut used: BTreeSet<String> = BTreeSet::new();
    {
        let mut used_refs: BTreeSet<&str> = BTreeSet::new();
        for c in components {
            for a in &c.actions {
                ir_stmt_user_calls(&a.body, &mut used_refs);
            }
            ir_node_user_calls(&c.view, &mut used_refs);
        }
        for a in actors {
            for d in &a.derived {
                ir_expr_user_calls(&d.value, &mut used_refs);
            }
            for i in &a.interactions {
                ir_expr_user_calls(&i.accept, &mut used_refs);
                for arg in &i.arguments {
                    ir_expr_user_calls(arg, &mut used_refs);
                }
            }
            for r in &a.resources {
                ir_expr_user_calls(&r.argument, &mut used_refs);
                for opt in [&r.when, &r.watch].into_iter().flatten() {
                    ir_expr_user_calls(opt, &mut used_refs);
                }
            }
            for act in &a.actions {
                ir_stmt_user_calls(&act.body, &mut used_refs);
            }
            for view in a.all_views() {
                ir_node_user_calls(view, &mut used_refs);
            }
        }
        let live_names: BTreeSet<&str> = live_variants
            .iter()
            .map(|shared| shared.emitted_name.as_str())
            .collect();
        // Propagate reachability through live variants and any compile-only variants
        // referenced by retained mounted components (e.g. replaced slot fallbacks).
        loop {
            let before = used_refs.len();
            for shared in live_variants.iter().rev() {
                if used_refs.contains(shared.emitted_name.as_str()) {
                    ir_expr_user_calls(&shared.ir.body, &mut used_refs);
                }
            }
            for shared in compile_shared.values() {
                let name = shared.emitted_name.as_str();
                if !live_names.contains(name) && used_refs.contains(name) {
                    ir_expr_user_calls(&shared.ir.body, &mut used_refs);
                }
            }
            if used_refs.len() == before {
                break;
            }
        }
        used.extend(used_refs.into_iter().map(str::to_owned));
    }
    let live_names: BTreeSet<String> = live_variants
        .iter()
        .map(|shared| shared.emitted_name.clone())
        .collect();
    let take_fn = |shared: std::sync::Arc<super::resolver::SharedFunction>| -> crate::ir::Function {
        match std::sync::Arc::try_unwrap(shared) {
            Ok(owned) => {
                let mut f =
                    std::sync::Arc::try_unwrap(owned.ir).unwrap_or_else(|arc| (*arc).clone());
                f.name = owned.emitted_name;
                f
            }
            Err(shared) => {
                let mut f = (*shared.ir).clone();
                f.name = shared.emitted_name.clone();
                f
            }
        }
    };
    let mut out: Vec<crate::ir::Function> = live_variants
        .into_iter()
        .filter(|shared| used.contains(&shared.emitted_name))
        .map(take_fn)
        .collect();
    for shared in compile_shared.into_values() {
        if !live_names.contains(&shared.emitted_name) && used.contains(&shared.emitted_name) {
            out.push(take_fn(shared));
        }
    }
    out
}

fn collect_ir_scope_definitions(nodes: &[crate::ir::Node], out: &mut BTreeSet<usize>) {
    use crate::ir::Node as N;
    for n in nodes {
        match n {
            N::Scope {
                definition,
                children,
                ..
            } => {
                out.insert(definition.0);
                collect_ir_scope_definitions(children, out);
            }
            N::Element { children, .. }
            | N::Each { children, .. }
            | N::Fragment { children, .. } => collect_ir_scope_definitions(children, out),
            N::If { yes, no, .. } => {
                collect_ir_scope_definitions(yes, out);
                collect_ir_scope_definitions(no, out);
            }
            N::Slot { fallback, .. } => collect_ir_scope_definitions(fallback, out),
            N::Text { .. } | N::Host { .. } => (),
        }
    }
}

fn verify_ir_references(ir: &crate::ir::Program) -> Result<(), Diagnostic> {
    let defined_components: BTreeSet<usize> = ir.components.iter().map(|c| c.id.0).collect();
    let defined_functions: BTreeSet<&str> = ir.functions.iter().map(|f| f.name.as_str()).collect();
    let mut referenced_scopes = BTreeSet::new();
    let mut referenced_calls: BTreeSet<&str> = BTreeSet::new();

    for c in &ir.components {
        collect_ir_scope_definitions(&c.view, &mut referenced_scopes);
        for a in &c.actions {
            ir_stmt_user_calls(&a.body, &mut referenced_calls);
        }
        ir_node_user_calls(&c.view, &mut referenced_calls);
    }
    for a in &ir.actors {
        for view in a.all_views() {
            collect_ir_scope_definitions(view, &mut referenced_scopes);
        }
        for d in &a.derived {
            ir_expr_user_calls(&d.value, &mut referenced_calls);
        }
        for i in &a.interactions {
            ir_expr_user_calls(&i.accept, &mut referenced_calls);
            for arg in &i.arguments {
                ir_expr_user_calls(arg, &mut referenced_calls);
            }
        }
        for r in &a.resources {
            ir_expr_user_calls(&r.argument, &mut referenced_calls);
            for opt in [&r.when, &r.watch].into_iter().flatten() {
                ir_expr_user_calls(opt, &mut referenced_calls);
            }
        }
        for act in &a.actions {
            ir_stmt_user_calls(&act.body, &mut referenced_calls);
        }
        for view in a.all_views() {
            ir_node_user_calls(view, &mut referenced_calls);
        }
    }
    for f in &ir.functions {
        ir_expr_user_calls(&f.body, &mut referenced_calls);
    }

    for def_id in referenced_scopes {
        if !defined_components.contains(&def_id) {
            return Err(err(
                "IR_REFERENCE",
                format!("serialized IR references missing component definition {def_id}"),
            ));
        }
    }
    for fn_name in referenced_calls {
        if !defined_functions.contains(fn_name) {
            return Err(err(
                "IR_REFERENCE",
                format!("serialized IR references missing shared function {fn_name}"),
            ));
        }
    }
    Ok(())
}

fn validate_layout_and_slots(program: &Program) -> Result<(), Diagnostic> {
    fn collect_layout_slots<'a>(
        nodes: &'a [LayoutNode],
        declared: &mut BTreeMap<&'a str, Span>,
    ) -> Result<(), Diagnostic> {
        for node in nodes {
            match node {
                LayoutNode::Element { children, .. } => {
                    collect_layout_slots(children, declared)?;
                }
                LayoutNode::Text { .. } => {}
                LayoutNode::ActorSlot { name, span, .. } => {
                    if !super::parser::is_valid_slot_name(name) {
                        return Err(Diagnostic::new(
                            "PARSE",
                            format!("invalid actor-slot name `{name}`"),
                            span.line,
                            span.column,
                        )
                        .at_span(*span));
                    }
                    if declared.insert(name.as_str(), *span).is_some() {
                        return Err(Diagnostic::new(
                            "DUPLICATE_SLOT",
                            format!("duplicate actor-slot `{name}` in layout"),
                            span.line,
                            span.column,
                        )
                        .at_span(*span));
                    }
                }
            }
        }
        Ok(())
    }

    let mut declared_slots = BTreeMap::new();
    collect_layout_slots(&program.layout_nodes, &mut declared_slots)?;

    const MAX_ACTOR_SURFACES: usize = 64;
    const MAX_TOTAL_SURFACES: usize = 1024;
    let mut bound_slots: BTreeMap<&str, Span> = BTreeMap::new();
    let mut seen_slots: BTreeSet<String> = BTreeSet::new();
    let mut total_surfaces: usize = 0;
    let mut total_roots: usize = 0;
    for (actor_idx, actor) in program.actors.iter().enumerate() {
        if actor.headless
            && (!actor.view.is_empty()
                || !actor.surfaces.is_empty()
                || !actor.references.is_empty()
                || !actor.interactions.is_empty())
        {
            return Err(Diagnostic::new(
                "HEADLESS_ACTOR",
                format!(
                    "headless actor `{}` cannot declare views, references or interactions",
                    actor.name
                ),
                actor.span.line,
                actor.span.column,
            )
            .at_span(actor.span));
        }
        if !actor.view.is_empty() && !actor.surfaces.is_empty() {
            return Err(Diagnostic::new(
                "ACTOR_VIEW",
                format!(
                    "actor `{}` cannot mix bare view and named view in the same actor",
                    actor.name
                ),
                actor.span.line,
                actor.span.column,
            )
            .at_span(actor.span));
        }
        if actor.surfaces.len() > MAX_ACTOR_SURFACES {
            return Err(Diagnostic::new(
                "LAYOUT_LIMIT",
                format!(
                    "actor `{}` exceeds maximum of {MAX_ACTOR_SURFACES} surfaces",
                    actor.name
                ),
                actor.span.line,
                actor.span.column,
            )
            .at_span(actor.span));
        }
        total_surfaces = total_surfaces.saturating_add(actor.surfaces.len());
        if !actor.headless {
            if actor.surfaces.is_empty() {
                total_roots = total_roots.saturating_add(1);
                let synthetic = format!("a{actor_idx}");
                if !seen_slots.insert(synthetic.clone()) {
                    return Err(Diagnostic::new(
                        "DUPLICATE_SLOT",
                        format!(
                            "actor `{}` bare view collides with reserved slot `{synthetic}`",
                            actor.name
                        ),
                        actor.span.line,
                        actor.span.column,
                    )
                    .at_span(actor.span));
                }
            } else {
                total_roots = total_roots.saturating_add(actor.surfaces.len());
            }
        }
        if total_surfaces >= MAX_TOTAL_SURFACES || total_roots >= MAX_TOTAL_SURFACES {
            return Err(Diagnostic::new(
                "LAYOUT_LIMIT",
                format!(
                    "program exceeds maximum of {} surfaces",
                    MAX_TOTAL_SURFACES - 1
                ),
                actor.span.line,
                actor.span.column,
            )
            .at_span(actor.span));
        }
        for surface in &actor.surfaces {
            if !super::parser::is_valid_slot_name(&surface.slot) {
                return Err(Diagnostic::new(
                    "PARSE",
                    format!("invalid actor slot name `{}`", surface.slot),
                    surface.span.line,
                    surface.span.column,
                )
                .at_span(surface.span));
            }
            if bound_slots
                .insert(surface.slot.as_str(), surface.span)
                .is_some()
                || !seen_slots.insert(surface.slot.clone())
            {
                return Err(Diagnostic::new(
                    "DUPLICATE_SLOT",
                    format!(
                        "duplicate actor surface binding for slot `{}`",
                        surface.slot
                    ),
                    surface.span.line,
                    surface.span.column,
                )
                .at_span(surface.span));
            }
        }
    }

    if !program.layout_nodes.is_empty() {
        for (slot, span) in &bound_slots {
            if !declared_slots.contains_key(slot) {
                return Err(Diagnostic::new(
                    "UNKNOWN_SLOT",
                    format!("actor binds undeclared layout slot `{slot}`"),
                    span.line,
                    span.column,
                )
                .at_span(*span));
            }
        }
        for (slot, span) in &declared_slots {
            if !bound_slots.contains_key(slot) {
                return Err(Diagnostic::new(
                    "UNBOUND_SLOT",
                    format!("layout slot `{slot}` is not bound by any actor"),
                    span.line,
                    span.column,
                )
                .at_span(*span));
            }
        }
        for actor in &program.actors {
            if !actor.headless && actor.surfaces.is_empty() {
                return Err(Diagnostic::new(
                    "UNBOUND_SLOT",
                    format!(
                        "actor `{}` must declare `view in <slot>` when static layout is declared",
                        actor.name
                    ),
                    actor.span.line,
                    actor.span.column,
                )
                .at_span(actor.span));
            }
        }
    }
    Ok(())
}

/// Partial type/symbol metadata retained even when recovering checking collects
/// diagnostics, allowing IDE hover, symbols, and completion on broken programs.
#[derive(Clone, Debug, Default, Serialize)]
pub struct CheckedSymbols {
    pub records: BTreeMap<String, BTreeMap<String, Type>>,
    pub unions: BTreeMap<String, BTreeMap<String, Option<Type>>>,
    pub data: BTreeMap<String, BTreeMap<String, Type>>,
    pub operations: BTreeMap<String, (OperationKind, Type, Type)>,
    pub capabilities: BTreeMap<String, (String, String)>,
    pub functions: BTreeMap<String, (Vec<(String, Type)>, Type)>,
    pub actors: BTreeMap<String, CheckedActorSymbols>,
    pub components: BTreeMap<String, CheckedComponentSymbols>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct CheckedActorSymbols {
    pub state: BTreeMap<String, Type>,
    pub derived: BTreeMap<String, Type>,
    pub resources: BTreeMap<String, Type>,
    pub actions: BTreeMap<String, Vec<(String, Type)>>,
    pub reads: Vec<String>,
    pub uses: Vec<String>,
    pub surfaces: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct CheckedComponentSymbols {
    pub props: BTreeMap<String, Type>,
    pub events: BTreeMap<String, Type>,
    pub state: BTreeMap<String, Type>,
    pub actions: BTreeMap<String, Vec<(String, Type)>>,
    pub slots: BTreeMap<String, Vec<(String, Type)>>,
}

/// Result of an error-collecting check pass.
pub struct RecoveringCheckResult<'a> {
    pub diagnostics: Vec<Diagnostic>,
    pub warnings: Vec<Diagnostic>,
    pub checked: Option<Checked<'a>>,
    pub symbols: CheckedSymbols,
}

/// Error-collecting check mode for the default profile.
pub fn check_recovering<'a>(program: &'a Program, policy: &'a Policy) -> RecoveringCheckResult<'a> {
    check_profile_recovering(
        program,
        policy,
        crate::backends::web::profile::Profile::default(),
    )
}

/// Error-collecting check mode collecting independent semantic, type, policy,
/// capability, and DOM admission errors in a single pass.
pub fn check_profile_recovering<'a>(
    program: &'a Program,
    policy: &'a Policy,
    profile: crate::web::profile::Profile,
) -> RecoveringCheckResult<'a> {
    let symbols = extract_checked_symbols(program);
    match check_profile(program, policy, profile) {
        Ok(checked) => {
            let warnings = checked.warnings.clone();
            RecoveringCheckResult {
                diagnostics: Vec::new(),
                warnings,
                checked: Some(checked),
                symbols,
            }
        }
        Err(first_error) => {
            let (raw_diags, raw_warnings) = collect_check_diagnostics(program, policy, profile);
            let mut diagnostics = Vec::new();
            for diag in raw_diags {
                push_check_diag(
                    &mut diagnostics,
                    diag.with_fallback_span(program.span)
                        .locate(&program.sources),
                );
            }
            if diagnostics.is_empty() {
                push_check_diag(&mut diagnostics, first_error);
            }
            let warnings = raw_warnings
                .into_iter()
                .map(|w| w.locate(&program.sources))
                .collect();
            RecoveringCheckResult {
                diagnostics,
                warnings,
                checked: None,
                symbols,
            }
        }
    }
}

fn extract_checked_symbols(program: &Program) -> CheckedSymbols {
    let mut symbols = CheckedSymbols::default();
    for r in &program.records {
        symbols.records.insert(
            r.name.clone(),
            r.fields
                .iter()
                .map(|f| (f.name.clone(), f.ty.clone()))
                .collect(),
        );
    }
    for u in &program.unions {
        symbols.unions.insert(
            u.name.clone(),
            u.variants
                .iter()
                .map(|(n, ty)| (n.clone(), ty.clone()))
                .collect(),
        );
    }
    for d in &program.data {
        symbols.data.insert(
            d.name.clone(),
            d.fields
                .iter()
                .map(|f| (f.name.clone(), f.ty.clone()))
                .collect(),
        );
    }
    for op in &program.operations {
        symbols.operations.insert(
            op.name.clone(),
            (op.kind, op.input.clone(), op.output.clone()),
        );
    }
    for cap in &program.capabilities {
        symbols
            .capabilities
            .insert(cap.name.clone(), (cap.store.clone(), cap.field.clone()));
    }
    for f in &program.functions {
        symbols.functions.insert(
            f.name.clone(),
            (
                f.parameters
                    .iter()
                    .map(|p| (p.name.clone(), p.ty.clone()))
                    .collect(),
                f.result.clone(),
            ),
        );
    }
    for actor in &program.actors {
        symbols.actors.insert(
            actor.name.clone(),
            CheckedActorSymbols {
                state: actor
                    .state
                    .iter()
                    .map(|s| (s.field.name.clone(), s.field.ty.clone()))
                    .collect(),
                derived: actor
                    .derived
                    .iter()
                    .map(|d| (d.name.clone(), d.ty.clone()))
                    .collect(),
                resources: actor
                    .resources
                    .iter()
                    .map(|r| (r.name.clone(), r.ty.clone()))
                    .collect(),
                actions: actor
                    .actions
                    .iter()
                    .map(|a| {
                        (
                            a.name.clone(),
                            a.parameters
                                .iter()
                                .map(|p| (p.name.clone(), p.ty.clone()))
                                .collect(),
                        )
                    })
                    .collect(),
                reads: actor.reads.clone(),
                uses: actor.uses.clone(),
                surfaces: actor.surfaces.iter().map(|s| s.slot.clone()).collect(),
            },
        );
    }
    for comp in &program.components {
        symbols.components.insert(
            comp.name.clone(),
            CheckedComponentSymbols {
                props: comp
                    .props
                    .iter()
                    .map(|p| (p.name.clone(), p.ty.clone()))
                    .collect(),
                events: comp
                    .events
                    .iter()
                    .map(|p| (p.name.clone(), p.ty.clone()))
                    .collect(),
                state: comp
                    .state
                    .iter()
                    .map(|s| (s.field.name.clone(), s.field.ty.clone()))
                    .collect(),
                actions: comp
                    .actions
                    .iter()
                    .map(|a| {
                        (
                            a.name.clone(),
                            a.parameters
                                .iter()
                                .map(|p| (p.name.clone(), p.ty.clone()))
                                .collect(),
                        )
                    })
                    .collect(),
                slots: comp
                    .slots
                    .iter()
                    .map(|s| {
                        (
                            s.name.clone(),
                            s.parameters
                                .iter()
                                .map(|p| (p.name.clone(), p.ty.clone()))
                                .collect(),
                        )
                    })
                    .collect(),
            },
        );
    }
    symbols
}

fn push_check_diag(diagnostics: &mut Vec<Diagnostic>, diagnostic: Diagnostic) {
    if diagnostics.len() >= super::parser::MAX_RECOVERY_DIAGNOSTICS {
        return;
    }
    if diagnostics.iter().any(|existing| {
        existing.code == diagnostic.code
            && existing.message == diagnostic.message
            && existing.line == diagnostic.line
            && existing.column == diagnostic.column
            && existing.range == diagnostic.range
    }) {
        return;
    }
    diagnostics.push(diagnostic);
}

fn unique_collect<'a>(
    items: impl Iterator<Item = (&'a str, Span)>,
    what: &str,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let mut seen = BTreeSet::new();
    for (item, span) in items {
        if !seen.insert(item) {
            push_check_diag(
                diagnostics,
                err("DUPLICATE", format!("duplicate {what}: {item}")).with_fallback_span(span),
            );
        }
    }
}

fn validate_layout_and_slots_recovering(program: &Program, diagnostics: &mut Vec<Diagnostic>) {
    fn collect_layout_slots<'a>(
        nodes: &'a [LayoutNode],
        declared: &mut BTreeMap<&'a str, Span>,
        diagnostics: &mut Vec<Diagnostic>,
    ) {
        for node in nodes {
            match node {
                LayoutNode::Element { children, .. } => {
                    collect_layout_slots(children, declared, diagnostics);
                }
                LayoutNode::Text { .. } => {}
                LayoutNode::ActorSlot { name, span, .. } => {
                    if !super::parser::is_valid_slot_name(name) {
                        push_check_diag(
                            diagnostics,
                            Diagnostic::new(
                                "PARSE",
                                format!("invalid actor-slot name `{name}`"),
                                span.line,
                                span.column,
                            )
                            .at_span(*span),
                        );
                    } else if declared.insert(name.as_str(), *span).is_some() {
                        push_check_diag(
                            diagnostics,
                            Diagnostic::new(
                                "DUPLICATE_SLOT",
                                format!("duplicate actor-slot `{name}` in layout"),
                                span.line,
                                span.column,
                            )
                            .at_span(*span),
                        );
                    }
                }
            }
        }
    }

    let mut declared_slots = BTreeMap::new();
    collect_layout_slots(&program.layout_nodes, &mut declared_slots, diagnostics);

    const MAX_ACTOR_SURFACES: usize = 64;
    const MAX_TOTAL_SURFACES: usize = 1024;
    let mut bound_slots: BTreeMap<&str, Span> = BTreeMap::new();
    let mut seen_slots: BTreeSet<String> = BTreeSet::new();
    let mut total_surfaces: usize = 0;
    let mut total_roots: usize = 0;
    for (actor_idx, actor) in program.actors.iter().enumerate() {
        if actor.headless
            && (!actor.view.is_empty()
                || !actor.surfaces.is_empty()
                || !actor.references.is_empty()
                || !actor.interactions.is_empty())
        {
            push_check_diag(
                diagnostics,
                Diagnostic::new(
                    "HEADLESS_ACTOR",
                    format!(
                        "headless actor `{}` cannot declare views, references or interactions",
                        actor.name
                    ),
                    actor.span.line,
                    actor.span.column,
                )
                .at_span(actor.span),
            );
        }
        if !actor.view.is_empty() && !actor.surfaces.is_empty() {
            push_check_diag(
                diagnostics,
                Diagnostic::new(
                    "ACTOR_VIEW",
                    format!(
                        "actor `{}` cannot mix bare view and named view in the same actor",
                        actor.name
                    ),
                    actor.span.line,
                    actor.span.column,
                )
                .at_span(actor.span),
            );
        }
        if actor.surfaces.len() > MAX_ACTOR_SURFACES {
            push_check_diag(
                diagnostics,
                Diagnostic::new(
                    "LAYOUT_LIMIT",
                    format!(
                        "actor `{}` exceeds maximum of {MAX_ACTOR_SURFACES} surfaces",
                        actor.name
                    ),
                    actor.span.line,
                    actor.span.column,
                )
                .at_span(actor.span),
            );
        }
        total_surfaces = total_surfaces.saturating_add(actor.surfaces.len());
        if !actor.headless {
            if actor.surfaces.is_empty() {
                total_roots = total_roots.saturating_add(1);
                let synthetic = format!("a{actor_idx}");
                if !seen_slots.insert(synthetic.clone()) {
                    push_check_diag(
                        diagnostics,
                        Diagnostic::new(
                            "DUPLICATE_SLOT",
                            format!(
                                "actor `{}` bare view collides with reserved slot `{synthetic}`",
                                actor.name
                            ),
                            actor.span.line,
                            actor.span.column,
                        )
                        .at_span(actor.span),
                    );
                }
            } else {
                total_roots = total_roots.saturating_add(actor.surfaces.len());
            }
        }
        if total_surfaces >= MAX_TOTAL_SURFACES || total_roots >= MAX_TOTAL_SURFACES {
            push_check_diag(
                diagnostics,
                Diagnostic::new(
                    "LAYOUT_LIMIT",
                    format!(
                        "program exceeds maximum of {} surfaces",
                        MAX_TOTAL_SURFACES - 1
                    ),
                    actor.span.line,
                    actor.span.column,
                )
                .at_span(actor.span),
            );
        }
        for surface in &actor.surfaces {
            if !super::parser::is_valid_slot_name(&surface.slot) {
                push_check_diag(
                    diagnostics,
                    Diagnostic::new(
                        "PARSE",
                        format!("invalid actor slot name `{}`", surface.slot),
                        surface.span.line,
                        surface.span.column,
                    )
                    .at_span(surface.span),
                );
            } else if bound_slots
                .insert(surface.slot.as_str(), surface.span)
                .is_some()
                || !seen_slots.insert(surface.slot.clone())
            {
                push_check_diag(
                    diagnostics,
                    Diagnostic::new(
                        "DUPLICATE_SLOT",
                        format!(
                            "duplicate actor surface binding for slot `{}`",
                            surface.slot
                        ),
                        surface.span.line,
                        surface.span.column,
                    )
                    .at_span(surface.span),
                );
            }
        }
    }
    if !program.layout_nodes.is_empty() {
        for (slot, span) in &bound_slots {
            if !declared_slots.contains_key(slot) {
                push_check_diag(
                    diagnostics,
                    Diagnostic::new(
                        "UNKNOWN_SLOT",
                        format!("actor binds undeclared layout slot `{slot}`"),
                        span.line,
                        span.column,
                    )
                    .at_span(*span),
                );
            }
        }
        for (slot, span) in &declared_slots {
            if !bound_slots.contains_key(slot) {
                push_check_diag(
                    diagnostics,
                    Diagnostic::new(
                        "UNBOUND_SLOT",
                        format!("layout slot `{slot}` is not bound by any actor"),
                        span.line,
                        span.column,
                    )
                    .at_span(*span),
                );
            }
        }
        for actor in &program.actors {
            if !actor.headless && actor.surfaces.is_empty() {
                push_check_diag(
                    diagnostics,
                    Diagnostic::new(
                        "UNBOUND_SLOT",
                        format!(
                            "actor `{}` must declare `view in <slot>` when static layout is declared",
                            actor.name
                        ),
                        actor.span.line,
                        actor.span.column,
                    )
                    .at_span(actor.span),
                );
            }
        }
    }
}

fn collect_check_diagnostics(
    program_in: &Program,
    configuration: &Policy,
    profile: crate::web::profile::Profile,
) -> (Vec<Diagnostic>, Vec<Diagnostic>) {
    let target = match profile {
        crate::web::profile::Profile::Legacy => &crate::backends::web::admission::TARGET,
        crate::web::profile::Profile::Uix1 => &crate::backends::web::native::TARGET,
    };
    let mut diagnostics = Vec::new();
    let mut warnings = Vec::new();
    let mut source = program_in.clone();

    if let Err(e) = crate::flow_contract::sites::collect(&mut source) {
        push_check_diag(&mut diagnostics, e);
    }
    if let Some(contract) = source.host_contract {
        let rejection = err(
            "UIX_PROFILE",
            format!(
                "browser host contract {} requires neutral mounted web-uix-1 admission",
                contract.name()
            ),
        );
        push_check_diag(
            &mut diagnostics,
            match source.host_contract_span {
                Some(span) => rejection.at_span(span),
                None => rejection,
            },
        );
    }
    if source.actors.is_empty() || source.actors.len() > crate::limits::actors() {
        push_check_diag(
            &mut diagnostics,
            err(
                "ACTORS",
                format!("expected 1..{} actors", crate::limits::actors()),
            ),
        );
    }
    if configuration
        .providers
        .values()
        .any(|b| b.transport == crate::providers::Transport::Neutral)
    {
        push_check_diag(
            &mut diagnostics,
            Diagnostic::new(
                "PN_INPUTS",
                "neutral bindings require separate provider inputs and operator approval",
                0,
                0,
            ),
        );
    }
    source.native_profile = target.profile == crate::web::profile::Profile::Uix1;

    if super::generics::present(&source) {
        if !source.native_profile {
            push_check_diag(
                &mut diagnostics,
                err("UIX_PROFILE", "generic declarations require web-uix-1"),
            );
        } else {
            match super::generics::expand(&source) {
                Ok((concrete, mut abstract_bodies)) => {
                    if let Err(e) = super::formatting::prepare(
                        &mut abstract_bodies,
                        configuration.formatting.as_ref(),
                    ) {
                        push_check_diag(&mut diagnostics, e);
                    }
                    match super::generics::check_bodies(&abstract_bodies, target) {
                        Ok(w) => warnings.extend(w),
                        Err(e) => push_check_diag(&mut diagnostics, e),
                    }
                    match super::behaviors::lower(concrete) {
                        Ok(lowered) => source = lowered,
                        Err(e) => push_check_diag(&mut diagnostics, e),
                    }
                }
                Err(e) => push_check_diag(&mut diagnostics, e),
            }
        }
    }
    if let Err(e) = super::formatting::prepare(&mut source, configuration.formatting.as_ref()) {
        push_check_diag(&mut diagnostics, e);
    }
    let program = &source;

    if (!program.assets.is_empty() || !program.fonts.is_empty()) && !program.native_profile {
        push_check_diag(
            &mut diagnostics,
            err("UIX_PROFILE", "bundled assets require web-uix-1"),
        );
    }
    if let Err(e) = crate::assets::source::package(program) {
        push_check_diag(&mut diagnostics, e);
    }
    if let Err(e) = super::references::declarations(program) {
        push_check_diag(&mut diagnostics, e);
    }
    let reference_syntax = program.actors.iter().any(|a| !a.references.is_empty())
        || super::references::uses_syntax(program)
        || program
            .components
            .iter()
            .any(|c| !c.references.is_empty() || !c.exported_references.is_empty());
    if reference_syntax && !program.native_profile {
        push_check_diag(
            &mut diagnostics,
            err(
                "UIX_PROFILE",
                "element references require the web-uix-1 target profile",
            ),
        );
    }
    if let Err(e) = super::outputs::validate_source(program) {
        push_check_diag(&mut diagnostics, e);
    }
    if program.actors.iter().any(|a| !a.behavior_uses.is_empty()) {
        push_check_diag(
            &mut diagnostics,
            err(
                "BEHAVIOR",
                "behavior instances must be specialized by parser/module linker before checking",
            ),
        );
    }

    let mut authority = super::authority::Authority::from(configuration);
    if let Err(e) = super::schema_policy::normalize_authority(program, &mut authority) {
        push_check_diag(&mut diagnostics, e);
    }
    let policy = &authority;
    if let Err(e) = super::schemas::validate_program(program, configuration, &authority, target) {
        push_check_diag(&mut diagnostics, e);
    }
    if policy.schema_version != POLICY_SCHEMA_VERSION {
        push_check_diag(
            &mut diagnostics,
            err("POLICY_VERSION", "unsupported policy schema"),
        );
    }

    unique_collect(
        program.data.iter().map(|s| (s.name.as_str(), s.span)),
        "data compartment",
        &mut diagnostics,
    );
    unique_collect(
        program
            .capabilities
            .iter()
            .map(|s| (s.name.as_str(), s.span)),
        "capability",
        &mut diagnostics,
    );
    unique_collect(
        program.actors.iter().map(|s| (s.name.as_str(), s.span)),
        "actor",
        &mut diagnostics,
    );
    validate_layout_and_slots_recovering(program, &mut diagnostics);
    unique_collect(
        program.records.iter().map(|r| (r.name.as_str(), r.span)),
        "record",
        &mut diagnostics,
    );
    unique_collect(
        program
            .records
            .iter()
            .map(|r| (r.name.as_str(), r.span))
            .chain(program.unions.iter().map(|u| (u.name.as_str(), u.span))),
        "type",
        &mut diagnostics,
    );
    let builtin_records = crate::language::builtins::records_for(program);
    for record in &program.records {
        if builtin_records.contains_key(&record.name) {
            push_check_diag(
                &mut diagnostics,
                err("TYPE", "interaction record names are reserved").at_span(record.span),
            );
        }
        if ["text", "number", "bool", "list", "option"].contains(&record.name.as_str()) {
            push_check_diag(
                &mut diagnostics,
                err("TYPE", "record name cannot shadow a built-in type").at_span(record.span),
            );
        }
    }
    for u in &program.unions {
        if builtin_records.contains_key(&u.name)
            || ["text", "bool", "number", "list", "option"].contains(&u.name.as_str())
        {
            push_check_diag(
                &mut diagnostics,
                err("TYPE", "reserved type name").at_span(u.span),
            );
        }
    }
    unique_collect(
        program.functions.iter().map(|f| (f.name.as_str(), f.span)),
        "function",
        &mut diagnostics,
    );
    unique_collect(
        program
            .operations
            .iter()
            .map(|o| (o.name.as_str(), o.span))
            .chain(
                program
                    .capabilities
                    .iter()
                    .map(|c| (c.name.as_str(), c.span)),
            ),
        "capability",
        &mut diagnostics,
    );

    // Operations policy & schema checks (isolated per operation)
    let mut approved_schemas = BTreeSet::new();
    for op in &program.operations {
        if let Err(e) = schema_authority(program, policy, &op.input, &mut approved_schemas) {
            push_check_diag(&mut diagnostics, e.with_fallback_span(op.span));
        }
        if let Err(e) = schema_authority(program, policy, &op.output, &mut approved_schemas) {
            push_check_diag(&mut diagnostics, e.with_fallback_span(op.span));
        }
        match policy.operations.get(&op.name) {
            None => push_check_diag(
                &mut diagnostics,
                err("CAP_AUTHORITY", format!("unapproved operation {}", op.name)).at_span(op.span),
            ),
            Some(p) => {
                if p.kind != op.kind
                    || p.input != op.input
                    || p.output != op.output
                    || p.invalidates != op.invalidates
                {
                    push_check_diag(
                        &mut diagnostics,
                        err(
                            "CAP_AUTHORITY",
                            "operation signature or invalidation effects differ from policy",
                        )
                        .at_span(op.span),
                    );
                }
            }
        }
        if let Some(host) = &op.host {
            match crate::providers::host::source_binding(host) {
                Ok(expected) => {
                    let actual = configuration
                        .operations
                        .get(&op.name)
                        .and_then(|operation| configuration.providers.get(&operation.binding));
                    if actual.is_none_or(|binding| {
                        binding.transport != expected.transport
                            || binding.path != expected.path
                            || binding.adapter != expected.adapter
                            || binding.configuration != expected.configuration
                    }) {
                        push_check_diag(
                            &mut diagnostics,
                            err(
                                "HOST_AUTHORITY",
                                "source-owned host declaration differs from policy binding",
                            )
                            .at_span(host.span),
                        );
                    }
                }
                Err(e) => push_check_diag(&mut diagnostics, e.with_fallback_span(host.span)),
            }
        }
    }
    if let Err(e) = super::invalidation::validate(program, policy) {
        push_check_diag(&mut diagnostics, e);
    }
    if let Err(e) = (target.styles)(program) {
        if program.styles.len() > 1 {
            let mut single = program.clone();
            let mut found_any = false;
            for style in &program.styles {
                single.styles = vec![style.clone()];
                if let Err(se) = (target.styles)(&single) {
                    found_any = true;
                    push_check_diag(&mut diagnostics, se.with_fallback_span(style.span));
                }
            }
            if !found_any {
                push_check_diag(&mut diagnostics, e);
            }
        } else {
            push_check_diag(&mut diagnostics, e);
        }
    }

    // Data compartments (isolated per store & per field)
    for store in &program.data {
        let policy_store = policy.data.get(&store.name);
        if policy_store.is_none() {
            push_check_diag(
                &mut diagnostics,
                err(
                    "DATA_AUTHORITY",
                    format!("unapproved data compartment {}", store.name),
                )
                .at_span(store.span),
            );
        }
        unique_collect(
            store.fields.iter().map(|f| (f.name.as_str(), f.span)),
            "data field",
            &mut diagnostics,
        );
        for f in &store.fields {
            if let Err(e) = field_valid(program, f) {
                push_check_diag(&mut diagnostics, e);
            }
            if let Err(e) = schema_authority(program, policy, &f.ty, &mut approved_schemas) {
                push_check_diag(&mut diagnostics, e.with_fallback_span(f.span));
            }
            if let Some(p) = policy_store
                && p.fields.get(&f.name) != Some(&f.ty)
            {
                push_check_diag(
                    &mut diagnostics,
                    err(
                        "DATA_AUTHORITY",
                        format!("unapproved data field {}.{}", store.name, f.name),
                    )
                    .at_span(f.span),
                );
            }
        }
    }

    // Capabilities (isolated per capability)
    for cap in &program.capabilities {
        match policy.capabilities.get(&cap.name) {
            None => push_check_diag(
                &mut diagnostics,
                err("CAP_AUTHORITY", "unapproved capability").at_span(cap.span),
            ),
            Some(p) if p.store != cap.store || p.field != cap.field => {
                push_check_diag(
                    &mut diagnostics,
                    err("CAP_AUTHORITY", "capability target differs from policy").at_span(cap.span),
                );
            }
            Some(_) => {}
        }
        if let Err(e) = data_type(program, &cap.store, &cap.field) {
            push_check_diag(&mut diagnostics, e.with_fallback_span(cap.span));
        }
    }

    // Functions (isolated per function)
    for f in &program.functions {
        if is_reserved_function_name(program, &f.name) {
            push_check_diag(
                &mut diagnostics,
                err("FUNCTION", "reserved function name").at_span(f.span),
            );
        }
        unique_collect(
            f.parameters.iter().map(|p| (p.name.as_str(), p.span)),
            "parameter",
            &mut diagnostics,
        );
        if let Ok(mut resolver) = crate::ir::Resolver::in_environment(
            program,
            super::environment::Environment::function(f),
            policy,
            target,
        ) {
            for parameter in &f.parameters {
                resolver.locals.insert(
                    parameter.name.clone(),
                    crate::actions::local(
                        &parameter.name,
                        parameter.ty.clone(),
                        format!("parameter:{}", parameter.name),
                        parameter.span,
                    ),
                );
            }
            resolver.function_stack.push(f.name.clone());
            let body = resolver.expression_recovering(&f.body, Some(&f.result), &mut diagnostics);
            if !super::resolver::is_error_type(&body.ty)
                && !crate::types::assignable(&body.ty, &f.result)
            {
                push_check_diag(
                    &mut diagnostics,
                    err("TYPE", "function result type mismatch").at_span(f.body.span),
                );
            }
            warnings.extend(resolver.warnings);
        }
    }

    // Components (isolated per component)
    for comp in &program.components {
        check_component_recovering(
            program,
            comp,
            policy,
            target,
            &mut diagnostics,
            &mut warnings,
        );
    }

    // Actors (isolated per actor, checking all members even when unapproved)
    for actor in &program.actors {
        check_actor_recovering(
            program,
            actor,
            policy,
            target,
            &mut diagnostics,
            &mut warnings,
        );
    }

    // Links check
    if let Err(e) = (target.links)(program, configuration) {
        push_check_diag(&mut diagnostics, e);
    }

    (diagnostics, warnings)
}

fn is_reserved_function_name(program: &Program, name: &str) -> bool {
    [
        "changes",
        "patch_empty",
        "checked_add",
        "compare",
        "trim",
        "lower_ascii",
        "upper_ascii",
        "substring",
        "split",
        "take",
        "chunk",
        "sort_by",
        "sort_desc_by",
        "distinct_by",
        "length",
        "value_or",
        "has_value",
        "range_anchor",
        "key_anchor",
        "selection_anchor",
        "contains",
        "reverse",
        "append",
        "round",
        "abs",
        "floor",
        "ceil",
        "min",
        "max",
        "clamp",
        "sqrt",
        "pow",
        "log",
        "log10",
        "exp",
        "sin",
        "cos",
        "tan",
        "atan2",
        "pi",
        "text",
        "map",
        "filter",
        "take_while",
        "fold",
        "join",
        "drop_while",
        "any",
        "all",
        "find",
        "match",
        "if",
        "true",
        "false",
        "null",
    ]
    .contains(&name)
        || crate::forms::language::BUILTINS.contains(&name)
        || (program.native_profile && super::formatting::FUNCTIONS.contains(&name))
}

fn check_component_recovering(
    program: &Program,
    comp: &Component,
    policy: &super::authority::Authority<'_>,
    target: &'static super::target::Target,
    diagnostics: &mut Vec<Diagnostic>,
    warnings: &mut Vec<Diagnostic>,
) {
    unique_collect(
        comp.props
            .iter()
            .map(|p| (p.name.as_str(), p.span))
            .chain(comp.events.iter().map(|e| (e.name.as_str(), e.span)))
            .chain(
                comp.state
                    .iter()
                    .map(|s| (s.field.name.as_str(), s.field.span)),
            )
            .chain(comp.actions.iter().map(|a| (a.name.as_str(), a.span))),
        "component member",
        diagnostics,
    );
    unique_collect(
        comp.slots.iter().map(|s| (s.name.as_str(), s.span)),
        "slot",
        diagnostics,
    );
    for state in &comp.state {
        if let Err(e) = field_valid(program, &state.field) {
            push_check_diag(diagnostics, e);
        }
    }
    let Ok(mut resolver) = crate::ir::Resolver::in_environment(
        program,
        super::environment::Environment::component(comp),
        policy,
        target,
    ) else {
        return;
    };
    for prop in &comp.props {
        resolver.locals.insert(
            prop.name.clone(),
            crate::actions::local(
                &prop.name,
                prop.ty.clone(),
                format!("prop:{}", prop.name),
                prop.span,
            ),
        );
    }
    for action in &comp.actions {
        check_action_recovering(&mut resolver, action, diagnostics);
    }
    check_nodes_recovering(&mut resolver, &comp.view, false, diagnostics);
    if let Err(e) = (target.check_ids)(&comp.view) {
        push_check_diag(diagnostics, e.with_fallback_span(comp.span));
    }
    warnings.extend(resolver.warnings);
}

fn check_actor_recovering(
    program: &Program,
    actor: &Actor,
    policy: &super::authority::Authority<'_>,
    target: &'static super::target::Target,
    diagnostics: &mut Vec<Diagnostic>,
    warnings: &mut Vec<Diagnostic>,
) {
    let policy_actor = policy.actors.get(&actor.name);
    if policy_actor.is_none() {
        push_check_diag(
            diagnostics,
            err(
                "ACTOR_AUTHORITY",
                format!("unapproved actor {}", actor.name),
            )
            .at_span(actor.span),
        );
    }
    if actor
        .resources
        .iter()
        .map(|r| r.options.family.as_ref().map_or(1, |f| f.max_instances))
        .fold(0usize, usize::saturating_add)
        > crate::limits::resource_instances()
    {
        push_check_diag(
            diagnostics,
            err("QUERY", "actor resource capacity exceeds 64 instances").at_span(actor.span),
        );
    }
    if actor
        .resources
        .iter()
        .map(|r| r.options.cache.as_ref().map_or(0, |c| c.entries))
        .fold(0usize, usize::saturating_add)
        > crate::limits::resource_cache_entries()
    {
        push_check_diag(
            diagnostics,
            err("QUERY", "actor cache capacity exceeds 64 entries").at_span(actor.span),
        );
    }
    unique_collect(
        actor.reads.iter().map(|s| (s.as_str(), actor.span)),
        "read",
        diagnostics,
    );
    unique_collect(
        actor.uses.iter().map(|s| (s.as_str(), actor.span)),
        "capability use",
        diagnostics,
    );
    unique_collect(
        actor
            .state
            .iter()
            .map(|s| (s.field.name.as_str(), s.field.span))
            .chain(actor.derived.iter().map(|d| (d.name.as_str(), d.span))),
        "local/computed field",
        diagnostics,
    );
    unique_collect(
        actor
            .actions
            .iter()
            .map(|s| (s.name.as_str(), s.span))
            .chain(actor.resources.iter().map(|r| (r.name.as_str(), r.span)))
            .chain(actor.interactions.iter().map(|r| (r.name.as_str(), r.span)))
            .chain(
                actor
                    .state
                    .iter()
                    .map(|s| (s.field.name.as_str(), s.field.span)),
            )
            .chain(actor.derived.iter().map(|d| (d.name.as_str(), d.span)))
            .chain(program.data.iter().map(|d| (d.name.as_str(), actor.span))),
        "actor member",
        diagnostics,
    );
    for read in &actor.reads {
        if !program.data.iter().any(|d| &d.name == read) {
            push_check_diag(diagnostics, err("UNKNOWN_DATA", read).at_span(actor.span));
        } else if let Some(p) = policy_actor
            && !p.reads.contains(read)
        {
            push_check_diag(
                diagnostics,
                err("READ_DENIED", format!("{} cannot read {read}", actor.name))
                    .at_span(actor.span),
            );
        }
    }
    for name in &actor.uses {
        let declared = program.capabilities.iter().any(|c| &c.name == name)
            || program.operations.iter().any(|o| &o.name == name);
        if !declared || policy_actor.is_some_and(|p| !p.uses.contains(name)) {
            push_check_diag(
                diagnostics,
                err("CAP_DENIED", format!("{} cannot use {name}", actor.name)).at_span(actor.span),
            );
        }
    }
    for state in &actor.state {
        if let Err(e) = field_valid(program, &state.field) {
            push_check_diag(diagnostics, e);
        }
    }

    let Ok(mut resolver) = crate::ir::Resolver::in_environment(
        program,
        super::environment::Environment::actor(actor),
        policy,
        target,
    ) else {
        return;
    };

    resolver.definitions_recovering(diagnostics);
    if !actor.resources.is_empty()
        && let Err(e) = crate::actions::resources(&mut resolver)
    {
        // Isolate per-resource errors when whole-actor resource checking fails.
        let mut found = false;
        for resource in &actor.resources {
            let mut arg_ok = true;
            let resolved_arg =
                resolver.expression_recovering(&resource.argument, None, diagnostics);
            if super::resolver::is_error_type(&resolved_arg.ty) {
                arg_ok = false;
                found = true;
            }
            if let Some(when) = &resource.when {
                let w = resolver.expression_recovering(when, Some(&Type::Bool), diagnostics);
                if super::resolver::is_error_type(&w.ty) {
                    found = true;
                } else if w.ty != Type::Bool {
                    found = true;
                    push_check_diag(
                        diagnostics,
                        err("TYPE", "resource when clause must be bool").at_span(when.span),
                    );
                }
            }
            if let Some(watch) = &resource.watch {
                let w = resolver.expression_recovering(watch, None, diagnostics);
                if super::resolver::is_error_type(&w.ty) {
                    found = true;
                }
            }
            if arg_ok
                && !program
                    .operations
                    .iter()
                    .any(|o| o.name == resource.operation)
            {
                found = true;
                push_check_diag(
                    diagnostics,
                    err(
                        "CAP_DENIED",
                        format!("unknown operation {}", resource.operation),
                    )
                    .at_span(resource.span),
                );
            }
        }
        if !found {
            push_check_diag(diagnostics, e.with_fallback_span(actor.span));
        }
    }

    for action in &actor.actions {
        check_action_recovering(&mut resolver, action, diagnostics);
    }

    if !actor.view.is_empty() {
        check_nodes_recovering(&mut resolver, &actor.view, false, diagnostics);
        if let Err(e) = (target.check_ids)(&actor.view) {
            push_check_diag(diagnostics, e.with_fallback_span(actor.span));
        }
    }
    for surface in &actor.surfaces {
        check_nodes_recovering(&mut resolver, &surface.view, false, diagnostics);
        if let Err(e) = (target.check_ids)(&surface.view) {
            push_check_diag(diagnostics, e.with_fallback_span(surface.span));
        }
    }
    warnings.extend(resolver.warnings);
}

fn check_action_recovering(
    resolver: &mut crate::ir::Resolver<'_>,
    action: &Action,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let saved_locals = resolver.locals.clone();
    if crate::actions::compile(resolver, action).is_ok() {
        resolver.locals = saved_locals;
        return;
    }
    resolver.locals = saved_locals.clone();

    fn check_duplicate_bindings(
        body: &[Statement],
        names: &mut BTreeSet<String>,
        diagnostics: &mut Vec<Diagnostic>,
    ) {
        for s in body {
            match s {
                Statement::For { body, .. } => check_duplicate_bindings(body, names, diagnostics),
                Statement::Await {
                    name: Some(name),
                    argument,
                    ..
                } => {
                    if !names.insert(name.clone()) {
                        push_check_diag(
                            diagnostics,
                            err(
                                "DUPLICATE",
                                "result binding names must be unique throughout an action",
                            )
                            .at_span(argument.span),
                        );
                    }
                }
                Statement::Match { arms, .. } => {
                    for arm in arms {
                        check_duplicate_bindings(&arm.body, names, diagnostics);
                    }
                }
                Statement::If { yes, no, .. } => {
                    check_duplicate_bindings(yes, names, diagnostics);
                    check_duplicate_bindings(no, names, diagnostics);
                }
                _ => {}
            }
        }
    }
    check_duplicate_bindings(&action.body, &mut BTreeSet::new(), diagnostics);

    for parameter in &action.parameters {
        if resolver
            .program
            .data
            .iter()
            .any(|d| d.name == parameter.name)
            || resolver
                .actor
                .actions
                .iter()
                .any(|a| a.name == parameter.name)
            || resolver.locals.contains_key(&parameter.name)
            || resolver.reference_named(&parameter.name)
            || resolver
                .actor
                .state
                .iter()
                .any(|s| s.field.name == parameter.name)
            || resolver
                .actor
                .derived
                .iter()
                .any(|d| d.name == parameter.name)
            || resolver
                .actor
                .resources
                .iter()
                .any(|r| r.name == parameter.name)
        {
            push_check_diag(
                diagnostics,
                err("DUPLICATE", "action parameters cannot shadow actor fields")
                    .at_span(parameter.span),
            );
        }
        resolver.locals.insert(
            parameter.name.clone(),
            crate::actions::local(
                &parameter.name,
                parameter.ty.clone(),
                format!("parameter:{}.{}", action.name, parameter.name),
                parameter.span,
            ),
        );
    }

    let before = diagnostics.len();
    check_statements_recovering(resolver, &action.body, diagnostics);
    if diagnostics.len() == before
        && let Err(e) = crate::actions::compile(resolver, action)
    {
        push_check_diag(diagnostics, e.with_fallback_span(action.span));
    }
    resolver.locals = saved_locals;
}

fn check_statements_recovering(
    resolver: &mut crate::ir::Resolver<'_>,
    stmts: &[Statement],
    diagnostics: &mut Vec<Diagnostic>,
) {
    for stmt in stmts {
        match stmt {
            Statement::If {
                condition, yes, no, ..
            } => {
                let c = resolver.expression_recovering(condition, Some(&Type::Bool), diagnostics);
                if !super::resolver::is_error_type(&c.ty) && c.ty != Type::Bool {
                    push_check_diag(
                        diagnostics,
                        err("TYPE", "if condition must be bool").at_span(condition.span),
                    );
                }
                check_statements_recovering(resolver, yes, diagnostics);
                check_statements_recovering(resolver, no, diagnostics);
            }
            Statement::For {
                binding,
                items,
                body,
                span,
                ..
            } => {
                let ri = resolver.expression_recovering(items, None, diagnostics);
                let item_ty = match &ri.ty {
                    Type::List(inner) => (**inner).clone(),
                    ty if super::resolver::is_error_type(ty) => super::resolver::error_type(),
                    _ => {
                        push_check_diag(
                            diagnostics,
                            err("TYPE", "for loop requires list<T>").at_span(items.span),
                        );
                        super::resolver::error_type()
                    }
                };
                let prev = resolver.locals.insert(
                    binding.clone(),
                    crate::actions::local(binding, item_ty, format!("for:{binding}"), *span),
                );
                check_statements_recovering(resolver, body, diagnostics);
                if let Some(prev) = prev {
                    resolver.locals.insert(binding.clone(), prev);
                } else {
                    resolver.locals.remove(binding);
                }
            }
            Statement::Match { value, arms, .. } => {
                let rv = resolver.expression_recovering(value, None, diagnostics);
                let variants = if super::resolver::is_error_type(&rv.ty) {
                    None
                } else {
                    super::builtins::variants(resolver.program, &rv.ty)
                };
                for arm in arms {
                    let payload_ty = variants.as_ref().and_then(|vs| {
                        vs.iter()
                            .find(|(n, _)| n == &arm.variant)
                            .and_then(|(_, p)| p.clone())
                    });
                    let saved = arm.binding.as_ref().map(|b| {
                        let ty = payload_ty.unwrap_or_else(super::resolver::error_type);
                        let local = crate::actions::local(b, ty, format!("match:{b}"), arm.span);
                        (b.clone(), resolver.locals.insert(b.clone(), local))
                    });
                    check_statements_recovering(resolver, &arm.body, diagnostics);
                    if let Some((b, prev)) = saved {
                        if let Some(prev) = prev {
                            resolver.locals.insert(b, prev);
                        } else {
                            resolver.locals.remove(&b);
                        }
                    }
                }
            }
            Statement::Set { path, value, span } => {
                let target_ty = resolve_state_target_type(resolver, path, *span, diagnostics);
                let rv = resolver.expression_recovering(value, target_ty.as_ref(), diagnostics);
                if let Some(expected) = target_ty
                    && !super::resolver::is_error_type(&rv.ty)
                    && !crate::types::assignable(&rv.ty, &expected)
                {
                    push_check_diag(
                        diagnostics,
                        err(
                            "TYPE",
                            format!(
                                "cannot assign {:?} to state {} of type {:?}",
                                rv.ty,
                                path.join("."),
                                expected
                            ),
                        )
                        .at_span(value.span),
                    );
                }
            }
            Statement::Update {
                path,
                binding,
                value,
                span,
            } => {
                let target_ty = resolve_state_target_type(resolver, path, *span, diagnostics);
                let bind_ty = target_ty
                    .clone()
                    .unwrap_or_else(super::resolver::error_type);
                let prev = resolver.locals.insert(
                    binding.clone(),
                    crate::actions::local(binding, bind_ty, format!("update:{binding}"), *span),
                );
                let rv = resolver.expression_recovering(value, target_ty.as_ref(), diagnostics);
                if let Some(prev) = prev {
                    resolver.locals.insert(binding.clone(), prev);
                } else {
                    resolver.locals.remove(binding);
                }
                if let Some(expected) = target_ty
                    && !super::resolver::is_error_type(&rv.ty)
                    && !crate::types::assignable(&rv.ty, &expected)
                {
                    push_check_diag(
                        diagnostics,
                        err(
                            "TYPE",
                            format!(
                                "update expression {:?} does not match state {} of type {:?}",
                                rv.ty,
                                path.join("."),
                                expected
                            ),
                        )
                        .at_span(value.span),
                    );
                }
            }
            Statement::Invoke {
                capability,
                argument,
                span,
            } => {
                let expected_input =
                    check_capability_invoke_target(resolver, capability, *span, diagnostics);
                let ra =
                    resolver.expression_recovering(argument, expected_input.as_ref(), diagnostics);
                if let Some(expected) = expected_input
                    && !super::resolver::is_error_type(&ra.ty)
                    && !crate::types::assignable(&ra.ty, &expected)
                {
                    push_check_diag(
                        diagnostics,
                        err(
                            "TYPE",
                            format!("capability {capability} argument type mismatch"),
                        )
                        .at_span(argument.span),
                    );
                }
            }
            Statement::InvokeUpdate {
                capability,
                binding,
                value,
                span,
            } => {
                let expected_input =
                    check_capability_invoke_target(resolver, capability, *span, diagnostics);
                let bind_ty = expected_input
                    .clone()
                    .unwrap_or_else(super::resolver::error_type);
                let prev = resolver.locals.insert(
                    binding.clone(),
                    crate::actions::local(binding, bind_ty, format!("update:{binding}"), *span),
                );
                let rv =
                    resolver.expression_recovering(value, expected_input.as_ref(), diagnostics);
                if let Some(prev) = prev {
                    resolver.locals.insert(binding.clone(), prev);
                } else {
                    resolver.locals.remove(binding);
                }
                if let Some(expected) = expected_input
                    && !super::resolver::is_error_type(&rv.ty)
                    && !crate::types::assignable(&rv.ty, &expected)
                {
                    push_check_diag(
                        diagnostics,
                        err(
                            "TYPE",
                            format!("capability {capability} argument type mismatch"),
                        )
                        .at_span(value.span),
                    );
                }
            }
            Statement::Await {
                settled,
                name,
                capability,
                argument,
                span,
            } => {
                if !resolver.actor.uses.iter().any(|u| u == capability) {
                    push_check_diag(
                        diagnostics,
                        err(
                            "CAP_DENIED",
                            format!("{} cannot use {capability}", resolver.actor.name),
                        )
                        .at_span(*span),
                    );
                }
                let op = resolver
                    .program
                    .operations
                    .iter()
                    .find(|o| o.name == *capability);
                let expected_in = op.map(|o| o.input.clone());
                if op.is_none() {
                    push_check_diag(
                        diagnostics,
                        err("UNKNOWN_CAPABILITY", capability).at_span(*span),
                    );
                }
                let ra =
                    resolver.expression_recovering(argument, expected_in.as_ref(), diagnostics);
                if let Some(expected) = expected_in
                    && !super::resolver::is_error_type(&ra.ty)
                    && !crate::types::assignable(&ra.ty, &expected)
                {
                    push_check_diag(
                        diagnostics,
                        err(
                            "TYPE",
                            format!("operation {capability} argument type mismatch"),
                        )
                        .at_span(argument.span),
                    );
                }
                if let Some(binding_name) = name {
                    let out_ty = match op {
                        Some(op) if *settled => Type::Outcome(Box::new(op.output.clone())),
                        Some(op) => op.output.clone(),
                        None => super::resolver::error_type(),
                    };
                    resolver.locals.insert(
                        binding_name.clone(),
                        crate::actions::local(
                            binding_name,
                            out_ty,
                            format!("await:{binding_name}"),
                            *span,
                        ),
                    );
                }
            }
            Statement::Emit {
                event,
                argument,
                span,
            } => {
                let expected = resolver
                    .actor
                    .outputs
                    .iter()
                    .find(|e| e.name == *event)
                    .map(|e| e.ty.clone());
                if expected.is_none() {
                    push_check_diag(
                        diagnostics,
                        err("COMPONENT", format!("unknown component event {event}")).at_span(*span),
                    );
                }
                let ra = resolver.expression_recovering(argument, expected.as_ref(), diagnostics);
                if let Some(expected) = expected
                    && !super::resolver::is_error_type(&ra.ty)
                    && !crate::types::assignable(&ra.ty, &expected)
                {
                    push_check_diag(
                        diagnostics,
                        err("TYPE", format!("event {event} argument type mismatch"))
                            .at_span(argument.span),
                    );
                }
            }
            Statement::Refresh(name, span) | Statement::Cancel(name, span) => {
                if !resolver.actor.resources.iter().any(|r| r.name == *name) {
                    push_check_diag(diagnostics, err("UNKNOWN_RESOURCE", name).at_span(*span));
                }
            }
            Statement::CancelAction(name, span) => {
                if !resolver.actor.actions.iter().any(|a| a.name == *name) {
                    push_check_diag(diagnostics, err("UNKNOWN_ACTION", name).at_span(*span));
                }
            }
            Statement::ResourceCommand {
                name, key, span, ..
            } => {
                if !resolver.actor.resources.iter().any(|r| r.name == *name) {
                    push_check_diag(diagnostics, err("UNKNOWN_RESOURCE", name).at_span(*span));
                }
                if let Some(key) = key {
                    let _ = resolver.expression_recovering(key, None, diagnostics);
                }
            }
            Statement::Invalidate {
                query,
                input,
                result,
                predicate,
                span,
            } => {
                let op = resolver
                    .program
                    .operations
                    .iter()
                    .find(|o| o.name == *query && o.kind == OperationKind::Query);
                let (in_ty, out_ty) = match op {
                    Some(op) => (op.input.clone(), op.output.clone()),
                    None => {
                        push_check_diag(
                            diagnostics,
                            err("QUERY", format!("unknown query {query}")).at_span(*span),
                        );
                        (super::resolver::error_type(), super::resolver::error_type())
                    }
                };
                let p1 = resolver.locals.insert(
                    input.clone(),
                    crate::actions::local(input, in_ty, format!("inv:{input}"), *span),
                );
                let p2 = resolver.locals.insert(
                    result.clone(),
                    crate::actions::local(result, out_ty, format!("inv:{result}"), *span),
                );
                let pred =
                    resolver.expression_recovering(predicate, Some(&Type::Bool), diagnostics);
                if !super::resolver::is_error_type(&pred.ty) && pred.ty != Type::Bool {
                    push_check_diag(
                        diagnostics,
                        err("TYPE", "invalidate predicate must be bool").at_span(predicate.span),
                    );
                }
                if let Some(p2) = p2 {
                    resolver.locals.insert(result.clone(), p2);
                } else {
                    resolver.locals.remove(result);
                }
                if let Some(p1) = p1 {
                    resolver.locals.insert(input.clone(), p1);
                } else {
                    resolver.locals.remove(input);
                }
            }
            Statement::Deliver {
                argument,
                arguments,
                ..
            } => {
                let _ = resolver.expression_recovering(argument, None, diagnostics);
                for arg in arguments {
                    let _ = resolver.expression_recovering(arg, None, diagnostics);
                }
            }
        }
    }
}

fn resolve_state_target_type(
    resolver: &crate::ir::Resolver<'_>,
    path: &[String],
    span: Span,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<Type> {
    if path.is_empty() {
        return None;
    }
    let root_ty = resolver
        .scoped_states
        .get(&path[0])
        .map(|(_, s)| s.field.ty.clone())
        .or_else(|| {
            resolver
                .actor
                .state
                .iter()
                .find(|s| s.field.name == path[0])
                .map(|s| s.field.ty.clone())
        });
    let Some(mut ty) = root_ty else {
        let code = if resolver.actor.derived.iter().any(|d| d.name == path[0]) {
            "DERIVED_READ_ONLY"
        } else {
            "UNKNOWN_STATE"
        };
        push_check_diag(
            diagnostics,
            err(code, format!("cannot mutate {}", path.join("."))).at_span(span),
        );
        return None;
    };
    if let Err(e) = crate::forms::language::writable(&ty, path) {
        push_check_diag(diagnostics, e.with_fallback_span(span));
        return None;
    }
    for field in &path[1..] {
        match crate::types::field(resolver.program, &ty, field) {
            Ok(next) => ty = next,
            Err(e) => {
                push_check_diag(diagnostics, e.with_fallback_span(span));
                return None;
            }
        }
    }
    Some(ty)
}

fn check_capability_invoke_target(
    resolver: &crate::ir::Resolver<'_>,
    capability: &str,
    span: Span,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<Type> {
    if !resolver.actor.uses.iter().any(|u| u == capability) {
        push_check_diag(
            diagnostics,
            err(
                "CAP_DENIED",
                format!("{} cannot use {capability}", resolver.actor.name),
            )
            .at_span(span),
        );
    }
    if let Some(cap) = resolver
        .program
        .capabilities
        .iter()
        .find(|c| c.name == capability)
    {
        return data_type(resolver.program, &cap.store, &cap.field).ok();
    }
    if let Some(op) = resolver
        .program
        .operations
        .iter()
        .find(|o| o.name == capability)
    {
        return Some(op.input.clone());
    }
    push_check_diag(
        diagnostics,
        err("UNKNOWN_CAPABILITY", capability).at_span(span),
    );
    None
}

fn check_nodes_recovering(
    resolver: &mut crate::ir::Resolver<'_>,
    ns: &[Node],
    in_form: bool,
    diagnostics: &mut Vec<Diagnostic>,
) {
    for node in ns {
        match node {
            Node::Text { value } => {
                let resolved = resolver.expression_recovering(value, None, diagnostics);
                if !super::resolver::is_error_type(&resolved.ty)
                    && !matches!(resolved.ty, Type::Text | Type::Number | Type::Bool)
                    && crate::values::scalar(resolver.program, &resolved.ty).is_none()
                {
                    push_check_diag(
                        diagnostics,
                        err(
                            "TYPE",
                            "text interpolation requires a scalar; unwrap/format structured values explicitly",
                        )
                        .at_span(value.span),
                    );
                }
            }
            Node::If {
                condition, yes, no, ..
            } => {
                let cond =
                    resolver.expression_recovering(condition, Some(&Type::Bool), diagnostics);
                if !super::resolver::is_error_type(&cond.ty) && cond.ty != Type::Bool {
                    push_check_diag(
                        diagnostics,
                        err("TYPE", "view if condition must be bool").at_span(condition.span),
                    );
                }
                check_nodes_recovering(resolver, yes, in_form, diagnostics);
                check_nodes_recovering(resolver, no, in_form, diagnostics);
            }
            Node::Each {
                items,
                name,
                key,
                children,
                span,
                ..
            } => {
                if resolver.actor.actions.iter().any(|a| &a.name == name)
                    || resolver.locals.contains_key(name)
                    || resolver.actor.state.iter().any(|s| &s.field.name == name)
                    || resolver.actor.resources.iter().any(|r| &r.name == name)
                    || resolver.actor.derived.iter().any(|d| &d.name == name)
                    || resolver.actor.references.iter().any(|r| &r.name == name)
                    || resolver.scoped_references.contains_key(name)
                    || resolver.program.data.iter().any(|d| &d.name == name)
                {
                    push_check_diag(
                        diagnostics,
                        err("DUPLICATE", "each variable cannot shadow a field").at_span(*span),
                    );
                }
                let ri = resolver.expression_recovering(items, None, diagnostics);
                let item_ty = match &ri.ty {
                    Type::List(inner) => (**inner).clone(),
                    ty if super::resolver::is_error_type(ty) => super::resolver::error_type(),
                    _ => {
                        push_check_diag(
                            diagnostics,
                            err("TYPE", "each requires list<T>").at_span(items.span),
                        );
                        super::resolver::error_type()
                    }
                };
                let prev = resolver.locals.insert(
                    name.clone(),
                    crate::actions::local(name, item_ty, format!("each:{name}"), *span),
                );
                let rk = resolver.expression_recovering(key, None, diagnostics);
                if !super::resolver::is_error_type(&rk.ty)
                    && !matches!(
                        rk.ty,
                        Type::Text | Type::Number | Type::Abstract(_, Constraint::Key)
                    )
                    && crate::values::scalar(resolver.program, &rk.ty).is_none()
                {
                    push_check_diag(
                        diagnostics,
                        err("TYPE", "each key must be text or number").at_span(key.span),
                    );
                }
                check_nodes_recovering(resolver, children, in_form, diagnostics);
                if let Some(prev) = prev {
                    resolver.locals.insert(name.clone(), prev);
                } else {
                    resolver.locals.remove(name);
                }
            }
            Node::Outlet {
                bindings, children, ..
            } => {
                let mut old = Vec::new();
                for (p, e) in bindings {
                    let v = resolver.expression_recovering(e, Some(&p.ty), diagnostics);
                    if !super::resolver::is_error_type(&v.ty)
                        && !crate::types::assignable(&v.ty, &p.ty)
                    {
                        push_check_diag(
                            diagnostics,
                            super::slots::error("slot argument has wrong type").at_span(e.span),
                        );
                    }
                    let local = crate::actions::local(
                        &p.name,
                        p.ty.clone(),
                        format!("outlet:{}", p.name),
                        e.span,
                    );
                    old.push((
                        p.name.clone(),
                        resolver.locals.insert(p.name.clone(), local),
                    ));
                }
                check_nodes_recovering(resolver, children, in_form, diagnostics);
                for (name, prev) in old {
                    if let Some(prev) = prev {
                        resolver.locals.insert(name, prev);
                    } else {
                        resolver.locals.remove(&name);
                    }
                }
            }
            Node::Element {
                span,
                tag,
                attributes,
                children,
                ..
            } => {
                if tag == "slot" && resolver.actor.component {
                    let slot_name = static_attr(attributes, "name").unwrap_or("children");
                    if !resolver.actor.slots.iter().any(|s| s.name == slot_name) {
                        push_check_diag(
                            diagnostics,
                            super::slots::error("unknown slot").at_span(*span),
                        );
                    }
                    for attr in attributes {
                        if let Attribute::Dynamic { value, .. } = attr {
                            let _ = resolver.expression_recovering(value, None, diagnostics);
                        }
                    }
                    check_nodes_recovering(resolver, children, in_form, diagnostics);
                    continue;
                }
                if tag.chars().next().is_some_and(|c| c.is_ascii_uppercase()) {
                    if let Some(comp) = resolver.program.components.iter().find(|c| c.name == *tag)
                    {
                        let prop_map: BTreeMap<String, Type> = comp
                            .props
                            .iter()
                            .map(|p| (p.name.clone(), p.ty.clone()))
                            .collect();
                        let mut any_attr_err = false;
                        for attr in attributes {
                            match attr {
                                Attribute::Dynamic { name, value, .. }
                                    if !name.starts_with("ref:") =>
                                {
                                    let expected = prop_map.get(name);
                                    if expected.is_none() {
                                        any_attr_err = true;
                                        push_check_diag(
                                            diagnostics,
                                            err(
                                                "COMPONENT",
                                                format!("unknown prop {name} on {tag}"),
                                            )
                                            .at_span(attr.span()),
                                        );
                                    }
                                    let v = resolver.expression_recovering(
                                        value,
                                        expected,
                                        diagnostics,
                                    );
                                    if super::resolver::is_error_type(&v.ty) {
                                        any_attr_err = true;
                                    } else if let Some(exp) = expected
                                        && !crate::types::assignable(&v.ty, exp)
                                    {
                                        any_attr_err = true;
                                        push_check_diag(
                                            diagnostics,
                                            err(
                                                "TYPE",
                                                format!("prop {name} on {tag} has wrong type"),
                                            )
                                            .at_span(value.span),
                                        );
                                    }
                                }
                                Attribute::Event {
                                    action, arguments, ..
                                } => {
                                    if resolver.parameters(action).is_none() {
                                        any_attr_err = true;
                                        push_check_diag(
                                            diagnostics,
                                            err("UNKNOWN_ACTION", action).at_span(attr.span()),
                                        );
                                    }
                                    for arg in arguments {
                                        let v =
                                            resolver.expression_recovering(arg, None, diagnostics);
                                        if super::resolver::is_error_type(&v.ty) {
                                            any_attr_err = true;
                                        }
                                    }
                                }
                                _ => {}
                            }
                        }
                        if !any_attr_err
                            && let Err(e) =
                                super::views::nodes(resolver, std::slice::from_ref(node), in_form)
                        {
                            push_check_diag(diagnostics, e.with_fallback_span(*span));
                        }
                    } else {
                        push_check_diag(
                            diagnostics,
                            err("COMPONENT", format!("unknown component {tag}")).at_span(*span),
                        );
                        for attr in attributes {
                            if let Attribute::Dynamic { value, .. } = attr {
                                let _ = resolver.expression_recovering(value, None, diagnostics);
                            }
                        }
                    }
                    check_nodes_recovering(resolver, children, in_form, diagnostics);
                    continue;
                }
                if tag == "host" {
                    if let Err(e) =
                        super::views::nodes(resolver, std::slice::from_ref(node), in_form)
                    {
                        push_check_diag(diagnostics, e.with_fallback_span(*span));
                    }
                    continue;
                }
                if !(resolver.target.tag)(tag) {
                    push_check_diag(
                        diagnostics,
                        err("DOM_TAG", format!("unsupported element {tag}")).at_span(*span),
                    );
                    for attr in attributes {
                        if let Attribute::Dynamic { value, .. } = attr {
                            let _ = resolver.expression_recovering(value, None, diagnostics);
                        }
                    }
                    check_nodes_recovering(resolver, children, in_form, diagnostics);
                    continue;
                }
                let attr_names: Vec<(String, Span)> =
                    attributes.iter().map(|a| (a.name(), a.span())).collect();
                unique_collect(
                    attr_names.iter().map(|(n, s)| (n.as_str(), *s)),
                    "attribute",
                    diagnostics,
                );
                let input_type = static_attr(attributes, "type").unwrap_or("text");
                let button_type = static_attr(attributes, "type").unwrap_or("button");
                let activation =
                    match crate::language::activation::binding(resolver, tag, attributes) {
                        Ok(a) => a,
                        Err(e) => {
                            push_check_diag(diagnostics, e.with_fallback_span(*span));
                            None
                        }
                    };
                for attr in attributes {
                    check_element_attr_recovering(
                        resolver,
                        tag,
                        input_type,
                        button_type,
                        attributes,
                        activation.as_ref(),
                        attr,
                        diagnostics,
                    );
                }
                if let Err(e) =
                    (resolver.target.structure)(tag, attributes, !children.is_empty(), in_form)
                {
                    push_check_diag(diagnostics, e.with_fallback_span(*span));
                }
                check_nodes_recovering(resolver, children, in_form || tag == "form", diagnostics);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn check_element_attr_recovering(
    resolver: &mut crate::ir::Resolver<'_>,
    tag: &str,
    input_type: &str,
    button_type: &str,
    attributes: &[Attribute],
    activation: Option<&crate::ir::Activation>,
    attr: &Attribute,
    diagnostics: &mut Vec<Diagnostic>,
) {
    match attr {
        Attribute::Types { .. } => {
            push_check_diag(
                diagnostics,
                err(
                    "GENERIC",
                    "type applications must be specialized before view checking",
                )
                .at_span(attr.span()),
            );
        }
        Attribute::Static { name, value, .. } => {
            if let Err(e) = (resolver.target.static_attribute)(tag, name, value) {
                push_check_diag(diagnostics, e.with_fallback_span(attr.span()));
            }
        }
        Attribute::Bind {
            property, state, ..
        } => {
            let expected = match (resolver.target.binding_type)(tag, input_type, property) {
                Ok(ty) => ty,
                Err(e) => {
                    push_check_diag(diagnostics, e.with_fallback_span(attr.span()));
                    return;
                }
            };
            if resolver.actor.derived.iter().any(|d| &d.name == state) {
                push_check_diag(
                    diagnostics,
                    err(
                        "DERIVED_READ_ONLY",
                        format!("computed field {state} cannot be an input binding"),
                    )
                    .at_span(attr.span()),
                );
                return;
            }
            let path: Vec<String> = state.split('.').map(str::to_owned).collect();
            let Some(ty) = resolve_state_target_type(resolver, &path, attr.span(), diagnostics)
            else {
                return;
            };
            let compatible = ty == expected
                || expected == Type::Text && crate::values::text_type(resolver.program, &ty);
            let compatible = if resolver.target.profile == crate::web::profile::Profile::Uix1 {
                crate::web::native::binding_accepts(
                    resolver.program,
                    tag,
                    input_type,
                    property,
                    &ty,
                    attributes,
                )
                .unwrap_or(compatible)
            } else {
                compatible
            };
            if !compatible {
                push_check_diag(
                    diagnostics,
                    err("TYPE", "binding state type does not match control").at_span(attr.span()),
                );
            }
        }
        Attribute::Dynamic { name, value, .. } => {
            if name.starts_with("activate:") {
                return;
            }
            if let Some(event) = name.strip_prefix("event:") {
                if resolver.target.profile != crate::web::profile::Profile::Uix1
                    || !["keydown", "textkeydown", "pointerdown"].contains(&event)
                {
                    push_check_diag(
                        diagnostics,
                        err(
                            "UIX_EVENT_POLICY",
                            "event policy requires the native profile and keydown, textkeydown or pointerdown",
                        )
                        .at_span(attr.span()),
                    );
                }
                return;
            }
            if let Some((kind, operation)) = name.split_once(':')
                && ["route", "external"].contains(&kind)
            {
                let v = resolver.expression_recovering(value, None, diagnostics);
                if resolver.actor.component
                    || tag != "a"
                    || !resolver.actor.uses.iter().any(|n| n == operation)
                {
                    push_check_diag(
                        diagnostics,
                        err(
                            "CAP_DENIED",
                            "native links require the owning actor's explicit operation",
                        )
                        .at_span(attr.span()),
                    );
                } else if let Some(op) = resolver
                    .program
                    .operations
                    .iter()
                    .find(|o| o.name == operation)
                    && !super::resolver::is_error_type(&v.ty)
                    && v.ty != op.input
                {
                    push_check_diag(
                        diagnostics,
                        err(
                            "REFERENCE_TYPE",
                            "native link requires a destination of its declared type",
                        )
                        .at_span(value.span),
                    );
                }
                return;
            }
            if name.starts_with("drag:") {
                if let Err(e) = super::drag::attribute(resolver, tag, attributes, name, value) {
                    push_check_diag(diagnostics, e.with_fallback_span(attr.span()));
                }
                return;
            }
            let expected_ctx = (name == "anchor").then_some(&Type::Anchor);
            let resolved = resolver.expression_recovering(value, expected_ctx, diagnostics);
            if super::resolver::is_error_type(&resolved.ty) {
                return;
            }
            if resolver.target.profile == crate::web::profile::Profile::Uix1
                && let Some(accepted) =
                    crate::web::native::reference_accepts(tag, attributes, name, &resolved.ty)
            {
                if !accepted {
                    push_check_diag(
                        diagnostics,
                        err(
                            "REFERENCE_TYPE",
                            "reference attachment kind or relationship value shape is incompatible with this element",
                        )
                        .at_span(resolved.span),
                    );
                }
                return;
            }
            if name.starts_with("style:") {
                if let Err(e) = crate::web::typed_styles::check_binding(resolver.program, name) {
                    push_check_diag(diagnostics, e.with_fallback_span(attr.span()));
                } else if resolved.ty != Type::Number {
                    push_check_diag(
                        diagnostics,
                        err("TYPE", "style parameters require number values")
                            .at_span(resolved.span),
                    );
                }
                return;
            }
            let expected = match (resolver.target.dynamic_type)(tag, input_type, name) {
                Ok(ty) => ty,
                Err(e) => {
                    push_check_diag(diagnostics, e.with_fallback_span(attr.span()));
                    return;
                }
            };
            let matches = if resolver.target.profile == crate::web::profile::Profile::Uix1 {
                crate::web::native::dynamic_accepts(resolver.program, tag, name, &resolved.ty)
                    .unwrap_or(resolved.ty == expected)
            } else {
                resolved.ty == expected
            };
            if !matches {
                if resolver.target.profile == crate::web::profile::Profile::Uix1 {
                    push_check_diag(
                        diagnostics,
                        err(
                            "UIX_ATTRIBUTE_TYPE",
                            format!(
                                "{name} requires {expected:?}; change the expression to the declared attribute type"
                            ),
                        )
                        .at_span(resolved.span),
                    );
                } else {
                    push_check_diag(
                        diagnostics,
                        err("TYPE", "dynamic attribute type mismatch").at_span(resolved.span),
                    );
                }
            }
        }
        Attribute::Event {
            event,
            action,
            arguments,
            ..
        } => {
            let params = resolver.parameters(action).map(|p| p.to_vec());
            if params.is_none() {
                push_check_diag(
                    diagnostics,
                    err("UNKNOWN_ACTION", action).at_span(attr.span()),
                );
            }
            let payload = if event == "activation" {
                match activation {
                    Some(descriptor) => Some(crate::language::events::local_type(
                        Type::Outcome(Box::new(descriptor.output.clone())),
                        &format!("activation:{}", descriptor.operation),
                    )),
                    None => {
                        push_check_diag(
                            diagnostics,
                            err(
                                "UIX_ACTIVATION",
                                "activation result requires an operation binding",
                            )
                            .at_span(attr.span()),
                        );
                        None
                    }
                }
            } else {
                if let Err(e) = (resolver.target.event)(tag, button_type, event) {
                    push_check_diag(diagnostics, e.with_fallback_span(attr.span()));
                }
                crate::language::events::local(event).ok()
            };
            let old_event = payload.map(|p| resolver.locals.insert("event".into(), p));
            if let Some(parameters) = params {
                if parameters.len() != arguments.len() {
                    push_check_diag(
                        diagnostics,
                        err(
                            if resolver.actor.component {
                                "COMPONENT"
                            } else {
                                "TYPE"
                            },
                            "event/action arity mismatch",
                        )
                        .at_span(attr.span()),
                    );
                }
                for (index, arg) in arguments.iter().enumerate() {
                    let expected = parameters.get(index).map(|p| &p.ty);
                    let v = resolver.expression_recovering(arg, expected, diagnostics);
                    if let Some(exp) = expected
                        && !super::resolver::is_error_type(&v.ty)
                        && !crate::types::assignable(&v.ty, exp)
                    {
                        push_check_diag(
                            diagnostics,
                            err(
                                if resolver.actor.component {
                                    "COMPONENT"
                                } else {
                                    "TYPE"
                                },
                                "event argument type mismatch",
                            )
                            .at_span(v.span),
                        );
                    }
                }
            } else {
                for arg in arguments {
                    let _ = resolver.expression_recovering(arg, None, diagnostics);
                }
            }
            if let Some(prev) = old_event {
                if let Some(prev) = prev {
                    resolver.locals.insert("event".into(), prev);
                } else {
                    resolver.locals.remove("event");
                }
            }
        }
    }
}
