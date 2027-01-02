//! Local observations at the stdio service boundary, after rmcp has adjusted
//! the result for the client's protocol version and before JSON-RPC framing.

use std::borrow::Cow;
use std::io;
use std::path::Path;
use std::sync::{Arc, Weak, mpsc};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use rmcp::{
    ErrorData, RoleServer, Service,
    model::{ClientNotification, ClientRequest, ProtocolVersion, ServerConfig, ServerResult},
    service::{NotificationContext, RequestContext},
};

use super::OsrsMcpServer;
use crate::metrics::{self, Outcome};
use crate::settings;

struct Sample {
    at: SystemTime,
    tool: String,
    outcome: Outcome,
    elapsed: Duration,
    bytes: Option<u64>,
}

struct Writer {
    queue: Arc<mpsc::SyncSender<Sample>>,
    thread: thread::JoinHandle<()>,
}

impl Writer {
    fn start() -> Option<Self> {
        if !settings::metrics::recording_enabled() {
            return None;
        }
        let path = settings::metrics::default_path()?;
        let (queue, receiver) = mpsc::sync_channel::<Sample>(128);
        let thread = thread::Builder::new()
            .name("local-metrics".into())
            .spawn(move || {
                for sample in receiver {
                    sample.persist(&path);
                }
            })
            .ok()?;
        Some(Self {
            queue: Arc::new(queue),
            thread,
        })
    }

    fn drain(self) {
        drop(self.queue);
        let _ = self.thread.join();
    }
}

pub(super) async fn serve_stdio(server: OsrsMcpServer) -> Result<(), super::ServeError> {
    let writer = Writer::start();
    let service = MeasuredServer {
        server,
        queue: writer
            .as_ref()
            .map_or_else(Weak::new, |w| Arc::downgrade(&w.queue)),
    };
    let result = super::serve(service, rmcp::transport::stdio()).await;
    if let Some(writer) = writer {
        writer.drain();
    }
    result
}

struct MeasuredServer {
    server: OsrsMcpServer,
    // In-flight requests may outlive the connection. They must not keep the
    // queue open while the server drains completed calls on disconnect.
    queue: Weak<mpsc::SyncSender<Sample>>,
}

impl Service<RoleServer> for MeasuredServer {
    async fn handle_request(
        &self,
        request: ClientRequest,
        context: RequestContext<RoleServer>,
    ) -> Result<ServerResult, ErrorData> {
        let ClientRequest::CallToolRequest(call) = &request else {
            return self.server.handle_request(request, context).await;
        };
        let tool = self
            .server
            .tool_router
            .get(&call.params.name)
            .map_or("<unknown>", |route| route.name.as_ref());
        let start = Instant::now();
        let result = self.server.handle_request(request, context).await;
        let elapsed = start.elapsed();
        if let Some(queue) = self.queue.upgrade() {
            let _ = queue.try_send(Sample::new(tool, elapsed, &result));
        }
        result
    }

    async fn handle_notification(
        &self,
        notification: ClientNotification,
        context: NotificationContext<RoleServer>,
    ) -> Result<(), ErrorData> {
        self.server.handle_notification(notification, context).await
    }

    fn get_info(&self) -> ServerConfig {
        self.server.get_info()
    }

    fn supported_protocol_versions(&self) -> Cow<'static, [ProtocolVersion]> {
        self.server.supported_protocol_versions()
    }
}

impl Sample {
    fn persist(self, path: &Path) {
        let _ = metrics::record(
            path,
            self.at,
            &self.tool,
            self.outcome,
            self.elapsed,
            self.bytes,
        );
    }

    fn new(tool: &str, elapsed: Duration, result: &Result<ServerResult, ErrorData>) -> Self {
        let at = SystemTime::now();
        let (outcome, bytes) = match result {
            Ok(ServerResult::CallToolResult(value)) => {
                let outcome = if value.is_error == Some(true) {
                    Outcome::ToolError
                } else {
                    Outcome::Success
                };
                let mut counter = ByteCount(0);
                let bytes = serde_json::to_writer(&mut counter, value)
                    .ok()
                    .map(|()| counter.0);
                (outcome, bytes)
            }
            _ => (Outcome::ProtocolError, None),
        };
        Self {
            at,
            tool: tool.to_owned(),
            outcome,
            elapsed,
            bytes,
        }
    }
}

// Count compact UTF-8 JSON without allocating or queueing another copy of
// potentially sensitive result content.
struct ByteCount(u64);

impl io::Write for ByteCount {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0 += buf.len() as u64;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use rmcp::ServiceExt;
    use rmcp::model::{CallToolRequestParams, CallToolResult, ContentBlock};

