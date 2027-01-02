//! What a client observes of `item_prices`.

use std::collections::BTreeMap;

use market_data::{Endpoint, LatestPrices, MarketDataError, Observed, TimedPrice};
use mcp_tool_contract_testkit::{Failure, VERSIONS, call_tool, error_text, success, tool_error};
use osrs_types::{ItemId, Price, UnixSeconds};
use serde_json::{Value, json};

use super::{
    FakeMarket, assert_each, checked_calls, connect_on, discovery_requests, malformed_requests,
    provenance,
};

const RETRIEVED_AT: u64 = 1_700_000_000;
const ITEM: ItemId = ItemId(2);

const fn timed(price: u64, observed_at: u64) -> TimedPrice {
    TimedPrice {
        price: Price(price),
        observed_at: UnixSeconds(observed_at),
    }
}

fn latest_with(entry: Option<LatestPrices>) -> Observed<BTreeMap<ItemId, LatestPrices>> {
    Observed {
        value: entry.map(|prices| (ITEM, prices)).into_iter().collect(),
        provenance: provenance(Endpoint::Latest, RETRIEVED_AT),
    }
}

#[tokio::test]
async fn tool_is_discoverable_read_only_and_describes_its_input_and_output() {
    for version in VERSIONS {
        let market = FakeMarket::with_latest(Ok(latest_with(None)));
        let client = connect_on(&market, &version).await.unwrap();

        let tools = client.list_all_tools().await.expect("tools/list");
        drop(client);

        let tool = tools
            .iter()
            .find(|tool| tool.name == "item_prices")
            .expect("item_prices is registered");
        let annotations = tool.annotations.as_ref().expect("annotations");
        assert_eq!(annotations.read_only_hint, Some(true));
        assert_eq!(annotations.destructive_hint, Some(false));
        assert_eq!(annotations.idempotent_hint, Some(true));
        let input = Value::Object((*tool.input_schema).clone());
        assert_eq!(input["required"], json!(["item_id"]));
        assert!(input["properties"]["max_age_seconds"].is_object());
        assert!(tool.output_schema.is_some(), "typed output schema");
        assert_eq!(market.requests(), 0, "discovery must not fetch data");
    }
}

#[tokio::test]
async fn a_valid_call_returns_structured_content_after_exactly_one_request() {
    for version in VERSIONS {
        let entry = LatestPrices {
            high: Some(timed(150, RETRIEVED_AT - 10)),
            low: Some(timed(140, RETRIEVED_AT - 20)),
        };
        let market = FakeMarket::with_latest(Ok(latest_with(Some(entry))));
        let client = connect_on(&market, &version).await.unwrap();

        let result = call_tool(&client, "item_prices", Some(&json!({ "item_id": 2 })))
            .await
            .unwrap();
        drop(client);

        assert_ne!(result.is_error, Some(true), "result: {result:?}");
        let structured = result.structured_content.expect("structured content");
        assert_eq!(structured["high"]["price_gp"], 150);
        assert_eq!(structured["source"]["world_type"], "hardcore");
        assert_eq!(market.requests(), 1);
    }
}

#[tokio::test]
async fn invalid_input_is_a_tool_error_and_makes_no_request() {
    for version in VERSIONS {
        let market = FakeMarket::with_latest(Ok(latest_with(None)));
        let client = connect_on(&market, &version).await.unwrap();

        for arguments in [
            json!({}),
            json!({ "item_id": 2, "max_age_seconds": 2_592_001 }),
            json!({ "item_id": -1 }),
            json!({ "item_id": 2, "extra": true }),
        ] {
            let result = call_tool(&client, "item_prices", Some(&arguments))
                .await
                .unwrap();
            assert_eq!(result.is_error, Some(true), "result: {result:?}");
        }
        drop(client);

        assert_eq!(market.requests(), 0);
    }
}

#[tokio::test]
async fn upstream_failure_is_a_safe_tool_error_distinct_from_missing_data() {
    for version in VERSIONS {
        let failure = MarketDataError::ResponseTooLarge {
            endpoint: Endpoint::Latest,
            limit_bytes: 1_024,
        };
        let market = FakeMarket::with_latest(Err(failure));
        let client = connect_on(&market, &version).await.unwrap();

        let result = call_tool(&client, "item_prices", Some(&json!({ "item_id": 2 })))
            .await
            .unwrap();
        drop(client);

        assert_eq!(
            error_text(&result).unwrap(),
            "Hardcore latest response exceeded 1024 bytes"
        );
        assert_eq!(market.requests(), 1, "no retry");
    }
}

