//! In-process MCP tests for `combat_achievements`: a real rmcp client talks to
//! the server over an in-memory pipe, reading a synthetic `progress.json` from
//! a temporary directory. No private export, process or network is involved.

use std::fs;

use osrs_mcp::mcp::{OsrsMcpServer, ServerSources};
use osrs_mcp::runelite::{DATA_SYNC_PROGRESS_FILE_NAME, DataSyncSource};
use rmcp::{
    ServiceExt,
    model::{CallToolRequestParams, CallToolResult},
    service::{RoleClient, RunningService},
};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::task::JoinHandle;

type Client = RunningService<RoleClient, ()>;

/// Completed IDs 0 (easy), 7 (hard), 640 (grandmaster), 654 (elite) and 9999,
/// which no catalogue lists. 640 and 654 are above 639.
const PROGRESS: &str = include_str!("fixtures/data_sync/progress.synthetic.json");

async fn connect(source: DataSyncSource) -> (Client, JoinHandle<()>) {
    let (client_io, server_io) = tokio::io::duplex(65536);
    let server = tokio::spawn(async move {
        let sources = ServerSources {
            data_sync: source,
            ..ServerSources::default()
        };
        OsrsMcpServer::new(sources)
            .expect("server should be configured")
            .serve(server_io)
            .await
            .expect("server should initialise")
            .waiting()
            .await
            .expect("clean shutdown");
    });
    let client = ().serve(client_io).await.expect("client should initialise");
    (client, server)
}

async fn call(client: &Client) -> CallToolResult {
    client
        .call_tool(CallToolRequestParams::new("combat_achievements"))
        .await
        .expect("combat_achievements should be callable")
}

fn source_with(content: &str) -> (TempDir, DataSyncSource) {
    let dir = TempDir::with_prefix("osrs-mcp-combat-").unwrap();
    fs::write(dir.path().join(DATA_SYNC_PROGRESS_FILE_NAME), content).unwrap();
    let source = DataSyncSource::new(dir.path().to_path_buf());
    (dir, source)
}

fn failure_json(result: &CallToolResult) -> Value {
    assert_eq!(result.is_error, Some(true), "result: {result:?}");
    assert!(result.structured_content.is_none());
    let text = &result.content[0].as_text().expect("failure text").text;
    serde_json::from_str(text).expect("failure text is JSON")
}

fn tier<'a>(result: &'a Value, name: &str) -> &'a Value {
    result["tiers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["tier"] == name)
        .expect("tier row")
}

#[tokio::test]
async fn combat_achievements_is_discoverable_read_only_with_no_input() {
    let (client, _server) = connect(DataSyncSource::unconfigured()).await;

    let tools = client.list_all_tools().await.expect("tools/list");

    let tool = tools
        .iter()
        .find(|tool| tool.name == "combat_achievements")
        .expect("combat_achievements is listed");
    let annotations = tool.annotations.as_ref().expect("annotations");
    assert_eq!(annotations.read_only_hint, Some(true));
    assert_eq!(annotations.destructive_hint, Some(false));
    assert_eq!(annotations.open_world_hint, Some(false));
    assert!(tool.description.is_some());
    assert!(tool.output_schema.is_some(), "typed output");
    let input = Value::Object((*tool.input_schema).clone());
    assert_eq!(input["properties"], json!({}), "no path-like input");
}

#[tokio::test]
async fn ids_resolve_to_tiers_by_game_id_and_points_follow_the_tiers() {
    let (_dir, source) = source_with(PROGRESS);
    let (client, _server) = connect(source).await;

    let result = call(&client).await;

    let result = result.structured_content.expect("structured content");
    assert_eq!(result["status"], "ok");
    assert_eq!(result["source"], "osrs_data_sync");
    assert_eq!(result["exported_at"]["text"], "2026-11-03T18:04:12.345Z");
    assert_eq!(result["completed_task_ids"], 5);
    assert_eq!(result["resolved_tasks"], 4);
    // Easy 1 + hard 3 + grandmaster 6 + elite 4.
    assert_eq!(result["points"], 14);
    assert_eq!(result["points_exact"], false);
    for (name, completed, points_per_task) in [
        ("easy", 1, 1),
        ("medium", 0, 2),
        ("hard", 1, 3),
        ("elite", 1, 4),
        ("master", 0, 5),
        ("grandmaster", 1, 6),
    ] {
        let row = tier(&result, name);
        assert_eq!(row["completed"], completed, "{name}");
        assert_eq!(row["points_per_task"], points_per_task, "{name}");
        let catalogue_tasks = row["catalogue_tasks"].as_u64().unwrap();
        assert_eq!(
            row["remaining"].as_u64().unwrap(),
            catalogue_tasks - completed,
            "{name}"
        );
    }
}

