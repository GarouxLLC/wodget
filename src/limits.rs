//! Compiler resource policy. IR volume and derived-chain limits are opt-in.
//! A scope applies to synchronous compilation on the calling thread only.
use serde::Serialize;
use std::cell::RefCell;

macro_rules! define_limits {
    ($($name:ident = $value:expr => $description:literal;)+) => {
        #[derive(Clone, Debug, PartialEq, Eq, Serialize)]
        pub struct CompilerLimits { $( pub(crate) $name: usize, )+ pub(crate) flow_replay_total_work: u64 }
        pub(crate) const DEFAULT: CompilerLimits = CompilerLimits { $( $name: $value, )+ flow_replay_total_work: 50_000_000_000 };
        impl Default for CompilerLimits {
            fn default() -> Self { DEFAULT }
        }
        impl CompilerLimits {
            /// Set an allowance by its CLI name. Zero disables an optional IR limit.
            pub fn set(&mut self, name: &str, value: impl TryInto<u64>) -> Result<(), String> {
                let value = value.try_into().map_err(|_| format!("limit {name} requires an unsigned integer"))?;
                if value < minimum(name) || value > maximum(name) {
                    return Err(format!("limit {name} must be in {}..={}", minimum(name), maximum(name)));
                }
                match name {
                    $(stringify!($name) => self.$name = usize::try_from(value).map_err(|_| format!("limit {name} exceeds this target's address space"))?,)+
                    "flow_replay_total_work" => self.flow_replay_total_work = value,
                    _ => return Err(format!("unknown compiler limit {name}")),
                }
                Ok(())
            }
            pub fn override_value(&mut self, argument: &str) -> Result<(), String> {
                let (name, value) = argument.split_once('=')
                    .ok_or("expected compiler limit NAME=VALUE")?;
                if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
                    return Err(format!("limit {name} requires an unsigned decimal integer"));
                }
                self.set(name, value.parse::<u64>().map_err(|_| format!("limit {name} is too large"))?)
            }
            pub fn describe(&self) -> Vec<LimitDescription> {
                vec![$(LimitDescription { name: stringify!($name), value: self.$name as u64, default: $value as u64, description: $description, minimum: minimum(stringify!($name)), maximum: maximum(stringify!($name)) },)+ LimitDescription { name: "flow_replay_total_work", value: self.flow_replay_total_work, default: DEFAULT.flow_replay_total_work, description: "Aggregate work across evidence replay runs.", minimum: 1, maximum: u64::MAX }]
            }
            fn value(&self, name: &str) -> Option<usize> {
                match name { $(stringify!($name) => Some(self.$name),)+ _ => None }
            }
        }
        $(#[inline] pub fn $name() -> usize {
            ACTIVE.with(|active| active.borrow().$name)
        })+
    }
}
#[derive(Clone, Debug, Serialize)]
pub struct LimitDescription {
    pub name: &'static str,
    pub value: u64,
    pub default: u64,
    pub description: &'static str,
    pub minimum: u64,
    pub maximum: u64,
}
fn minimum(name: &str) -> u64 {
    if matches!(
        name,
        "actor_derives" | "derive_depth" | "metadata_work" | "metadata_total_work"
    ) {
        0
    } else if name == "compiler_stack_bytes" {
        1048576
    } else if name == "editor_dedup_bytes" {
        2048
    } else {
        1
    }
}
fn maximum(name: &str) -> u64 {
    if matches!(
        name,
        "countdown_ms"
            | "clock_min_ms"
            | "clock_max_ms"
            | "provider_deadline_ms"
            | "request_timeout_ms"
            | "focus_timeout_ms"
            | "provider_dispose_ms"
    ) {
        i32::MAX as u64 // Browser timer delays use a signed 32-bit range.
    } else if name == "document_ordered_start" {
        9_999_999 // Closed Markdown marker grammar has at most seven digits.
    } else if name == "flow_replay_total_work" {
        u64::MAX
    } else if name == "formatting_fraction" {
        u8::MAX as u64
    } else if matches!(
        name,
        "decimal_precision" | "textarea_dimension" | "table_span"
    ) {
        u16::MAX as u64
    } else {
        (u32::MAX as u64).min((usize::MAX - 1) as u64)
    }
}
pub fn flow_replay_total_work() -> u64 {
    ACTIVE.with(|active| active.borrow().flow_replay_total_work)
}
thread_local! {
    static ACTIVE: RefCell<CompilerLimits> = RefCell::new(CompilerLimits::default());
}
impl CompilerLimits {
    pub(crate) fn current() -> Self {
        ACTIVE.with(|active| active.borrow().clone())
    }
    pub(crate) fn runtime_overrides(&self) -> std::collections::BTreeMap<String, usize> {
        self.describe()
            .into_iter()
            .filter(|entry| RUNTIME_NAMES.contains(&entry.name) && entry.value != entry.default)
            .map(|entry| (entry.name.to_owned(), entry.value as usize))
            .collect()
    }
    /// Run a synchronous compiler pipeline with these allowances.
    /// Nested scopes restore their caller, including on panic. Concurrent threads
    /// are isolated; new threads do not inherit a scope. Do not return a future
    /// expecting the scope to remain installed while it is polled.
    pub fn run<R>(&self, work: impl FnOnce() -> R) -> R {
        struct Restore(Option<CompilerLimits>);
        impl Drop for Restore {
            fn drop(&mut self) {
                ACTIVE.with(|active| *active.borrow_mut() = self.0.take().expect("scope"));
            }
        }
        let previous = ACTIVE.with(|active| active.replace(self.clone()));
        let _restore = Restore(Some(previous));
        work()
    }
}

