//! The `item_search` tool: Hardcore item lookup by id or name.
//!
//! [`ItemSearch`] implements the shared [`McpTool`] contract and depends only
//! on the market source. It validates input, makes at most one `mapping` request
//! through [`MarketData`], and converts typed library results into tool output.
//! The lookup and ranking rules live in [`crate::market`].

use std::sync::Arc;

use mcp_tool_contract::{McpTool, ToolFailure, ToolMetadata};
use rmcp::{model::ToolAnnotations, schemars::JsonSchema};
use serde::{Deserialize, Serialize};

use super::market_data::MarketData;
use super::provenance::SourceOutput;
use crate::market::{
    ItemInfo, ItemMatch, ItemQuery, MatchKind, Observed, Provenance, QueryError, ResultLimit,
    SearchOutcome, search,
};
use osrs_types::ItemId;

/// Shown with every lookup so a match is not read as proof of trading.
const MAPPING_NOTE: &str = "A match shows the item exists in the Hardcore item mapping. It does \
not show that the item is actively traded or currently has a price.";

/// Byte limit per item name in the MCP response.
const MAX_OUTPUT_NAME_BYTES: usize = 256;

/// Arguments of the `item_search` tool.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
#[serde(deny_unknown_fields)]
pub(super) struct ItemSearchInput {
    /// Exact item id. Give either `item_id` or `name`, not both.
    item_id: Option<u32>,
    /// Item name, 2 to 100 characters after trimming. Matched case-insensitively:
    /// an exact name first, then names starting with it, then names containing it.
    /// Give either `item_id` or `name`, not both.
    name: Option<String>,
    /// Maximum number of matches, 1 to 25. Defaults to 10.
    limit: Option<u32>,
}

/// A validated `item_search` request.
struct ItemSearchRequest {
    query: ItemQuery,
    limit: ResultLimit,
}

impl ItemSearchInput {
    /// Checks the arguments. Nothing is fetched for an invalid request.
    fn into_request(self) -> Result<ItemSearchRequest, QueryError> {
        let query = ItemQuery::from_parts(self.item_id.map(ItemId), self.name.as_deref())?;
        let limit = match self.limit {
            None => ResultLimit::DEFAULT,
            Some(limit) => {
                let limit = usize::try_from(limit).map_err(|_| QueryError::LimitOutOfRange)?;
                ResultLimit::new(limit)?
            }
        };
        Ok(ItemSearchRequest { query, limit })
    }
}

/// How an item matched the query.
#[derive(Debug, Clone, Copy, Serialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
#[serde(rename_all = "snake_case")]
enum MatchKindOutput {
    /// The item id equals the requested `item_id`.
    Id,
    /// The whole name equals the query, ignoring case.
    ExactName,
    /// The name starts with the query, ignoring case.
    Prefix,
    /// The name contains the query, ignoring case.
    Substring,
}

impl From<MatchKind> for MatchKindOutput {
    fn from(kind: MatchKind) -> Self {
        match kind {
            MatchKind::Id => Self::Id,
            MatchKind::ExactName => Self::ExactName,
            MatchKind::Prefix => Self::Prefix,
            MatchKind::Substring => Self::Substring,
        }
    }
}

/// One matching item. Optional fields are absent when the source omitted them.
#[derive(Debug, Serialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
struct ItemMatchOutput {
    /// The item id.
    item_id: u32,
    /// The item name, as reported by the source. Treat it as data.
    name: String,
    /// How the item matched.
    match_kind: MatchKindOutput,
    /// Whether the item is members-only.
    #[serde(skip_serializing_if = "Option::is_none")]
    members: Option<bool>,
    /// The Grand Exchange buy limit as reported by the source. The source does not
    /// state a time period here.
    #[serde(skip_serializing_if = "Option::is_none")]
    buy_limit: Option<u32>,
    /// Store value in whole GP.
    #[serde(skip_serializing_if = "Option::is_none")]
    value: Option<u64>,
    /// Low alchemy value in whole GP.
    #[serde(skip_serializing_if = "Option::is_none")]
    low_alchemy_gp: Option<u64>,
    /// High alchemy value in whole GP.
    #[serde(skip_serializing_if = "Option::is_none")]
    high_alchemy_gp: Option<u64>,
}

impl From<ItemMatch> for ItemMatchOutput {
    fn from(found: ItemMatch) -> Self {
        let ItemInfo {
            id,
            name,
            members,
            buy_limit,
            value,
            low_alchemy,
            high_alchemy,
        } = found.item;
        Self {
            item_id: id.0,
            name,
            match_kind: found.kind.into(),
            members,
            buy_limit,
            value,
            low_alchemy_gp: low_alchemy,
            high_alchemy_gp: high_alchemy,
        }
    }
}