#[tokio::test]
async fn unresolved_ids_are_preserved_and_the_catalogue_coverage_is_reported() {
    let (_dir, source) = source_with(PROGRESS);
    let (client, _server) = connect(source).await;

    let result = call(&client).await;

    let result = result.structured_content.expect("structured content");
    assert_eq!(result["unresolved_task_ids"], json!([9999]));
    assert_eq!(result["unresolved_count"], 1);
    assert_eq!(result["unresolved_truncated"], false);
    assert_eq!(result["catalogue"]["tasks"], 655);
    assert_eq!(result["catalogue"]["highest_task_id"], 654);
}

#[tokio::test]
async fn a_file_with_only_catalogued_ids_has_exact_points() {
    let (_dir, source) = source_with(r#"{"updated":"2026-11-03T18:04:12Z","ca":[0,7,640,654]}"#);
    let (client, _server) = connect(source).await;

    let result = call(&client).await;

    let result = result.structured_content.expect("structured content");
    assert_eq!(result["points"], 14);
    assert_eq!(result["points_exact"], true);
    assert_eq!(result["unresolved_task_ids"], json!([]));
}

#[tokio::test]
async fn an_empty_list_is_zero_points_but_a_missing_list_is_a_failure_not_zero() {
    let (_dir, source) = source_with(r#"{"updated":"2026-11-03T18:04:12Z","ca":[]}"#);
    let (client, _server) = connect(source).await;
    let result = call(&client).await;
    let result = result.structured_content.expect("structured content");
    assert_eq!(
        (result["points"].as_u64(), result["points_exact"].as_bool()),
        (Some(0), Some(true))
    );

    let (_dir, source) = source_with(r#"{"updated":"2026-11-03T18:04:12Z","diaries":{}}"#);
    let (client, _server) = connect(source).await;
    let failure = failure_json(&call(&client).await);
    assert_eq!(failure["status"], "invalid_export");
    assert!(failure["detail"].as_str().unwrap().contains("ca"));
}

#[tokio::test]
async fn failures_are_fixed_statuses_without_file_content_or_paths() {
    let (client, _server) = connect(DataSyncSource::unconfigured()).await;
    let failure = failure_json(&call(&client).await);
    assert_eq!(failure["status"], "not_configured");
    assert!(
        failure["message"]
            .as_str()
            .unwrap()
            .contains("OSRS_MCP_DATA_SYNC_DIR")
    );

    let empty_dir = TempDir::with_prefix("osrs-mcp-combat-").unwrap();
    let source = DataSyncSource::new(empty_dir.path().to_path_buf());
    let (client, _server) = connect(source).await;
    let failure = failure_json(&call(&client).await);
    assert_eq!(failure["status"], "file_not_found");
    assert!(
        failure["message"]
            .as_str()
            .unwrap()
            .contains("progress.json")
    );

    let (dir, source) = source_with(
        r#"{"updated":"2026-11-03T18:04:12Z","player":"PRIVATE-NAME","ca":["MARKER"]}"#,
    );
    let (client, _server) = connect(source).await;
    let failure = failure_json(&call(&client).await);
    assert_eq!(failure["status"], "invalid_export");
    let text = failure.to_string();
    for private in ["MARKER", "PRIVATE-NAME"] {
        assert!(!text.contains(private), "{text}");
    }
    assert!(
        !text.contains(&dir.path().to_string_lossy().into_owned()),
        "{text}"
    );
}

#[tokio::test]
async fn the_account_name_is_never_returned() {
    let (_dir, source) = source_with(PROGRESS);
    let (client, _server) = connect(source).await;

    let result = call(&client).await;

    let text = serde_json::to_string(&result).unwrap();
    assert!(!text.contains("Synthetic Player"), "{text}");
}
