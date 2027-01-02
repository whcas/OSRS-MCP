//! `diary_status` over original synthetic exports in temporary directories.

use std::fs;
use std::io;

use character_data::{
    DATA_SYNC_PROGRESS_FILE_NAME, DIARY_FILE_NAME, DataSyncSource, LocalExportSource,
};
use mcp_tool_contract_testkit::{Client, Failure, VERSIONS, call_tool};
use rmcp::model::CallToolResult;
use serde_json::{Value, json};
use tempfile::TempDir;

use super::{connect_data_sync, connect_export, failure_json, source_in};

async fn call(client: &Client, arguments: Value) -> Result<CallToolResult, Failure> {
    call_tool(client, "diary_status", Some(&arguments)).await
}

fn source_with(content: &str) -> io::Result<(TempDir, LocalExportSource)> {
    source_in("osrs-mcp-diaries-", DIARY_FILE_NAME, content)
}

fn data_sync_in(content: &str) -> io::Result<(TempDir, DataSyncSource)> {
    let dir = TempDir::with_prefix("osrs-mcp-data-sync-")?;
    fs::write(dir.path().join(DATA_SYNC_PROGRESS_FILE_NAME), content)?;
    let source = DataSyncSource::new(dir.path().to_path_buf());
    Ok((dir, source))
}

/// Alpha's medium tier contradicts itself (flagged complete, count 5, two
/// listed tasks of which one is done); Beta has an easy tier with no task list;
/// Gamma has a hard tier and an unrecognised tier.
const DIARIES: &str = r#"{
  "exported_at": "2026-01-01T12:00:00Z",
  "plugin_version": "0.6.0",
  "session_id": "private-session",
  "diaries": {
    "Alpha": {
      "easy": {"complete": true, "tasks_done": 2, "tasks": [
        {"name": "Task A1", "complete": true}, {"name": "Task A2", "complete": true}]},
      "medium": {"complete": true, "tasks_done": 5, "tasks": [
        {"name": "Task M1", "complete": true}, {"name": "Task M2", "complete": false}]}
    },
    "Beta": { "easy": {"complete": false, "tasks_done": 0} },
    "Gamma": { "hard": {"complete": false, "tasks_done": 1}, "mystery": {"complete": true, "tasks_done": 0} }
  }
}"#;

/// The name of each area listed, or `None` if the result has no such list.
fn area_names(result: &Value) -> Option<Vec<&str>> {
    result["areas"]
        .as_array()?
        .iter()
        .map(|area| area["name"].as_str())
        .collect()
}

#[tokio::test]
async fn conflicting_observations_are_reported_side_by_side_with_named_warnings() {
    for version in VERSIONS {
        let (_dir, source) = source_with(DIARIES).unwrap();
        let client = connect_export(source, &version).await.unwrap();

        let result = call(&client, json!({})).await.unwrap();

        let result = result.structured_content.expect("structured content");
        assert_eq!(result["status"], "ok");
        assert_eq!(area_names(&result).unwrap(), ["Alpha", "Beta", "Gamma"]);
        let medium = &result["areas"][0]["tiers"][1];
        assert_eq!(medium["tier"], "medium");
        assert_eq!(medium["flagged_complete"], true);
        assert_eq!(medium["tasks_done"], 5);
        assert_eq!(medium["tasks_listed"], 2);
        assert_eq!(medium["tasks_listed_complete"], 1);
        assert_eq!(
            medium["tasks"],
            Value::Null,
            "task names need include_tasks"
        );
        let beta_easy = &result["areas"][1]["tiers"][0];
        assert_eq!(beta_easy["tasks_listed"], Value::Null);
        let warnings = &result["warnings"];
        assert!(warnings.as_array().unwrap().contains(&json!(
            { "kind": "complete_with_incomplete_task", "area": "Alpha", "tier": "medium" }
        )));
        assert!(warnings.as_array().unwrap().contains(&json!(
            { "kind": "task_count_mismatch", "area": "Alpha", "tier": "medium" }
        )));
        assert!(warnings.as_array().unwrap().contains(&json!(
            { "kind": "unknown_tier", "area": "Gamma" }
        )));
        assert_eq!(result["exported_at"]["text"], "2026-01-01T12:00:00Z");
        client.close().await.unwrap();
    }
}