#[tokio::test]
async fn discovery_entry_is_unchanged() {
    for version in VERSIONS {
        let requests = discovery_requests(
            "item_prices",
            include_str!("../fixtures/item_prices/tool.json"),
            &version,
        )
        .await
        .unwrap();

        assert_eq!(requests, 0, "discovery must not fetch data");
    }
}

/// The market requests each call made, and the items they asked for.
struct Observation {
    requests: Vec<usize>,
    items: Vec<ItemId>,
}

/// Checks the whole result of each call against a source holding `entry`.
async fn observe(
    entry: Option<LatestPrices>,
    cases: &[(Value, Value)],
) -> Result<Observation, Failure> {
    let market = FakeMarket::with_latest(Ok(latest_with(entry)));
    let requests = checked_calls(&market, "item_prices", cases).await?;
    Ok(Observation {
        requests,
        items: market.latest_items(),
    })
}

fn assert_asked_once_for_the_item(observation: &Observation) {
    assert_each(&observation.requests, 1);
    assert!(observation.items.iter().all(|item| *item == ITEM));
}

#[tokio::test]
async fn fresh_stale_and_future_sides_keep_their_whole_wire_form() {
    const FRESH: &str = r#"{"crossed":false,"evaluated_at_unix_seconds":1700000000,"high":{"age_seconds":60,"freshness":"fresh","observed_at_unix_seconds":1699999940,"price_gp":150},"item_id":2,"low":{"age_seconds":120,"freshness":"fresh","observed_at_unix_seconds":1699999880,"price_gp":140},"max_age_seconds":3600,"note":"high is the last observed instant-buy trade and low is the last observed instant-sell trade. They are observations, not guaranteed executable offers or fill prices. A null side means no observation was returned for it, not proof that it never traded. Ages are measured at the retrieval time, not the current time.","present_in_latest":true,"source":{"endpoint":"latest","retrieved_at_unix_seconds":1700000000,"source_url":"https://example.invalid/latest","world_type":"hardcore"}}"#;
    const STALE_AND_FUTURE: &str = r#"{"crossed":false,"evaluated_at_unix_seconds":1700000000,"high":{"age_seconds":7200,"freshness":"stale","observed_at_unix_seconds":1699992800,"price_gp":150},"item_id":2,"low":{"ahead_seconds":90,"freshness":"future","observed_at_unix_seconds":1700000090,"price_gp":140},"max_age_seconds":3600,"note":"high is the last observed instant-buy trade and low is the last observed instant-sell trade. They are observations, not guaranteed executable offers or fill prices. A null side means no observation was returned for it, not proof that it never traded. Ages are measured at the retrieval time, not the current time.","present_in_latest":true,"source":{"endpoint":"latest","retrieved_at_unix_seconds":1700000000,"source_url":"https://example.invalid/latest","world_type":"hardcore"}}"#;

    let fresh = observe(
        Some(LatestPrices {
            high: Some(timed(150, RETRIEVED_AT - 60)),
            low: Some(timed(140, RETRIEVED_AT - 120)),
        }),
        &[
            (json!({ "item_id": 2 }), success(FRESH).unwrap()),
            // An explicit null is an omitted argument.
            (
                json!({ "item_id": 2, "max_age_seconds": null }),
                success(FRESH).unwrap(),
            ),
        ],
    )
    .await
    .unwrap();
    let stale_and_future = observe(
        Some(LatestPrices {
            high: Some(timed(150, RETRIEVED_AT - 7_200)),
            low: Some(timed(140, RETRIEVED_AT + 90)),
        }),
        &[(json!({ "item_id": 2 }), success(STALE_AND_FUTURE).unwrap())],
    )
    .await
    .unwrap();

    assert_asked_once_for_the_item(&fresh);
    assert_asked_once_for_the_item(&stale_and_future);
}

