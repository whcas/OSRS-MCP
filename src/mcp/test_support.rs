//! Shared fixtures for the market tool tests: a fake market source, clients of
//! servers that read from it, and testkit checks that also count its requests.

use std::collections::BTreeMap;
use std::slice;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use mcp_tool_contract_testkit::{
    Client, VERSIONS, check_discovery_entry, check_malformed, check_result,
};
use rmcp::model::ProtocolVersion;
use serde_json::Value;
use tokio::sync::watch;

use super::market_data::{MarketData, MarketFuture};
use super::{OsrsMcpServer, ServerSources};
use crate::market::{
    Endpoint, ItemInfo, LatestPrices, MarketDataError, Observed, Provenance, WorldType,
};
use osrs_types::{ItemId, UnixSeconds};

type Response<T> = Result<Observed<T>, MarketDataError>;

/// Provenance for a response from `endpoint`, retrieved at `retrieved_at`.
pub(super) fn provenance(endpoint: Endpoint, retrieved_at: u64) -> Provenance {
    Provenance {
        world_type: WorldType::Hardcore,
        endpoint,
        source_url: format!("https://example.invalid/{}", endpoint.path()),
        retrieved_at: UnixSeconds(retrieved_at),
    }
}

/// A market source returning canned responses and counting requests. Calling a
/// method a test did not configure closes the server's connection, so that the
/// waiting call fails.
#[derive(Debug, Default)]
pub(super) struct FakeMarket {
    mapping: Option<Response<Vec<ItemInfo>>>,
    latest: Option<Response<BTreeMap<ItemId, LatestPrices>>>,
    requests: AtomicUsize,
    latest_items: Mutex<Vec<ItemId>>,
    misused: watch::Sender<bool>,
}

impl FakeMarket {
    pub(super) fn with_mapping(mapping: Response<Vec<ItemInfo>>) -> Arc<Self> {
        Arc::new(Self {
            mapping: Some(mapping),
            ..Self::default()
        })
    }

    pub(super) fn with_latest(latest: Response<BTreeMap<ItemId, LatestPrices>>) -> Arc<Self> {
        Arc::new(Self {
            latest: Some(latest),
            ..Self::default()
        })
    }

    pub(super) fn with_mapping_and_latest(
        mapping: Response<Vec<ItemInfo>>,
        latest: Response<BTreeMap<ItemId, LatestPrices>>,
    ) -> Arc<Self> {
        Arc::new(Self {
            mapping: Some(mapping),
            latest: Some(latest),
            ..Self::default()
        })
    }

    /// Requests made through any method so far.
    pub(super) fn requests(&self) -> usize {
        self.requests.load(Ordering::SeqCst)
    }

    /// The items whose latest prices were requested, in order.
    pub(super) fn latest_items(&self) -> Vec<ItemId> {
        self.latest_items.lock().expect("not poisoned").clone()
    }

    // A panic alone only ends the SDK's handler task: no response is sent and
    // the client waits for ever. `connect_on` watches this flag and hangs up.
    fn unconfigured(&self, method: &str) -> ! {
        self.misused.send_replace(true);
        panic!("{method} was not configured");
    }
}

impl MarketData for FakeMarket {
    fn mapping(&self) -> MarketFuture<'_, Vec<ItemInfo>> {
        self.requests.fetch_add(1, Ordering::SeqCst);
        let Some(result) = self.mapping.clone() else {
            self.unconfigured("mapping");
        };
        Box::pin(async move { result })
    }

    fn latest(&self, item: ItemId) -> MarketFuture<'_, BTreeMap<ItemId, LatestPrices>> {
        self.requests.fetch_add(1, Ordering::SeqCst);
        self.latest_items.lock().expect("not poisoned").push(item);
        let Some(result) = self.latest.clone() else {
            self.unconfigured("latest");
        };
        Box::pin(async move { result })
    }
}

/// Connects a real SDK client to a server reading from `market`, on the lifecycle
/// that negotiates `version`. Misusing the fake ends the server.
async fn connect_on(market: &Arc<FakeMarket>, version: &ProtocolVersion) -> Client {
    let server = OsrsMcpServer::with_market(market.clone(), ServerSources::default())
        .expect("server should be configured");
    let client = mcp_tool_contract_testkit::connect(server, version)
        .await
        .unwrap();
    let server = client.server_abort_handle();
    let mut misused = market.misused.subscribe();
    tokio::spawn(async move {
        if misused.wait_for(|misused| *misused).await.is_ok() {
            server.abort();
        }
    });
    client
}

/// [`connect_on`] the SDK client's default lifecycle.
pub(super) async fn connect(market: &Arc<FakeMarket>) -> Client {
    connect_on(market, &ProtocolVersion::V_2025_11_25).await
}

/// Asserts that discovery lists `tool` exactly as `expected` and fetches nothing.
pub(super) async fn assert_discovery_entry(tool: &str, expected: &str) {
    for version in VERSIONS {
        let market = Arc::new(FakeMarket::default());
        let client = connect_on(&market, &version).await;

        check_discovery_entry(&client, tool, expected)
            .await
            .unwrap();
        assert_eq!(market.requests(), 0, "discovery must not fetch data");
    }
}

/// Asserts the whole result of each `(arguments, expected)` call, and that each
/// made exactly `requests` market requests.
pub(super) async fn assert_calls(
    market: &Arc<FakeMarket>,
    tool: &'static str,
    requests: usize,
    cases: &[(Value, Value)],
) {
    for version in VERSIONS {
        let client = connect_on(market, &version).await;
        for (arguments, expected) in cases {
            let before = market.requests();
            check_result(&client, tool, Some(arguments), expected)
                .await
                .unwrap();
            assert_eq!(
                market.requests() - before,
                requests,
                "{version:?} {arguments}"
            );
        }
    }
}

/// [`check_malformed`], asserting that no case made a market request. `market`
/// must answer requests, so that one is counted rather than ending the
/// connection.
pub(super) async fn assert_malformed(
    market: &Arc<FakeMarket>,
    tool: &'static str,
    cases: &[Option<Value>],
) {
    for version in VERSIONS {
        let client = connect_on(market, &version).await;
        for case in cases {
            check_malformed(&client, tool, slice::from_ref(case))
                .await
                .unwrap();
            assert_eq!(market.requests(), 0, "{version:?} {case:?}");
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use rmcp::model::CallToolRequestParams;
    use serde_json::json;

    use super::*;

    #[tokio::test]
    async fn a_call_to_an_unconfigured_market_method_fails_instead_of_hanging() {
        for (tool, method) in [("item_search", "mapping"), ("item_prices", "latest")] {
            let market = Arc::new(FakeMarket::default());
            let client = connect(&market).await;
            let arguments = json!({ "item_id": 1 });
            let request = CallToolRequestParams::new(tool)
                .with_arguments(arguments.as_object().expect("object").clone());

            let outcome = tokio::time::timeout(Duration::from_secs(10), client.call_tool(request))
                .await
                .unwrap_or_else(|_| panic!("an unconfigured `{method}` call hung"));

            assert!(outcome.is_err(), "{method}: {outcome:?}");
            assert_eq!(market.requests(), 1, "{method}");
        }
    }
}
