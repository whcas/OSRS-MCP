//! Arguments a tool refuses: values that break a rule are protocol errors, and
//! malformed arguments are tool errors.

use mcp_tool_contract_testkit::{VERSIONS, check_malformed, protocol_error};
use osrs_mcp::mcp::ServerSources;
use serde_json::{Value, json};

use super::{Directories, connect};

const INVALID_PARAMS: i32 = -32602;

#[tokio::test]
async fn values_that_break_a_rule_are_protocol_errors_before_any_read() {
    let item_ids = "item_ids must list between 1 and 50 item ids";
    let bank_limit = "limit must be between 1 and 200";
    let quest_limit = "limit must be between 1 and 250";
    let diary_limit = "limit must be between 1 and 64";
    let area = "area must be 1 to 128 bytes after trimming";
    let tasks = "include_tasks requires area";
    let too_many: Vec<u32> = (1..=51).collect();

    let cases = [
        ("bank_contents", json!({ "limit": 0 }), bank_limit),
        ("bank_contents", json!({ "limit": 201 }), bank_limit),
        ("bank_contents", json!({ "item_ids": [] }), item_ids),
        ("bank_contents", json!({ "item_ids": too_many }), item_ids),
        // The page is checked before the ids.
        (
            "bank_contents",
            json!({ "item_ids": [], "limit": 0 }),
            bank_limit,
        ),
        ("quest_status", json!({ "limit": 0 }), quest_limit),
        ("quest_status", json!({ "limit": 251 }), quest_limit),
        ("diary_status", json!({ "limit": 0 }), diary_limit),
        ("diary_status", json!({ "limit": 65 }), diary_limit),
        ("diary_status", json!({ "area": "" }), area),
        ("diary_status", json!({ "area": "   " }), area),
        ("diary_status", json!({ "area": "x".repeat(129) }), area),
        ("diary_status", json!({ "include_tasks": true }), tasks),
        // The area is checked first, then `include_tasks`, then the page.
        (
            "diary_status",
            json!({ "area": "", "include_tasks": true, "limit": 0 }),
            area,
        ),
        (
            "diary_status",
            json!({ "include_tasks": true, "limit": 0 }),
            tasks,
        ),
    ];

    for version in VERSIONS {
        // With nothing configured, a read would be a `not_configured` result.
        let client = connect(ServerSources::default(), &version).await;
        for (tool, arguments, message) in &cases {
            assert_eq!(
                protocol_error(&client, tool, Some(arguments))
                    .await
                    .unwrap(),
                json!({ "code": INVALID_PARAMS, "message": message }),
                "{version:?} {tool} {arguments}"
            );
        }
        client.close().await.unwrap();
    }
}

// Only the shape of these errors is pinned, not their text. Every file is
// readable, so arguments that were accepted would give a successful result.
#[tokio::test]
async fn malformed_arguments_are_rejected_as_one_text_tool_error() {
    let page = [
        json!({ "limit": "1" }),
        json!({ "limit": -1 }),
        json!({ "limit": 1.5 }),
        json!({ "limit": 4_294_967_296_u64 }),
        json!({ "offset": -1 }),
        json!({ "path": "/x" }),
    ];
    let cases: [(&str, Vec<Value>); 3] = [
        (
            "bank_contents",
            vec![
                json!({ "item_ids": 5 }),
                json!({ "item_ids": ["1"] }),
                json!({ "item_ids": [-1] }),
            ],
        ),
        (
            "quest_status",
            vec![
                json!({ "state": "done" }),
                json!({ "state": 1 }),
                json!({ "state": { "finished": 1 } }),
            ],
        ),
        (
            "diary_status",
            vec![
                json!({ "source": "progress" }),
                json!({ "tier": "legendary" }),
                json!({ "area": 5 }),
                json!({ "include_tasks": "true" }),
            ],
        ),
    ];
    let directories = Directories::synthetic();

    for version in VERSIONS {
        let client = connect(directories.sources(), &version).await;
        for (tool, own) in &cases {
            let malformed: Vec<Option<Value>> = page.iter().chain(own).cloned().map(Some).collect();
            check_malformed(&client, tool, &malformed).await.unwrap();
        }
        client.close().await.unwrap();
    }
}