#[tokio::test]
async fn crossed_and_missing_observations_keep_their_whole_wire_form() {
    const CROSSED: &str = r#"{"crossed":true,"evaluated_at_unix_seconds":1700000000,"high":{"age_seconds":0,"freshness":"fresh","observed_at_unix_seconds":1700000000,"price_gp":100},"item_id":2,"low":{"age_seconds":0,"freshness":"fresh","observed_at_unix_seconds":1700000000,"price_gp":120},"max_age_seconds":0,"note":"high is the last observed instant-buy trade and low is the last observed instant-sell trade. They are observations, not guaranteed executable offers or fill prices. A null side means no observation was returned for it, not proof that it never traded. Ages are measured at the retrieval time, not the current time.","present_in_latest":true,"source":{"endpoint":"latest","retrieved_at_unix_seconds":1700000000,"source_url":"https://example.invalid/latest","world_type":"hardcore"}}"#;
    const ONE_SIDE: &str = r#"{"evaluated_at_unix_seconds":1700000000,"high":null,"item_id":2,"low":{"age_seconds":0,"freshness":"fresh","observed_at_unix_seconds":1700000000,"price_gp":0},"max_age_seconds":2592000,"note":"high is the last observed instant-buy trade and low is the last observed instant-sell trade. They are observations, not guaranteed executable offers or fill prices. A null side means no observation was returned for it, not proof that it never traded. Ages are measured at the retrieval time, not the current time.","present_in_latest":true,"source":{"endpoint":"latest","retrieved_at_unix_seconds":1700000000,"source_url":"https://example.invalid/latest","world_type":"hardcore"}}"#;
    const OMITTED: &str = r#"{"evaluated_at_unix_seconds":1700000000,"high":null,"item_id":2,"low":null,"max_age_seconds":3600,"note":"high is the last observed instant-buy trade and low is the last observed instant-sell trade. They are observations, not guaranteed executable offers or fill prices. A null side means no observation was returned for it, not proof that it never traded. Ages are measured at the retrieval time, not the current time.","present_in_latest":false,"source":{"endpoint":"latest","retrieved_at_unix_seconds":1700000000,"source_url":"https://example.invalid/latest","world_type":"hardcore"}}"#;

    let crossed = observe(
        Some(LatestPrices {
            high: Some(timed(100, RETRIEVED_AT)),
            low: Some(timed(120, RETRIEVED_AT)),
        }),
        &[(
            json!({ "item_id": 2, "max_age_seconds": 0 }),
            success(CROSSED).unwrap(),
        )],
    )
    .await
    .unwrap();
    let one_side = observe(
        Some(LatestPrices {
            high: None,
            low: Some(timed(0, RETRIEVED_AT)),
        }),
        &[(
            json!({ "item_id": 2, "max_age_seconds": 2_592_000 }),
            success(ONE_SIDE).unwrap(),
        )],
    )
    .await
    .unwrap();
    let omitted = observe(
        None,
        &[(json!({ "item_id": 2 }), success(OMITTED).unwrap())],
    )
    .await
    .unwrap();

    for observation in [crossed, one_side, omitted] {
        assert_asked_once_for_the_item(&observation);
    }
}

#[tokio::test]
async fn semantic_errors_keep_their_text_and_make_no_request() {
    const TOO_OLD: &str = "`max_age_seconds` must be at most 2592000";
    let market = FakeMarket::with_latest(Ok(latest_with(None)));

    let cases = [
        (
            json!({ "item_id": 2, "max_age_seconds": 2_592_001 }),
            tool_error(TOO_OLD),
        ),
        (
            json!({ "item_id": 2, "max_age_seconds": u64::MAX }),
            tool_error(TOO_OLD),
        ),
    ];

    let requests = checked_calls(&market, "item_prices", &cases).await.unwrap();

    assert_each(&requests, 0);
}

#[tokio::test]
async fn upstream_failures_keep_their_text_after_one_request() {
    let endpoint = Endpoint::Latest;
    let failures = [
        (
            MarketDataError::ResponseTooLarge {
                endpoint,
                limit_bytes: 1_024,
            },
            "Hardcore latest response exceeded 1024 bytes",
        ),
        (
            MarketDataError::Http {
                endpoint,
                status: 403,
            },
            "Hardcore latest endpoint returned HTTP 403",
        ),
    ];
    for (failure, message) in failures {
        let market = FakeMarket::with_latest(Err(failure));
        let cases = [(json!({ "item_id": 2 }), tool_error(message))];
        let requests = checked_calls(&market, "item_prices", &cases).await.unwrap();
        assert_each(&requests, 1);
    }
}

#[tokio::test]
async fn malformed_arguments_are_rejected_without_a_request() {
    let market = FakeMarket::with_latest(Ok(latest_with(None)));
    let cases = [
        None,
        Some(json!({})),
        Some(json!({ "max_age_seconds": 1 })),
        Some(json!({ "item_id": null })),
        Some(json!({ "item_id": "2" })),
        Some(json!({ "item_id": -1 })),
        Some(json!({ "item_id": 2.0 })),
        Some(json!({ "item_id": 1_u64 << 32 })),
        Some(json!({ "item_id": 2, "max_age_seconds": "1" })),
        Some(json!({ "item_id": 2, "max_age_seconds": -1 })),
        Some(json!({ "item_id": 2, "max_age_seconds": 1.5 })),
        Some(json!({ "item_id": 2, "extra": true })),
    ];

    let requests = malformed_requests(&market, "item_prices", &cases)
        .await
        .unwrap();

    assert_each(&requests, 0);
}
