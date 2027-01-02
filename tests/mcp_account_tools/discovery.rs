//! Each tool's complete `tools/list` entry.

use mcp_tool_contract_testkit::{VERSIONS, check_discovery_entry};
use osrs_mcp::mcp::ServerSources;

use super::connect;

#[tokio::test]
async fn discovery_entries_are_unchanged() {
    let entries = [
        (
            "character_summary",
            include_str!("../fixtures/character_summary/tool.json"),
        ),
        (
            "bank_contents",
            include_str!("../fixtures/bank_contents/tool.json"),
        ),
        (
            "equipment_contents",
            include_str!("../fixtures/equipment_contents/tool.json"),
        ),
        (
            "inventory_contents",
            include_str!("../fixtures/inventory_contents/tool.json"),
        ),
        (
            "quest_status",
            include_str!("../fixtures/quest_status/tool.json"),
        ),
        (
            "diary_status",
            include_str!("../fixtures/diary_status/tool.json"),
        ),
        (
            "combat_achievements",
            include_str!("../fixtures/combat_achievements/tool.json"),
        ),
    ];

    for version in VERSIONS {
        let client = connect(ServerSources::default(), &version).await;
        for (tool, expected) in entries {
            check_discovery_entry(&client, tool, expected)
                .await
                .unwrap();
        }
        client.close().await.unwrap();
    }
}
