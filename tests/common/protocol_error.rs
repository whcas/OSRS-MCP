//! A call that fails as a JSON-RPC error rather than a tool result. Include
//! with `#[path = "common/protocol_error.rs"] mod protocol_error;`.

// As in `common`: `unreachable_pub` rejects `pub` in a test crate's module.
#![expect(
    clippy::redundant_pub_crate,
    reason = "unreachable_pub forbids plain `pub` in a test-crate module, so `pub(crate)` is the only form"
)]

use rmcp::{
    ServiceError,
    model::CallToolRequestParams,
    service::{RoleClient, RunningService},
};
use serde_json::Value;

/// The protocol error the client received. `None` omits the arguments.
pub(crate) async fn protocol_error(
    client: &RunningService<RoleClient, ()>,
    tool: &'static str,
    arguments: Option<&Value>,
) -> Value {
    let mut request = CallToolRequestParams::new(tool);
    if let Some(arguments) = arguments {
        request = request.with_arguments(arguments.as_object().expect("object").clone());
    }
    match client.call_tool(request).await {
        Err(ServiceError::McpError(error)) => {
            serde_json::to_value(error).expect("error serialises")
        }
        other => panic!("expected a protocol error from {tool}, got {other:?}"),
    }
}
