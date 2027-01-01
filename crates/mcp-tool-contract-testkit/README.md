# MCP tool contract testkit

Shared checks for endpoints of the [tool contract](../mcp-tool-contract/README.md),
made through a real SDK client over memory. A development dependency only. See
[ADR-0010](../../docs/adr/0010-public-contract-tests.md) and
[the executable contract](tests/contracts.rs).

## Public contract

- `TestServer` holds only the endpoints registered with it, through
  `mcp_tool_contract::into_route`. It refuses a taken name or an endpoint the
  contract rejects, and is then unchanged.
- `connect` serves any SDK server and connects a client on the lifecycle for a
  protocol version; `VERSIONS` lists the supported two. Negotiating another
  version fails. `Client` dereferences to the SDK peer. `close` waits for the
  server to end cleanly, and `server_abort_handle` lets a fake end it.
- `call_tool`, `wire_result` and `protocol_error` give what the client received.
  `error_text` reads a tool error.
- `success`, `tool_error` and `negotiated` build expected results.
- `check_result`, `check_discovery_entry` and `check_malformed` compare the
  whole result, the whole discovery entry, and the shape of a rejection: a tool
  error with one text block and no structured content.
- `check_all_tools_called` names the listed tools that had no successful call on
  this connection. Names come from discovery. A call counts if it was made with
  `call_tool`, directly or through `wire_result` or a check, and its result is
  not a tool error.

A guarantee that does not hold is a returned `Failure` naming it and, where they
apply, the tool and the protocol version. The testkit returns errors rather than panicking, so that
`unwrap` reports the calling test's line, no lint exception is needed for
panics, and its own tests can assert on each failure.

Data sources, fixtures, expected values, the rules of any tool and everything
about the application stay with the consumer. The dependencies are
`mcp-tool-contract`, `rmcp`, `serde_json`, `thiserror` and `tokio`, never an
endpoint or the application.

Limits: calls have no timeout, so an endpoint that panics leaves its call
waiting. `check_all_tools_called` passes for a server that lists no tools.

## Usage

```rust,ignore
let mut server = TestServer::default();
server.register(MyTool)?;
let client = connect(server, &version).await?;
check_discovery_entry(&client, "my_tool", include_str!("fixtures/tool.json")).await?;
check_result(&client, "my_tool", Some(&arguments), &success(TEXT)?).await?;
check_all_tools_called(&client).await?;
client.close().await?;
```

## Verification

```sh
cargo test --locked -p mcp-tool-contract-testkit
scripts/check.sh
```
