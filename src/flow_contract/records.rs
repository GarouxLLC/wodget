//! Review-record schemas frozen by IFC-FLOW1: the actor inventory, the
//! resolved contract record, the comparison result and discovery, with their
//! closed vocabularies. Schemas and names only: nothing here reads a file or
//! a program, and the compiler produces none of these records until IFC-REV1.
//! See `docs/flow-contract-review-records.md`.
use super::contract::NodeKind;
use super::schema::{OWNER, array, document, names as name_list, reference, shared_defs};
use super::vocabulary::{
    AdapterEffect, ContractStatus, EFFECT_FAMILIES, HostEffect, LifecyclePort, OperationKind,
    RuleStatus, UnresolvedReason, host_adapter_effect, names,
};
use crate::providers::Transport;
use crate::providers::host::HostAdapter;
use serde_json::{Value, json};

pub const RECORD_SCHEMA_VERSION: u64 = 1;
/// Bound on every list of declarations in a record. A record that would
/// exceed a bound is an error at IFC-REV1, never a truncated record.
pub const MAX_ENTRIES: usize = crate::limits::DEFAULT.flow_record_entries;
pub const MAX_CHANGES: usize = crate::limits::DEFAULT.flow_record_changes;
/// The statement of a comparison that lacks an input.
pub const BASELINE_UNAVAILABLE: &str = "Baseline unavailable: a side of this comparison has no retained input. This is not a report of no changes and not a report that everything was added.";

names! {
    /// One classification per change. Fixed by the change code alone.
    ChangeClass { Loosens => "loosens", Tightens => "tightens", Changes => "changes", Descriptive => "descriptive" }
}

names! {
    /// The three comparisons. Each is a function of its two inputs only.
    ComparisonKind { AuthoredContract => "authored_contract", ResolvedContract => "resolved_contract", ActorInventory => "actor_inventory" }
}

impl ComparisonKind {
    /// The limit a completed comparison of this kind states. Spec section 7.3
    /// gives one sentence for the declared prohibitions and the declared
    /// actor authority together; one comparison has only two inputs, so each
    /// kind states what those inputs establish and no more.
    pub const fn no_changes_limit(self) -> &'static str {
        match self {
            Self::AuthoredContract => {
                "No changes means the two contracts declare the same prohibitions. It says nothing about declared actor authority or about what a rule resolves to in a program. It does not mean the program's flows are the same: a flow the contract does not prohibit can appear or disappear without changing either artifact."
            }
            Self::ResolvedContract => {
                "No changes means every rule and node resolved to the same declarations with the same status. Field paths are compared by the authored contract comparison and declared actor authority by the actor inventory comparison. It does not mean the program's flows are the same: a flow the contract does not prohibit can appear or disappear without changing either artifact."
            }
            Self::ActorInventory => {
                "No changes means the declared actor authority is the same. It says nothing about declared prohibitions. It does not mean the program's flows are the same: a flow the contract does not prohibit can appear or disappear without changing either artifact."
            }
        }
    }
}

names! {
    /// A comparison either compared its two inputs or says why it did not.
    ComparisonOutcome { Compared => "compared", BaselineUnavailable => "baseline_unavailable", VersionError => "version_error" }
}

names! {
    /// Why two inputs are not declared comparable.
    VersionErrorReason { SchemaVersion => "schema_version", AnalysisVersion => "analysis_version" }
}

names! {
    /// How a capability declaration is bound. `none` is a store write, which
    /// has no provider.
    ProviderKind { Neutral => "neutral", Host => "host", Wire => "wire", Json => "json", Ndjson => "ndjson", None => "none" }
}

names! {
    /// What a contract node resolved to in the resolved contract record.
    ResolutionKind { InputSite => "input_site", CapabilityPort => "capability_port", HostEffect => "host_effect", Unresolved => "unresolved" }
}

