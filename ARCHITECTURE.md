# Architecture

This describes the current workspace, not the proposed final crate inventory.
See [migration #200](https://github.com/whcas/OSRS-MCP/issues/200) for the staged
plan; ordinary work still targets `main`.

| Crate | Responsibility | Contract and entry points |
| --- | --- | --- |
| `osrs-mcp` (repository root) | Existing CLI, application composition, MCP server and tool families, domain/data-access implementations | [Library](src/lib.rs), [MCP server](src/mcp/mod.rs), [application tests](tests/) |
| `mcp-tool-contract` | Typed MCP endpoint interface and common route adaptation | [README](crates/mcp-tool-contract/README.md), [public API](crates/mcp-tool-contract/src/lib.rs), [contract tests](crates/mcp-tool-contract/tests/contracts.rs) |

`osrs-mcp` depends on `mcp-tool-contract`, never the reverse. The contract
depends on the public rmcp SDK and serialization types, not on application code,
domain services or persistence. Its tests use the SDK client.

Tool registration is mixed while the migration is in progress. Fourteen tools are
endpoint types that implement the contract and do not depend on the server:

- `calculate_profit` ([`src/mcp/profit.rs`](src/mcp/profit.rs)), which has no
  dependencies.
- `item_search` ([`src/mcp/market.rs`](src/mcp/market.rs)) and `item_prices`
  ([`src/mcp/prices.rs`](src/mcp/prices.rs)), which depend only on the shared
  [market source](src/mcp/market_data.rs).
- The account tools, each holding only the local source it reads. The Character
  Exporter source serves `character_summary`
  ([`character.rs`](src/mcp/character.rs)), `bank_contents`,
  `equipment_contents`, `inventory_contents`
  ([`containers.rs`](src/mcp/containers.rs)) and `quest_status`
  ([`quests.rs`](src/mcp/quests.rs)). The Data Sync source serves
  `combat_achievements`
  ([`combat_achievements.rs`](src/mcp/combat_achievements.rs)), and
  `diary_status` ([`diaries.rs`](src/mcp/diaries.rs)) holds both. Reading off
  the async threads and the typed read failures are shared in
  [`export_output.rs`](src/mcp/export_output.rs).
- The Wiki read tools, each holding only the local Wiki source: `wiki_status`
  and `wiki_search` ([`wiki.rs`](src/mcp/wiki.rs)), `wiki_page`
  ([`wiki_page.rs`](src/mcp/wiki_page.rs)) and `wiki_requests`
  ([`wiki_requests.rs`](src/mcp/wiki_requests.rs)). `wiki_search` and
  `wiki_page` are also told at construction whether their `report_gap` hint
  applies.

The [MCP server](src/mcp/mod.rs) constructs each endpoint, turns it into a route
and rejects a duplicate name before insertion. All other tools still use rmcp
macro routers on the server type. Data ownership is unchanged.

`OsrsMcpServer::new` takes every local source as one
[`ServerSources`](src/mcp/sources.rs) value, and nothing adds, removes or
replaces a route afterwards. Which tools that write are offered, and which kinds
`report_gap` accepts, is decided once in
[`availability`](src/mcp/availability.rs). Their macro routes are then inserted
with the same duplicate-name check as the endpoints. `serve_stdio` builds the
sources from the environment.

In later stages the composition root will construct configured endpoints; the
server will own registration and dispatch; endpoint families will depend on the
contract and relevant domain/data libraries, not the server. These are target
responsibilities, not current crate boundaries.

- [ADR-0010](docs/adr/0010-public-contract-tests.md): public contracts and reusable
  conformance suites.
- [ADR-0011](docs/adr/0011-typed-mcp-tool-contract.md): typed instance-based
  endpoint contract.

Run `scripts/check.sh` and `scripts/check.sh audit` from the root to verify the
workspace. The default Cargo member remains `osrs-mcp` for existing developer
and binary commands. Use `cargo test --workspace --locked` for an explicit
workspace test run.
