use crate::{Diagnostic, ast::*};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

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
    pub(crate) flow_contract: crate::flow_contract::analysis::Report,
    pub(crate) flow_contract_identity: String,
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
    check_target(
        program.clone(),
        policy,
        &crate::backends::web::admission::TARGET,
        None,
        crate::web::embed::AssetDelivery::Files,
        None,
    )
    .map_err(|error| {
        error
            .with_fallback_span(program.span)
            .locate(&program.sources)
    })
}
pub fn check_profile<'a>(
    program: &'a Program,
    policy: &'a Policy,
    profile: crate::backends::web::profile::Profile,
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
    check_contract_impl(
        program,
        policy,
        profile,
        contract,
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
    check_contract_impl(program, policy, profile, contract, Some(capture))
}

fn check_contract_impl<'a>(
    program: &'a Program,
    policy: &'a Policy,
    profile: crate::backends::web::profile::Profile,
    contract: ContractOptions<'_>,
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
    )
    .map_err(|error| {
        error
            .with_fallback_span(program.span)
            .locate(&program.sources)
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
    let (references, asset_types, formatting_types, document_feature, editor_feature) =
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
            let mut resolver = crate::ir::Resolver::in_environment(
                program,
                super::environment::Environment::function(f),
                policy,
                target,
            )?;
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
    let components = crate::language::components::check_templates_with_warnings(
        program,
        policy,
        target,
        &mut resolution_work,
        &mut warnings,
        &mut has_default_match,
    )?;
    let mut typed_actors = vec![];
    for actor in &program.actors {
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
            let mut resolver = crate::ir::Resolver::new(program, actor, policy, target)?;
            let derived = resolver.definitions()?;
            let resources = crate::actions::resources(&mut resolver)?;
            let mut actions = vec![];
            for action in &actor.actions {
                actions.push(crate::actions::compile(&mut resolver, action)?);
            }
            let view = nodes(&mut resolver, &actor.view, false)?;
            let interactions = super::drag::compile(&mut resolver, &view)?;
            (target.check_ids)(&actor.view)?;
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
            let mut reactivity =
                crate::analysis::dependencies::reactivity(&view, &resources, &actions)?;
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
            });
            Ok(())
        })()
        .map_err(|error| error.with_fallback_span(actor.span))?;
    }
    let event_policies = typed_actors
        .iter()
        .any(|a| crate::language::events::has_policies(&a.view));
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
        super::activation::operations(&actor.view, &mut activated);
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
            .any(|actor| super::events::has_keyboard(&actor.view));
    let text_key_feature = program.native_profile
        && typed_actors
            .iter()
            .any(|actor| super::events::has_text_keyboard(&actor.view));
    let observer_feature = program.native_profile
        && typed_actors
            .iter()
            .any(|actor| super::events::has_observers(&actor.view));
    let pointer_boundary_feature = program.native_profile
        && typed_actors
            .iter()
            .any(|actor| super::events::has_pointer_boundaries(&actor.view));
    let countdown_feature = program.native_profile
        && configuration.operations.values().any(|op| {
            configuration
                .providers
                .get(&op.binding)
                .is_some_and(|b| (target.countdown_service)(b, op.kind))
        });
    let reader_feature = program.operations.iter().any(|op| {
        configuration
            .operations
            .get(&op.name)
            .and_then(|contract| configuration.providers.get(&contract.binding))
            .is_some_and(|binding| {
                (target.input_port)(binding, op.kind) == crate::providers::InputPort::BundledView
            })
    });
    let editor_operations: BTreeSet<_> = configuration
        .operations
        .iter()
        .filter_map(|(name, op)| {
            configuration
                .providers
                .get(&op.binding)
                .filter(|binding| {
                    (target.input_port)(binding, op.kind) == crate::providers::InputPort::EditorView
                })
                .map(|_| name.clone())
        })
        .collect();
    fn host_references(
        nodes: &[crate::ir::Node],
        editors: &BTreeSet<String>,
        readers: &BTreeSet<String>,
    ) -> Result<bool, Diagnostic> {
        use crate::ir::Node;
        let mut present = false;
        for node in nodes {
            match node {
                Node::Host {
                    operation,
                    reference: Some(reference),
                    ..
                } if reference.ty == Type::ElementRef(crate::values::references::Kind::Reader)
                    && !readers.contains(operation) =>
                {
                    return Err(err(
                        "REFERENCE_TYPE",
                        "reader refs attach only to registered document_reader v2 views",
                    )
                    .at_span(reference.span));
                }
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
                | Node::Fragment { children, .. } => {
                    present |= host_references(children, editors, readers)?
                }
                Node::If { yes, no, .. } => {
                    present |= host_references(yes, editors, readers)?;
                    present |= host_references(no, editors, readers)?;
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
    let reader_operations: BTreeSet<_> = configuration
        .operations
        .iter()
        .filter_map(|(name, op)| {
            configuration
                .providers
                .get(&op.binding)
                .filter(|b| b.adapter.as_deref() == Some("document_reader_v2"))
                .map(|_| name.clone())
        })
        .collect();
    for actor in &typed_actors {
        super::anchors::validate_cycles(&actor.view)?;
        host_reference_feature |=
            host_references(&actor.view, &editor_operations, &reader_operations)?;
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
    let reader_v2 = configuration
        .providers
        .values()
        .any(|b| b.adapter.as_deref() == Some("document_reader_v2"));
    let motion_feature = crate::web::styles::animations::geometric(&program.styles);
    let anchor_feature = typed_actors
        .iter()
        .any(|a| super::anchors::present(&a.view))
        || program
            .actors
            .iter()
            .flat_map(|a| &a.references)
            .chain(program.components.iter().flat_map(|c| &c.references))
            .any(|r| r.kind == crate::values::references::Kind::Reader);
    let refusal_feature = typed_actors
        .iter()
        .any(|a| crate::web::control_invalid::present(&a.view));
    let interaction_feature = reader_v2
        || typed_actors
            .iter()
            .any(|a| crate::web::control_invalid::present(&a.view))
        || program
            .styles
            .iter()
            .any(|s| s.parameter.is_some() || crate::web::styles::animations::new_rule(s))
        || typed_actors.iter().any(|a| new_elements(&a.view));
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
    let mut ir = crate::ir::Program {
        provider_bindings: BTreeMap::new(),
        runtime_limits: crate::limits::CompilerLimits::current().runtime_overrides(),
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
    if target.profile == crate::web::profile::Profile::Uix1 {
        for component in &ir.components {
            crate::web::native::definition_content(&component.view)?;
            crate::web::native_selection::validate(program, &component.view)?;
        }
        for actor in &ir.actors {
            crate::web::native::content(&actor.view, None, false)?;
            crate::web::native_selection::validate(program, &actor.view)?;
            crate::web::native::warnings(&actor.view, &mut warnings);
        }
    }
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
    (target.links)(program, configuration)?;
    let mut schemas = crate::language::builtins::records_for(program);
    if !asset_feature {
        schemas.remove("ImageEvent");
    }
    if !formatting_feature {
        for name in super::formatting::records().keys() {
            schemas.remove(name);
        }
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
        .with_documents(document_feature)
        .with_document_reader(reader_feature)
        .with_document_interaction(reader_v2)
        .with_motion_and_refusal(motion_feature, refusal_feature)
        .with_graphics(crate::web::styles::graphics::present(&program.styles))
        .with_anchors(anchor_feature)
        .with_editor_anchors(
            anchor_feature
                && ir
                    .actors
                    .iter()
                    .any(|a| super::anchors::editor_selection(&a.view)),
        )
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
        ExprKind::List(items) | ExprKind::Call(_, items) => items.iter().any(expr_uses_let),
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
    ir.components
        .iter()
        .any(|c| c.actions.iter().any(|a| statements_use_let(&a.body)) || nodes_use_let(&c.view))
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
                || nodes_use_let(&a.view)
        })
}