/// The frozen provider kind of a binding transport. Exhaustive by
/// construction: a new transport does not compile until it is recorded here.
pub const fn provider_kind(transport: &Transport) -> ProviderKind {
    match transport {
        Transport::Neutral => ProviderKind::Neutral,
        Transport::Wire => ProviderKind::Wire,
        Transport::Host => ProviderKind::Host,
        Transport::Json => ProviderKind::Json,
        Transport::Ndjson => ProviderKind::Ndjson,
    }
}

names! {
    /// The members a change `subject` can hold. Which of them one code
    /// carries is fixed by the code.
    SubjectMember {
        Rule => "rule", RenamedTo => "renamed_to", Node => "node", Actor => "actor",
        Capability => "capability", Store => "store", Field => "field", Port => "port",
        EffectPort => "effect_port", Input => "input", Owner => "owner", Effect => "effect",
        Component => "component", Behavior => "behavior", Action => "action",
        Resource => "resource", View => "view",
    }
}

macro_rules! change_codes {
    ($($variant:ident => $text:literal, $comparison:ident, $class:ident,
        [$($member:ident),+] $(, one_of [$($choice:ident),+])?;)+) => {
        names! {
            /// The closed change-code set of the three comparisons. A code's
            /// comparison and classification are fixed by the code.
            ChangeCode { $($variant => $text),+ }
        }
        impl ChangeCode {
            pub const fn class(self) -> ChangeClass {
                match self { $(Self::$variant => ChangeClass::$class),+ }
            }
            /// The one comparison that can emit this code.
            pub const fn comparison(self) -> ComparisonKind {
                match self { $(Self::$variant => ComparisonKind::$comparison),+ }
            }
            /// The `subject` members every entry of this code carries.
            pub const fn subject(self) -> &'static [SubjectMember] {
                match self { $(Self::$variant => &[$(SubjectMember::$member),+]),+ }
            }
            /// When not empty, an entry carries exactly one of these as well.
            pub const fn subject_choice(self) -> &'static [SubjectMember] {
                match self { $(Self::$variant => &[$($(SubjectMember::$choice),+)?]),+ }
            }
        }
    };
}

