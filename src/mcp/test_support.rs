//! Shared fixtures for the MCP tool tests: a fake market source, helpers that
//! connect the real SDK client to a server reading from it, and assertions on
//! what that client observes on both supported lifecycles.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use rmcp::{
    ClientLifecycleMode, ClientServiceExt, ServiceExt,
    model::{CallToolRequestParams, CallToolResult, ProtocolVersion},
    service::{RoleClient, RunningService},
};
use serde_json::{Value, json};
use tokio::io::DuplexStream;
use tokio::sync::watch;

use super::market_data::{MarketData, MarketFuture};
use super::{OsrsMcpServer, ServerSources};
use crate::domain::{ItemId, UnixSeconds};
use crate::market::{
    Endpoint, ItemInfo, LatestPrices, MarketDataError, Observed, Provenance, WorldType,
};

type Response<T> = Result<Observed<T>, MarketDataError>;

const VERSIONS: [ProtocolVersion; 2] =
    [ProtocolVersion::V_2025_11_25, ProtocolVersion::V_2026_07_28];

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
    // the client waits for ever. `serve` watches this flag and hangs up.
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

/// Starts a server reading from `market`, returning the client's end.
fn serve(market: &Arc<FakeMarket>) -> DuplexStream {
    let (client_io, server_io) = tokio::io::duplex(16 * 1024);
    let server = OsrsMcpServer::with_market(market.clone(), ServerSources::default())
        .expect("server should be configured");
    let mut misused = market.misused.subscribe();
    tokio::spawn(async move {
        if let Ok(running) = server.serve(server_io).await {
            // Dropping the running server closes the connection.
            tokio::select! {
                _ = running.waiting() => {}
                _ = misused.wait_for(|misused| *misused) => {}
            }
        }
    });
    client_io
}

/// Connects a real SDK client to a server reading from `market`.
pub(super) async fn connect(market: &Arc<FakeMarket>) -> RunningService<RoleClient, ()> {
    ().serve(serve(market))
        .await
        .expect("client should initialise")
}

/// [`connect`] on the lifecycle that negotiates `version`.
async fn connect_on(
    market: &Arc<FakeMarket>,
    version: &ProtocolVersion,
) -> RunningService<RoleClient, ()> {
    let lifecycle = if *version == ProtocolVersion::V_2026_07_28 {
        ClientLifecycleMode::Discover {
            preferred_versions: vec![version.clone()],
        }
    } else {
        ClientLifecycleMode::Initialize
    };
    let client =
        ().serve_with_lifecycle(serve(market), lifecycle)
            .await
            .expect("client should initialise");
    let negotiated = &client.peer_info().expect("server info").protocol_version;
    assert_eq!(negotiated, version);
    client
}

/// The whole result as the client received it. `None` omits the arguments.
async fn wire_result(
    client: &RunningService<RoleClient, ()>,
    tool: &'static str,
    arguments: Option<&Value>,
) -> Value {
    let mut request = CallToolRequestParams::new(tool);
    if let Some(arguments) = arguments {
        request = request.with_arguments(arguments.as_object().expect("object").clone());
    }
    let result = client.call_tool(request).await.expect("a tool result");
    serde_json::to_value(result).expect("result serialises")
}

/// A successful result whose text fallback is exactly `text`.
pub(super) fn success(text: &str) -> Value {
    let structured: Value = serde_json::from_str(text).expect("expected text is JSON");
    json!({
        "content": [{ "type": "text", "text": text }],
        "structuredContent": structured,
        "isError": false,
    })
}

/// A tool error with exactly this text.
pub(super) fn tool_error(message: &str) -> Value {
    json!({ "content": [{ "type": "text", "text": message }], "isError": true })
}

/// Asserts that discovery lists `tool` exactly as `expected` and fetches nothing.
pub(super) async fn assert_discovery_entry(tool: &str, expected: &str) {
    let expected: Value = serde_json::from_str(expected).expect("fixture is JSON");
    for version in VERSIONS {
        let market = Arc::new(FakeMarket::default());
        let client = connect_on(&market, &version).await;

        let tools = client.list_all_tools().await.expect("tools/list");
        let listed = tools
            .iter()
            .find(|listed| listed.name == tool)
            .expect("tool is registered");

        assert_eq!(
            serde_json::to_value(listed).expect("tool serialises"),
            expected,
            "{version:?}"
        );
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
            let result = wire_result(&client, tool, Some(arguments)).await;

            let mut expected = expected.clone();
            if version == ProtocolVersion::V_2026_07_28 {
                expected["resultType"] = json!("complete");
            }
            assert_eq!(result, expected, "{version:?} {arguments}");
            assert_eq!(
                market.requests() - before,
                requests,
                "{version:?} {arguments}"
            );
        }
    }
}

/// Asserts that each of `cases` is a tool error with one text block and no
/// structured content, made without a market request. The text is not pinned.
/// `market` must answer requests, so that one is counted rather than ending the
/// connection.
pub(super) async fn assert_malformed(
    market: &Arc<FakeMarket>,
    tool: &'static str,
    cases: &[Option<Value>],
) {
    for version in VERSIONS {
        let client = connect_on(market, &version).await;
        for arguments in cases {
            let result = wire_result(&client, tool, arguments.as_ref()).await;
            let context = format!("{version:?} {arguments:?}: {result}");

            assert_eq!(result["isError"], true, "{context}");
            assert_eq!(result.get("structuredContent"), None, "{context}");
            let blocks = result["content"].as_array().expect("content");
            assert_eq!(blocks.len(), 1, "{context}");
            assert_eq!(blocks[0]["type"], "text", "{context}");
            assert_eq!(market.requests(), 0, "{context}");
        }
    }
}

/// Calls `tool` with JSON object `arguments`.
pub(super) async fn call_tool(
    client: &RunningService<RoleClient, ()>,
    tool: &'static str,
    arguments: Value,
) -> CallToolResult {
    let arguments = arguments.as_object().expect("object arguments").clone();
    client
        .call_tool(CallToolRequestParams::new(tool).with_arguments(arguments))
        .await
        .expect("tool call should complete")
}

/// The text of a tool error result, asserting that it is one.
pub(super) fn error_text(result: &CallToolResult) -> String {
    assert_eq!(result.is_error, Some(true), "result: {result:?}");
    result
        .content
        .first()
        .and_then(|block| block.as_text())
        .expect("text content")
        .text
        .clone()
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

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
