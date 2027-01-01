//! What a client observes of the seven account tools, on both supported MCP
//! lifecycles: their discovery entries, results, failures and which arguments
//! they accept. A change here is a change to the public wire behaviour.
//!
//! Every export is synthetic and lives in a temporary directory.

use std::fs;

use osrs_mcp::mcp::{OsrsMcpServer, ServerSources};
use osrs_mcp::runelite::{DataSyncSource, LocalExportSource};
use rmcp::model::ProtocolVersion;
use tempfile::TempDir;
use tokio::task::JoinHandle;

#[path = "../common/protocol_error.rs"]
mod protocol_error;
#[path = "../common/wire.rs"]
mod wire;

mod arguments;
mod discovery;
mod failures;
mod results;

use wire::{Client, VERSIONS};

const CHARACTER: &str = r#"{"exported_at":"2026-01-01T12:00:00Z","plugin_version":"0.6.0",
    "session_id":"private-session","account_name":"Private Name","stats":{
    "Attack":{"real_level":5,"experience":0},
    "Sailing2":{"real_level":3,"experience":200}}}"#;

const BANK: &str = r#"{"exported_at":"2026-01-01T12:00:00Z","plugin_version":"0.6.0",
    "session_id":"private-session","kind":"bank","item_count":4,"items":[
    {"slot":0,"id":4151,"quantity":1,"name":"Abyssal whip"},
    {"slot":1,"id":995,"quantity":1000},
    {"slot":2,"id":4151,"quantity":2}]}"#;

const EQUIPMENT: &str = r#"{"exported_at":"2026-01-01T12:00:00Z","kind":"equipment",
    "item_count":2,"items":[
    {"slot":3,"id":4151,"quantity":1,"name":"Abyssal whip"},
    {"slot":99,"id":1163,"quantity":1}]}"#;

const INVENTORY: &str = r#"{"exported_at":"2026-01-01T12:00:00Z","kind":"inventory",
    "item_count":1,"items":[{"slot":0,"id":995,"quantity":5,"name":"Coins"}]}"#;

const QUESTS: &str = r#"{"exported_at":"2026-01-01T12:00:00Z","plugin_version":"0.6.0",
    "summary":{"finished":9,"in_progress":1,"not_started":1},"quests":[
    {"id":203,"name":"Quest A","state":"FINISHED"},
    {"id":18,"name":"Quest B","state":"IN_PROGRESS"},
    {"id":90,"name":"Quest C","state":"NOT_STARTED"}]}"#;

/// Alpha's medium tier is flagged complete with a count of 5, but one of its
/// two listed tasks is not done.
const DIARIES: &str = r#"{"exported_at":"2026-01-01T12:00:00Z","plugin_version":"0.6.0",
    "diaries":{
    "Alpha":{
        "easy":{"complete":true,"tasks_done":0},
        "medium":{"complete":true,"tasks_done":5,"tasks":[
            {"name":"Task M1","complete":true},{"name":"Task M2","complete":false}]}},
    "Beta":{"easy":{"complete":false,"tasks_done":0}}}}"#;

/// Completed IDs 0 (easy), 7 (hard) and 9999, which no catalogue lists.
const PROGRESS: &str = r#"{"updated":"2026-11-03T18:04:12.345Z","player":"Private Name",
    "diaries":{"Karamja":{"Easy":true,"Medium":false}},
    "diaryTasks":{"Karamja":{"Easy":"11111","Medium":"1010"}},
    "ca":[0,7,9999]}"#;

/// The directories the two account sources read.
struct Directories {
    export: TempDir,
    data_sync: TempDir,
}

impl Directories {
    fn empty() -> Self {
        let directory = || TempDir::with_prefix("osrs-mcp-account-").unwrap();
        Self {
            export: directory(),
            data_sync: directory(),
        }
    }

    /// Both directories holding every file an account tool reads.
    fn synthetic() -> Self {
        let directories = Self::empty();
        for (file, content) in [
            ("character.json", CHARACTER),
            ("bank.json", BANK),
            ("equipment.json", EQUIPMENT),
            ("inventory.json", INVENTORY),
            ("quests.json", QUESTS),
            ("diaries.json", DIARIES),
        ] {
            fs::write(directories.export.path().join(file), content).unwrap();
        }
        fs::write(directories.data_sync.path().join("progress.json"), PROGRESS).unwrap();
        directories
    }

    fn export_source(&self) -> LocalExportSource {
        LocalExportSource::new(self.export.path().to_path_buf())
    }

    fn data_sync_source(&self) -> DataSyncSource {
        DataSyncSource::new(self.data_sync.path().to_path_buf())
    }

    /// A server reading both directories.
    fn sources(&self) -> ServerSources {
        ServerSources {
            export: self.export_source(),
            data_sync: self.data_sync_source(),
            ..ServerSources::default()
        }
    }
}

async fn connect(sources: ServerSources, version: &ProtocolVersion) -> (Client, JoinHandle<()>) {
    let server = OsrsMcpServer::new(sources).expect("server should be configured");
    wire::connect(server, version).await
}

async fn close(client: Client, server: JoinHandle<()>) {
    drop(client);
    server.await.unwrap();
}
