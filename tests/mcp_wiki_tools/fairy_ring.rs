//! Synthetic evidence for the worked example in docs/investigations/fairy-ring.md.

use std::fs;

use character_data::{CHARACTER_FILE_NAME, LocalExportSource, QUEST_FILE_NAME};
use serde_json::json;
use tempfile::TempDir;

use super::{
    Page, call, connect_with_account, failure_json, import_pages, shut_down, success, with_excerpts,
};

const PASSAGE: &str = "During Fairytale II, permission from the Fairy Godfather lets you use fairy rings with a dramen staff. You can obtain permission before finishing the quest. The Farming, Herblore and Thieving checks for completion come later.";

const QUESTS: &str = r#"{
    "exported_at":"2026-01-01T12:01:00Z",
    "plugin_version":"0.6.0",
    "session_id":"synthetic-session",
    "summary":{"finished":0,"in_progress":1,"not_started":0},
    "quests":[{"id":1,"name":"Fairytale II - Cure a Queen","state":"IN_PROGRESS"}]
}"#;

#[tokio::test]
async fn evidence_for_fairy_ring_access_before_quest_completion() {
    let directory = TempDir::new().unwrap();
    let root = directory.path();
    fs::write(
        root.join(CHARACTER_FILE_NAME),
        include_bytes!(
            "../../crates/character-data/tests/fixtures/runelite_export/character.synthetic.json"
        ),
    )
    .unwrap();
    let database = import_pages(
        root,
        "Example Wiki",
        "https://wiki.example/w/Main_Page",
        &[Page(42, "Fairy rings", 71, None, PASSAGE)],
    );
    let (client, server) = connect_with_account(
        with_excerpts(&database),
        LocalExportSource::new(root.to_owned()),
    )
    .await;

    let character = call(&client, "character_summary", json!({})).await;
    let skills = success(&character)["skills"].as_array().unwrap();
    for name in ["Farming", "Herblore", "Thieving"] {
        let skill = skills
            .iter()
            .find(|skill| skill["name"] == name)
            .expect("recorded skill");
        assert_eq!(skill["real_level"], 1);
    }

    let search = call(&client, "wiki_search", json!({"query":"fairy rings"})).await;
    let hit = &success(&search)["hits"][0];
    assert_eq!(hit["title"], "Fairy rings");
    assert_eq!(hit["citation"]["revision_id"], 71);
    assert_eq!(hit["excerpt"], PASSAGE);

    let missing = call(&client, "quest_status", json!({})).await;
    assert_eq!(failure_json(&missing)["status"], "file_not_found");

    fs::write(root.join(QUEST_FILE_NAME), QUESTS).unwrap();
    let result = call(&client, "quest_status", json!({})).await;
    let quest = &success(&result)["quests"][0];
    assert_eq!(quest["name"], "Fairytale II - Cure a Queen");
    assert_eq!(quest["state"], "in_progress");
    shut_down(client, server).await;
}
