//! Standalone, pure-Rust, IO-free embeddable incremental analysis library for Wodget.
//!
//! Re-exports the complete [`wodget::ide`] incremental analysis engine (`WorkspaceSnapshot`,
//! `AnalysisCache`, `IdeEngine`, diagnostics, quick fixes, formatting, symbol navigation,
//! rename, completions, semantic tokens, policy & DOM-vocab introspection, flow-contract
//! checking & exact witness explanation, deterministic compile preview, and compiler-generated
//! MCP resources/prompts) together with [`wodget_dom_vocab`].

#![forbid(unsafe_code)]

pub use wodget::backends::web::profile::Profile;
pub use wodget::ide::*;
pub use wodget::limits::CompilerLimits;
pub use wodget_dom_vocab;