#[tokio::test]
async fn task_names_are_returned_only_for_a_named_area_with_include_tasks() {
    for version in VERSIONS {
        let (_dir, source) = source_with(DIARIES).unwrap();
        let client = connect_export(source, &version).await.unwrap();

        let result = call(&client, json!({ "area": "alpha", "include_tasks": true }))
            .await
            .unwrap();

        let result = result.structured_content.expect("structured content");
        assert_eq!(area_names(&result).unwrap(), ["Alpha"]);
        let tasks = &result["areas"][0]["tiers"][1]["tasks"];
        assert_eq!(
            tasks[0],
            json!({ "name": "Task M1", "name_truncated": false, "complete": true })
        );
        assert_eq!(tasks[1]["complete"], false);
        // Beta's tier has no list, so there is nothing to return even if asked.
        let beta = call(&client, json!({ "area": "Beta", "include_tasks": true }))
            .await
            .unwrap();
        let beta = beta.structured_content.expect("structured content");
        assert_eq!(beta["areas"][0]["tiers"][0]["tasks"], Value::Null);
        client.close().await.unwrap();
    }
}

#[tokio::test]
async fn filters_apply_before_paging_and_counts_cover_the_whole_export() {
    for version in VERSIONS {
        let (_dir, source) = source_with(DIARIES).unwrap();
        let client = connect_export(source, &version).await.unwrap();

        let first = call(&client, json!({ "tier": "easy", "limit": 1 }))
            .await
            .unwrap();
        let second = call(&client, json!({ "tier": "easy", "limit": 1, "offset": 1 }))
            .await
            .unwrap();

        let first = first.structured_content.expect("structured content");
        let second = second.structured_content.expect("structured content");
        // Only Alpha and Beta have an easy tier; Gamma is dropped before paging.
        assert_eq!(
            (
                area_names(&first).unwrap(),
                first["matched"].as_u64(),
                first["truncated"].as_bool()
            ),
            (vec!["Alpha"], Some(2), Some(true))
        );
        assert_eq!(
            (
                area_names(&second).unwrap(),
                second["matched"].as_u64(),
                second["truncated"].as_bool()
            ),
            (vec!["Beta"], Some(2), Some(false))
        );
        assert_eq!(first["areas"][0]["tiers"].as_array().map(Vec::len), Some(1));
        for result in [&first, &second] {
            assert_eq!(result["counts"]["areas_recorded"], 3);
            assert_eq!(result["counts"]["tiers_recorded"], 4);
            assert_eq!(result["counts"]["tiers_flagged_complete"], 2);
        }
        client.close().await.unwrap();
    }
}

#[tokio::test]
async fn an_unrecorded_area_is_an_empty_ok_result_not_an_incomplete_one() {
    for version in VERSIONS {
        let (_dir, source) = source_with(DIARIES).unwrap();
        let client = connect_export(source, &version).await.unwrap();

        let result = call(&client, json!({ "area": "Nowhere" })).await.unwrap();

        let result = result.structured_content.expect("structured content");
        assert_eq!(result["status"], "ok");
        assert_eq!(result["areas"], json!([]));
        assert_eq!(result["matched"], 0);
        client.close().await.unwrap();
    }
}

