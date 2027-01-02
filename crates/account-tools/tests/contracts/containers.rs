//! The container tools over original synthetic exports in temporary directories.

use std::io;

use character_data::{BANK_FILE_NAME, EQUIPMENT_FILE_NAME, INVENTORY_FILE_NAME, LocalExportSource};
use mcp_tool_contract_testkit::{Client, Failure, VERSIONS, call_tool};
use rmcp::model::CallToolResult;
use serde_json::{Value, json};
use tempfile::TempDir;

use super::{connect_export, failure_json, source_in};

async fn call(client: &Client, tool: &str, arguments: Value) -> Result<CallToolResult, Failure> {
    call_tool(client, tool, Some(&arguments)).await
}

fn source_with(file: &str, content: &str) -> io::Result<(TempDir, LocalExportSource)> {
    source_in("osrs-mcp-containers-", file, content)
}

/// A bank export of `count` rows, all holding item 1.
fn bank_json(count: usize) -> String {
    let rows: Vec<String> = (0..count)
        .map(|slot| format!(r#"{{"slot":{slot},"id":1,"quantity":{}}}"#, slot + 1))
        .collect();
    format!(
        r#"{{"exported_at":"2026-01-01T12:00:00Z","plugin_version":"0.6.0","session_id":"private-session","kind":"bank","item_count":{count},"items":[{}]}}"#,
        rows.join(",")
    )
}

#[tokio::test]
async fn a_synthetic_bank_is_paged_in_file_order() {
    for version in VERSIONS {
        let (_dir, source) = source_with(BANK_FILE_NAME, &bank_json(5)).unwrap();
        let client = connect_export(source, &version).await.unwrap();

        let first = call(&client, "bank_contents", json!({ "limit": 2 }))
            .await
            .unwrap();
        let second = call(&client, "bank_contents", json!({ "offset": 2, "limit": 2 }))
            .await
            .unwrap();

        let first = first.structured_content.expect("structured content");
        let second = second.structured_content.expect("structured content");
        assert_eq!(first["status"], "ok");
        assert_eq!(first["container"], "bank");
        assert_eq!(first["total_rows"], 5);
        assert_eq!(first["truncated"], true);
        assert_eq!(first["rows"][0]["slot"], 0);
        assert_eq!(first["rows"][1]["quantity"], 2);
        assert_eq!(second["rows"][0]["slot"], 2);
        assert_eq!(second["offset"], 2);
        assert_eq!(first["exported_at"]["text"], "2026-01-01T12:00:00Z");
        assert_eq!(first["plugin_version"], "0.6.0");
        assert!(first["read_at"].is_string());
        client.close().await.unwrap();
    }
}

#[tokio::test]
async fn an_empty_bank_is_ok_and_a_missing_file_is_a_failure() {
    for version in VERSIONS {
        let (_dir, source) = source_with(BANK_FILE_NAME, &bank_json(0)).unwrap();
        let client = connect_export(source, &version).await.unwrap();
        let empty = call(&client, "bank_contents", json!({})).await.unwrap();

        let empty = empty.structured_content.expect("structured content");
        assert_eq!(
            (empty["status"].as_str(), empty["total_rows"].as_u64()),
            (Some("ok"), Some(0))
        );

        let dir = TempDir::with_prefix("osrs-mcp-containers-").unwrap();
        client.close().await.unwrap();
        let client = connect_export(LocalExportSource::new(dir.path().to_path_buf()), &version)
            .await
            .unwrap();
        let missing =
            failure_json(&call(&client, "bank_contents", json!({})).await.unwrap()).unwrap();
        assert_eq!(missing["status"], "file_not_found");
        assert!(missing["message"].as_str().unwrap().contains("bank.json"));
        client.close().await.unwrap();
    }
}

/// A bank of 1,200 rows. Slot `n` holds item `10_000 + n`, except that item 555
/// is also in slots 3, 700 and 1,150 and item 777 is in slot 1,190.
fn large_bank_json() -> String {
    let rows: Vec<String> = (0..1_200)
        .map(|slot| {
            let id = match slot {
                3 | 700 | 1_150 => 555,
                1_190 => 777,
                _ => 10_000 + slot,
            };
            format!(r#"{{"slot":{slot},"id":{id},"quantity":1}}"#)
        })
        .collect();
    format!(
        r#"{{"exported_at":"2026-01-01T12:00:00Z","kind":"bank","item_count":1200,"items":[{}]}}"#,
        rows.join(",")
    )
}

/// The slot of each row, or `None` if the result has no such rows.
fn slots(result: &Value) -> Option<Vec<u64>> {
    result["rows"]
        .as_array()?
        .iter()
        .map(|row| row["slot"].as_u64())
        .collect()
}

#[tokio::test]
async fn an_item_filter_searches_the_whole_bank_before_paging() {
    for version in VERSIONS {
        let (_dir, source) = source_with(BANK_FILE_NAME, &large_bank_json()).unwrap();
        let client = connect_export(source, &version).await.unwrap();
        // 555 repeats in different slots and 777 is near the end; 888 is not in the bank.
        let filter = json!([555, 777, 888]);

        let first = call(
            &client,
            "bank_contents",
            json!({ "item_ids": filter, "limit": 2 }),
        )
        .await
        .unwrap();
        let second = call(
            &client,
            "bank_contents",
            json!({ "item_ids": filter, "limit": 2, "offset": 2 }),
        )
        .await
        .unwrap();

        let first = first.structured_content.expect("structured content");
        let second = second.structured_content.expect("structured content");
        // Matches are counted over the whole bank, before paging.
        assert_eq!(first["snapshot_rows"], 1_200);
        assert_eq!(first["total_rows"], 4);
        assert_eq!(slots(&first).unwrap(), [3, 700]);
        assert_eq!(first["truncated"], true);
        // 777 is on a later page, so it is not reported absent; only 888 is.
        assert_eq!(
            first["item_filter"]["requested_item_ids"],
            json!([555, 777, 888])
        );
        assert_eq!(first["item_filter"]["unmatched_item_ids"], json!([888]));
        assert_eq!(second["item_filter"]["unmatched_item_ids"], json!([888]));
        // The later page holds the third repeat and the match near the end, in file order.
        assert_eq!(slots(&second).unwrap(), [1_150, 1_190]);
        assert_eq!(second["rows"][0]["item_id"], 555);
        assert_eq!(second["rows"][1]["item_id"], 777);
        assert_eq!(second["truncated"], false);
        client.close().await.unwrap();
    }
}

#[tokio::test]
async fn an_unfiltered_call_on_a_large_bank_reports_no_filter_section() {
    for version in VERSIONS {
        let (_dir, source) = source_with(BANK_FILE_NAME, &large_bank_json()).unwrap();
        let client = connect_export(source, &version).await.unwrap();

        let result = call(&client, "bank_contents", json!({ "limit": 5 }))
            .await
            .unwrap();

        let result = result.structured_content.expect("structured content");
        assert_eq!(result["total_rows"], 1_200);
        assert_eq!(result["snapshot_rows"], 1_200);
        assert_eq!(result["item_filter"], Value::Null);
        client.close().await.unwrap();
    }
}

#[tokio::test]
async fn a_filter_on_an_empty_bank_is_ok_with_every_id_unmatched() {
    for version in VERSIONS {
        let (_dir, source) = source_with(BANK_FILE_NAME, &bank_json(0)).unwrap();
        let client = connect_export(source, &version).await.unwrap();

        let result = call(&client, "bank_contents", json!({ "item_ids": [1, 2] }))
            .await
            .unwrap();

        let result = result.structured_content.expect("structured content");
        assert_eq!(result["status"], "ok");
        assert_eq!(
            (
                result["total_rows"].as_u64(),
                result["snapshot_rows"].as_u64()
            ),
            (Some(0), Some(0))
        );
        assert_eq!(result["item_filter"]["unmatched_item_ids"], json!([1, 2]));
        client.close().await.unwrap();
    }
}

#[tokio::test]
async fn a_filter_on_a_missing_file_is_still_file_not_found() {
    for version in VERSIONS {
        let dir = TempDir::with_prefix("osrs-mcp-containers-").unwrap();
        let client = connect_export(LocalExportSource::new(dir.path().to_path_buf()), &version)
            .await
            .unwrap();

        let failure = failure_json(
            &call(&client, "bank_contents", json!({ "item_ids": [1] }))
                .await
                .unwrap(),
        )
        .unwrap();

        assert_eq!(failure["status"], "file_not_found");
        client.close().await.unwrap();
    }
}

/// An equipment export with the given `(slot, id)` rows, one of each.
fn equipment_json(rows: &[(u16, u32)]) -> String {
    let items: Vec<String> = rows
        .iter()
        .map(|(slot, id)| format!(r#"{{"slot":{slot},"id":{id},"quantity":1}}"#))
        .collect();
    format!(
        r#"{{"exported_at":"2026-01-01T12:00:00Z","kind":"equipment","item_count":{},"items":[{}]}}"#,
        rows.len(),
        items.join(",")
    )
}

#[tokio::test]
async fn populated_equipment_is_returned_in_file_order() {
    for version in VERSIONS {
        let (_dir, source) = source_with(
            EQUIPMENT_FILE_NAME,
            &equipment_json(&[(3, 4151), (0, 1163)]),
        )
        .unwrap();
        let client = connect_export(source, &version).await.unwrap();

        let result = call(&client, "equipment_contents", json!({}))
            .await
            .unwrap();

        let equipment = result.structured_content.expect("structured content");
        assert_eq!(equipment["status"], "ok");
        assert_eq!(equipment["container"], "equipment");
        assert_eq!(equipment["total_rows"], 2);
        assert_eq!(equipment["rows"][0]["slot"], 3);
        assert_eq!(equipment["rows"][0]["item_id"], 4151);
        assert_eq!(equipment["rows"][1]["slot"], 0);
        assert_eq!(equipment["warnings"], json!([]));
        client.close().await.unwrap();
    }
}

#[tokio::test]
async fn empty_equipment_is_ok_and_a_missing_file_is_a_failure() {
    for version in VERSIONS {
        let (_dir, source) = source_with(EQUIPMENT_FILE_NAME, &equipment_json(&[])).unwrap();
        let client = connect_export(source, &version).await.unwrap();
        let empty = call(&client, "equipment_contents", json!({}))
            .await
            .unwrap();
        let empty = empty.structured_content.expect("structured content");
        assert_eq!(
            (empty["status"].as_str(), empty["total_rows"].as_u64()),
            (Some("ok"), Some(0))
        );

        // A bank file in the directory is never read as equipment.
        let (_dir, source) = source_with(BANK_FILE_NAME, &bank_json(1)).unwrap();
        client.close().await.unwrap();
        let client = connect_export(source, &version).await.unwrap();
        let missing = failure_json(
            &call(&client, "equipment_contents", json!({}))
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(missing["status"], "file_not_found");
        assert!(
            missing["message"]
                .as_str()
                .unwrap()
                .contains("equipment.json")
        );
        client.close().await.unwrap();
    }
}

#[tokio::test]
async fn a_file_holding_another_container_kind_is_an_invalid_export() {
    for version in VERSIONS {
        let (_dir, source) = source_with(EQUIPMENT_FILE_NAME, &bank_json(1)).unwrap();
        let client = connect_export(source, &version).await.unwrap();

        let failure = failure_json(
            &call(&client, "equipment_contents", json!({}))
                .await
                .unwrap(),
        )
        .unwrap();

        assert_eq!(failure["status"], "invalid_export");
        assert_eq!(failure["retryable"], false);
        client.close().await.unwrap();
    }
}

/// An inventory export of `count` rows, one item per slot.
fn inventory_json(count: usize) -> String {
    let rows: Vec<String> = (0..count)
        .map(|slot| format!(r#"{{"slot":{slot},"id":{},"quantity":1}}"#, 100 + slot))
        .collect();
    format!(
        r#"{{"exported_at":"2026-01-01T12:00:00Z","kind":"inventory","item_count":{count},"items":[{}]}}"#,
        rows.join(",")
    )
}

#[tokio::test]
async fn a_populated_inventory_is_returned_in_file_order() {
    for version in VERSIONS {
        let (_dir, source) = source_with(INVENTORY_FILE_NAME, &inventory_json(3)).unwrap();
        let client = connect_export(source, &version).await.unwrap();

        let result = call(&client, "inventory_contents", json!({}))
            .await
            .unwrap();

        let inventory = result.structured_content.expect("structured content");
        assert_eq!(inventory["status"], "ok");
        assert_eq!(inventory["container"], "inventory");
        assert_eq!(inventory["total_rows"], 3);
        assert_eq!(inventory["truncated"], false);
        assert_eq!(inventory["rows"][2]["item_id"], 102);
        client.close().await.unwrap();
    }
}

#[tokio::test]
async fn exactly_28_rows_are_returned_whole() {
    for version in VERSIONS {
        let (_dir, source) = source_with(INVENTORY_FILE_NAME, &inventory_json(28)).unwrap();
        let client = connect_export(source, &version).await.unwrap();

        let result = call(&client, "inventory_contents", json!({}))
            .await
            .unwrap();

        let inventory = result.structured_content.expect("structured content");
        assert_eq!(inventory["rows"].as_array().map(Vec::len), Some(28));
        assert_eq!(inventory["rows"][27]["slot"], 27);
        assert_eq!(inventory["truncated"], false);
        client.close().await.unwrap();
    }
}

#[tokio::test]
async fn an_empty_inventory_is_ok_and_a_missing_file_is_a_failure() {
    for version in VERSIONS {
        let (_dir, source) = source_with(INVENTORY_FILE_NAME, &inventory_json(0)).unwrap();
        let client = connect_export(source, &version).await.unwrap();
        let empty = call(&client, "inventory_contents", json!({}))
            .await
            .unwrap();
        let empty = empty.structured_content.expect("structured content");
        assert_eq!(
            (empty["status"].as_str(), empty["total_rows"].as_u64()),
            (Some("ok"), Some(0))
        );

        // A bank file in the directory is never read as the inventory.
        let (_dir, source) = source_with(BANK_FILE_NAME, &bank_json(1)).unwrap();
        client.close().await.unwrap();
        let client = connect_export(source, &version).await.unwrap();
        let missing = failure_json(
            &call(&client, "inventory_contents", json!({}))
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(missing["status"], "file_not_found");
        assert!(
            missing["message"]
                .as_str()
                .unwrap()
                .contains("inventory.json")
        );
        client.close().await.unwrap();
    }
}

/// Equipment rows `(slot, 1000 + slot)` for every slot in `0..count`.
fn equipment_slots(count: u16) -> String {
    let rows: Vec<(u16, u32)> = (0..count)
        .map(|slot| (slot, 1_000 + u32::from(slot)))
        .collect();
    equipment_json(&rows)
}

/// The most rows `equipment_contents` returns; documented in `docs/local-exports.md`.
const EQUIPMENT_ROW_BOUND: u16 = 64;

#[tokio::test]
async fn an_equipment_snapshot_at_the_row_bound_is_returned_whole() {
    for version in VERSIONS {
        let (_dir, source) =
            source_with(EQUIPMENT_FILE_NAME, &equipment_slots(EQUIPMENT_ROW_BOUND)).unwrap();
        let client = connect_export(source, &version).await.unwrap();

        let result = call(&client, "equipment_contents", json!({}))
            .await
            .unwrap();

        let equipment = result.structured_content.expect("structured content");
        assert_eq!(equipment["status"], "ok");
        assert_eq!(equipment["total_rows"], EQUIPMENT_ROW_BOUND);
        assert_eq!(equipment["rows"].as_array().unwrap().len(), 64);
        assert_eq!(equipment["rows"][63]["item_id"], 1_063);
        assert_eq!(equipment["truncated"], false);
        client.close().await.unwrap();
    }
}

/// The finding's reproduction: 201 distinct slots used to give 200 rows and
/// `truncated: true`, with no argument to reach the last row.
#[tokio::test]
async fn a_201_slot_equipment_export_never_hides_a_row_behind_truncation() {
    for version in VERSIONS {
        let (dir, source) = source_with(EQUIPMENT_FILE_NAME, &equipment_slots(201)).unwrap();
        let client = connect_export(source, &version).await.unwrap();

        let result = call(&client, "equipment_contents", json!({}))
            .await
            .unwrap();

        assert!(
            result.structured_content.is_none(),
            "no partial page: {result:?}"
        );
        let failure = failure_json(&result).unwrap();
        assert_eq!(failure["status"], "invalid_export");
        let text = serde_json::to_string(&result).unwrap();
        assert!(!text.contains(&dir.path().to_string_lossy().into_owned()));
        client.close().await.unwrap();
    }
}

#[tokio::test]
async fn a_small_equipment_snapshot_may_use_an_unfamiliar_slot_index() {
    for version in VERSIONS {
        let (_dir, source) = source_with(
            EQUIPMENT_FILE_NAME,
            &equipment_json(&[(3, 4151), (u16::MAX, 1163)]),
        )
        .unwrap();
        let client = connect_export(source, &version).await.unwrap();

        let result = call(&client, "equipment_contents", json!({}))
            .await
            .unwrap();

        let equipment = result.structured_content.expect("structured content");
        assert_eq!(equipment["status"], "ok");
        assert_eq!(equipment["rows"][1]["slot"], u16::MAX);
        assert_eq!(
            equipment["warnings"],
            json!([{ "kind": "unknown_equipment_slot", "row": 2 }])
        );
        assert_eq!(equipment["truncated"], false);
        client.close().await.unwrap();
    }
}

#[tokio::test]
async fn a_full_equipment_snapshot_with_65_warnings_keeps_every_row_and_counts_the_warnings() {
    for version in VERSIONS {
        // 64 unfamiliar slots (14 and above) and an `item_count` that disagrees
        // with the rows: one warning more than the tool returns.
        let rows: Vec<(u16, u32)> = (14..14 + EQUIPMENT_ROW_BOUND)
            .map(|slot| (slot, 1_000 + u32::from(slot)))
            .collect();
        let json = equipment_json(&rows).replace(r#""item_count":64"#, r#""item_count":65"#);
        assert!(json.contains(r#""item_count":65"#));
        let (_dir, source) = source_with(EQUIPMENT_FILE_NAME, &json).unwrap();
        let client = connect_export(source, &version).await.unwrap();

        let result = call(&client, "equipment_contents", json!({}))
            .await
            .unwrap();

        let equipment = result.structured_content.expect("structured content");
        assert_eq!(equipment["status"], "ok");
        assert_eq!(equipment["rows"].as_array().unwrap().len(), 64);
        assert_eq!(equipment["truncated"], false);
        assert_eq!(equipment["warning_count"], 65);
        assert_eq!(equipment["warnings"].as_array().unwrap().len(), 64);
        assert_eq!(equipment["warnings_truncated"], true);
        client.close().await.unwrap();
    }
}
