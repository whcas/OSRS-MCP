//! The local files the server is built to use.

use crate::gaps::GapReportSource;
use crate::runelite::{DataSyncSource, LocalExportSource};
use crate::wiki::LocalWikiSource;

/// Every local source, supplied to [`OsrsMcpServer::new`](super::OsrsMcpServer::new).
///
/// By default no export directory, Data Sync directory, Wiki database, request
/// queue or report file is configured, so the tools that read them say so and
/// no tool that writes is offered. The write opt-outs are on by default:
/// configuring the paths is enough to enable a write. Market data is not a
/// local source; it always comes from the Hardcore prices API.
#[derive(Debug, Clone)]
pub struct ServerSources {
    /// The Character Exporter directory the account tools read.
    pub export: LocalExportSource,
    /// The OSRS Data Sync directory holding `progress.json`.
    pub data_sync: DataSyncSource,
    /// The Wiki database and request queue, with their settings.
    pub wiki: LocalWikiSource,
    /// The gap report file and its opt-out.
    pub gaps: GapReportSource,
}

impl Default for ServerSources {
    fn default() -> Self {
        Self {
            export: LocalExportSource::unconfigured(),
            data_sync: DataSyncSource::unconfigured(),
            wiki: LocalWikiSource::unconfigured(),
            gaps: GapReportSource::unconfigured(),
        }
    }
}

impl ServerSources {
    /// Each source as its own environment variables describe it.
    pub(super) fn from_env() -> Self {
        Self {
            export: LocalExportSource::from_env(),
            data_sync: DataSyncSource::from_env(),
            wiki: LocalWikiSource::from_env(),
            gaps: GapReportSource::from_env(),
        }
    }
}
