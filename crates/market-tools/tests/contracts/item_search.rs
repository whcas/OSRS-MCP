//! What a client observes of `item_search`.

use market_data::{Endpoint, ItemInfo, MarketDataError, Observed, TransportKind};
use mcp_tool_contract_testkit::{
    Client, Failure, VERSIONS, call_tool, error_text, success, tool_error,
};
use osrs_types::ItemId;
use rmcp::model::CallToolResult;
use serde_json::{Value, json};

use super::{
    FakeMarket, assert_each, checked_calls, connect_on, discovery_requests, malformed_requests,
    provenance,
};

const RETRIEVED_AT: u64 = 1_700_000_000;

fn item(id: u32, name: &str) -> ItemInfo {
    ItemInfo {
        id: ItemId(id),
        name: name.to_owned(),
        members: None,
        buy_limit: None,
        value: None,
        low_alchemy: None,
        high_alchemy: None,
    }
}

fn observed(items: Vec<ItemInfo>) -> Observed<Vec<ItemInfo>> {
    Observed {
        value: items,
        provenance: provenance(Endpoint::Mapping, RETRIEVED_AT),
    }
}

fn sample_mapping() -> Observed<Vec<ItemInfo>> {
    let mut ammo = item(2, "Cannonball");
    ammo.members = Some(true);
    ammo.buy_limit = Some(11_000);
    ammo.value = Some(5);
    ammo.low_alchemy = Some(2);
    ammo.high_alchemy = Some(3);
    observed(vec![
        ammo,
        item(3, "Granite cannonball"),
        item(6, "Dragon scimitar"),
    ])
}

async fn call_item_search(client: &Client, arguments: Value) -> Result<CallToolResult, Failure> {
    call_tool(client, "item_search", Some(&arguments)).await
}

#[tokio::test]
async fn tool_is_discoverable_read_only_and_describes_its_input_and_output() {
    for version in VERSIONS {
        let market = FakeMarket::with_mapping(Ok(sample_mapping()));
        let client = connect_on(&market, &version).await.unwrap();

        let tools = client.list_all_tools().await.expect("tools/list");
        drop(client);

        let tool = tools
            .iter()
            .find(|tool| tool.name == "item_search")
            .expect("item_search is registered");
        let annotations = tool.annotations.as_ref().expect("annotations");
        assert_eq!(annotations.read_only_hint, Some(true));
        assert_eq!(annotations.destructive_hint, Some(false));
        assert_eq!(annotations.idempotent_hint, Some(true));
        let input = Value::Object((*tool.input_schema).clone());
        let properties = &input["properties"];
        for field in ["item_id", "name", "limit"] {
            assert!(
                properties[field].is_object(),
                "input field {field}: {input}"
            );
        }
        assert!(tool.output_schema.is_some(), "typed output schema");
        assert_eq!(market.requests(), 0, "discovery must not fetch data");
    }
}

#[tokio::test]
async fn name_search_returns_typed_structured_content_after_one_request() {
    for version in VERSIONS {
        let market = FakeMarket::with_mapping(Ok(sample_mapping()));
        let client = connect_on(&market, &version).await.unwrap();

        let result = call_item_search(&client, json!({ "name": "CANNONBALL", "limit": 1 }))
            .await
            .unwrap();
        drop(client);

        assert_ne!(result.is_error, Some(true), "result: {result:?}");
        let structured = result.structured_content.expect("structured content");
        assert_eq!(structured["matches"][0]["item_id"], 2);
        assert_eq!(structured["total_matches"], 2);
        assert_eq!(structured["truncated"], true);
        assert_eq!(structured["source"]["world_type"], "hardcore");
        assert_eq!(market.requests(), 1);
    }
}

#[tokio::test]
async fn old_generic_name_returns_candidates_for_renamed_and_split_items() {
    for version in VERSIONS {
        let market = FakeMarket::with_mapping(Ok(observed(vec![
            item(2, "Steel cannonball"),
            item(3, "Granite cannonball"),
        ])));
        let client = connect_on(&market, &version).await.unwrap();

        let result = call_item_search(&client, json!({ "name": "cannonball" }))
            .await
            .unwrap();
        drop(client);

        assert_ne!(result.is_error, Some(true), "result: {result:?}");
        let structured = result.structured_content.expect("structured content");
        assert_eq!(
            structured["matches"],
            json!([
                {"item_id": 3, "name": "Granite cannonball", "match_kind": "substring"},
                {"item_id": 2, "name": "Steel cannonball", "match_kind": "substring"}
            ])
        );
        assert_eq!(structured["ambiguous"], true);
        assert_eq!(market.requests(), 1);
    }
}