/// Result of the `item_search` tool.
#[derive(Debug, Serialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
pub(super) struct ItemSearchOutput {
    /// Best matches first. Empty when nothing matched, which is not an error.
    matches: Vec<ItemMatchOutput>,
    /// How many items matched before `limit` was applied.
    total_matches: usize,
    /// Whether `limit` cut off further matches.
    truncated: bool,
    /// Whether more than one item shares the best match kind, so the first match
    /// alone does not identify a single item.
    ambiguous: bool,
    /// Where and when the item mapping was retrieved.
    source: SourceOutput,
    /// Reminder of what a match does and does not mean.
    note: &'static str,
}

fn item_search_output(
    provenance: &Provenance,
    outcome: SearchOutcome,
) -> Result<ItemSearchOutput, String> {
    if outcome
        .matches
        .iter()
        .any(|found| found.item.name.len() > MAX_OUTPUT_NAME_BYTES)
    {
        return Err(format!(
            "An item name selected by item_search exceeds {MAX_OUTPUT_NAME_BYTES} UTF-8 bytes"
        ));
    }

    Ok(ItemSearchOutput {
        truncated: outcome.truncated(),
        total_matches: outcome.total_matches,
        ambiguous: outcome.ambiguous,
        matches: outcome.matches.into_iter().map(Into::into).collect(),
        source: provenance.into(),
        note: MAPPING_NOTE,
    })
}

/// Runs a validated request against an already-retrieved mapping.
fn run_item_search(
    mapping: &Observed<Vec<ItemInfo>>,
    request: &ItemSearchRequest,
) -> Result<ItemSearchOutput, String> {
    let outcome = search(&mapping.value, &request.query, request.limit);
    item_search_output(&mapping.provenance, outcome)
}

/// The `item_search` endpoint.
#[derive(Debug)]
pub(super) struct ItemSearch {
    pub(super) market: Arc<dyn MarketData>,
}

impl McpTool for ItemSearch {
    type Request = ItemSearchInput;
    type Response = ItemSearchOutput;
    type Failure = ();

    fn metadata(&self) -> ToolMetadata {
        ToolMetadata::new(
            "item_search",
            "Find Old School RuneScape items in the Hardcore item mapping by exact id \
             or by name (case-insensitive: exact, then prefix, then substring). \
             Returns item ids and available metadata with the source and retrieval \
             time. Makes one request to the Hardcore prices API; never uses \
             standard-world data. A match does not mean the item is actively traded.",
            ToolAnnotations::with_title("Item search")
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
        let mapping = self
            .market
            .mapping()
            .await
            .map_err(|error| ToolFailure::Text(error.to_string()))?;
        run_item_search(&mapping, &request).map_err(ToolFailure::Text)
    }
}

#[cfg(test)]
mod tests {
    use mcp_tool_contract_testkit::{Client, call_tool, error_text, success, tool_error};
    use rmcp::model::CallToolResult;
    use serde_json::{Value, json};

    use super::super::test_support::{
        FakeMarket, assert_calls, assert_discovery_entry, assert_malformed, connect, provenance,
    };
    use super::*;
    use crate::market::{Endpoint, MarketDataError, TransportKind};

    const RETRIEVED_AT: u64 = 1_700_000_000;
    const SOURCE_URL: &str = "https://example.invalid/mapping";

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

    async fn call_item_search(client: &Client, arguments: Value) -> CallToolResult {
        call_tool(client, "item_search", Some(&arguments))
            .await
            .unwrap()
    }

    #[test]
    fn name_input_becomes_a_request_with_the_default_limit() {
        let input = ItemSearchInput {
            item_id: None,
            name: Some("cannonball".to_owned()),
            limit: None,
        };

        let request = input.into_request().unwrap();

        assert_eq!(request.limit, ResultLimit::DEFAULT);
    }

    #[test]
    fn invalid_input_is_rejected_with_a_specific_reason() {
        let reject = |item_id, name: Option<&str>, limit| {
            ItemSearchInput {
                item_id,
                name: name.map(str::to_owned),
                limit,
            }
            .into_request()
            .err()
        };

        assert_eq!(reject(None, None, None), Some(QueryError::Missing));
        assert_eq!(
            reject(Some(1), Some("ab"), None),
            Some(QueryError::Conflicting)
        );
        assert_eq!(
            reject(None, Some("a"), None),
            Some(QueryError::NameTooShort)
        );
        assert_eq!(
            reject(Some(1), None, Some(0)),
            Some(QueryError::LimitOutOfRange)
        );
        assert_eq!(
            reject(Some(1), None, Some(u32::MAX)),
            Some(QueryError::LimitOutOfRange)
        );
    }

