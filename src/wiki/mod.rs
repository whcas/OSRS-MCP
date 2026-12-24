//! Offline Wiki knowledge: importing manually exported `MediaWiki` pages.
//!
//! Everything here is local and offline. Nothing fetches Wiki pages, and all
//! content is untrusted data, never instructions (see ADR-0002 for the
//! acquisition decision and the licensing questions that remain open).
//!
//! # Layout
//!
//! - `export`: the streaming importer for `Special:Export` XML ([`ExportReader`]).
//! - `model`: plain types for a page and its provenance ([`ImportedPage`],
//!   [`SourceId`]).
//! - `queue`: rules for the manual page request queue ([`queue::RequestQueue`]).
//! - `request_store`: the queue's own `SQLite` file; `queue_commands`: the
//!   operations the command line runs over them.
//! - `sections`: section paths and bounded chunks for retrieval ([`prepare`]).
//! - `timestamp`: the export's fixed-shape revision timestamp.
//!
//! Wiki types stay independent of MCP, storage and the CLI.

pub mod commands;
mod export;
mod model;
pub mod queue;
pub mod queue_commands;
pub mod request_store;
mod sections;
mod source;
mod store;
mod timestamp;

pub use export::{
    ExportError, ExportReader, ExportSummary, ImportIssue, ImportLimits, LimitKind, PageField,
    PageIssue, PageIssueKind, XmlFault,
};
pub use model::{ExportedHash, ImportedPage, PageId, PageTitle, RevisionId, SourceField, SourceId};
pub use sections::{
    Chunk, ChunkKind, InvalidLimits, Loss, PrepareError, PrepareLimits, PreparedPage, Section,
    SectionId, SectionPath, prepare, readable_arguments,
};
pub use source::{
    EXCERPTS_ENV, ExcerptSetting, LocalWikiSource, QUEUE_WRITES_ENV, QueueWriteSetting, is_enabled,
};
pub use store::{
    ImportSession, ImportSummary, InvalidSearch, MAX_QUERY_BYTES, MAX_QUERY_TERMS, MAX_RESULTS,
    MatchMode, Operation, PageOutcome, Resolution, SearchHit, SearchQuery, SourceStats, Store,
    StoreError, StoredChunk, StoredPage, TitleMatch,
};
pub use timestamp::{InvalidTimestamp, RevisionTimestamp};