#[tokio::test]
async fn a_missing_diary_file_is_file_not_found_and_an_empty_export_is_ok() {
    for version in VERSIONS {
        let dir = TempDir::with_prefix("osrs-mcp-diaries-").unwrap();
        let client = connect_export(LocalExportSource::new(dir.path().to_path_buf()), &version)
            .await
            .unwrap();
        let failure = failure_json(&call(&client, json!({})).await.unwrap()).unwrap();
        assert_eq!(failure["status"], "file_not_found");
        assert!(
            failure["message"]
                .as_str()
                .unwrap()
                .contains("diaries.json")
        );

        let (_dir, source) =
            source_with(r#"{"exported_at":"2026-01-01T12:00:00Z","diaries":{}}"#).unwrap();
        client.close().await.unwrap();
        let client = connect_export(source, &version).await.unwrap();
        let empty = call(&client, json!({})).await.unwrap();
        let empty = empty.structured_content.expect("structured content");
        assert_eq!(empty["status"], "ok");
        assert_eq!(empty["counts"]["areas_recorded"], 0);
        client.close().await.unwrap();
    }
}

#[tokio::test]
async fn an_unconfigured_server_reports_not_configured() {
    for version in VERSIONS {
        let client = connect_export(LocalExportSource::unconfigured(), &version)
            .await
            .unwrap();

        let failure = failure_json(&call(&client, json!({})).await.unwrap()).unwrap();

        assert_eq!(failure["status"], "not_configured");
        client.close().await.unwrap();
    }
}

#[tokio::test]
async fn the_response_carries_no_session_identifier_or_path() {
    for version in VERSIONS {
        let (dir, source) = source_with(DIARIES).unwrap();
        let client = connect_export(source, &version).await.unwrap();

        let result = call(&client, json!({})).await.unwrap();

        let text = serde_json::to_string(&result).unwrap();
        let directory = dir.path().to_string_lossy().into_owned();
        for private in ["private-session", "session_id", directory.as_str()] {
            assert!(!text.contains(private), "response contains {private}");
        }
        client.close().await.unwrap();
    }
}

/// A synthetic `progress.json`: Karamja's Medium tier is incomplete although
/// two of its four tasks are done, and the account name must never be returned.
const PROGRESS: &str =
    include_str!("../../../character-data/tests/fixtures/data_sync/progress.synthetic.json");

#[tokio::test]
async fn data_sync_reports_an_incomplete_karamja_medium_with_some_tasks_done() {
    for version in VERSIONS {
        let (_dir, data_sync) = data_sync_in(PROGRESS).unwrap();
        let client = connect_data_sync(data_sync, &version).await.unwrap();

        let result = call(&client, json!({ "area": "karamja" })).await.unwrap();

        let result = result.structured_content.expect("structured content");
        assert_eq!(result["status"], "ok");
        assert_eq!(result["source"], "osrs_data_sync");
        assert_eq!(result["exported_at"]["text"], "2026-11-03T18:04:12.345Z");
        let tiers = &result["areas"][0]["tiers"];
        let medium = tiers
            .as_array()
            .unwrap()
            .iter()
            .find(|tier| tier["tier"] == "medium")
            .expect("medium tier");
        assert_eq!(medium["flagged_complete"], false);
        assert_eq!(medium["tasks_listed"], 4);
        assert_eq!(medium["tasks_listed_complete"], 2);
        assert_eq!(medium["tasks_done"], Value::Null);
        assert_eq!(medium["tasks"], Value::Null);
        let easy = &tiers[0];
        assert_eq!(
            (easy["tier"].as_str(), easy["flagged_complete"].as_bool()),
            (Some("easy"), Some(true))
        );
        assert!(!result.to_string().contains("Synthetic Player"));
        client.close().await.unwrap();
    }
}

#[tokio::test]
async fn data_sync_never_returns_task_names_even_when_asked() {
    for version in VERSIONS {
        let (_dir, data_sync) = data_sync_in(PROGRESS).unwrap();
        let client = connect_data_sync(data_sync, &version).await.unwrap();

        let result = call(&client, json!({ "area": "Karamja", "include_tasks": true }))
            .await
            .unwrap();

        let result = result.structured_content.expect("structured content");
        for tier in result["areas"][0]["tiers"].as_array().unwrap() {
            assert_eq!(tier["tasks"], Value::Null);
        }
        client.close().await.unwrap();
    }
}

#[tokio::test]
async fn malformed_and_missing_progress_files_fail_without_file_content_or_paths() {
    for version in VERSIONS {
        let dir = TempDir::with_prefix("osrs-mcp-data-sync-").unwrap();
        let data_sync = DataSyncSource::new(dir.path().to_path_buf());
        let client = connect_data_sync(data_sync, &version).await.unwrap();
        let failure = failure_json(&call(&client, json!({})).await.unwrap()).unwrap();
        assert_eq!(failure["status"], "file_not_found");
        assert!(
            failure["message"]
                .as_str()
                .unwrap()
                .contains("progress.json")
        );

        let invalid = r#"{"updated":"2026-11-03T18:04:12Z","player":"PRIVATE-NAME","diaries":{"Karamja":{"Easy":"MARKER"}}}"#;
        let (invalid_dir, data_sync) = data_sync_in(invalid).unwrap();
        client.close().await.unwrap();
        let client = connect_data_sync(data_sync, &version).await.unwrap();
        let failure = failure_json(&call(&client, json!({})).await.unwrap()).unwrap();
        assert_eq!(failure["status"], "invalid_export");
        assert_eq!(failure["retryable"], false);
        let text = failure.to_string();
        for private in ["MARKER", "PRIVATE-NAME"] {
            assert!(!text.contains(private), "{text}");
        }
        let directory = invalid_dir.path().to_string_lossy().into_owned();
        assert!(!text.contains(&directory), "{text}");
        client.close().await.unwrap();
    }
}

#[tokio::test]
async fn a_progress_file_without_diaries_is_invalid_not_an_empty_diary_set() {
    for version in VERSIONS {
        let (_dir, data_sync) =
            data_sync_in(r#"{"updated":"2026-11-03T18:04:12Z","ca":[]}"#).unwrap();
        let client = connect_data_sync(data_sync, &version).await.unwrap();

        let failure = failure_json(&call(&client, json!({})).await.unwrap()).unwrap();

        assert_eq!(failure["status"], "invalid_export");
        assert!(failure["detail"].as_str().unwrap().contains("diaries"));
        client.close().await.unwrap();
    }
}
