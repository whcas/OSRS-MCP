//! `quest_status` over original synthetic exports in temporary directories.

use std::io;

use character_data::{LocalExportSource, QUEST_FILE_NAME};
use mcp_tool_contract_testkit::{Client, Failure, VERSIONS, call_tool};
use rmcp::model::CallToolResult;
use serde_json::{Value, json};
use tempfile::TempDir;

use super::{connect_export, failure_json, source_in};

fn source_with(content: &str) -> io::Result<(TempDir, LocalExportSource)> {
    source_in("osrs-mcp-quests-", QUEST_FILE_NAME, content)
}

async fn call(client: &Client, arguments: Value) -> Result<CallToolResult, Failure> {
    call_tool(client, "quest_status", Some(&arguments)).await
}

/// The state of synthetic quest `id` in the large export.
const fn state_of(id: u32) -> &'static str {
    if id.is_multiple_of(10) {
        "IN_PROGRESS"
    } else if id.is_multiple_of(3) {
        "NOT_STARTED"
    } else {
        "FINISHED"
    }
}

/// An export of quests 1 to 220 in id order, with `state_of` states. The
/// summary is consistent, so there are no warnings.
fn large_quests_json() -> String {
    let ids: Vec<u32> = (1..=220).collect();
    let count = |state: &str| ids.iter().filter(|id| state_of(**id) == state).count();
    let rows: Vec<String> = ids
        .iter()
        .map(|id| {
            format!(
                r#"{{"id":{id},"name":"Quest {id}","state":"{}"}}"#,
                state_of(*id)
            )
        })
        .collect();
    format!(
        r#"{{"exported_at":"2026-01-01T12:00:00Z","plugin_version":"0.6.0","session_id":"private-session",
           "summary":{{"finished":{},"in_progress":{},"not_started":{}}},"quests":[{}]}}"#,
        count("FINISHED"),
        count("IN_PROGRESS"),
        count("NOT_STARTED"),
        rows.join(",")
    )
}

/// The ID of each quest listed, or `None` if the result has no such list.
fn ids(result: &Value) -> Option<Vec<u64>> {
    result["quests"]
        .as_array()?
        .iter()
        .map(|quest| quest["runelite_id"].as_u64())
        .collect()
}

#[tokio::test]
async fn the_state_filter_is_applied_before_paging() {
    for version in VERSIONS {
        let (_dir, source) = source_with(&large_quests_json()).unwrap();
        let client = connect_export(source, &version).await.unwrap();
        let finished: Vec<u64> = (1..=220u32)
            .filter(|id| state_of(*id) == "FINISHED")
            .map(u64::from)
            .collect();

        let first = call(&client, json!({ "state": "finished", "limit": 50 }))
            .await
            .unwrap();
        let second = call(
            &client,
            json!({ "state": "finished", "limit": 50, "offset": 50 }),
        )
        .await
        .unwrap();

        let first = first.structured_content.expect("structured content");
        let second = second.structured_content.expect("structured content");
        // Every row on both pages is finished, and the pages continue the filtered list.
        assert_eq!(ids(&first).unwrap(), finished[..50]);
        assert_eq!(ids(&second).unwrap(), finished[50..100]);
        assert!(
            first["quests"]
                .as_array()
                .unwrap()
                .iter()
                .all(|quest| quest["state"] == "finished")
        );
        // `matched` counts the filtered list before paging.
        assert_eq!(first["matched"], finished.len());
        assert_eq!(first["truncated"], true);
        assert_eq!(first["offset"], 0);
        assert_eq!(second["offset"], 50);
        client.close().await.unwrap();
    }
}

#[tokio::test]
async fn counts_cover_the_whole_export_whatever_the_filter_or_page() {
    for version in VERSIONS {
        let (_dir, source) = source_with(&large_quests_json()).unwrap();
        let client = connect_export(source, &version).await.unwrap();
        let count = |state: &str| (1..=220u32).filter(|id| state_of(*id) == state).count();

        let filtered = call(&client, json!({ "state": "in_progress", "limit": 3 }))
            .await
            .unwrap();
        let paged = call(&client, json!({ "offset": 200, "limit": 5 }))
            .await
            .unwrap();

        for result in [filtered, paged] {
            let result = result.structured_content.expect("structured content");
            assert_eq!(result["counts"]["recorded"], 220);
            assert_eq!(result["counts"]["finished"], count("FINISHED"));
            assert_eq!(result["counts"]["in_progress"], count("IN_PROGRESS"));
            assert_eq!(result["counts"]["not_started"], count("NOT_STARTED"));
            assert_eq!(result["warnings"], json!([]));
        }
        client.close().await.unwrap();
    }
}

#[tokio::test]
async fn an_unfiltered_call_lists_every_state_in_file_order_with_runelite_ids() {
    for version in VERSIONS {
        let (_dir, source) = source_with(&large_quests_json()).unwrap();
        let client = connect_export(source, &version).await.unwrap();

        let result = call(&client, json!({})).await.unwrap();

        let result = result.structured_content.expect("structured content");
        assert_eq!(result["status"], "ok");
        assert_eq!(result["matched"], 220);
        assert_eq!(result["limit"], 100);
        assert_eq!(ids(&result).unwrap(), (1..=100).collect::<Vec<u64>>());
        assert_eq!(result["quests"][2]["state"], "not_started");
        assert_eq!(result["quests"][9]["state"], "in_progress");
        assert_eq!(result["exported_at"]["text"], "2026-01-01T12:00:00Z");
        assert_eq!(result["plugin_version"], "0.6.0");
        assert!(result["read_at"].is_string());
        client.close().await.unwrap();
    }
}

#[tokio::test]
async fn a_missing_quest_file_is_file_not_found_never_an_empty_list() {
    for version in VERSIONS {
        let dir = TempDir::with_prefix("osrs-mcp-quests-").unwrap();
        let client = connect_export(LocalExportSource::new(dir.path().to_path_buf()), &version)
            .await
            .unwrap();

        let failure = failure_json(&call(&client, json!({})).await.unwrap()).unwrap();

        assert_eq!(failure["status"], "file_not_found");
        assert!(failure["message"].as_str().unwrap().contains("quests.json"));
        client.close().await.unwrap();
    }
}

#[tokio::test]
async fn an_exported_empty_list_is_ok_not_a_failure() {
    for version in VERSIONS {
        let (_dir, source) =
            source_with(r#"{"exported_at":"2026-01-01T12:00:00Z","quests":[]}"#).unwrap();
        let client = connect_export(source, &version).await.unwrap();

        let result = call(&client, json!({})).await.unwrap();

        let result = result.structured_content.expect("structured content");
        assert_eq!(result["status"], "ok");
        assert_eq!(result["counts"]["recorded"], 0);
        assert_eq!(result["quests"], json!([]));
        client.close().await.unwrap();
    }
}

#[tokio::test]
async fn the_response_carries_no_session_identifier_or_path() {
    for version in VERSIONS {
        let (dir, source) = source_with(&large_quests_json()).unwrap();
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
