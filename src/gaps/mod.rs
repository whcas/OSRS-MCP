//! Gap reports: what an agent could not get from this server, kept locally so
//! repeated gaps can guide Wiki imports, retrieval fixes and new tools (#153).
//!
//! # Layout
//!
//! - `report`: the report types and the rules that bound them
//!   ([`GapReport`]).
//! - `store`: the reports' own `SQLite` file, with counts and triage state
//!   ([`GapStore`], ADR-0007).
//! - `commands`: the operations behind `osrs-mcp gaps`.
//!
//! Nothing here contacts a site, files an issue or changes the Wiki database
//! or the request queue. A page that is simply not imported is not a gap
//! report: it is a request in the Wiki queue.

pub mod commands;
mod report;
mod store;

pub use report::{
    GapError, GapField, GapKind, GapReport, GapText, MAX_TEXT_CHARS, MAX_TOOL_NAME_CHARS,
    MAX_TOOLS, MissingCapability, RetrievalProblem, ToolName,
};
pub use store::{GapId, GapStatus, GapStore, GapStoreError, MAX_OPEN_REPORTS, Recorded, StoredGap};
