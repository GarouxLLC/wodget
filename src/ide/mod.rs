//! Shared pure-Rust, IO-free incremental analysis core for `wodget lsp`, `wodget mcp`,
//! and the standalone embeddable `wodget-ide` crate (spec Sections 1, 2, 4.1, 4.3, 5, 6).

pub mod cache;
pub mod compile;
pub mod completion;
pub mod diagnostics;
pub mod dom_vocab;
pub mod flow;
pub mod policy;
pub mod quickfix;
pub mod rename;
pub mod resources;
pub mod semantic_tokens;
pub mod snapshot;
pub mod symbols;
pub mod types;

pub use cache::{AnalysisCache, CacheStats, FileCacheKey, ProgramCacheKey, sha256_hex};
pub(crate) use compile::compile_summary_with_options;
pub use compile::{CompileSummary, CompileTarget, FetchProfileSummary, compile_summary};
pub use completion::{CompletionItem, CompletionKind, completions};
pub use diagnostics::{
    FallbackDecl, ParsedFileData, ParsedImport, diagnose, diagnose_with_options,
};
pub use dom_vocab::{
    AttrValidationOutcome, DomVocabContext, DomVocabLimits, DomVocabReport, ReservedAttrRules,
    StyleAttrRules, UrlAttrRules, all_html_tags, all_svg_tags, allowed_attrs_for_tag,
    query_dom_vocab,
};
pub use flow::{
    ExplanationHop, FlowCheckResult, FlowEndpointEntry, FlowEndpointFilter, FlowEndpointsResult,
    FlowNodeStatus, FlowRemediation, FlowRuleStatus, FlowViolationExplanation, StateFieldEndpoint,
    check_flow_contract, explain_flow_violation, list_flow_endpoints,
};
pub use policy::{
    ActorGrantSummary, ConfinedWasmCapabilityInfo, HostAdapterInfo, OperationSummary,
    PolicyDescription, SchemaDefinition, StoreCapabilitySummary, describe_policy,
};
pub use quickfix::{
    ApplyQuickFixResult, FormattedFile, QuickFixSelector, apply_quick_fix,
    apply_quick_fix_targeted, format_source,
};
pub use rename::{FlaggedJsonReference, RenameResult, rename_symbol};
pub use resources::{
    EXAMPLE_NAMES, PromptArgument, PromptDescriptor, PromptMessage, PromptTemplate,
    ResourceContent, ResourceDescriptor, get_prompt, list_prompts, list_resources, read_resource,
};
pub use semantic_tokens::{
    SEMANTIC_TOKEN_TYPES, SemanticToken, SemanticTokenType, encode_lsp_delta, semantic_tokens,
};
pub use snapshot::{MAX_OVERLAY_BYTES, MAX_WORKSPACE_FILES, WorkspaceSnapshot};
pub use symbols::{
    ActorInfo, COMPILER_VERSION, ComponentInfo, DocumentSymbol, HoverResult, LayoutSlotInfo,
    RecordInfo, ReferenceKind, StoreInfo, SymbolDecl, SymbolInspection, SymbolQuery,
    SymbolReference, UnionInfo, WorkspaceIndex, WorkspaceSummary, WorkspaceSymbol,
    build_workspace_index, document_symbols, find_references, goto_definition, hover,
    inspect_symbol, workspace_summary, workspace_symbols,
};
pub use types::{
    DiagnoseResult, IdeDiagnostic, IdeError, IdeSeverity, IdeSpan, Location, QuickFix,
    RelatedLocation, TextEdit, Utf16Position, WorkspaceEdit, format_type, is_keyword,
    is_valid_identifier, levenshtein_distance, normalize_workspace_path, rank_candidates,
    unified_diff,
};

use std::collections::BTreeMap;

/// Stateful, pure-Rust, IO-free IDE analysis session combining a [`WorkspaceSnapshot`]
/// with its SHA-256 content-keyed [`AnalysisCache`].
#[derive(Default)]
pub struct IdeEngine {
    snapshot: WorkspaceSnapshot,
    cache: AnalysisCache,
}

impl IdeEngine {
    pub fn new(snapshot: WorkspaceSnapshot) -> Self {
        Self {
            snapshot,
            cache: AnalysisCache::new(),
        }
    }

    pub fn snapshot(&self) -> &WorkspaceSnapshot {
        &self.snapshot
    }

    pub fn snapshot_mut(&mut self) -> &mut WorkspaceSnapshot {
        &mut self.snapshot
    }

    pub fn cache(&self) -> &AnalysisCache {
        &self.cache
    }

    pub fn cache_mut(&mut self) -> &mut AnalysisCache {
        &mut self.cache
    }

    pub fn cache_stats(&self) -> CacheStats {
        self.cache.stats()
    }

    pub fn diagnose(&mut self, include_warnings: bool) -> DiagnoseResult {
        diagnose(&self.snapshot, &mut self.cache, include_warnings)
    }

    pub fn diagnose_with_options(
        &mut self,
        include_warnings: bool,
        options: crate::check::CheckOptions,
        report: bool,
    ) -> DiagnoseResult {
        diagnose_with_options(
            &self.snapshot,
            &mut self.cache,
            include_warnings,
            options,
            report,
        )
    }