    use super::super::ServerSources;
    use super::super::test_support::{FakeMarket, provenance};
    use super::*;
    use crate::market::{Endpoint, Observed};

    #[test]
    fn empty_success_and_tool_errors_include_serialised_result_size() {
        let error = CallToolResult::error(vec![ContentBlock::text("private 🐉\n\"test\"")]);
        for (result, outcome) in [
            (CallToolResult::success(vec![]), Outcome::Success),
            (error, Outcome::ToolError),
        ] {
            let expected = serde_json::to_vec(&result).unwrap().len() as u64;
            let elapsed = Duration::from_micros(1234);
            let sample = Sample::new(
                "wiki_search",
                elapsed,
                &Ok(ServerResult::CallToolResult(result)),
            );
            assert_eq!(sample.outcome, outcome);
            assert_eq!(sample.bytes, Some(expected));
            assert_eq!(sample.elapsed, elapsed);
        }
    }

    #[tokio::test]
    async fn a_full_queue_drops_the_sample_without_changing_the_call() {
        let (sender, receiver) = mpsc::sync_channel(1);
        let queue = Arc::new(sender);
        let service = MeasuredServer {
            server: OsrsMcpServer::new(ServerSources::default()).unwrap(),
            queue: Arc::downgrade(&queue),
        };
        let (client_io, server_io) = tokio::io::duplex(8192);
        let server = tokio::spawn(super::super::serve(service, server_io));
        let client = ().serve(client_io).await.unwrap();
        for _ in 0..2 {
            let result = client
                .call_tool(CallToolRequestParams::new("server_info"))
                .await
                .unwrap();
            assert_ne!(result.is_error, Some(true));
        }
        assert_eq!(receiver.try_recv().unwrap().tool, "server_info");
        assert!(matches!(
            receiver.try_recv(),
            Err(mpsc::TryRecvError::Empty)
        ));
        client.cancel().await.unwrap();
        server.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn endpoint_calls_are_recorded_under_their_name_and_outcome() {
        let market = FakeMarket::with_mapping_and_latest(
            Ok(Observed {
                value: Vec::new(),
                provenance: provenance(Endpoint::Mapping, 0),
            }),
            Ok(Observed {
                value: std::collections::BTreeMap::new(),
                provenance: provenance(Endpoint::Latest, 0),
            }),
        );
        let (sender, receiver) = mpsc::sync_channel(1);
        let queue = Arc::new(sender);
        let service = MeasuredServer {
            server: OsrsMcpServer::with_market(market, ServerSources::default()).unwrap(),
            queue: Arc::downgrade(&queue),
        };
        let (client_io, server_io) = tokio::io::duplex(8192);
        let server = tokio::spawn(super::super::serve(service, server_io));
        let client = ().serve(client_io).await.unwrap();
        let trade = serde_json::json!({ "buy_price_gp": 1, "sell_price_gp": 2, "quantity": 1 });

        // For each tool: a success, then a semantic error or malformed arguments.
        for (tool, arguments, outcome) in [
            (
                "calculate_profit",
                serde_json::json!({ "trade": trade, "fees": { "kind": "none" } }),
                Outcome::Success,
            ),
            (
                "calculate_profit",
                serde_json::json!({ "fees": { "kind": "none" } }),
                Outcome::ToolError,
            ),
            (
                "calculate_profit",
                serde_json::json!({}),
                Outcome::ToolError,
            ),
            (
                "item_search",
                serde_json::json!({ "item_id": 1 }),
                Outcome::Success,
            ),
            ("item_search", serde_json::json!({}), Outcome::ToolError),
            (
                "item_prices",
                serde_json::json!({ "item_id": 1 }),
                Outcome::Success,
            ),
            ("item_prices", serde_json::json!({}), Outcome::ToolError),
        ] {
            let arguments = arguments.as_object().unwrap().clone();
            client
                .call_tool(CallToolRequestParams::new(tool).with_arguments(arguments))
                .await
                .unwrap();
            let sample = receiver.try_recv().unwrap();
            assert_eq!(sample.tool, tool);
            assert_eq!(sample.outcome, outcome);
        }
        client.cancel().await.unwrap();
        server.await.unwrap().unwrap();
    }

    #[test]
    fn protocol_error_has_no_result_size() {
        let failure = Err(ErrorData::invalid_params("private detail", None));
        let sample = Sample::new("<unknown>", Duration::ZERO, &failure);
        assert_eq!(sample.outcome, Outcome::ProtocolError);
        assert_eq!(sample.bytes, None);
    }
}