/// Replace generated identifier references, never strings, comments or regexes.
pub(crate) fn javascript(source: &str) -> String {
    const PREFIX: &str = "__IFC_LIMIT_";
    if !source.contains(PREFIX) {
        return source.to_owned();
    }
    use oxc_ast_visit::Visit;
    let wrapper = "function __ifc_limits__(){\n";
    let wrapped = format!("{wrapper}{source}\n}}");
    let allocator = oxc_allocator::Allocator::default();
    let parsed = oxc_parser::Parser::new(&allocator, &wrapped, oxc_span::SourceType::mjs()).parse();
    assert!(
        parsed.errors.is_empty() && !parsed.panicked,
        "invalid generated limit template: {:?}",
        parsed.errors
    );
    struct References(Vec<(usize, usize, String)>);
    impl<'a> Visit<'a> for References {
        fn visit_identifier_reference(&mut self, ident: &oxc_ast::ast::IdentifierReference<'a>) {
            if let Some(name) = ident
                .name
                .strip_prefix(PREFIX)
                .and_then(|name| name.strip_suffix("__"))
            {
                self.0.push((
                    ident.span.start as usize,
                    ident.span.end as usize,
                    name.to_owned(),
                ));
            }
        }
    }
    let mut references = References(vec![]);
    references.visit_program(&parsed.program);
    references.0.sort_unstable_by_key(|entry| entry.0);
    let settings = CompilerLimits::current();
    let mut out = String::with_capacity(source.len());
    let mut at = 0;
    for (start, end, name) in references.0 {
        let (start, end) = (start - wrapper.len(), end - wrapper.len());
        out.push_str(&source[at..start]);
        if name == "control_maxlength" {
            let expression = "uix&&n.attrs.maxlength!==undefined?Math.min(limit,Number(n.attrs.maxlength)):limit";
            if settings.text_bytes > i32::MAX as usize
                || settings.document_source_bytes > i32::MAX as usize
                || settings.named_text_bytes > i32::MAX as usize
            {
                out.push_str("Math.min(2147483647,");
                out.push_str(expression);
                out.push(')');
            } else {
                out.push_str(expression);
            }
            at = end;
            continue;
        }
        let (name, grouped) = name
            .strip_suffix("_grouped")
            .map_or((name.as_str(), false), |name| (name, true));
        let digits = settings
            .value(name)
            .expect("registered generated limit")
            .to_string();
        for (index, ch) in digits.chars().enumerate() {
            if grouped && index > 0 && (digits.len() - index).is_multiple_of(3) {
                out.push('_');
            }
            out.push(ch);
        }
        at = end;
    }
    out.push_str(&source[at..]);
    out
}