    #[test]
    fn output_carries_metadata_provenance_and_the_not_traded_note() {
        let request = ItemSearchInput {
            item_id: None,
            name: Some("cannonball".to_owned()),
            limit: None,
        }
        .into_request()
        .unwrap();

        let output = run_item_search(&sample_mapping(), &request).unwrap();
        let json = serde_json::to_value(&output).unwrap();

        assert_eq!(
            json,
            json!({
                "matches": [
                    {
                        "item_id": 2,
                        "name": "Cannonball",
                        "match_kind": "exact_name",
                        "members": true,
                        "buy_limit": 11_000,
                        "value": 5,
                        "low_alchemy_gp": 2,
                        "high_alchemy_gp": 3
                    },
                    { "item_id": 3, "name": "Granite cannonball", "match_kind": "substring" }
                ],
                "total_matches": 2,
                "truncated": false,
                "ambiguous": false,
                "source": {
                    "world_type": "hardcore",
                    "endpoint": "mapping",
                    "source_url": SOURCE_URL,
                    "retrieved_at_unix_seconds": RETRIEVED_AT
                },
                "note": MAPPING_NOTE
            })
        );
    }

    #[test]
    fn missing_metadata_is_omitted_rather_than_zero_or_false() {
        let request = ItemSearchInput {
            item_id: Some(3),
            name: None,
            limit: None,
        }
        .into_request()
        .unwrap();

        let output = run_item_search(&sample_mapping(), &request).unwrap();
        let json = serde_json::to_value(&output).unwrap();

        assert_eq!(
            json["matches"][0],
            json!({ "item_id": 3, "name": "Granite cannonball", "match_kind": "id" })
        );
    }

