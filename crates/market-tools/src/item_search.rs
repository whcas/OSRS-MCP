//! The `item_search` tool: Hardcore item lookup by id or name.
//!
//! [`ItemSearch`] implements the shared [`McpTool`] contract and depends only
//! on the market source. It validates input, makes at most one `mapping` request
//! through [`MarketData`], and converts typed library results into tool output.
//! The lookup and ranking rules live in [`market_data`].

use std::sync::Arc;

use mcp_tool_contract::{McpTool, ToolFailure, ToolMetadata};
use rmcp::{model::ToolAnnotations, schemars::JsonSchema};
use serde::{Deserialize, Serialize};

use crate::{MarketData, SourceOutput};
use market_data::{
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
pub struct ItemSearchInput {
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
pub struct ItemSearchOutput {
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
pub struct ItemSearch {
    market: Arc<dyn MarketData>,
}

impl ItemSearch {
    /// The endpoint reading from `market`.
    #[must_use]
    pub const fn new(market: Arc<dyn MarketData>) -> Self {
        Self { market }
    }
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
    use market_data::{Endpoint, WorldType};
    use osrs_types::UnixSeconds;
    use serde_json::json;

    use super::*;

    const RETRIEVED_AT: u64 = 1_700_000_000;
    const SOURCE_URL: &str = "https://example.invalid/mapping";

    fn provenance(endpoint: Endpoint, retrieved_at: u64) -> Provenance {
        Provenance {
            world_type: WorldType::Hardcore,
            endpoint,
            source_url: format!("https://example.invalid/{}", endpoint.path()),
            retrieved_at: UnixSeconds(retrieved_at),
        }
    }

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
}
