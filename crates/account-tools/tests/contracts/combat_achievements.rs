//! `combat_achievements` over synthetic `progress.json` files in temporary
//! directories.

use std::fs;
use std::io;

use character_data::{DATA_SYNC_PROGRESS_FILE_NAME, DataSyncSource};
use mcp_tool_contract_testkit::{Client, Failure, VERSIONS, call_tool};
use rmcp::model::CallToolResult;
use serde_json::{Value, json};
use tempfile::TempDir;

use super::{connect_data_sync, failure_json};

/// Completed IDs 0 (easy), 7 (hard), 640 (grandmaster), 654 (elite) and 9999,
/// which no catalogue lists. 640 and 654 are above 639.
const PROGRESS: &str =
    include_str!("../../../character-data/tests/fixtures/data_sync/progress.synthetic.json");

async fn call(client: &Client) -> Result<CallToolResult, Failure> {
    call_tool(client, "combat_achievements", None).await
}

fn source_with(content: &str) -> io::Result<(TempDir, DataSyncSource)> {
    let dir = TempDir::with_prefix("osrs-mcp-combat-")?;
    fs::write(dir.path().join(DATA_SYNC_PROGRESS_FILE_NAME), content)?;
    let source = DataSyncSource::new(dir.path().to_path_buf());
    Ok((dir, source))
}

fn tier<'a>(result: &'a Value, name: &str) -> Option<&'a Value> {
    result["tiers"]
        .as_array()?
        .iter()
        .find(|row| row["tier"] == name)
}

#[tokio::test]
async fn ids_resolve_to_tiers_by_game_id_and_points_follow_the_tiers() {
    for version in VERSIONS {
        let (_dir, source) = source_with(PROGRESS).unwrap();
        let client = connect_data_sync(source, &version).await.unwrap();

        let result = call(&client).await.unwrap();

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
            let row = tier(&result, name).unwrap();
            assert_eq!(row["completed"], completed, "{name}");
            assert_eq!(row["points_per_task"], points_per_task, "{name}");
            let catalogue_tasks = row["catalogue_tasks"].as_u64().unwrap();
            assert_eq!(
                row["remaining"].as_u64().unwrap(),
                catalogue_tasks - completed,
                "{name}"
            );
        }
        client.close().await.unwrap();
    }
}

#[tokio::test]
async fn a_file_with_only_catalogued_ids_has_exact_points() {
    for version in VERSIONS {
        let (_dir, source) =
            source_with(r#"{"updated":"2026-11-03T18:04:12Z","ca":[0,7,640,654]}"#).unwrap();
        let client = connect_data_sync(source, &version).await.unwrap();

        let result = call(&client).await.unwrap();

        let result = result.structured_content.expect("structured content");
        assert_eq!(result["points"], 14);
        assert_eq!(result["points_exact"], true);
        assert_eq!(result["unresolved_task_ids"], json!([]));
        client.close().await.unwrap();
    }
}

#[tokio::test]
async fn an_empty_list_is_zero_points_but_a_missing_list_is_a_failure_not_zero() {
    for version in VERSIONS {
        let (_dir, source) = source_with(r#"{"updated":"2026-11-03T18:04:12Z","ca":[]}"#).unwrap();
        let client = connect_data_sync(source, &version).await.unwrap();
        let result = call(&client).await.unwrap();
        let result = result.structured_content.expect("structured content");
        assert_eq!(
            (result["points"].as_u64(), result["points_exact"].as_bool()),
            (Some(0), Some(true))
        );

        let (_dir, source) =
            source_with(r#"{"updated":"2026-11-03T18:04:12Z","diaries":{}}"#).unwrap();
        client.close().await.unwrap();
        let client = connect_data_sync(source, &version).await.unwrap();
        let failure = failure_json(&call(&client).await.unwrap()).unwrap();
        assert_eq!(failure["status"], "invalid_export");
        assert!(failure["detail"].as_str().unwrap().contains("ca"));
        client.close().await.unwrap();
    }
}

#[tokio::test]
async fn failures_are_fixed_statuses_without_file_content_or_paths() {
    for version in VERSIONS {
        let client = connect_data_sync(DataSyncSource::unconfigured(), &version)
            .await
            .unwrap();
        let failure = failure_json(&call(&client).await.unwrap()).unwrap();
        assert_eq!(failure["status"], "not_configured");
        assert!(
            failure["message"]
                .as_str()
                .unwrap()
                .contains("OSRS_MCP_DATA_SYNC_DIR")
        );

        let empty_dir = TempDir::with_prefix("osrs-mcp-combat-").unwrap();
        let source = DataSyncSource::new(empty_dir.path().to_path_buf());
        client.close().await.unwrap();
        let client = connect_data_sync(source, &version).await.unwrap();
        let failure = failure_json(&call(&client).await.unwrap()).unwrap();
        assert_eq!(failure["status"], "file_not_found");
        assert!(
            failure["message"]
                .as_str()
                .unwrap()
                .contains("progress.json")
        );

        let (dir, source) = source_with(
            r#"{"updated":"2026-11-03T18:04:12Z","player":"PRIVATE-NAME","ca":["MARKER"]}"#,
        )
        .unwrap();
        client.close().await.unwrap();
        let client = connect_data_sync(source, &version).await.unwrap();
        let failure = failure_json(&call(&client).await.unwrap()).unwrap();
        assert_eq!(failure["status"], "invalid_export");
        let text = failure.to_string();
        for private in ["MARKER", "PRIVATE-NAME"] {
            assert!(!text.contains(private), "{text}");
        }
        assert!(
            !text.contains(&dir.path().to_string_lossy().into_owned()),
            "{text}"
        );
        client.close().await.unwrap();
    }
}