#[tokio::test]
async fn only_selected_match_names_are_subject_to_the_output_byte_limit() {
    for version in VERSIONS {
        let at_limit = format!("Sample {}", "é".repeat(124) + "x");
        let over_limit = format!("{at_limit}y");
        assert_eq!(at_limit.len(), 256);
        let market =
            FakeMarket::with_mapping(Ok(observed(vec![item(2, &at_limit), item(3, &over_limit)])));
        let client = connect_on(&market, &version).await.unwrap();

        for arguments in [json!({"item_id": 2}), json!({"name": "sample", "limit": 1})] {
            let result = call_item_search(&client, arguments).await.unwrap();
            assert_ne!(result.is_error, Some(true));
            let output = result.structured_content.expect("structured content");
            assert_eq!(output["matches"][0]["name"], at_limit);
        }

        let result = call_item_search(&client, json!({"item_id": 3}))
            .await
            .unwrap();
        drop(client);
        assert_eq!(
            error_text(&result).unwrap(),
            "An item name selected by item_search exceeds 256 UTF-8 bytes"
        );
        assert_eq!(market.requests(), 3);
    }
}

#[tokio::test]
async fn invalid_input_is_a_tool_error_and_makes_no_request() {
    for version in VERSIONS {
        let market = FakeMarket::with_mapping(Ok(sample_mapping()));
        let client = connect_on(&market, &version).await.unwrap();

        for arguments in [
            json!({}),
            json!({ "item_id": 1, "name": "ab" }),
            json!({ "name": "x" }),
            json!({ "name": "ab", "limit": 26 }),
        ] {
            let result = call_item_search(&client, arguments).await.unwrap();
            assert_eq!(result.is_error, Some(true), "result: {result:?}");
        }
        drop(client);

        assert_eq!(market.requests(), 0);
    }
}

#[tokio::test]
async fn upstream_failure_is_a_safe_tool_error_distinct_from_no_matches() {
    for version in VERSIONS {
        let failure = MarketDataError::Http {
            endpoint: Endpoint::Mapping,
            status: 429,
        };
        let market = FakeMarket::with_mapping(Err(failure));
        let client = connect_on(&market, &version).await.unwrap();

        let result = call_item_search(&client, json!({ "name": "cannonball" }))
            .await
            .unwrap();
        drop(client);

        assert_eq!(
            error_text(&result).unwrap(),
            "Hardcore mapping endpoint returned HTTP 429"
        );
        assert_eq!(market.requests(), 1, "no retry");
    }
}

#[tokio::test]
async fn unmatched_search_succeeds_with_an_empty_list() {
    for version in VERSIONS {
        let market = FakeMarket::with_mapping(Ok(sample_mapping()));
        let client = connect_on(&market, &version).await.unwrap();

        let result = call_item_search(&client, json!({ "name": "zzzz" }))
            .await
            .unwrap();
        drop(client);

        assert_ne!(result.is_error, Some(true));
        let structured = result.structured_content.expect("structured content");
        assert_eq!(structured["matches"], json!([]));
        assert_eq!(structured["total_matches"], 0);
    }
}

#[tokio::test]
async fn discovery_entry_is_unchanged() {
    for version in VERSIONS {
        let requests = discovery_requests(
            "item_search",
            include_str!("../fixtures/item_search/tool.json"),
            &version,
        )
        .await
        .unwrap();

        assert_eq!(requests, 0, "discovery must not fetch data");
    }
}

#[tokio::test]
async fn successful_results_keep_their_whole_wire_form() {
    const BOTH: &str = r#"{"ambiguous":false,"matches":[{"buy_limit":11000,"high_alchemy_gp":3,"item_id":2,"low_alchemy_gp":2,"match_kind":"exact_name","members":true,"name":"Cannonball","value":5},{"item_id":3,"match_kind":"substring","name":"Granite cannonball"}],"note":"A match shows the item exists in the Hardcore item mapping. It does not show that the item is actively traded or currently has a price.","source":{"endpoint":"mapping","retrieved_at_unix_seconds":1700000000,"source_url":"https://example.invalid/mapping","world_type":"hardcore"},"total_matches":2,"truncated":false}"#;
    const FIRST: &str = r#"{"ambiguous":false,"matches":[{"buy_limit":11000,"high_alchemy_gp":3,"item_id":2,"low_alchemy_gp":2,"match_kind":"exact_name","members":true,"name":"Cannonball","value":5}],"note":"A match shows the item exists in the Hardcore item mapping. It does not show that the item is actively traded or currently has a price.","source":{"endpoint":"mapping","retrieved_at_unix_seconds":1700000000,"source_url":"https://example.invalid/mapping","world_type":"hardcore"},"total_matches":2,"truncated":true}"#;
    const BY_ID: &str = r#"{"ambiguous":false,"matches":[{"item_id":3,"match_kind":"id","name":"Granite cannonball"}],"note":"A match shows the item exists in the Hardcore item mapping. It does not show that the item is actively traded or currently has a price.","source":{"endpoint":"mapping","retrieved_at_unix_seconds":1700000000,"source_url":"https://example.invalid/mapping","world_type":"hardcore"},"total_matches":1,"truncated":false}"#;
    const EMPTY: &str = r#"{"ambiguous":false,"matches":[],"note":"A match shows the item exists in the Hardcore item mapping. It does not show that the item is actively traded or currently has a price.","source":{"endpoint":"mapping","retrieved_at_unix_seconds":1700000000,"source_url":"https://example.invalid/mapping","world_type":"hardcore"},"total_matches":0,"truncated":false}"#;
    let padded = format!("{}cannonball{}", " ".repeat(60), " ".repeat(60));
    let market = FakeMarket::with_mapping(Ok(sample_mapping()));

    let cases = [
        (json!({ "name": "cannonball" }), success(BOTH).unwrap()),
        (
            json!({ "name": "cannonball", "limit": 1 }),
            success(FIRST).unwrap(),
        ),
        (json!({ "item_id": 3 }), success(BY_ID).unwrap()),
        (json!({ "name": "zzzz" }), success(EMPTY).unwrap()),
        // An explicit null is an omitted argument.
        (
            json!({ "item_id": null, "name": "cannonball", "limit": null }),
            success(BOTH).unwrap(),
        ),
        (
            json!({ "item_id": 3, "name": null }),
            success(BY_ID).unwrap(),
        ),
        // The length limit applies after trimming.
        (json!({ "name": padded }), success(BOTH).unwrap()),
    ];

    let requests = checked_calls(&market, "item_search", &cases).await.unwrap();

    assert_each(&requests, 1);
}

