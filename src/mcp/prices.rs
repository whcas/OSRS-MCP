//! The `item_prices` tool: latest observed Hardcore Grand Exchange trades.
//!
//! [`ItemPrices`] implements the shared [`McpTool`] contract and depends only
//! on the market source. It validates input, makes at most one `latest` request
//! through [`MarketData`], and converts the pure assessment from
//! [`crate::market`] into tool output. Missing, stale, future-dated and crossed
//! data are reported, not hidden; only failures to obtain data are errors.

use std::collections::BTreeMap;
use std::sync::Arc;

use mcp_tool_contract::{McpTool, ToolFailure, ToolMetadata};
use rmcp::{model::ToolAnnotations, schemars::JsonSchema};
use serde::{Deserialize, Serialize};

use super::market_data::MarketData;
use super::provenance::SourceOutput;
use crate::market::{
    LatestAssessment, LatestPrices, MaxAge, MaxAgeError, ObservationAge, Observed, SideAssessment,
    assess_latest,
};
use osrs_types::ItemId;

/// Shown with every result so observations are not read as executable offers.
const PRICES_NOTE: &str = "high is the last observed instant-buy trade and low is the last \
observed instant-sell trade. They are observations, not guaranteed executable offers or fill \
prices. A null side means no observation was returned for it, not proof that it never traded. \
Ages are measured at the retrieval time, not the current time.";

/// Arguments of the `item_prices` tool.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
#[serde(deny_unknown_fields)]
pub(super) struct ItemPricesInput {
    /// The item id, for example from `item_search`.
    item_id: u32,
    /// How old an observation may be, in whole seconds, and still be reported as
    /// fresh. Inclusive. 0 to 2592000 (30 days); defaults to 3600. Older
    /// observations are still returned, marked stale.
    max_age_seconds: Option<u64>,
}

/// A validated `item_prices` request.
struct ItemPricesRequest {
    item: ItemId,
    max_age: MaxAge,
}

impl ItemPricesInput {
    /// Checks the arguments. Nothing is fetched for an invalid request.
    fn into_request(self) -> Result<ItemPricesRequest, MaxAgeError> {
        let max_age = self
            .max_age_seconds
            .map_or(Ok(MaxAge::DEFAULT), MaxAge::new)?;
        Ok(ItemPricesRequest {
            item: ItemId(self.item_id),
            max_age,
        })
    }
}

/// Whether an observation is within the age limit.
#[derive(Debug, Clone, Copy, Serialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
#[serde(rename_all = "snake_case")]
enum FreshnessOutput {
    /// Age is within the limit.
    Fresh,
    /// Older than the limit.
    Stale,
    /// Dated after the retrieval time: clock skew or bad data, never fresh.
    Future,
}

/// One side's last observed trade.
#[derive(Debug, Serialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
struct SideOutput {
    /// Price in whole GP. Zero is a real observed price.
    price_gp: u64,
    /// When the trade was observed, in whole seconds since the Unix epoch (UTC).
    observed_at_unix_seconds: u64,
    /// Whether this side is within the age limit. Judged for each side alone.
    freshness: FreshnessOutput,
    /// Age in whole seconds at the retrieval time. Present for `fresh` and `stale`.
    #[serde(skip_serializing_if = "Option::is_none")]
    age_seconds: Option<u64>,
    /// How far after the retrieval time the observation is, in whole seconds.
    /// Present only for `future`.
    #[serde(skip_serializing_if = "Option::is_none")]
    ahead_seconds: Option<u64>,
}

impl From<SideAssessment> for SideOutput {
    fn from(side: SideAssessment) -> Self {
        let (freshness, age_seconds, ahead_seconds) = match side.age {
            ObservationAge::Fresh { age_seconds } => {
                (FreshnessOutput::Fresh, Some(age_seconds), None)
            }
            ObservationAge::Stale { age_seconds } => {
                (FreshnessOutput::Stale, Some(age_seconds), None)
            }
            ObservationAge::Future { ahead_seconds } => {
                (FreshnessOutput::Future, None, Some(ahead_seconds))
            }
        };
        Self {
            price_gp: side.price.0,
            observed_at_unix_seconds: side.observed_at.0,
            freshness,
            age_seconds,
            ahead_seconds,
        }
    }
}