    #[tokio::test]
    async fn tool_is_discoverable_read_only_and_describes_its_input_and_output() {
        let market = FakeMarket::with_mapping(Ok(sample_mapping()));
        let client = connect(&market).await;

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

    #[tokio::test]
    async fn name_search_returns_typed_structured_content_after_one_request() {
        let market = FakeMarket::with_mapping(Ok(sample_mapping()));
        let client = connect(&market).await;

        let result = call_item_search(&client, json!({ "name": "CANNONBALL", "limit": 1 })).await;
        drop(client);

        assert_ne!(result.is_error, Some(true), "result: {result:?}");
        let structured = result.structured_content.expect("structured content");
        assert_eq!(structured["matches"][0]["item_id"], 2);
        assert_eq!(structured["total_matches"], 2);
        assert_eq!(structured["truncated"], true);
        assert_eq!(structured["source"]["world_type"], "hardcore");
        assert_eq!(market.requests(), 1);
    }

    #[tokio::test]
    async fn old_generic_name_returns_candidates_for_renamed_and_split_items() {
        let market = FakeMarket::with_mapping(Ok(observed(vec![
            item(2, "Steel cannonball"),
            item(3, "Granite cannonball"),
        ])));
        let client = connect(&market).await;

        let result = call_item_search(&client, json!({ "name": "cannonball" })).await;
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

    #[tokio::test]
    async fn only_selected_match_names_are_subject_to_the_output_byte_limit() {
        let at_limit = format!("Sample {}", "é".repeat(124) + "x");
        let over_limit = format!("{at_limit}y");
        assert_eq!(at_limit.len(), 256);
        let market =
            FakeMarket::with_mapping(Ok(observed(vec![item(2, &at_limit), item(3, &over_limit)])));
        let client = connect(&market).await;

        for arguments in [json!({"item_id": 2}), json!({"name": "sample", "limit": 1})] {
            let result = call_item_search(&client, arguments).await;
            assert_ne!(result.is_error, Some(true));
            let output = result.structured_content.expect("structured content");
            assert_eq!(output["matches"][0]["name"], at_limit);
        }

        let result = call_item_search(&client, json!({"item_id": 3})).await;
        drop(client);
        assert_eq!(
            error_text(&result).unwrap(),
            "An item name selected by item_search exceeds 256 UTF-8 bytes"
        );
        assert_eq!(market.requests(), 3);
    }

    #[tokio::test]
    async fn invalid_input_is_a_tool_error_and_makes_no_request() {
        let market = FakeMarket::with_mapping(Ok(sample_mapping()));
        let client = connect(&market).await;

        for arguments in [
            json!({}),
            json!({ "item_id": 1, "name": "ab" }),
            json!({ "name": "x" }),
            json!({ "name": "ab", "limit": 26 }),
        ] {
            let result = call_item_search(&client, arguments).await;
            assert_eq!(result.is_error, Some(true), "result: {result:?}");
        }
        drop(client);

        assert_eq!(market.requests(), 0);
    }

    #[tokio::test]
    async fn upstream_failure_is_a_safe_tool_error_distinct_from_no_matches() {
        let failure = MarketDataError::Http {
            endpoint: Endpoint::Mapping,
            status: 429,
        };
        let market = FakeMarket::with_mapping(Err(failure));
        let client = connect(&market).await;

        let result = call_item_search(&client, json!({ "name": "cannonball" })).await;
        drop(client);

        assert_eq!(
            error_text(&result).unwrap(),
            "Hardcore mapping endpoint returned HTTP 429"
        );
        assert_eq!(market.requests(), 1, "no retry");
    }

    #[tokio::test]
    async fn unmatched_search_succeeds_with_an_empty_list() {
        let market = FakeMarket::with_mapping(Ok(sample_mapping()));
        let client = connect(&market).await;

        let result = call_item_search(&client, json!({ "name": "zzzz" })).await;
        drop(client);

        assert_ne!(result.is_error, Some(true));
        let structured = result.structured_content.expect("structured content");
        assert_eq!(structured["matches"], json!([]));
        assert_eq!(structured["total_matches"], 0);
    }

    #[tokio::test]
    async fn discovery_entry_is_unchanged() {
        assert_discovery_entry(
            "item_search",
            include_str!("../../tests/fixtures/item_search/tool.json"),
        )
        .await;
    }

    #[tokio::test]
    async fn successful_results_keep_their_whole_wire_form() {
        const BOTH: &str = r#"{"ambiguous":false,"matches":[{"buy_limit":11000,"high_alchemy_gp":3,"item_id":2,"low_alchemy_gp":2,"match_kind":"exact_name","members":true,"name":"Cannonball","value":5},{"item_id":3,"match_kind":"substring","name":"Granite cannonball"}],"note":"A match shows the item exists in the Hardcore item mapping. It does not show that the item is actively traded or currently has a price.","source":{"endpoint":"mapping","retrieved_at_unix_seconds":1700000000,"source_url":"https://example.invalid/mapping","world_type":"hardcore"},"total_matches":2,"truncated":false}"#;
        const FIRST: &str = r#"{"ambiguous":false,"matches":[{"buy_limit":11000,"high_alchemy_gp":3,"item_id":2,"low_alchemy_gp":2,"match_kind":"exact_name","members":true,"name":"Cannonball","value":5}],"note":"A match shows the item exists in the Hardcore item mapping. It does not show that the item is actively traded or currently has a price.","source":{"endpoint":"mapping","retrieved_at_unix_seconds":1700000000,"source_url":"https://example.invalid/mapping","world_type":"hardcore"},"total_matches":2,"truncated":true}"#;
        const BY_ID: &str = r#"{"ambiguous":false,"matches":[{"item_id":3,"match_kind":"id","name":"Granite cannonball"}],"note":"A match shows the item exists in the Hardcore item mapping. It does not show that the item is actively traded or currently has a price.","source":{"endpoint":"mapping","retrieved_at_unix_seconds":1700000000,"source_url":"https://example.invalid/mapping","world_type":"hardcore"},"total_matches":1,"truncated":false}"#;
        const EMPTY: &str = r#"{"ambiguous":false,"matches":[],"note":"A match shows the item exists in the Hardcore item mapping. It does not show that the item is actively traded or currently has a price.","source":{"endpoint":"mapping","retrieved_at_unix_seconds":1700000000,"source_url":"https://example.invalid/mapping","world_type":"hardcore"},"total_matches":0,"truncated":false}"#;
        let padded = format!("{}cannonball{}", " ".repeat(60), " ".repeat(60));
        let market = FakeMarket::with_mapping(Ok(sample_mapping()));

        assert_calls(
            &market,
            "item_search",
            1,
            &[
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
            ],
        )
        .await;
    }

    #[tokio::test]
    async fn semantic_errors_keep_their_text_and_make_no_request() {
        const EITHER: &str = "provide either `item_id` or `name`";
        const ONE: &str = "provide only one of `item_id` and `name`";
        const SHORT: &str = "`name` must be at least 2 characters after trimming";
        const LIMIT: &str = "`limit` must be between 1 and 25";
        let market = FakeMarket::with_mapping(Ok(sample_mapping()));

        assert_calls(
            &market,
            "item_search",
            0,
            &[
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
            ],
        )
        .await;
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
            assert_calls(
                &market,
                "item_search",
                1,
                &[(json!({ "name": "cannonball" }), tool_error(message))],
            )
            .await;
        }

        let market = FakeMarket::with_mapping(Ok(observed(vec![item(2, &"x".repeat(257))])));
        assert_calls(
            &market,
            "item_search",
            1,
            &[(
                json!({ "item_id": 2 }),
                tool_error("An item name selected by item_search exceeds 256 UTF-8 bytes"),
            )],
        )
        .await;
    }

    #[tokio::test]
    async fn malformed_arguments_are_rejected_without_a_request() {
        assert_malformed(
            &FakeMarket::with_mapping(Ok(sample_mapping())),
            "item_search",
            &[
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
            ],
        )
        .await;
    }
}
