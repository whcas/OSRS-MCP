//! The documented bounds on names and lists, as literal numbers.

use std::fs;

use mcp_tool_contract_testkit::{Client, Failure, VERSIONS, call_tool};
use serde_json::{Value, json};

use super::{Directories, connect};

async fn structured(client: &Client, tool: &str) -> Result<Value, Failure> {
    let result = call_tool(client, tool, None).await?;
    Ok(result.structured_content.unwrap_or_default())
}

fn characters(value: &Value) -> Option<usize> {
    value.as_str().map(|text| text.chars().count())
}

fn length(value: &Value) -> Option<usize> {
    value.as_array().map(Vec::len)
}

#[tokio::test]
async fn names_are_cut_at_their_bounds() {
    let long = "x".repeat(100);
    let directories = Directories::empty().unwrap();
    let exports = [
        (
            "character.json",
            json!({ "exported_at": "2026-01-01T12:00:00Z",
                "stats": { &long: { "real_level": 1, "experience": 0 } } }),
        ),
        (
            "bank.json",
            json!({ "exported_at": "2026-01-01T12:00:00Z", "kind": "bank", "item_count": 1,
                "items": [{ "slot": 0, "id": 1, "quantity": 1, "name": long }] }),
        ),
        (
            "quests.json",
            json!({ "exported_at": "2026-01-01T12:00:00Z",
                "quests": [{ "id": 1, "name": long, "state": "FINISHED" }] }),
        ),
        (
            "diaries.json",
            json!({ "exported_at": "2026-01-01T12:00:00Z", "diaries": { &long: {
                "easy": { "complete": false, "tasks_done": 0,
                    "tasks": [{ "name": long, "complete": false }] } } } }),
        ),
    ];
    for (file, export) in exports {
        fs::write(directories.export.path().join(file), export.to_string()).unwrap();
    }

    for version in VERSIONS {
        let client = connect(directories.sources(), &version).await.unwrap();

        let skills = structured(&client, "character_summary").await.unwrap();
        let bank = structured(&client, "bank_contents").await.unwrap();
        let quests = structured(&client, "quest_status").await.unwrap();
        let arguments =
            json!({ "source": "character_exporter", "area": long, "include_tasks": true });
        let diaries = call_tool(&client, "diary_status", Some(&arguments))
            .await
            .unwrap()
            .structured_content
            .expect("structured content");

        assert_eq!(characters(&skills["skills"][0]["name"]), Some(32));
        assert_eq!(characters(&bank["rows"][0]["name"]), Some(32));
        assert_eq!(characters(&quests["quests"][0]["name"]), Some(64));
        let area = &diaries["areas"][0];
        assert_eq!(characters(&area["name"]), Some(64));
        assert_eq!(characters(&area["tiers"][0]["tasks"][0]["name"]), Some(64));
        client.close().await.unwrap();
    }
}

#[tokio::test]
async fn lists_are_cut_at_their_bounds_and_counted_in_full() {
    let skills: serde_json::Map<String, Value> = (0..65)
        .map(|n| {
            let record = json!({ "real_level": 1, "experience": 0 });
            (format!("Unknown{n}"), record)
        })
        .collect();
    // Each area gives two warnings: 66 in all.
    let diaries: serde_json::Map<String, Value> = (0..33)
        .map(|n| {
            let tier = json!({ "complete": true, "tasks_done": 5,
                "tasks": [{ "name": "Task", "complete": false }] });
            (format!("Area {n}"), json!({ "easy": tier }))
        })
        .collect();
    let directories = Directories::empty().unwrap();
    let export = directories.export.path();
    fs::write(
        export.join("character.json"),
        json!({ "exported_at": "2026-01-01T12:00:00Z", "stats": skills }).to_string(),
    )
    .unwrap();
    fs::write(
        export.join("diaries.json"),
        json!({ "exported_at": "2026-01-01T12:00:00Z", "diaries": diaries }).to_string(),
    )
    .unwrap();
    // Both quest warnings at once.
    fs::write(
        export.join("quests.json"),
        json!({ "exported_at": "2026-01-01T12:00:00Z",
            "summary": { "finished": 1, "in_progress": 0, "not_started": 0 },
            "quests": [{ "id": 1, "name": "Quest", "state": "NOT_STARTED" }] })
        .to_string(),
    )
    .unwrap();
    let unresolved: Vec<u32> = (1000..1065).collect();
    fs::write(
        directories.data_sync.path().join("progress.json"),
        json!({ "updated": "2026-01-01T12:00:00Z", "ca": unresolved }).to_string(),
    )
    .unwrap();

    for version in VERSIONS {
        let client = connect(directories.sources(), &version).await.unwrap();

        let summary = structured(&client, "character_summary").await.unwrap();
        let quests = structured(&client, "quest_status").await.unwrap();
        let combat = structured(&client, "combat_achievements").await.unwrap();
        let arguments = json!({ "source": "character_exporter" });
        let diaries = call_tool(&client, "diary_status", Some(&arguments))
            .await
            .unwrap()
            .structured_content
            .expect("structured content");

        assert_eq!(length(&summary["skills"]), Some(64));
        assert_eq!(summary["skill_count"], 65);
        assert_eq!(length(&summary["warnings"]), Some(64));
        assert_eq!(length(&quests["warnings"]), Some(2));
        assert_eq!(length(&diaries["warnings"]), Some(64));
        assert_eq!(diaries["warning_count"], 66);
        assert_eq!(length(&combat["unresolved_task_ids"]), Some(64));
        assert_eq!(combat["unresolved_count"], 65);
        client.close().await.unwrap();
    }
}
