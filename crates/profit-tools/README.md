# Profit tools

The `calculate_profit` MCP endpoint. The source is [`src/lib.rs`](src/lib.rs);
the executable contract is [`tests/contracts.rs`](tests/contracts.rs).

## Public contract

`CalculateProfit` implements `McpTool` from
[`mcp-tool-contract`](../mcp-tool-contract/README.md). A server registers it
with `into_route`. `CalculateProfitInput` and `CalculateProfitOutput` are public
only because they are its associated types; they have no public fields or
constructors.

- The name, description, annotations and schemas are those in the
  [discovery fixture](tests/fixtures/calculate_profit/tool.json).
- Exactly one of `trade` and `recipe`, with at most 50 lines on a recipe side.
- A request integer above 2^53 − 1, or a result outside ±(2^53 − 1), is a tool
  error with fixed text that names the field. Nothing is rounded.
- Other semantic errors are tool errors with the fixed text of the rule broken.
  Arguments that cannot be decoded never reach the endpoint.
- No network, clock, storage or state.

[`docs/calculate-profit.md`](../../docs/calculate-profit.md) describes each
argument and result.

## Not in this crate

The arithmetic ([`profit`](../profit/README.md)), argument decoding and result
encoding (`mcp-tool-contract`), registration and usage metrics.

## Dependencies

`mcp-tool-contract`, `profit`, [`osrs-types`](../osrs-types/README.md), `rmcp`,
`serde` and `thiserror`, never the application or the server. Tests also use
[`mcp-tool-contract-testkit`](../mcp-tool-contract-testkit/README.md).

## Verification

```sh
cargo test --locked -p profit-tools
scripts/check.sh
```