    /// Runs speculative diagnostics with transient overlays without mutating session state.
    pub fn diagnose_with_overlays(
        &mut self,
        entry: Option<&str>,
        files_overlay: Option<&BTreeMap<String, String>>,
        policy_overlay: Option<&str>,
        contract_overlay: Option<&str>,
        include_warnings: bool,
    ) -> Result<DiagnoseResult, IdeError> {
        let speculative = self.snapshot.with_transient_overlays(
            entry,
            files_overlay,
            policy_overlay,
            contract_overlay,
        )?;
        Ok(diagnose(&speculative, &mut self.cache, include_warnings))
    }

    pub fn apply_quick_fix(
        &mut self,
        file: &str,
        diagnostic_code: &str,
        fix_index: usize,
        dry_run: bool,
    ) -> Result<ApplyQuickFixResult, IdeError> {
        apply_quick_fix(
            &mut self.snapshot,
            &mut self.cache,
            file,
            diagnostic_code,
            fix_index,
            dry_run,
        )
    }

    pub fn apply_quick_fix_targeted(
        &mut self,
        selector: &QuickFixSelector,
        fix_index: usize,
        dry_run: bool,
    ) -> Result<ApplyQuickFixResult, IdeError> {
        apply_quick_fix_targeted(
            &mut self.snapshot,
            &mut self.cache,
            selector,
            fix_index,
            dry_run,
        )
    }

    pub fn format_source(&self, files: &[String]) -> Result<Vec<FormattedFile>, IdeError> {
        format_source(&self.snapshot, files)
    }

    pub fn workspace_summary(&mut self) -> WorkspaceSummary {
        workspace_summary(&self.snapshot, &mut self.cache)
    }

    pub fn inspect_symbol(&mut self, query: &SymbolQuery) -> Option<SymbolInspection> {
        inspect_symbol(&self.snapshot, &mut self.cache, query)
    }

    pub fn hover(&mut self, file: &str, line: usize, column: usize) -> Option<HoverResult> {
        hover(&self.snapshot, &mut self.cache, file, line, column)
    }

    pub fn goto_definition(&mut self, file: &str, line: usize, column: usize) -> Vec<Location> {
        goto_definition(&self.snapshot, &mut self.cache, file, line, column)
    }

    pub fn find_references(&mut self, query: &SymbolQuery) -> Vec<SymbolReference> {
        find_references(&self.snapshot, &mut self.cache, query)
    }

    pub fn rename_symbol(
        &mut self,
        query: &SymbolQuery,
        new_name: &str,
        dry_run: bool,
    ) -> Result<RenameResult, IdeError> {
        rename_symbol(
            &mut self.snapshot,
            &mut self.cache,
            query,
            new_name,
            dry_run,
        )
    }

    pub fn document_symbols(&mut self, file: &str) -> Vec<DocumentSymbol> {
        document_symbols(&self.snapshot, &mut self.cache, file)
    }

    pub fn workspace_symbols(&mut self, query: &str) -> Vec<WorkspaceSymbol> {
        workspace_symbols(&self.snapshot, &mut self.cache, query)
    }

    pub fn completions(&mut self, file: &str, line: usize, column: usize) -> Vec<CompletionItem> {
        completions(&self.snapshot, &mut self.cache, file, line, column)
    }

    pub fn semantic_tokens(&mut self, file: &str) -> Vec<SemanticToken> {
        semantic_tokens(&self.snapshot, &mut self.cache, file)
    }

    pub fn describe_policy(
        &self,
        policy_override: Option<&str>,
        operation_filter: Option<&str>,
        adapter_filter: Option<&str>,
    ) -> Result<PolicyDescription, IdeError> {
        describe_policy(
            &self.snapshot,
            policy_override,
            operation_filter,
            adapter_filter,
        )
    }

    pub fn query_dom_vocab(
        &self,
        tag: Option<&str>,
        attr: Option<&str>,
        value: Option<&str>,
        context: DomVocabContext,
    ) -> DomVocabReport {
        query_dom_vocab(tag, attr, value, context)
    }

    pub fn list_flow_endpoints(
        &mut self,
        filter: FlowEndpointFilter,
    ) -> Result<FlowEndpointsResult, IdeError> {
        list_flow_endpoints(&self.snapshot, &mut self.cache, filter)
    }

    pub fn check_flow_contract(
        &mut self,
        require_contract: bool,
    ) -> Result<FlowCheckResult, IdeError> {
        check_flow_contract(&self.snapshot, &mut self.cache, require_contract)
    }

    pub fn explain_flow_violation(
        &mut self,
        rule_id: &str,
        from: Option<&str>,
    ) -> Result<FlowViolationExplanation, IdeError> {
        explain_flow_violation(&self.snapshot, &mut self.cache, rule_id, from)
    }

    pub fn compile_summary(
        &mut self,
        target: CompileTarget,
        per_actor_isolation: bool,
    ) -> Result<CompileSummary, IdeError> {
        compile_summary(&self.snapshot, &mut self.cache, target, per_actor_isolation)
    }
}
