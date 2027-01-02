# Market tools

The `item_search` and `item_prices` MCP endpoints. The entry point is
[`src/lib.rs`](src/lib.rs); the executable contract is
[`tests/contracts/`](tests/contracts/main.rs).

## Public contract

`ItemSearch` and `ItemPrices` implement `McpTool` from
[`mcp-tool-contract`](../mcp-tool-contract/README.md). Each is built with a
`MarketData` source, and a server registers it with `into_route`. The input and
output types are public only because they are associated types; they have no
public fields or constructors.

`MarketData` has one method per upstream request: `mapping` for `item_search` and
`latest` for one item for `item_prices`. `HardcoreClient` from
[`market-data`](../market-data/README.md) implements it. Its futures are boxed
(`MarketFuture`) so that a source can be used as `dyn`.

- Names, descriptions, annotations and schemas are those in the discovery
  fixtures for [`item_search`](tests/fixtures/item_search/tool.json) and
  [`item_prices`](tests/fixtures/item_prices/tool.json).
- A valid call makes exactly one request to the source. Rejected arguments make
  none.
- Results report where and when the data was retrieved. Missing, stale,
  future-dated and crossed prices are results, not errors.
- Failures to obtain data are tool errors with the fixed text of
  `MarketDataError`.

[`docs/market-tools.md`](../../docs/market-tools.md) describes each argument and
result.

## Not in this crate

The client, parsing, ranking and freshness rules
([`market-data`](../market-data/README.md)), argument decoding and result
encoding (`mcp-tool-contract`), registration and usage metrics.

## Dependencies

`market-data`, `mcp-tool-contract`, [`osrs-types`](../osrs-types/README.md),
`rmcp` and `serde`, never the application or the server. Tests also use
[`mcp-tool-contract-testkit`](../mcp-tool-contract-testkit/README.md),
`serde_json` and `tokio`.

## Verification

```sh
cargo test --locked -p market-tools
scripts/check.sh
```

The contract tests supply their own market, so no test makes a network request.