const RUNTIME_NAMES: &[&str] = &[
    "formatting_fraction",
    "content_slots",
    "document_node_id_bytes",
    "document_quote_depth",
    "document_list_depth",
    "document_table_depth",
    "native_image_dimension",
    "action_concurrency",
    "outputs_per_execution",
    "outputs_per_actor",
    "resource_jobs",
    "snapshot_depth",
    "snapshot_nodes",
    "snapshot_bytes",
    "provider_cancel_listeners",
    "provider_identifier_bytes",
    "activation_jobs",
    "editor_id_bytes",
    "editor_event_queue",
    "editor_dedup_ms",
    "editor_dedup_bytes",
    "document_key_bytes",
    "document_label_bytes",
    "document_link_bytes",
    "document_language_bytes",
    "document_ordered_start",
    "document_warnings",
    "provider_plan_bytes",
    "provider_plan_nodes",
    "provider_plan_items",
    "provider_schema_depth",
    "provider_token_bytes",
    "provider_header_bytes",
    "provider_origin_bytes",
    "provider_path_segments",
    "provider_headers",
    "provider_deadline_ms",
    "provider_stream_chunks",
    "provider_evaluator_rules",
    "provider_plan_identity_bytes",
    "provider_source_bytes",
    "provider_material_bytes",
    "provider_material_entries",
    "resource_bytes",
    "reader_revision_bytes",
    "reader_instances",
    "reader_nodes",
    "reader_revisions",
    "drag_surfaces",
    "drag_items",
    "clock_min_ms",
    "clock_max_ms",
    "scroll_positions",
    "document_reference_work",
    "complete_value_depth",
    "document_schema_work",
    "document_schema_depth",
    "provider_value_bytes",
    "provider_value_nodes",
    "provider_value_depth",
    "provider_value_items",
    "provider_invocations",
    "provider_actor_invocations",
    "provider_session_text_bytes",
    "provider_transport_url_bytes",
    "provider_path_value_bytes",
    "stream_line_bytes",
    "stream_bytes",
    "stream_items",
    "scope_path_bytes",
    "scope_instances",
    "reference_key_bytes",
    "countdown_ms",
    "editor_history_entries",
    "editor_history_bytes",
    "anchored_popovers",
    "request_timeout_ms",
    "focus_timeout_ms",
    "provider_dispose_ms",
    "render_depth",
    "render_inspection_work",
    "reference_slots",
    "reference_collection",
    "reference_relationships",
    "reference_id_bytes",
    "observation_binding_entries",
    "observation_binding_units",
    "observation_actor_entries",
    "observation_actor_units",
    "observation_binding_deliveries",
    "observation_actor_deliveries",
    "editor_receipts",
    "action_loop_iterations",
    "action_iterations",
    "action_effects",
    "document_text_wire_bytes",
    "route_segments",
    "route_component_bytes",
    "route_url_bytes",
    "text_bytes",
    "named_text_bytes",
    "list_items",
    "value_depth",
    "value_nodes",
    "value_bytes",
    "json_depth",
    "fold_steps",
    "function_steps",
    "render_values",
    "document_nodes",
    "document_depth",
    "document_text_bytes",
    "document_wire_bytes",
    "document_source_bytes",
    "document_media",
    "document_tables",
    "document_rows",
    "document_columns",
    "document_parse_nodes",
    "content_wire_bytes",
    "content_wire_nodes",
    "document_actor_bytes",
    "document_session_bytes",
    "document_actor_documents",
    "document_actor_roots",
    "document_root_aliases",
];
define_limits! {
    diagnostic_name_characters = 64 => "Diagnostic name characters.";
    diagnostic_excerpt_characters = 512 => "Diagnostic excerpt characters.";
    render_depth = 512 => "Render interaction inspection depth.";
    render_inspection_work = 50000 => "Render interaction inspection work.";
    reference_slots = 50000 => "Reference registry slots.";
    reference_collection = 1000 => "Keyed references per declaration.";
    reference_relationships = 32 => "Distinct relationship references.";
    reference_id_bytes = 1048576 => "Aggregate reference ID bytes.";
    observation_binding_entries = 16384 => "Queued observations per binding.";
    observation_binding_units = 16777216 => "Queued observation UTF-16 units per binding.";
    observation_actor_entries = 65536 => "Queued observations per actor.";
    observation_actor_units = 134217728 => "Queued observation UTF-16 units per actor.";
    observation_binding_deliveries = 4096 => "Observation deliveries per binding turn.";
    observation_actor_deliveries = 65536 => "Observation deliveries per actor turn.";
    editor_receipts = 256 => "Editor command receipts.";
    provider_plan_identity_bytes = 4096 => "Provider audience/destination bytes.";
    provider_token_bytes = 256 => "Provider transport token bytes.";
    provider_header_bytes = 65536 => "Provider header value bytes.";
    provider_origin_bytes = 1024 => "Provider transport authority bytes.";
    provider_path_segments = 256 => "Provider transport path segments.";
    provider_headers = 1024 => "Provider query/header fields.";
    provider_deadline_ms = 3600000 => "Provider transport deadline ceiling.";
    provider_stream_chunks = 1000000 => "Provider stream chunk ceiling.";
    provider_evaluator_rules = 4096 => "Provider evaluator rules.";
    audit_exclusions = 128 => "Style audit exclusions.";
    audit_reason_bytes = 2048 => "Style exclusion reason bytes.";
    audit_text_bytes = 33554432 => "Style audit extracted text bytes.";
    audit_stack_depth = 64 => "Style scanner stack depth.";
    audit_directory_visits = 16384 => "Style audit directory visits.";
    audit_manifest_bytes = 1048576 => "Style audit manifest bytes.";
    flow_record_entries = 65536 => "Flow record entries.";
    flow_record_changes = 262144 => "Flow record changes.";
    flow_evidence_bytes = 536870912 => "Flow evidence bytes.";
    flow_evidence_values = 32000000 => "Flow evidence values.";
    flow_replay_work = 1000000000 => "Flow evidence replay work.";
    provider_value_bytes = 67108864 => "Provider revision 1 value bytes.";
    provider_value_nodes = 1000000 => "Provider revision 1 value nodes.";
    provider_value_depth = 64 => "Provider structural value depth.";
    provider_value_items = 100000 => "Provider revision 1 value list items.";
    provider_invocations = 65536 => "Concurrent provider invocations per app.";
    provider_actor_invocations = 4096 => "Concurrent provider invocations per actor.";
    provider_session_text_bytes = 4096 => "Provider session identity bytes.";
    provider_transport_url_bytes = 65536 => "Provider transport URL bytes.";
    provider_path_value_bytes = 4096 => "Provider transport path parameter bytes.";
    stream_line_bytes = 65536 => "Legacy stream line bytes.";
    stream_bytes = 2000000 => "Legacy stream aggregate bytes.";
    stream_items = 1000 => "Legacy stream item count.";
    scope_path_bytes = 4096 => "Component instance path characters.";
    scope_instances = 10000 => "Mounted component instances.";
    reference_key_bytes = 2097152 => "Aggregate keyed reference bytes.";
    countdown_ms = 86400000 => "Countdown duration ceiling.";
    editor_history_entries = 100 => "Editor undo history entries.";
    editor_history_bytes = 8388608 => "Editor retained undo history bytes.";
    anchored_popovers = 64 => "Open anchored popovers per actor.";
    request_timeout_ms = 10000 => "Default provider request timeout.";
    focus_timeout_ms = 2000 => "Focus interaction timeout.";
    provider_dispose_ms = 5000 => "Provider disposal timeout.";
    reader_revision_bytes = 128 => "Reader revision token bytes.";
    reader_instances = 64 => "Document readers per actor.";
    reader_nodes = 50000 => "Aggregate reader document nodes per actor.";
    reader_revisions = 10000 => "Retained reader revisions.";
    drag_surfaces = 64 => "Drag surfaces per actor.";
    drag_items = 1000 => "Sources or targets per drag surface.";
    clock_min_ms = 1000 => "Minimum relative-clock interval.";
    clock_max_ms = 3600000 => "Maximum relative-clock interval.";
    scroll_positions = 64 => "Retained scroll positions.";
    document_reference_work = 2000000 => "Document ownership traversal work.";
    complete_value_depth = 64 => "Complete value nesting.";
    component_instances = 512 => "Expanded component instances per owner.";
    resource_declared_bytes = 4000000 => "Maximum parsed resource byte declaration.";
    action_concurrency = 64 => "Active or queued runs per action.";
    outputs_per_execution = 64 => "Queued outputs per execution.";
    outputs_per_actor = 256 => "Pending outputs per actor.";
    resource_jobs = 100000 => "Dependency scheduling jobs.";
    snapshot_depth = 36 => "Local snapshot depth including wrappers.";
    snapshot_nodes = 60004 => "Local snapshot nodes including wrappers.";
    snapshot_bytes = 6000000 => "Local snapshot string bytes.";
    provider_cancel_listeners = 1024 => "Cancellation subscribers per invocation.";
    provider_identifier_bytes = 1024 => "Provider symbolic identifier bytes.";
    provider_dependency_name = 256 => "Bundled dependency name bytes.";
    provider_dependency_version = 1024 => "Bundled dependency version bytes.";
    authority_text_bytes = 4096 => "Authority endpoint text bytes.";
    authority_actor_bytes = 1024 => "Grant actor identifier bytes.";
    activation_jobs = 64 => "Pending user activation jobs.";
    editor_id_bytes = 128 => "Editor identifiers and revision bytes.";
    editor_event_queue = 256 => "Editor pending events.";
    editor_dedup_ms = 300000 => "Editor command deduplication retention.";
    editor_dedup_bytes = 131072 => "Editor command deduplication bytes.";
    document_key_bytes = 128 => "Document media/reference key bytes.";
    document_label_bytes = 512 => "Document reference label bytes.";
    document_link_bytes = 4096 => "Document encoded link bytes.";
    document_language_bytes = 32 => "Document code language bytes.";
    document_ordered_start = 1000000 => "Ordered document list initial number.";
    document_warnings = 64 => "Retained document import warnings.";
    wire_parameters = 64 => "Legacy wire parameters/responses.";
    wire_operation_bytes = 128 => "Legacy wire operation ID bytes.";
    wire_schema_depth = 32 => "Legacy wire schema depth.";
    document_node_id_bytes = 64 => "Document node identifier bytes.";
    document_quote_depth = 30 => "Markdown quote nesting before flattening.";
    document_list_depth = 28 => "Markdown list nesting before flattening.";
    document_table_depth = 27 => "Markdown table nesting before flattening.";
    content_slots = 8 => "Special document/doc_text values per response.";
    formatting_schema_depth = 32 => "Formatting schema traversal depth.";
    baseline_depth = 24 => "Baseline JSON nesting.";
    formatting_zones = 64 => "Pinned formatting zones.";
    formatting_name_bytes = 128 => "Formatting table and zone name bytes.";
    formatting_currencies = 512 => "Pinned currency declarations.";
    formatting_transitions = 100000 => "Pinned timezone transitions.";

    profile_evidence_bytes = 16777216 => "Runtime profile evidence input bytes.";
    profile_evidence_nodes = 4000000 => "Runtime profile evidence JSON nodes.";
    profile_evidence_items = 1000000 => "Runtime profile evidence JSON array items.";
    formatting_fraction = 20 => "Displayed fractional decimal digits (u8 representation).";
    compiler_stack_bytes = 67108864 => "CLI compiler worker stack bytes (library callers own their worker stacks).";
    asset_manifest_bytes = 1000000 => "Asset delivery manifest bytes.";
    source_file_bytes = 524288 => "Bytes per IFC source file.";
    source_total_bytes = 4194304 => "Bytes across the module graph.";
    module_files = 128 => "Files in a module graph.";
    module_depth = 32 => "Active import depth.";
    module_specifier_bytes = 512 => "Bytes in an import specifier.";
    module_path_segments = 32 => "Import path segments.";
    module_imports = 256 => "Imports per module.";
    module_exports = 1024 => "Exports per module.";
    module_import_names = 1024 => "Names in an import.";
    module_origin_work = 50000 => "Origin entries retained during linking.";
    lexer_tokens = 65536 => "Lexer tokens per source.";
    lexer_block_depth = 64 => "Captured block nesting.";
    type_syntax_depth = 16 => "Parsed type nesting.";
    generic_parameters = 8 => "Generic parameters and arguments.";
    literal_syntax_depth = 32 => "Parsed literal nesting.";
    expression_syntax_depth = 32 => "Parsed expression nesting.";
    expression_tree_depth = 64 => "Parsed expression tree height.";
    expression_binary_terms = 64 => "Terms in a binary expression chain.";
    expression_postfix_depth = 16 => "Field/index chain depth.";
    action_syntax_depth = 16 => "Action block nesting.";
    action_block_statements = 128 => "Statements per action block.";
    template_depth = 32 => "Template nesting.";
    template_nodes = 10000 => "Nodes per parsed template.";
    element_attributes = 32 => "Attributes per element.";
    actors = 4096 => "Actor declarations.";
    actor_derives = 0 => "Derived values per actor (0 = unlimited).";
    derive_depth = 0 => "Derived-value dependency chain (0 = no separate cap, resolution_depth still applies).";
    resolution_depth = 64 => "Resolved expression and evaluation depth.";
    function_depth = 16 => "Pure function expansion depth.";
    component_depth = 16 => "Component composition depth.";
    metadata_work = 0 => "Expression/dependency metadata per resolver (0 = unlimited).";
    metadata_total_work = 0 => "Aggregate resolution metadata (0 = unlimited).";
    composition_work = 500000 => "Composition units per owner.";
    composition_total_work = 4000000 => "Aggregate composition units.";
    origin_chain = 128 => "Entries in an expansion origin chain.";
    origin_work = 2000000 => "Local expansion origin work.";
    origin_total_work = 16000000 => "Aggregate expansion origin work.";
    behavior_instances = 64 => "Behavior instances across the program.";
    behavior_bytes = 2097152 => "Aggregate copied behavior bytes.";
    reference_declarations = 50000 => "Reference declarations and exports.";
    generic_instances = 256 => "Specializations per declaration per pass.";
    generic_definition_bytes = 8388608 => "Copied bytes per generic declaration.";
    generic_concrete_bytes = 33554432 => "Aggregate concrete specialization bytes.";
    generic_abstract_bytes = 8388608 => "Aggregate abstract validation bytes.";
    generic_concrete_work = 500000 => "Concrete specialization work.";
    generic_abstract_work = 100000 => "Abstract validation work.";
    generic_depth = 16 => "Specialization and constraint depth.";
    schema_work = 50000 => "Schema graph traversal work.";
    schema_named_depth = 16 => "Named schema nesting.";
    schema_depth = 64 => "Total schema nesting.";
    policy_schema_work = 50000 => "Policy schema normalization work.";
    policy_schema_depth = 64 => "Policy schema normalization depth.";
    flow_endpoints = 16384 => "Static flow inventory endpoints.";
    css_source_bytes = 524288 => "Bytes per parsed stylesheet.";
    css_rules = 512 => "CSS rules.";
    css_declarations = 4096 => "CSS declarations.";
    css_value_bytes = 1024 => "CSS property value bytes.";
    css_delimiter_depth = 16 => "CSS delimiter/function nesting.";
    css_media_depth = 8 => "Nested media conditions.";
    css_media_bytes = 256 => "Media condition bytes.";
    css_media_alternatives = 8 => "Media condition alternatives.";
    css_selector_bytes = 512 => "Selector bytes.";
    css_selector_compounds = 64 => "Selector compounds.";
    css_selector_terms = 64 => "Terms per selector compound.";
    css_variable_depth = 32 => "CSS variable reference depth.";
    css_variable_expansion = 65536 => "Estimated CSS variable expansion bytes.";
    flow_graph_edges = 400000 => "Lowered flow graph edge budget.";
    flow_lowering_work_per_edge = 8 => "Lowering work allowance per admitted edge.";
    flow_solve_steps = 20000000 => "Steps per flow propagation.";
    flow_check_work = 1000000000 => "Work per checked certificate/witness invocation.";
    document_schema_work = 50000 => "Document schema framing visits.";
    document_schema_depth = 64 => "Document schema framing depth.";
    editor_schema_work = 50000 => "Editor ABI shape visits.";
    editor_schema_depth = 64 => "Editor ABI shape depth.";
    native_range_work = 5000000 => "Native range decimal digit visits.";
    native_range_steps = 100000 => "Native range increments.";
    provider_contract_bytes = 33554432 => "Provider contract/binding bytes.";
    provider_schema_work = 2000000 => "Provider schema/reference visits.";
    provider_declarations = 65536 => "Declarations per provider collection.";
    provider_metadata_nodes = 16000032 => "JSON nodes in provider metadata.";
    provider_package_bytes = 134217728 => "Provider package/build bytes.";
    provider_package_nodes = 64000128 => "JSON nodes in a provider package.";
    provider_source_bytes = 8388608 => "Bytes per bundled provider source.";
    provider_license_bytes = 262144 => "Bytes per provider license.";
    provider_material_bytes = 134217728 => "Aggregate provider material bytes.";
    provider_material_entries = 65536 => "Provider material entries/references.";
    authority_requirements = 1000000 => "Normalized requirements/grants per collection.";
    authority_ports = 2000000 => "Normalized port traversal work.";
    fetch_effects = 16000000 => "Provider fetch effect records/checking allowance.";
    text_bytes = 4096 => "Plain text UTF-8 bytes.";
    named_text_bytes = 400000 => "Maximum named text bound and scalar input bytes.";
    list_items = 1000 => "Ordinary value and collection list length.";
    value_depth = 32 => "Ordinary value and wire nesting.";
    value_nodes = 20000 => "Ordinary value traversal nodes.";
    value_bytes = 2000000 => "Ordinary value/wire bytes.";
    json_depth = 256 => "Tagged JSON scalar/envelope depth.";
    fold_steps = 100000 => "Body evaluations in an outermost fold.";
    function_steps = 100000 => "Shared pure function calls in one top-level expression evaluation.";
    render_values = 30000 => "Slots/rows traversed in one render.";
    document_nodes = 10000 => "Nodes in a document.";
    document_depth = 32 => "Document tree depth.";
    document_text_bytes = 400000 => "Aggregate document text bytes.";
    document_wire_bytes = 4194304 => "Canonical document wire bytes.";
    document_source_bytes = 1048576 => "Document source/doc_text bytes.";
    document_media = 1000 => "Document media references.";
    document_tables = 32 => "Tables per document.";
    document_rows = 100 => "Rows per table.";
    document_columns = 32 => "Columns per table row.";
    document_parse_nodes = 2097152 => "JSON nodes in document decoding.";
    content_wire_bytes = 16777216 => "Content response envelope bytes.";
    content_wire_nodes = 8388608 => "Content envelope JSON nodes.";
    document_actor_bytes = 67108864 => "Document retention per actor.";
    document_session_bytes = 134217728 => "Document retention per session.";
    document_actor_documents = 256 => "Retained documents per actor.";
    document_actor_roots = 65536 => "Document ownership roots per actor.";
    document_root_aliases = 20000 => "Document aliases per root.";
    enum_members = 64 => "Members in a scalar enum.";
    decimal_precision = 1000 => "Declared decimal precision (representation maximum 65535).";
    action_loop_iterations = 100 => "Declared bound of one action loop.";
    action_iterations = 1000 => "Estimated iterations per action.";
    action_effects = 1000 => "Estimated effects per action.";
    resource_instances = 64 => "Resource capacity per actor/family.";
    resource_cache_entries = 64 => "Cache capacity per actor/resource.";
    resource_bytes = 2000000 => "Declared cache/cursor byte ceiling.";
    resource_stale_ms = 3600000 => "Declared stale interval ceiling.";
    resource_pages = 100 => "Declared cursor page ceiling.";
    resource_items = 1000 => "Declared cursor item ceiling.";
    invalidation_rules = 32 => "Invalidation rules/queries per declaration.";
    css_number = 10000 => "CSS shared numeric magnitude.";
    css_angle = 36000 => "CSS angle magnitude.";
    css_nth_coefficient = 10000 => "Absolute nth selector coefficient.";
    css_grid_depth = 8 => "Grid track nesting.";
    css_grid_repeat = 64 => "Grid repeats/spans.";
    css_grid_areas = 16 => "Rows/columns in grid areas.";
    css_shadows = 8 => "Shadow layers.";
    css_gradient_stops = 64 => "Gradient stops.";
    css_transitions = 16 => "Transition list entries.";
    css_transition_ms = 2000 => "Transition duration/delay magnitude in milliseconds.";
    css_timing_steps = 128 => "Timing steps.";
    css_keyframe_offsets = 64 => "Offsets in a keyframe selector.";
    css_animation_ms = 60000 => "Animation duration/delay magnitude in milliseconds.";
    css_animation_iterations = 100000 => "Finite animation iteration ceiling.";
    css_line_clamp = 8 => "Line clamp ceiling.";
    css_parameter_name = 128 => "Typed CSS parameter name bytes.";
    css_parameter_token = 32 => "Typed CSS number token bytes.";
    css_parameter_max = 1000000 => "Typed CSS parameter maximum.";
    attribute_bytes = 4096 => "Literal HTML attribute bytes.";
    textarea_dimension = 100 => "Textarea rows ceiling.";
    table_span = 100 => "Table cell colspan/rowspan ceiling.";
    native_image_dimension = 16384 => "Native image width/height ceiling.";
    native_constraint_bytes = 64 => "Input constraint token bytes.";
    native_text_length = 400000 => "Native min/max-length ceiling.";
    scroll_key_bytes = 128 => "Scroll key bytes.";
    autocomplete_attribute_bytes = 512 => "Autocomplete attribute bytes.";
    asset_image_bytes = 8388608 => "Encoded image bytes.";
    asset_font_bytes = 4194304 => "Encoded font bytes.";
    asset_count = 256 => "Asset inputs per bundle.";
    asset_bundle_bytes = 134217728 => "Aggregate asset/license bytes.";
    asset_dimension = 16384 => "Image width/height ceiling.";
    asset_pixels = 40000000 => "Image pixel count.";
    asset_font_tables = 256 => "Font table count.";
    asset_licenses = 8 => "Licenses per asset.";
    asset_license_bytes = 262144 => "License text bytes.";
    asset_symbol_bytes = 1024 => "Asset symbol bytes.";
    bundle_entries = 4096 => "Output bundle entries.";
    bundle_path_bytes = 512 => "Portable output path bytes.";
    bundle_path_segments = 16 => "Portable output path segments.";
    bundle_existing_directories = 65536 => "Existing output directory visits.";
    bundle_manifest_bytes = 2000000 => "Existing bundle manifest bytes.";
    flow_contract_bytes = 1048576 => "Authored contract bytes.";
    flow_contract_nodes = 4096 => "Authored architecture nodes.";
    flow_contract_edges = 16384 => "Authored architecture edges.";
    flow_contract_path = 32 => "Contract field path segments.";
    flow_contract_id_bytes = 128 => "Contract identifier bytes.";
    flow_contract_label_bytes = 512 => "Contract label bytes.";
    flow_contract_name_bytes = 1024 => "Contract endpoint name bytes.";
    flow_contract_input_bytes = 64 => "Contract input name bytes.";
    flow_contract_module_segments = 32 => "Contract module path segments.";
    audit_input_bytes = 16777216 => "Style audit input bytes.";
    audit_total_bytes = 134217728 => "Style audit aggregate bytes.";
    audit_items = 100000 => "Style audit entries.";
    audit_files = 4096 => "Style audit files.";
    audit_depth = 32 => "Style scanner nesting.";
    audit_statement_bytes = 16384 => "Style scanner statement bytes.";
    audit_retained_bytes = 8388608 => "Retained style audit text.";
    baseline_file_bytes = 4194304 => "Baseline snapshot file bytes.";
    baseline_total_bytes = 33554432 => "Baseline snapshot aggregate bytes.";
    baseline_files = 128 => "Baseline snapshot files.";
    migration_policy_bytes = 4194304 => "Migration policy input bytes.";
    migration_batch_bytes = 4194304 => "Migration batch bytes.";
    migration_json_depth = 160 => "Migration JSON nesting.";
    provider_plan_bytes = 8388608 => "Provider plan bytes.";
    provider_plan_nodes = 1000000 => "Provider plan JSON nodes.";
    provider_plan_items = 100000 => "Provider plan JSON array items.";
    provider_schema_depth = 64 => "Provider schema structural depth.";
    route_count = 64 => "Declared routes.";
    route_path_bytes = 1024 => "Declared route path bytes.";
    route_query_fields = 16 => "Route query fields.";
    route_segments = 16 => "Route path segments.";
    route_component_bytes = 512 => "Encoded route component bytes.";
    route_url_bytes = 8192 => "Route URL bytes.";
    base_path_bytes = 1024 => "Application base path bytes.";
    base_segments = 16 => "Application base path segments.";
    base_segment_bytes = 64 => "Application base segment bytes.";
    external_hosts = 32 => "Allowed external destination hosts.";
    external_host_bytes = 253 => "External host bytes.";
    preference_name_bytes = 64 => "Preference namespace/key bytes.";
    preference_bytes = 16384 => "Preference storage bytes.";
    shortcut_key_bytes = 32 => "Shortcut key bytes.";
    static_source_bytes = 2000000 => "Static adapter source bytes.";
    document_text_wire_bytes = 6291458 => "Encoded doc_text bytes including escapes.";
}
