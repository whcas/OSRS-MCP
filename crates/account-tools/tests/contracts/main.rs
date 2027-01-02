//! What a client observes of the seven account tools, on both supported MCP
//! lifecycles: their discovery entries, results, failures and which arguments
//! they accept. A change here is a change to the public wire behaviour.
//!
//! Every export is synthetic and lives in a temporary directory.

use std::error::Error;
use std::fs;
use std::io;

use account_tools::{
    BankContentsTool, CharacterSummaryTool, CombatAchievementsTool, DiaryStatusTool,
    EquipmentContentsTool, InventoryContentsTool, QuestStatusTool,
};
use character_data::{DataSyncSource, LocalExportSource};
use mcp_tool_contract_testkit::{Client, Failure, TestServer, error_text};
use rmcp::model::{CallToolResult, ProtocolVersion};
use serde_json::Value;
use tempfile::TempDir;

mod arguments;
mod bounds;
mod character_summary;
mod combat_achievements;
mod containers;
mod diaries;
mod discovery;
mod failures;
mod quests;
mod results;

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
    fn empty() -> io::Result<Self> {
        let directory = || TempDir::with_prefix("osrs-mcp-account-");
        Ok(Self {
            export: directory()?,
            data_sync: directory()?,
        })
    }

    /// Both directories holding every file an account tool reads.
    fn synthetic() -> io::Result<Self> {
        let directories = Self::empty()?;
        for (file, content) in [
            ("character.json", CHARACTER),
            ("bank.json", BANK),
            ("equipment.json", EQUIPMENT),
            ("inventory.json", INVENTORY),
            ("quests.json", QUESTS),
            ("diaries.json", DIARIES),
        ] {
            fs::write(directories.export.path().join(file), content)?;
        }
        fs::write(directories.data_sync.path().join("progress.json"), PROGRESS)?;
        Ok(directories)
    }

    fn export_source(&self) -> LocalExportSource {
        LocalExportSource::new(self.export.path().to_path_buf())
    }

    fn data_sync_source(&self) -> DataSyncSource {
        DataSyncSource::new(self.data_sync.path().to_path_buf())
    }

    /// A server reading both directories.
    fn sources(&self) -> Sources {
        Sources {
            export: self.export_source(),
            data_sync: self.data_sync_source(),
        }
    }
}

/// What the account tools are built from; by default nothing is configured.
struct Sources {
    export: LocalExportSource,
    data_sync: DataSyncSource,
}

impl Default for Sources {
    fn default() -> Self {
        Self {
            export: LocalExportSource::unconfigured(),
            data_sync: DataSyncSource::unconfigured(),
        }
    }
}

/// A client of a server holding the seven account tools over `sources`.
async fn connect(sources: Sources, version: &ProtocolVersion) -> Result<Client, Failure> {
    let Sources { export, data_sync } = sources;
    let mut server = TestServer::default();
    server.register(CharacterSummaryTool::new(export.clone()))?;
    server.register(BankContentsTool::new(export.clone()))?;
    server.register(EquipmentContentsTool::new(export.clone()))?;
    server.register(InventoryContentsTool::new(export.clone()))?;
    server.register(QuestStatusTool::new(export.clone()))?;
    server.register(DiaryStatusTool::new(export, data_sync.clone()))?;
    server.register(CombatAchievementsTool::new(data_sync))?;
    mcp_tool_contract_testkit::connect(server, version).await
}

/// As [`connect`], with only the Character Exporter source configured.
async fn connect_export(
    export: LocalExportSource,
    version: &ProtocolVersion,
) -> Result<Client, Failure> {
    let sources = Sources {
        export,
        ..Sources::default()
    };
    connect(sources, version).await
}

/// As [`connect`], with only the Data Sync source configured.
async fn connect_data_sync(
    data_sync: DataSyncSource,
    version: &ProtocolVersion,
) -> Result<Client, Failure> {
    let sources = Sources {
        data_sync,
        ..Sources::default()
    };
    connect(sources, version).await
}

/// A temporary directory holding `content` as `file`, with a source reading it.
/// `prefix` names the directory after the calling module.
fn source_in(
    prefix: &str,
    file: &str,
    content: impl AsRef<[u8]>,
) -> io::Result<(TempDir, LocalExportSource)> {
    let dir = TempDir::with_prefix(prefix)?;
    fs::write(dir.path().join(file), content)?;
    let source = LocalExportSource::new(dir.path().to_path_buf());
    Ok((dir, source))
}

/// The error text of a failed call, parsed as JSON. Fails if the result is not
/// a tool error or carries structured content.
fn failure_json(result: &CallToolResult) -> Result<Value, Box<dyn Error>> {
    let text = error_text(result)?;
    if result.structured_content.is_some() {
        return Err("failures must not carry structured content".into());
    }
    Ok(serde_json::from_str(text)?)
}