#[tokio::test]
async fn semantic_errors_keep_their_text_and_make_no_request() {
    const EITHER: &str = "provide either `item_id` or `name`";
    const ONE: &str = "provide only one of `item_id` and `name`";
    const SHORT: &str = "`name` must be at least 2 characters after trimming";
    const LIMIT: &str = "`limit` must be between 1 and 25";
    let market = FakeMarket::with_mapping(Ok(sample_mapping()));

    let cases = [
        (json!({}), tool_error(EITHER)),
        (json!({ "item_id": null, "name": null }), tool_error(EITHER)),
        (json!({ "item_id": 1, "name": "ab" }), tool_error(ONE)),
        (json!({ "item_id": 1, "name": "" }), tool_error(ONE)),
        (json!({ "name": " x " }), tool_error(SHORT)),
        (
            json!({ "name": "x".repeat(101) }),
            tool_error("`name` must be at most 100 characters"),
        ),
        (json!({ "name": "ab", "limit": 0 }), tool_error(LIMIT)),
        (json!({ "name": "ab", "limit": 26 }), tool_error(LIMIT)),
        (
            json!({ "item_id": 1, "limit": u32::MAX }),
            tool_error(LIMIT),
        ),
    ];

    let requests = checked_calls(&market, "item_search", &cases).await.unwrap();

    assert_each(&requests, 0);
}

#[tokio::test]
async fn failures_after_one_request_keep_their_text() {
    let endpoint = Endpoint::Mapping;
    let failures = [
        (
            MarketDataError::Http {
                endpoint,
                status: 429,
            },
            "Hardcore mapping endpoint returned HTTP 429",
        ),
        (
            MarketDataError::Transport {
                endpoint,
                kind: TransportKind::Timeout,
            },
            "request to Hardcore mapping endpoint failed: timeout",
        ),
    ];
    for (failure, message) in failures {
        let market = FakeMarket::with_mapping(Err(failure));
        let cases = [(json!({ "name": "cannonball" }), tool_error(message))];
        let requests = checked_calls(&market, "item_search", &cases).await.unwrap();
        assert_each(&requests, 1);
    }

    let market = FakeMarket::with_mapping(Ok(observed(vec![item(2, &"x".repeat(257))])));
    let cases = [(
        json!({ "item_id": 2 }),
        tool_error("An item name selected by item_search exceeds 256 UTF-8 bytes"),
    )];
    let requests = checked_calls(&market, "item_search", &cases).await.unwrap();
    assert_each(&requests, 1);
}

#[tokio::test]
async fn malformed_arguments_are_rejected_without_a_request() {
    let market = FakeMarket::with_mapping(Ok(sample_mapping()));
    let cases = [
        Some(json!({ "name": "ab", "extra": 1 })),
        Some(json!({ "name": 5 })),
        Some(json!({ "name": ["ab"] })),
        Some(json!({ "item_id": "2" })),
        Some(json!({ "item_id": -1 })),
        Some(json!({ "item_id": 2.0 })),
        Some(json!({ "item_id": 1_u64 << 32 })),
        Some(json!({ "name": "ab", "limit": "1" })),
        Some(json!({ "name": "ab", "limit": -1 })),
        Some(json!({ "name": "ab", "limit": 1.5 })),
        Some(json!({ "name": "ab", "limit": 1_u64 << 32 })),
    ];

    let requests = malformed_requests(&market, "item_search", &cases)
        .await
        .unwrap();

    assert_each(&requests, 0);
}