change_codes! {
    ContractRuleAdded => "contract_rule_added", AuthoredContract, Tightens, [Rule];
    ContractRuleRemoved => "contract_rule_removed", AuthoredContract, Loosens, [Rule];
    ContractRuleRenamed => "contract_rule_renamed", AuthoredContract, Changes, [Rule, RenamedTo];
    ContractRuleEndpointChanged => "contract_rule_endpoint_changed", AuthoredContract, Changes, [Rule];
    ContractNodeAdded => "contract_node_added", AuthoredContract, Changes, [Node];
    ContractNodeRemoved => "contract_node_removed", AuthoredContract, Changes, [Node];
    ContractNodePathWidened => "contract_node_path_widened", AuthoredContract, Tightens, [Node];
    ContractNodePathNarrowed => "contract_node_path_narrowed", AuthoredContract, Loosens, [Node];
    ContractNodeEndpointChanged => "contract_node_endpoint_changed", AuthoredContract, Changes, [Node];
    ContractNodeLabelChanged => "contract_node_label_changed", AuthoredContract, Descriptive, [Node];
    ResolvedRuleAdded => "resolved_rule_added", ResolvedContract, Tightens, [Rule];
    ResolvedRuleRemoved => "resolved_rule_removed", ResolvedContract, Loosens, [Rule];
    ResolvedRuleEndpointChanged => "resolved_rule_endpoint_changed", ResolvedContract, Changes, [Rule];
    ResolvedRuleStatusChanged => "resolved_rule_status_changed", ResolvedContract, Changes, [Rule];
    ResolvedEndpointUnresolved => "resolved_endpoint_unresolved", ResolvedContract, Changes, [Node];
    ResolvedEndpointResolved => "resolved_endpoint_resolved", ResolvedContract, Changes, [Node];
    ResolvedEndpointChanged => "resolved_endpoint_changed", ResolvedContract, Changes, [Node];
    ResolvedProviderRebound => "resolved_provider_rebound", ResolvedContract, Changes, [Node];
    ResolvedSchemaChanged => "resolved_schema_changed", ResolvedContract, Changes, [Node];
    ResolvedActorsChanged => "resolved_actors_changed", ResolvedContract, Changes, [Node];
    ActorAdded => "actor_added", ActorInventory, Loosens, [Actor];
    ActorRemoved => "actor_removed", ActorInventory, Tightens, [Actor];
    ActorReadAdded => "actor_read_added", ActorInventory, Loosens, [Actor, Store];
    ActorReadRemoved => "actor_read_removed", ActorInventory, Tightens, [Actor, Store];
    ActorUseAdded => "actor_use_added", ActorInventory, Loosens, [Actor, Capability];
    ActorUseRemoved => "actor_use_removed", ActorInventory, Tightens, [Actor, Capability];
    ActorInvocationAdded => "actor_invocation_added", ActorInventory, Loosens, [Actor, Capability], one_of [Action, Resource, View];
    ActorInvocationRemoved => "actor_invocation_removed", ActorInventory, Tightens, [Actor, Capability], one_of [Action, Resource, View];
    ActorInputSiteAdded => "actor_input_site_added", ActorInventory, Loosens, [Actor, Input];
    ActorInputSiteRemoved => "actor_input_site_removed", ActorInventory, Tightens, [Actor, Input];
    ActorUnnamedInputSitesIncreased => "actor_unnamed_input_sites_increased", ActorInventory, Loosens, [Actor, Owner];
    ActorUnnamedInputSitesDecreased => "actor_unnamed_input_sites_decreased", ActorInventory, Tightens, [Actor, Owner];
    ActorHostEffectAdded => "actor_host_effect_added", ActorInventory, Loosens, [Actor, Effect];
    ActorHostEffectRemoved => "actor_host_effect_removed", ActorInventory, Tightens, [Actor, Effect];
    ActorInstantiationAdded => "actor_instantiation_added", ActorInventory, Loosens, [Actor], one_of [Component, Behavior];
    ActorInstantiationRemoved => "actor_instantiation_removed", ActorInventory, Tightens, [Actor], one_of [Component, Behavior];
    CapabilityAdded => "capability_added", ActorInventory, Loosens, [Capability];
    CapabilityRemoved => "capability_removed", ActorInventory, Tightens, [Capability];
    CapabilityBecameMutation => "capability_became_mutation", ActorInventory, Loosens, [Capability];
    CapabilityBecameQuery => "capability_became_query", ActorInventory, Tightens, [Capability];
    CapabilityKindChanged => "capability_kind_changed", ActorInventory, Changes, [Capability];
    CapabilityWriteTargetChanged => "capability_write_target_changed", ActorInventory, Changes, [Capability];
    CapabilityPortSchemaChanged => "capability_port_schema_changed", ActorInventory, Changes, [Capability, Port];
    CapabilityEffectPortAdded => "capability_effect_port_added", ActorInventory, Loosens, [Capability, EffectPort];
    CapabilityEffectPortRemoved => "capability_effect_port_removed", ActorInventory, Tightens, [Capability, EffectPort];
    CapabilityEffectPortChanged => "capability_effect_port_changed", ActorInventory, Changes, [Capability, EffectPort];
    CapabilityProviderChanged => "capability_provider_changed", ActorInventory, Changes, [Capability];
    StoreAdded => "store_added", ActorInventory, Loosens, [Store];
    StoreRemoved => "store_removed", ActorInventory, Tightens, [Store];
    StoreFieldAdded => "store_field_added", ActorInventory, Loosens, [Store, Field];
    StoreFieldRemoved => "store_field_removed", ActorInventory, Tightens, [Store, Field];
}

