//! Concrete tool families (R12). One verb + one resource domain per tool, "when to use / when
//! not to use" descriptions, strict input schemas.
//!
//! Note 04 adds the narrow `fs.*` family; note 05 adds the process-backed pair `process.run` and
//! `git.read` over the `Process` supervisor; note 06 adds `http.get` over the `Network` contract
//! (R18). S5 adds the configured `expert.<name>` tools (D10/R31): each is one tool-free
//! provider request, published with its host-authored charter. The demo tools live in the demo
//! facade and stay registered beside the real families.

use std::sync::Arc;

use crate::contracts::process::Process;
use crate::contracts::tool::Tool;
use crate::contracts::tool::ToolCatalog;

pub mod expert;
pub mod fs;
pub mod git;
pub mod http;
pub mod process;

/// The process-backed tool family over one supervisor: `process.run` and `git.read`.
pub fn process_tools(process: Arc<dyn Process>) -> Vec<Arc<dyn Tool>> {
    vec![
        Arc::new(process::ProcessRunTool::new(process.clone())),
        Arc::new(git::GitReadTool::new(process)),
    ]
}

/// Build a catalogue from the process-backed family alone (tests and embedders that do not want
/// the demo set).
pub fn process_catalog(process: Arc<dyn Process>) -> ToolCatalog {
    process_tools(process)
        .into_iter()
        .fold(ToolCatalog::new(), |catalog, tool| catalog.with(tool))
}