/// Result of the `item_prices` tool.
#[derive(Debug, Serialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
pub(super) struct ItemPricesOutput {
    /// The requested item id.
    item_id: u32,
    /// Whether the item appeared in the latest-prices response. This does not
    /// establish that the item is listed or tradable on the Grand Exchange.
    present_in_latest: bool,
    /// Last observed instant-buy trade, or null if none was returned.
    high: Option<SideOutput>,
    /// Last observed instant-sell trade, or null if none was returned.
    low: Option<SideOutput>,
    /// Present only when both sides were returned: whether `low` is above
    /// `high`. Both prices are reported exactly as observed either way.
    #[serde(skip_serializing_if = "Option::is_none")]
    crossed: Option<bool>,
    /// The age limit applied, in whole seconds.
    max_age_seconds: u64,
    /// The reference time ages were measured at: the retrieval time, in whole
    /// seconds since the Unix epoch (UTC).
    evaluated_at_unix_seconds: u64,
    /// Where and when the prices were retrieved.
    source: SourceOutput,
    /// What the observations do and do not mean.
    note: &'static str,
}

fn item_prices_output(
    request: &ItemPricesRequest,
    latest: &Observed<BTreeMap<ItemId, LatestPrices>>,
) -> ItemPricesOutput {
    let provenance = &latest.provenance;
    let LatestAssessment {
        present_in_latest,
        high,
        low,
        crossed,
    } = assess_latest(
        latest.value.get(&request.item),
        provenance.retrieved_at,
        request.max_age,
    );
    ItemPricesOutput {
        item_id: request.item.0,
        present_in_latest,
        high: high.map(Into::into),
        low: low.map(Into::into),
        crossed,
        max_age_seconds: request.max_age.seconds(),
        evaluated_at_unix_seconds: provenance.retrieved_at.0,
        source: provenance.into(),
        note: PRICES_NOTE,
    }
}

/// The `item_prices` endpoint.
#[derive(Debug)]
pub(super) struct ItemPrices {
    pub(super) market: Arc<dyn MarketData>,
}

impl McpTool for ItemPrices {
    type Request = ItemPricesInput;
    type Response = ItemPricesOutput;
    type Failure = ();

    fn metadata(&self) -> ToolMetadata {
        ToolMetadata::new(
            "item_prices",
            "Latest observed Hardcore Grand Exchange trades for one item id: the last \
             instant-buy (high) and instant-sell (low) price, each with its trade \
             time, age and freshness against a limit you can set, plus source and \
             retrieval time. Missing, stale, future-dated and crossed data are \
             reported, not hidden. Makes one request to the Hardcore prices API; \
             never uses standard-world data. Observations are not guaranteed \
             executable offers.",
            ToolAnnotations::with_title("Latest item prices")
                .read_only(true)
                .destructive(false)
                .idempotent(true)
                .open_world(true),
        )
    }

    async fn execute(
        &self,
        input: Self::Request,
    ) -> Result<Self::Response, ToolFailure<Self::Failure>> {
        let request = input
            .into_request()
            .map_err(|error| ToolFailure::Text(error.to_string()))?;
        let latest = self
            .market
            .latest(request.item)
            .await
            .map_err(|error| ToolFailure::Text(error.to_string()))?;
        Ok(item_prices_output(&request, &latest))
    }
}

#[cfg(test)]
mod tests {
    use mcp_tool_contract_testkit::{call_tool, error_text, success, tool_error};
    use serde_json::{Value, json};

    use super::super::test_support::{
        FakeMarket, assert_calls, assert_discovery_entry, assert_malformed, connect, provenance,
    };
    use super::*;
    use crate::market::{Endpoint, MarketDataError, TimedPrice};
    use osrs_types::{Price, UnixSeconds};

    const RETRIEVED_AT: u64 = 1_700_000_000;
    const ITEM: ItemId = ItemId(2);