fn choice<T: Copy>(all: &[T], name: impl Fn(T) -> &'static str) -> Value {
    json!({"enum":name_list(all, name)})
}
/// A closed object whose members are all required except those in `optional`.
fn closed(properties: Value, optional: &[&str]) -> Value {
    let required: Vec<String> = properties
        .as_object()
        .into_iter()
        .flat_map(|members| members.keys())
        .filter(|key| !optional.contains(&key.as_str()))
        .cloned()
        .collect();
    json!({"type":"object","properties":properties,"required":required,"additionalProperties":false})
}
fn kinded(kind: &str, mut properties: Value, optional: &[&str]) -> Value {
    properties["kind"] = json!({"const":kind});
    closed(properties, optional)
}
/// A list of distinct identifiers. Every such list is sorted ascending.
fn set(item: Value, max: usize) -> Value {
    let mut list = array(item, max);
    list["uniqueItems"] = json!(true);
    list
}
fn ids(definition: &str) -> Value {
    set(reference(definition), crate::limits::flow_record_entries())
}
fn effect_id() -> Value {
    choice(HostEffect::ALL, HostEffect::name)
}

/// The resolved provider identity of one capability declaration. Identities
/// and digests only: no configuration value, URL, host or credential.
fn provider() -> Value {
    let digest = || reference("digest");
    let id = || reference("identifier");
    let legacy = [ProviderKind::Wire, ProviderKind::Json, ProviderKind::Ndjson];
    json!({"oneOf":[
        kinded(
            ProviderKind::Neutral.name(),
            json!({"binding":id(),"binding_digest":digest(),"export":id(),"contract_digest":digest(),"operation":id()}),
            &[],
        ),
        kinded(
            ProviderKind::Host.name(),
            json!({"adapter":choice(HostAdapter::ALL, HostAdapter::name),"binding_digest":digest()}),
            &[],
        ),
        closed(json!({"kind":choice(&legacy, ProviderKind::name),"binding_digest":digest()}), &[]),
        kinded(ProviderKind::None.name(), json!({}), &[])
    ]})
}

/// Definitions shared by the four record schemas.
fn defs() -> Value {
    let mut defs = shared_defs();
    defs["digest"] = json!({"type":"string","pattern":"^[0-9a-f]{64}$"});
    defs["identifier"] = json!({"type":"string","minLength":1,"maxLength":1024,"pattern":"^[A-Za-z0-9_/.:$<> ,-]+$","not":{"pattern":"^([A-Za-z]:)?/"}});
    defs["owner"] = json!({"type":"string","maxLength":1024,"pattern":format!("^{OWNER}$")});
    defs["member"] = json!({"type":"string","maxLength":2049,"pattern":r"^[A-Za-z_][A-Za-z0-9_-]*(\.[A-Za-z_][A-Za-z0-9_-]*)?$"});
    defs["version"] =
        json!({"type":"string","minLength":1,"maxLength":128,"pattern":"^[A-Za-z0-9._+-]+$"});
    defs["provider"] = provider();
    defs
}

fn record(name: &str, mut properties: Value, optional: &[&str]) -> Value {
    properties["schema_version"] = json!({"const":RECORD_SCHEMA_VERSION});
    document(name, closed(properties, optional), defs())
}

