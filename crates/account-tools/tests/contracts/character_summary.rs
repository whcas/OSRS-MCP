//! `character_summary` over original synthetic exports in temporary directories.

use std::io;

use character_data::{CHARACTER_FILE_NAME, LocalExportSource};
use mcp_tool_contract_testkit::{Client, Failure, VERSIONS, call_tool};
use rmcp::model::CallToolResult;
use tempfile::TempDir;

use super::{connect_export, source_in};

const SYNTHETIC_EXPORT: &[u8] = include_bytes!(
    "../../../character-data/tests/fixtures/runelite_export/character.synthetic.json"
);

/// A directory holding `content` as `character.json`, with a source reading it.
fn source_with(content: &[u8]) -> io::Result<(TempDir, LocalExportSource)> {
    source_in("osrs-mcp-summary-", CHARACTER_FILE_NAME, content)
}

async fn call(client: &Client) -> Result<CallToolResult, Failure> {
    call_tool(client, "character_summary", None).await
}

#[tokio::test]
async fn a_configured_synthetic_export_is_summarised() {
    for version in VERSIONS {
        let (_dir, source) = source_with(SYNTHETIC_EXPORT).unwrap();
        let client = connect_export(source, &version).await.unwrap();

        let result = call(&client).await.unwrap();

        assert_ne!(result.is_error, Some(true), "result: {result:?}");
        let summary = result.structured_content.expect("structured content");
        assert_eq!(summary["status"], "ok");
        assert_eq!(
            summary["exported_at"]["text"],
            "2026-01-01T12:00:00.123456Z"
        );
        assert_eq!(summary["plugin_version"], "0.6.0");
        assert_eq!(summary["skill_count"], 24);
        assert_eq!(summary["skills_truncated"], false);
        assert_eq!(summary["skills"].as_array().map(Vec::len), Some(24));
        assert!(summary["read_at"].is_string());
        // The synthetic export is long past, so it has a positive age.
        assert!(summary["seconds_since_last_change"].as_u64().unwrap() > 0);
        assert_eq!(summary["exported_at_in_future"], false);
        client.close().await.unwrap();
    }
}

#[tokio::test]
async fn the_summary_carries_no_account_identifiers() {
    for version in VERSIONS {
        let (_dir, source) = source_with(SYNTHETIC_EXPORT).unwrap();
        let client = connect_export(source, &version).await.unwrap();

        let result = call(&client).await.unwrap();

        let text = serde_json::to_string(&result).unwrap();
        for private in [
            "Synthetic Account",
            "synthetic-session",
            "world_types",
            "account",
        ] {
            assert!(!text.contains(private), "response contains {private}");
        }
        client.close().await.unwrap();
    }
}

#[tokio::test]
async fn a_future_export_time_is_reported_without_an_age() {
    for version in VERSIONS {
        let (_dir, source) = source_with(
            br#"{"exported_at":"2999-01-01T00:00:00Z","stats":{"Attack":{"real_level":1,"experience":0}}}"#,
        ).unwrap();
        let client = connect_export(source, &version).await.unwrap();

        let result = call(&client).await.unwrap();

        let summary = result.structured_content.expect("structured content");
        assert_eq!(summary["exported_at_in_future"], true);
        assert!(summary["seconds_since_last_change"].is_null());
        client.close().await.unwrap();
    }
}