    fn timed(price: u64, observed_at: u64) -> TimedPrice {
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

    fn render(entry: Option<LatestPrices>, max_age_seconds: Option<u64>) -> Value {
        let request = ItemPricesInput {
            item_id: ITEM.0,
            max_age_seconds,
        }
        .into_request()
        .unwrap();
        serde_json::to_value(item_prices_output(&request, &latest_with(entry))).unwrap()
    }

    #[test]
    fn sides_report_price_time_age_and_freshness_with_provenance() {
        let json = render(
            Some(LatestPrices {
                high: Some(timed(150, RETRIEVED_AT - 60)),
                low: Some(timed(140, RETRIEVED_AT - 120)),
            }),
            None,
        );

        assert_eq!(
            json,
            json!({
                "item_id": 2,
                "present_in_latest": true,
                "high": {
                    "price_gp": 150,
                    "observed_at_unix_seconds": RETRIEVED_AT - 60,
                    "freshness": "fresh",
                    "age_seconds": 60
                },
                "low": {
                    "price_gp": 140,
                    "observed_at_unix_seconds": RETRIEVED_AT - 120,
                    "freshness": "fresh",
                    "age_seconds": 120
                },
                "crossed": false,
                "max_age_seconds": 3_600,
                "evaluated_at_unix_seconds": RETRIEVED_AT,
                "source": {
                    "world_type": "hardcore",
                    "endpoint": "latest",
                    "source_url": "https://example.invalid/latest",
                    "retrieved_at_unix_seconds": RETRIEVED_AT
                },
                "note": PRICES_NOTE
            })
        );
    }

    #[test]
    fn stale_and_future_sides_are_reported_per_side_not_discarded() {
        let json = render(
            Some(LatestPrices {
                high: Some(timed(150, RETRIEVED_AT - 7_200)),
                low: Some(timed(140, RETRIEVED_AT + 90)),
            }),
            None,
        );

        assert_eq!(json["high"]["freshness"], "stale");
        assert_eq!(json["high"]["age_seconds"], 7_200);
        assert_eq!(json["high"]["price_gp"], 150);
        assert_eq!(json["low"]["freshness"], "future");
        assert_eq!(json["low"]["ahead_seconds"], 90);
        assert!(json["low"].get("age_seconds").is_none());
    }

    #[test]
    fn a_per_request_age_limit_changes_the_verdict_and_is_echoed() {
        let entry = LatestPrices {
            high: Some(timed(150, RETRIEVED_AT - 7_200)),
            low: None,
        };

        let json = render(Some(entry), Some(86_400));

        assert_eq!(json["high"]["freshness"], "fresh");
        assert_eq!(json["max_age_seconds"], 86_400);
    }

    #[test]
    fn a_missing_side_is_null_and_a_zero_price_stays_zero() {
        let json = render(
            Some(LatestPrices {
                high: None,
                low: Some(timed(0, RETRIEVED_AT)),
            }),
            None,
        );

        assert_eq!(json["present_in_latest"], true);
        assert_eq!(json["high"], Value::Null);
        assert_eq!(json["low"]["price_gp"], 0);
        assert!(json.get("crossed").is_none(), "crossing needs both sides");
    }

    #[test]
    fn crossed_prices_are_flagged_and_both_kept_unchanged() {
        let json = render(
            Some(LatestPrices {
                high: Some(timed(100, RETRIEVED_AT)),
                low: Some(timed(120, RETRIEVED_AT)),
            }),
            None,
        );

        assert_eq!(json["crossed"], true);
        assert_eq!(json["high"]["price_gp"], 100);
        assert_eq!(json["low"]["price_gp"], 120);
    }

    #[test]
    fn an_omitted_item_is_distinct_from_one_with_no_observations() {
        let omitted = render(None, None);
        let empty = render(
            Some(LatestPrices {
                high: None,
                low: None,
            }),
            None,
        );

        assert_eq!(omitted["present_in_latest"], false);
        assert_eq!(empty["present_in_latest"], true);
        for json in [&omitted, &empty] {
            assert_eq!(json["high"], Value::Null);
            assert_eq!(json["low"], Value::Null);
        }
    }

    #[test]
    fn the_age_limit_is_bounded_to_thirty_days() {
        let reject = |seconds| {
            ItemPricesInput {
                item_id: 1,
                max_age_seconds: Some(seconds),
            }
            .into_request()
            .err()
        };

        assert_eq!(reject(2_592_001), Some(MaxAgeError));
        assert_eq!(reject(u64::MAX), Some(MaxAgeError));
        assert_eq!(reject(2_592_000), None);
        assert_eq!(reject(0), None);
    }

    #[tokio::test]
    async fn tool_is_discoverable_read_only_and_describes_its_input_and_output() {
        let market = FakeMarket::with_latest(Ok(latest_with(None)));
        let client = connect(&market).await;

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

    #[tokio::test]
    async fn a_valid_call_returns_structured_content_after_exactly_one_request() {
        let entry = LatestPrices {
            high: Some(timed(150, RETRIEVED_AT - 10)),
            low: Some(timed(140, RETRIEVED_AT - 20)),
        };
        let market = FakeMarket::with_latest(Ok(latest_with(Some(entry))));
        let client = connect(&market).await;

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

    #[tokio::test]
    async fn invalid_input_is_a_tool_error_and_makes_no_request() {
        let market = FakeMarket::with_latest(Ok(latest_with(None)));
        let client = connect(&market).await;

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

    #[tokio::test]
    async fn upstream_failure_is_a_safe_tool_error_distinct_from_missing_data() {
        let failure = MarketDataError::ResponseTooLarge {
            endpoint: Endpoint::Latest,
            limit_bytes: 1_024,
        };
        let market = FakeMarket::with_latest(Err(failure));
        let client = connect(&market).await;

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

    #[tokio::test]
    async fn discovery_entry_is_unchanged() {
        assert_discovery_entry(
            "item_prices",
            include_str!("../../tests/fixtures/item_prices/tool.json"),
        )
        .await;
    }

    /// Asserts the whole result of each call against a source holding `entry`,
    /// and that every call asked it once for [`ITEM`].
    async fn assert_observed(entry: Option<LatestPrices>, cases: &[(Value, Value)]) {
        let market = FakeMarket::with_latest(Ok(latest_with(entry)));

        assert_calls(&market, "item_prices", 1, cases).await;

        assert!(market.latest_items().iter().all(|item| *item == ITEM));
    }

    #[tokio::test]
    async fn fresh_stale_and_future_sides_keep_their_whole_wire_form() {
        const FRESH: &str = r#"{"crossed":false,"evaluated_at_unix_seconds":1700000000,"high":{"age_seconds":60,"freshness":"fresh","observed_at_unix_seconds":1699999940,"price_gp":150},"item_id":2,"low":{"age_seconds":120,"freshness":"fresh","observed_at_unix_seconds":1699999880,"price_gp":140},"max_age_seconds":3600,"note":"high is the last observed instant-buy trade and low is the last observed instant-sell trade. They are observations, not guaranteed executable offers or fill prices. A null side means no observation was returned for it, not proof that it never traded. Ages are measured at the retrieval time, not the current time.","present_in_latest":true,"source":{"endpoint":"latest","retrieved_at_unix_seconds":1700000000,"source_url":"https://example.invalid/latest","world_type":"hardcore"}}"#;
        const STALE_AND_FUTURE: &str = r#"{"crossed":false,"evaluated_at_unix_seconds":1700000000,"high":{"age_seconds":7200,"freshness":"stale","observed_at_unix_seconds":1699992800,"price_gp":150},"item_id":2,"low":{"ahead_seconds":90,"freshness":"future","observed_at_unix_seconds":1700000090,"price_gp":140},"max_age_seconds":3600,"note":"high is the last observed instant-buy trade and low is the last observed instant-sell trade. They are observations, not guaranteed executable offers or fill prices. A null side means no observation was returned for it, not proof that it never traded. Ages are measured at the retrieval time, not the current time.","present_in_latest":true,"source":{"endpoint":"latest","retrieved_at_unix_seconds":1700000000,"source_url":"https://example.invalid/latest","world_type":"hardcore"}}"#;

        assert_observed(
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
        .await;
        assert_observed(
            Some(LatestPrices {
                high: Some(timed(150, RETRIEVED_AT - 7_200)),
                low: Some(timed(140, RETRIEVED_AT + 90)),
            }),
            &[(json!({ "item_id": 2 }), success(STALE_AND_FUTURE).unwrap())],
        )
        .await;
    }

    #[tokio::test]
    async fn crossed_and_missing_observations_keep_their_whole_wire_form() {
        const CROSSED: &str = r#"{"crossed":true,"evaluated_at_unix_seconds":1700000000,"high":{"age_seconds":0,"freshness":"fresh","observed_at_unix_seconds":1700000000,"price_gp":100},"item_id":2,"low":{"age_seconds":0,"freshness":"fresh","observed_at_unix_seconds":1700000000,"price_gp":120},"max_age_seconds":0,"note":"high is the last observed instant-buy trade and low is the last observed instant-sell trade. They are observations, not guaranteed executable offers or fill prices. A null side means no observation was returned for it, not proof that it never traded. Ages are measured at the retrieval time, not the current time.","present_in_latest":true,"source":{"endpoint":"latest","retrieved_at_unix_seconds":1700000000,"source_url":"https://example.invalid/latest","world_type":"hardcore"}}"#;
        const ONE_SIDE: &str = r#"{"evaluated_at_unix_seconds":1700000000,"high":null,"item_id":2,"low":{"age_seconds":0,"freshness":"fresh","observed_at_unix_seconds":1700000000,"price_gp":0},"max_age_seconds":2592000,"note":"high is the last observed instant-buy trade and low is the last observed instant-sell trade. They are observations, not guaranteed executable offers or fill prices. A null side means no observation was returned for it, not proof that it never traded. Ages are measured at the retrieval time, not the current time.","present_in_latest":true,"source":{"endpoint":"latest","retrieved_at_unix_seconds":1700000000,"source_url":"https://example.invalid/latest","world_type":"hardcore"}}"#;
        const OMITTED: &str = r#"{"evaluated_at_unix_seconds":1700000000,"high":null,"item_id":2,"low":null,"max_age_seconds":3600,"note":"high is the last observed instant-buy trade and low is the last observed instant-sell trade. They are observations, not guaranteed executable offers or fill prices. A null side means no observation was returned for it, not proof that it never traded. Ages are measured at the retrieval time, not the current time.","present_in_latest":false,"source":{"endpoint":"latest","retrieved_at_unix_seconds":1700000000,"source_url":"https://example.invalid/latest","world_type":"hardcore"}}"#;

        assert_observed(
            Some(LatestPrices {
                high: Some(timed(100, RETRIEVED_AT)),
                low: Some(timed(120, RETRIEVED_AT)),
            }),
            &[(
                json!({ "item_id": 2, "max_age_seconds": 0 }),
                success(CROSSED).unwrap(),
            )],
        )
        .await;
        assert_observed(
            Some(LatestPrices {
                high: None,
                low: Some(timed(0, RETRIEVED_AT)),
            }),
            &[(
                json!({ "item_id": 2, "max_age_seconds": 2_592_000 }),
                success(ONE_SIDE).unwrap(),
            )],
        )
        .await;
        assert_observed(
            None,
            &[(json!({ "item_id": 2 }), success(OMITTED).unwrap())],
        )
        .await;
    }

    #[tokio::test]
    async fn semantic_errors_keep_their_text_and_make_no_request() {
        const TOO_OLD: &str = "`max_age_seconds` must be at most 2592000";
        let market = FakeMarket::with_latest(Ok(latest_with(None)));

        assert_calls(
            &market,
            "item_prices",
            0,
            &[
                (
                    json!({ "item_id": 2, "max_age_seconds": 2_592_001 }),
                    tool_error(TOO_OLD),
                ),
                (
                    json!({ "item_id": 2, "max_age_seconds": u64::MAX }),
                    tool_error(TOO_OLD),
                ),
            ],
        )
        .await;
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
            assert_calls(
                &market,
                "item_prices",
                1,
                &[(json!({ "item_id": 2 }), tool_error(message))],
            )
            .await;
        }
    }

    #[tokio::test]
    async fn malformed_arguments_are_rejected_without_a_request() {
        assert_malformed(
            &FakeMarket::with_latest(Ok(latest_with(None))),
            "item_prices",
            &[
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
            ],
        )
        .await;
    }
}