/// One capability declaration. The inventory form carries identities; the
/// discovery form says what a contract may select.
fn capability(discovery: bool) -> Value {
    let mut port = json!({"port":choice(LifecyclePort::ALL, LifecyclePort::name),"schema":reference("digest")});
    let mut effect = json!({
        "id":reference("identifier"),
        "direction":{"enum":["ingress","egress"]},
        "family":{"enum":EFFECT_FAMILIES}
    });
    let mut properties =
        json!({"name":reference("name"),"kind":choice(OperationKind::ALL, OperationKind::name)});
    if discovery {
        port["role"] = json!({"enum":["source","sink","not_selectable"]});
        effect["selectable"] = json!({"const":false});
    } else {
        effect["schema"] = reference("digest");
        properties["writes"] = closed(
            json!({"store":reference("name"),"field":reference("name")}),
            &[],
        );
        properties["provider"] = reference("provider");
    }
    properties["ports"] = array(closed(port, &["schema"]), LifecyclePort::ALL.len());
    properties["effect_ports"] = array(closed(effect, &[]), crate::limits::flow_record_entries());
    let mut capability = closed(properties, &["writes"]);
    if !discovery {
        // Only a neutral provider has effect ports, and admission requires
        // these two of every neutral operation.
        let holds =
            |id: &str| json!({"contains":{"properties":{"id":{"const":id}},"required":["id"]}});
        capability["if"] = json!({"properties":{"provider":{"properties":{"kind":{"const":ProviderKind::Neutral.name()}},"required":["kind"]}},"required":["provider"]});
        capability["then"] = json!({"properties":{"effect_ports":{"allOf":[holds("pn.identity"),holds("pn.completion")]}}});
        capability["else"] = json!({"properties":{"effect_ports":{"maxItems":0}}});
    }
    capability
}

/// What each actor is declared to read, write and invoke (spec section 7.2).
pub fn actor_inventory() -> Value {
    let usage = closed(
        json!({"capability":reference("name"),"actions":ids("member"),"resources":ids("member"),"view":{"type":"boolean"}}),
        &[],
    );
    let unnamed = closed(
        json!({"owner":reference("owner"),"count":{"type":"integer","minimum":1}}),
        &[],
    );
    let actor = closed(
        json!({
            "name":reference("name"),
            "reads":ids("name"),
            "uses":array(usage, crate::limits::flow_record_entries()),
            "input_sites":ids("input"),
            "unnamed_input_sites":array(unnamed, crate::limits::flow_record_entries()),
            "host_effects":set(effect_id(), HostEffect::ALL.len()),
            "components":ids("identifier"),
            "behaviors":ids("identifier")
        }),
        &[],
    );
    let store = closed(json!({"name":reference("name"),"fields":ids("name")}), &[]);
    record(
        "actor-inventory",
        json!({
            "compiler_version":reference("version"),
            "actors":array(actor, crate::limits::flow_record_entries()),
            "capabilities":array(capability(false), crate::limits::flow_record_entries()),
            "stores":array(store, crate::limits::flow_record_entries())
        }),
        &[],
    )
}

/// What each contract node resolved to and each rule's status.
pub fn resolved_contract() -> Value {
    let concerned = |kind: ResolutionKind, mut properties: Value, optional: &[&str]| {
        properties["used"] = json!({"type":"boolean"});
        properties["actors"] = ids("name");
        kinded(kind.name(), properties, optional)
    };
    let ports: Vec<&str> = LifecyclePort::ALL
        .iter()
        .filter(|port| **port != LifecyclePort::Cleanup)
        .map(|port| port.name())
        .collect();
    let resolution = json!({"oneOf":[
        concerned(ResolutionKind::InputSite, json!({"input":reference("input")}), &[]),
        concerned(
            ResolutionKind::CapabilityPort,
            json!({
                "capability":reference("name"),
                "operation_kind":choice(OperationKind::ALL, OperationKind::name),
                "port":{"enum":ports},
                "schema":reference("digest"),
                "provider":reference("provider")
            }),
            &["schema"],
        ),
        concerned(ResolutionKind::HostEffect, json!({"effect":effect_id()}), &[]),
        kinded(
            ResolutionKind::Unresolved.name(),
            json!({"reason":choice(UnresolvedReason::ALL, UnresolvedReason::name)}),
            &[],
        )
    ]});
    let mut node = closed(
        json!({"id":reference("id"),"kind":choice(NodeKind::ALL, NodeKind::name),"resolution":resolution}),
        &[],
    );
    // A source resolves to an input site or an inbound port; a sink to the
    // request port or a host effect. Either may be unresolved.
    let inbound: Vec<&str> = ports
        .iter()
        .copied()
        .filter(|port| *port != LifecyclePort::Request.name())
        .collect();
    let resolves = |kinds: [ResolutionKind; 2], ports: Value| {
        let mut kinds: Vec<&str> = kinds.iter().map(|kind| kind.name()).collect();
        kinds.push(ResolutionKind::Unresolved.name());
        json!({"properties":{"resolution":{"properties":{"kind":{"enum":kinds},"port":ports}}}})
    };
    node["if"] =
        json!({"properties":{"kind":{"const":NodeKind::Source.name()}},"required":["kind"]});
    node["then"] = resolves(
        [ResolutionKind::InputSite, ResolutionKind::CapabilityPort],
        json!({"enum":inbound}),
    );
    node["else"] = resolves(
        [ResolutionKind::CapabilityPort, ResolutionKind::HostEffect],
        json!({"const":LifecyclePort::Request.name()}),
    );
    let rule = closed(
        json!({"id":reference("id"),"from":reference("id"),"to":reference("id"),"status":choice(RuleStatus::ALL, RuleStatus::name)}),
        &[],
    );
    record(
        "resolved-contract",
        json!({
            "compiler_version":reference("version"),
            "analysis_version":reference("version"),
            "contract":reference("digest"),
            "source":reference("digest"),
            "bindings":reference("digest"),
            "status":choice(ContractStatus::ALL, ContractStatus::name),
            "nodes":array(node, crate::limits::flow_contract_nodes()),
            "rules":array(rule, crate::limits::flow_contract_edges())
        }),
        &["status"],
    )
}

