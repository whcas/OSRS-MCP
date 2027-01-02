//! What a client observes of the market tools, on both supported MCP lifecycles,
//! through a server holding only these endpoints. A change to a discovery entry,
//! result or error text is a change to the public wire behaviour.
//!
//! The endpoints read from a fake market that counts requests. The checks here
//! return what they counted, so that each test makes its own assertions.

mod item_prices;
mod item_search;

use std::collections::BTreeMap;
use std::future::pending;
use std::slice;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use market_data::{
    Endpoint, HardcoreClient, ItemInfo, LatestPrices, MarketDataError, Observed, Provenance,
    WorldType,
};
use market_tools::{ItemPrices, ItemSearch, MarketData, MarketFuture};
use mcp_tool_contract_testkit::{
    Client, Failure, TestServer, VERSIONS, check_discovery_entry, check_malformed, check_result,
};
use osrs_types::{ItemId, UnixSeconds};
use rmcp::model::{CallToolRequestParams, ProtocolVersion};
use serde_json::{Value, json};
use tokio::sync::watch;

type Response<T> = Result<Observed<T>, MarketDataError>;

/// Provenance for a response from `endpoint`, retrieved at `retrieved_at`.
fn provenance(endpoint: Endpoint, retrieved_at: u64) -> Provenance {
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
struct FakeMarket {
    mapping: Option<Response<Vec<ItemInfo>>>,
    latest: Option<Response<BTreeMap<ItemId, LatestPrices>>>,
    requests: AtomicUsize,
    latest_items: Mutex<Vec<ItemId>>,
    misused: watch::Sender<bool>,
}

impl FakeMarket {
    fn with_mapping(mapping: Response<Vec<ItemInfo>>) -> Arc<Self> {
        Arc::new(Self {
            mapping: Some(mapping),
            ..Self::default()
        })
    }

    fn with_latest(latest: Response<BTreeMap<ItemId, LatestPrices>>) -> Arc<Self> {
        Arc::new(Self {
            latest: Some(latest),
            ..Self::default()
        })
    }

    /// Requests made through any method so far.
    fn requests(&self) -> usize {
        self.requests.load(Ordering::SeqCst)
    }

    /// The items whose latest prices were requested, in order.
    fn latest_items(&self) -> Vec<ItemId> {
        self.latest_items
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    // There is no answer to give. `connect_on` watches this flag and hangs up,
    // which fails the call that would otherwise wait for ever.
    fn unconfigured<T: Send + 'static>(&self) -> MarketFuture<'_, T> {
        self.misused.send_replace(true);
        Box::pin(pending())
    }
}

impl MarketData for FakeMarket {
    fn mapping(&self) -> MarketFuture<'_, Vec<ItemInfo>> {
        self.requests.fetch_add(1, Ordering::SeqCst);
        let Some(result) = self.mapping.clone() else {
            return self.unconfigured();
        };
        Box::pin(async move { result })
    }

    fn latest(&self, item: ItemId) -> MarketFuture<'_, BTreeMap<ItemId, LatestPrices>> {
        self.requests.fetch_add(1, Ordering::SeqCst);
        self.latest_items
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(item);
        let Some(result) = self.latest.clone() else {
            return self.unconfigured();
        };
        Box::pin(async move { result })
    }
}

/// Connects a real SDK client to a server holding both endpoints over `market`,
/// on the lifecycle that negotiates `version`. Misusing the fake ends the server.
async fn connect_on(
    market: &Arc<FakeMarket>,
    version: &ProtocolVersion,
) -> Result<Client, Failure> {
    let mut server = TestServer::default();
    server.register(ItemSearch::new(market.clone()))?;
    server.register(ItemPrices::new(market.clone()))?;
    let client = mcp_tool_contract_testkit::connect(server, version).await?;
    let server = client.server_abort_handle();
    let mut misused = market.misused.subscribe();
    tokio::spawn(async move {
        if misused.wait_for(|misused| *misused).await.is_ok() {
            server.abort();
        }
    });
    Ok(client)
}

/// Checks that discovery lists `tool` exactly as `expected`, and returns the
/// market requests that made.
async fn discovery_requests(
    tool: &str,
    expected: &str,
    version: &ProtocolVersion,
) -> Result<usize, Failure> {
    let market = Arc::new(FakeMarket::default());
    let client = connect_on(&market, version).await?;
    check_discovery_entry(&client, tool, expected).await?;
    Ok(market.requests())
}

/// Checks the whole result of each `(arguments, expected)` call on both
/// lifecycles, and returns the market requests each call made.
async fn checked_calls(
    market: &Arc<FakeMarket>,
    tool: &str,
    cases: &[(Value, Value)],
) -> Result<Vec<usize>, Failure> {
    let mut requests = Vec::new();
    for version in VERSIONS {
        let client = connect_on(market, &version).await?;
        for (arguments, expected) in cases {
            let before = market.requests();
            check_result(&client, tool, Some(arguments), expected).await?;
            requests.push(market.requests() - before);
        }
    }
    Ok(requests)
}

/// [`check_malformed`] for each case on both lifecycles, returning the market
/// requests made by the end of each. `market` must answer requests, so that one
/// is counted rather than ending the connection.
async fn malformed_requests(
    market: &Arc<FakeMarket>,
    tool: &str,
    cases: &[Option<Value>],
) -> Result<Vec<usize>, Failure> {
    let mut requests = Vec::new();
    for version in VERSIONS {
        let client = connect_on(market, &version).await?;
        for case in cases {
            check_malformed(&client, tool, slice::from_ref(case)).await?;
            requests.push(market.requests());
        }
    }
    Ok(requests)
}

/// Asserts that every entry of `requests` is `each`.
fn assert_each(requests: &[usize], each: usize) {
    assert!(!requests.is_empty(), "no calls were counted");
    assert!(
        requests.iter().all(|count| *count == each),
        "expected {each} market requests each, counted {requests:?}"
    );
}

#[tokio::test]
async fn a_call_to_an_unconfigured_market_method_fails_instead_of_hanging() {
    for (tool, method) in [("item_search", "mapping"), ("item_prices", "latest")] {
        let market = Arc::new(FakeMarket::default());
        let client = connect_on(&market, &ProtocolVersion::V_2025_11_25)
            .await
            .unwrap();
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

// The application gives the endpoints the live client as their source.
#[test]
fn the_hardcore_client_is_a_market_source() {
    fn source<T: MarketData>() {}

    source::<HardcoreClient>();
}
