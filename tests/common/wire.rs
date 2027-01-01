//! What a client observes on the wire, on both supported MCP lifecycles.
//!
//! Each tool's test file keeps its own cases and expected values. Include this
//! with `#[path = "common/wire.rs"] mod wire;`: it is not part of `common`, so
//! that test files which do not use it compile none of it.

// As in `common`: `unreachable_pub` rejects `pub` in a test crate's module.
#![expect(
    clippy::redundant_pub_crate,
    reason = "unreachable_pub forbids plain `pub` in a test-crate module, so `pub(crate)` is the only form"
)]

use osrs_mcp::mcp::OsrsMcpServer;
use rmcp::{
    ClientLifecycleMode, ClientServiceExt, ServiceExt,
    model::{CallToolRequestParams, ProtocolVersion},
    service::{RoleClient, RunningService},
};
use serde_json::{Value, json};
use tokio::task::JoinHandle;

pub(crate) type Client = RunningService<RoleClient, ()>;

pub(crate) const VERSIONS: [ProtocolVersion; 2] =
    [ProtocolVersion::V_2025_11_25, ProtocolVersion::V_2026_07_28];

/// Serves `server` over an in-memory pipe and connects a client to it on the
/// lifecycle that negotiates `version`. Drop the client, then await the handle.
pub(crate) async fn connect(
    server: OsrsMcpServer,
    version: &ProtocolVersion,
) -> (Client, JoinHandle<()>) {
    let (client_io, server_io) = tokio::io::duplex(64 * 1024);
    let server = tokio::spawn(async move {
        server
            .serve(server_io)
            .await
            .expect("server should initialise")
            .waiting()
            .await
            .expect("server should shut down cleanly");
    });
    let lifecycle = if *version == ProtocolVersion::V_2026_07_28 {
        ClientLifecycleMode::Discover {
            preferred_versions: vec![version.clone()],
        }
    } else {
        ClientLifecycleMode::Initialize
    };
    let client =
        ().serve_with_lifecycle(client_io, lifecycle)
            .await
            .expect("client should initialise");
    assert_eq!(negotiated_version(&client), *version);
    (client, server)
}

fn negotiated_version(client: &Client) -> ProtocolVersion {
    client
        .peer_info()
        .expect("server info")
        .protocol_version
        .clone()
}

/// The whole result as the client received it. `None` omits the arguments.
pub(crate) async fn wire_result(
    client: &Client,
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

/// Adds what the newer lifecycle puts on every result.
pub(crate) fn negotiated(mut result: Value, version: &ProtocolVersion) -> Value {
    if *version == ProtocolVersion::V_2026_07_28 {
        result["resultType"] = json!("complete");
    }
    result
}

/// A successful result whose text fallback is exactly `text`.
pub(crate) fn success(text: &str) -> Value {
    let structured: Value = serde_json::from_str(text).expect("expected text is JSON");
    json!({
        "content": [{ "type": "text", "text": text }],
        "structuredContent": structured,
        "isError": false,
    })
}

/// A tool error with exactly this text.
pub(crate) fn tool_error(message: &str) -> Value {
    json!({ "content": [{ "type": "text", "text": message }], "isError": true })
}

/// Asserts that discovery lists `tool` exactly as the `expected` JSON does.
pub(crate) async fn assert_discovery_entry(client: &Client, tool: &str, expected: &str) {
    let expected: Value = serde_json::from_str(expected).expect("fixture is JSON");
    let tools = client.list_all_tools().await.expect("tools/list");
    let listed = tools
        .iter()
        .find(|listed| listed.name == tool)
        .expect("tool is registered");

    assert_eq!(
        serde_json::to_value(listed).expect("tool serialises"),
        expected,
        "{:?}",
        negotiated_version(client)
    );
}

/// Asserts that each of `cases` is a tool error with one text block and no
/// structured content. The text is not pinned.
pub(crate) async fn assert_malformed(client: &Client, tool: &'static str, cases: &[Option<Value>]) {
    let version = negotiated_version(client);
    for arguments in cases {
        let result = wire_result(client, tool, arguments.as_ref()).await;
        let context = format!("{version:?} {arguments:?}: {result}");

        assert_eq!(result["isError"], true, "{context}");
        assert_eq!(result.get("structuredContent"), None, "{context}");
        let blocks = result["content"].as_array().expect("content");
        assert_eq!(blocks.len(), 1, "{context}");
        assert_eq!(blocks[0]["type"], "text", "{context}");
    }
}