fn subject_member(member: SubjectMember) -> Value {
    use SubjectMember as M;
    match member {
        M::Rule | M::RenamedTo | M::Node => reference("id"),
        M::Actor | M::Capability | M::Store | M::Field => reference("name"),
        M::Port => choice(LifecyclePort::ALL, LifecyclePort::name),
        M::Input => reference("input"),
        M::Owner => reference("owner"),
        M::Effect => effect_id(),
        M::EffectPort | M::Component | M::Behavior => reference("identifier"),
        M::Action | M::Resource => reference("member"),
        M::View => json!({"const":true}),
    }
}

/// The identities one change of this code concerns: a closed object holding
/// exactly the code's members, with one alternative per choice member.
fn subject(code: ChangeCode) -> Value {
    let shape = |choice: Option<SubjectMember>| {
        let members: serde_json::Map<String, Value> = code
            .subject()
            .iter()
            .chain(choice.iter())
            .map(|member| (member.name().to_owned(), subject_member(*member)))
            .collect();
        closed(Value::Object(members), &[])
    };
    match code.subject_choice() {
        [] => shape(None),
        choices => {
            json!({"oneOf":choices.iter().map(|choice| shape(Some(*choice))).collect::<Vec<_>>()})
        }
    }
}

/// One outcome shape. `baseline` and `candidate` are the digests of the two
/// inputs; a side without an input has no member.
fn outcome(outcome: ComparisonOutcome, mut properties: Value, both_sides: bool) -> Value {
    properties["schema_version"] = json!({"const":RECORD_SCHEMA_VERSION});
    properties["outcome"] = json!({"const":outcome.name()});
    properties["compiler_version"] = reference("version");
    properties["baseline"] = reference("digest");
    properties["candidate"] = reference("digest");
    let optional: &[&str] = if both_sides {
        &[]
    } else {
        &["baseline", "candidate"]
    };
    closed(properties, optional)
}

