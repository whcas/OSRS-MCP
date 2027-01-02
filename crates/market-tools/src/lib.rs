//! The `item_search` and `item_prices` MCP endpoints, and the market source
//! they are given.
//!
//! Each endpoint implements [`mcp_tool_contract::McpTool`] and depends only on
//! a [`MarketData`] source, so a server registers it with
//! [`mcp_tool_contract::into_route`] and tests can supply a fake. The lookup,
//! ranking and freshness rules live in [`market_data`].

mod item_prices;
mod item_search;
mod source;

use market_data::{Provenance, WorldType};
use rmcp::schemars::JsonSchema;
use serde::Serialize;

pub use item_prices::{ItemPrices, ItemPricesInput, ItemPricesOutput};
pub use item_search::{ItemSearch, ItemSearchInput, ItemSearchOutput};
pub use source::{MarketData, MarketFuture};

/// Where and when the data came from.
#[derive(Debug, Serialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
struct SourceOutput {
    /// Always `hardcore`: results never come from standard-world data.
    world_type: &'static str,
    /// The upstream endpoint that supplied the data.
    endpoint: &'static str,
    /// The exact URL requested.
    source_url: String,
    /// When this server finished retrieving the response, in whole seconds since
    /// the Unix epoch (UTC). It is not the time of any trade.
    retrieved_at_unix_seconds: u64,
}

impl From<&Provenance> for SourceOutput {
    fn from(provenance: &Provenance) -> Self {
        Self {
            world_type: match provenance.world_type {
                WorldType::Hardcore => "hardcore",
            },
            endpoint: provenance.endpoint.path(),
            source_url: provenance.source_url.clone(),
            retrieved_at_unix_seconds: provenance.retrieved_at.0,
        }
    }
}
