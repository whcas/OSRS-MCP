//! In-process MCP tests that every account tool names its own export file
//! when that file is missing. A tool passes the file name to the shared
//! reader separately from choosing which reader to call, so the two can drift
//! apart: successful calls would still work while failed ones named the wrong
//! file. Add a row to `ACCOUNT_TOOLS` for each new account tool.

mod common;

use common::{connect, failure_json, source_in};
use rmcp::model::CallToolRequestParams;

/// An account tool and the one export file it reads.
struct AccountTool {
    name: &'static str,
    file: &'static str,
}

const ACCOUNT_TOOLS: [AccountTool; 6] = [
    AccountTool {
        name: "character_summary",
        file: "character.json",
    },
    AccountTool {
        name: "bank_contents",
        file: "bank.json",
    },
    AccountTool {
        name: "equipment_contents",
        file: "equipment.json",
    },
    AccountTool {
        name: "inventory_contents",
        file: "inventory.json",
    },
    AccountTool {
        name: "quest_status",
        file: "quests.json",
    },
    AccountTool {
        name: "diary_status",
        file: "diaries.json",
    },
];

/// Every export file name the account tools read.
const EXPORT_FILES: [&str; 6] = [
    "character.json",
    "bank.json",
    "inventory.json",
    "equipment.json",
    "quests.json",
    "diaries.json",
];

#[tokio::test]
async fn a_missing_export_names_the_tools_own_file_and_no_private_path() {
    for tool in ACCOUNT_TOOLS {
        // A configured directory holding none of the exports.
        let (dir, source) = source_in("osrs-mcp-failures-", "notes.txt", "unrelated");
        let (client, _server) = connect(source).await;

        let result = client
            .call_tool(CallToolRequestParams::new(tool.name))
            .await
            .unwrap_or_else(|error| panic!("{} should be callable: {error}", tool.name));

        let failure = failure_json(&result);
        assert_eq!(failure["status"], "file_not_found", "{}", tool.name);
        let message = failure["message"].as_str().expect("message text");
        assert!(
            message.contains(tool.file),
            "{} should name {}: {message}",
            tool.name,
            tool.file
        );
        for other in EXPORT_FILES.iter().filter(|other| **other != tool.file) {
            assert!(
                !message.contains(other),
                "{} should not name {other}: {message}",
                tool.name
            );
        }
        let text = serde_json::to_string(&result).unwrap();
        let directory = dir.path().to_string_lossy().into_owned();
        assert!(
            !text.contains(&directory),
            "{} leaked the directory path",
            tool.name
        );
    }
}