/// The change entries one comparison kind may hold: the schema pairs every
/// code with its fixed classification and its fixed `subject` members. Codes
/// with the same classification and members share one alternative.
fn changes(kind: ComparisonKind) -> Value {
    let mut groups: Vec<(ChangeCode, Vec<&str>)> = vec![];
    for code in ChangeCode::ALL
        .iter()
        .filter(|code| code.comparison() == kind)
    {
        let same = |first: &ChangeCode| {
            first.class() == code.class()
                && first.subject() == code.subject()
                && first.subject_choice() == code.subject_choice()
        };
        match groups.iter_mut().find(|(first, _)| same(first)) {
            Some((_, codes)) => codes.push(code.name()),
            None => groups.push((*code, vec![code.name()])),
        }
    }
    let entries: Vec<Value> = groups
        .into_iter()
        .map(|(first, codes)| {
            closed(
                json!({"code":{"enum":codes},"class":{"const":first.class().name()},"subject":subject(first)}),
                &[],
            )
        })
        .collect();
    array(
        json!({"oneOf":entries}),
        crate::limits::flow_record_changes(),
    )
}

/// One schema for the three comparisons, selected by `kind`, and for the
/// three outcomes, selected by `outcome`.
pub fn comparison() -> Value {
    let mut shapes: Vec<Value> = ComparisonKind::ALL
        .iter()
        .map(|kind| {
            outcome(
                ComparisonOutcome::Compared,
                json!({"kind":{"const":kind.name()},"changes":changes(*kind),"statement":{"const":kind.no_changes_limit()}}),
                true,
            )
        })
        .collect();
    let any = || choice(ComparisonKind::ALL, ComparisonKind::name);
    let mut unavailable = outcome(
        ComparisonOutcome::BaselineUnavailable,
        json!({"kind":any(),"statement":{"const":BASELINE_UNAVAILABLE}}),
        false,
    );
    unavailable["not"] = json!({"required":["baseline","candidate"]});
    shapes.push(unavailable);
    let mut version_error = outcome(
        ComparisonOutcome::VersionError,
        json!({"kind":any(),"reason":choice(VersionErrorReason::ALL, VersionErrorReason::name)}),
        false,
    );
    // Only the resolved comparison declares an analysis version.
    version_error["if"] = json!({"properties":{"reason":{"const":VersionErrorReason::AnalysisVersion.name()}},"required":["reason"]});
    version_error["then"] =
        json!({"properties":{"kind":{"const":ComparisonKind::ResolvedContract.name()}}});
    shapes.push(version_error);
    document("comparison", json!({"oneOf":shapes}), defs())
}

/// What a contract may name in one program (`docs/flow-contract-v1.md`,
/// section 10).
pub fn discovery() -> Value {
    let site = closed(
        json!({"id":reference("input"),"owner":reference("owner"),"actors":ids("name")}),
        &[],
    );
    let integer = || json!({"type":"integer","minimum":1});
    let position = closed(
        json!({"module":reference("identifier"),"line":integer(),"column":integer()}),
        &[],
    );
    let unnamed = closed(json!({"owner":reference("owner"),"position":position}), &[]);
    let outside: Vec<&str> = HostAdapter::ALL
        .iter()
        .filter(|adapter| {
            matches!(
                host_adapter_effect(**adapter),
                AdapterEffect::OutsideContract(_)
            )
        })
        .map(|adapter| adapter.name())
        .collect();
    let outside_count = outside.len();
    let outside_effect = closed(
        json!({"effect":{"enum":outside},"independent_check":{"type":"string","minLength":1,"maxLength":256}}),
        &[],
    );
    record(
        "discovery",
        json!({
            "input_sites":array(site, crate::limits::flow_record_entries()),
            "unnamed_input_sites":array(unnamed, crate::limits::flow_record_entries()),
            "capabilities":array(capability(true), crate::limits::flow_record_entries()),
            "host_effects":set(effect_id(), HostEffect::ALL.len()),
            "outside_contract":array(outside_effect, outside_count)
        }),
        &[],
    )
}

/// `(file name, schema)` for publication under `fixtures/flow-contract/schemas/`.
pub fn schemas() -> Vec<(&'static str, Value)> {
    vec![
        ("actor-inventory.schema.json", actor_inventory()),
        ("resolved-contract.schema.json", resolved_contract()),
        ("comparison.schema.json", comparison()),
        ("discovery.schema.json", discovery()),
    ]
}
