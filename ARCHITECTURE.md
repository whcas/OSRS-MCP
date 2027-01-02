# Architecture

This describes the current workspace, not the proposed final crate inventory.
See [migration #200](https://github.com/whcas/OSRS-MCP/issues/200) for the staged
plan; ordinary work still targets `main`.

| Crate | Responsibility | Contract and entry points |
| --- | --- | --- |
| `osrs-mcp` (repository root) | Existing CLI, application composition, MCP server and tool families, domain/data-access implementations | [Library](src/lib.rs), [MCP server](src/mcp/mod.rs), [application tests](tests/) |
| `account-tools` | The seven account MCP endpoints and the output rules they share | [README](crates/account-tools/README.md), [public API](crates/account-tools/src/lib.rs), [contract tests](crates/account-tools/tests/contracts/main.rs) |
| `character-data` | Bounded, read-only reading of the local Character Exporter and OSRS Data Sync files | [README](crates/character-data/README.md), [public API](crates/character-data/src/lib.rs), [contract tests](crates/character-data/tests/contracts.rs) |
| `combat-achievements` | Combat achievement task catalogue, points and tiers. Pure | [README](crates/combat-achievements/README.md), [public API](crates/combat-achievements/src/lib.rs), [contract tests](crates/combat-achievements/tests/contracts.rs) |
| `mcp-tool-contract` | Typed MCP endpoint interface and common route adaptation | [README](crates/mcp-tool-contract/README.md), [public API](crates/mcp-tool-contract/src/lib.rs), [contract tests](crates/mcp-tool-contract/tests/contracts.rs) |
| `mcp-tool-contract-testkit` | Shared checks for contract endpoints through a real SDK client. A development dependency only | [README](crates/mcp-tool-contract-testkit/README.md), [public API](crates/mcp-tool-contract-testkit/src/lib.rs), [contract tests](crates/mcp-tool-contract-testkit/tests/contracts.rs) |
| `osrs-types` | Shared value types: money, quantities, item identifiers and times. Pure data, no I/O | [README](crates/osrs-types/README.md), [public API](crates/osrs-types/src/lib.rs), [contract tests](crates/osrs-types/tests/contracts.rs) |
| `profit` | Deterministic profit arithmetic for trades and recipes. Pure, takes plain values | [README](crates/profit/README.md), [public API](crates/profit/src/lib.rs), [contract tests](crates/profit/tests/contracts.rs) |
| `profit-tools` | The `calculate_profit` MCP endpoint: request and response shapes, metadata, integer limits and error text | [README](crates/profit-tools/README.md), [public API](crates/profit-tools/src/lib.rs), [contract tests](crates/profit-tools/tests/contracts.rs) |
| `versioned-sqlite` | Safely opening, checking and migrating a versioned SQLite file | [README](crates/versioned-sqlite/README.md), [public API](crates/versioned-sqlite/src/lib.rs), [contract tests](crates/versioned-sqlite/tests/contracts.rs) |

`osrs-mcp` depends on `account-tools`, `character-data`, `mcp-tool-contract`,
`profit-tools` and `osrs-types`. No library depends on `osrs-mcp`.
`account-tools` depends on the contract, `character-data`,
`combat-achievements`, `osrs-types`, rmcp, serde, `jiff` and tokio.
`character-data` depends on `osrs-types` and its JSON, time and error
libraries, never on MCP, and `combat-achievements` has no dependencies.
`profit-tools` depends on the contract, `profit`, `osrs-types`, rmcp, serde and
`thiserror`. `profit` depends on `osrs-types`, and `osrs-types` depends only on
`thiserror`. The contract depends on the public rmcp SDK and serialization
types, not on application code, domain services or
persistence, and its tests use the SDK client.

`osrs-mcp` also depends on `versioned-sqlite`, never the reverse. The Wiki
database, request queue and gap reports open their files through it. Each keeps
its own file, schema, migrations and errors. Usage metrics do not use it.

`mcp-tool-contract-testkit` depends on the contract and rmcp. Only test targets
use it: `osrs-mcp`, `account-tools` and `profit-tools` have it as a
dev-dependency. It depends on no endpoint or application, and the contract does
not depend on it.

All 17 tools are endpoint types that implement the contract and do not depend on
the server:

- `calculate_profit` ([`profit-tools`](crates/profit-tools/src/lib.rs)). It and
  the account tools are in their own crates; the others are in `osrs-mcp`.
- `item_search` ([`src/mcp/market.rs`](src/mcp/market.rs)) and `item_prices`
  ([`src/mcp/prices.rs`](src/mcp/prices.rs)), which depend only on the shared
  [market source](src/mcp/market_data.rs).
- The account tools ([`account-tools`](crates/account-tools/README.md)), each
  holding only the local source it reads. The Character Exporter source serves
  `character_summary`, `bank_contents`, `equipment_contents`,
  `inventory_contents` and `quest_status`. The Data Sync source serves
  `combat_achievements`, and `diary_status` holds both.
- The Wiki read tools, each holding only the local Wiki source: `wiki_status`
  and `wiki_search` ([`wiki.rs`](src/mcp/wiki.rs)), `wiki_page`
  ([`wiki_page.rs`](src/mcp/wiki_page.rs)) and `wiki_requests`
  ([`wiki_requests.rs`](src/mcp/wiki_requests.rs)). `wiki_search` and
  `wiki_page` are also told at construction whether their `report_gap` hint
  applies.
- The write tools, registered only when a source can take the write:
  `request_wiki_pages`
  ([`wiki_request_pages.rs`](src/mcp/wiki_request_pages.rs)), which holds the
  Wiki source, and `report_gap` ([`gap_report.rs`](src/mcp/gap_report.rs)),
  which holds the gap report and Wiki sources, the report kinds available and
  the tool names it accepts.
- `server_info` ([`src/mcp/info.rs`](src/mcp/info.rs)), which holds only the
  names of the registered write tools.

There is one registration path. The [MCP server](src/mcp/mod.rs) constructs each
endpoint, turns it into a route and rejects a duplicate name before insertion.
The SDK router it inserts into is the only registry. Data ownership is
unchanged.

`OsrsMcpServer::new` takes every local source as one
[`ServerSources`](src/mcp/sources.rs) value, and nothing adds, removes or
replaces a route afterwards. Which tools that write are offered, and which kinds
`report_gap` accepts, is decided once in
[`availability`](src/mcp/availability.rs). No registry is passed to an endpoint.
`report_gap` and `server_info` are registered last and given plain facts read
from the router: `report_gap` the names of the tools registered so far, plus its
own and `server_info`'s, and `server_info` the registered write tools.
`serve_stdio` builds the sources from the environment. The two account directory
variables are read by the application, in
[`src/settings/account.rs`](src/settings/account.rs); `character-data` is given
the directories. The other settings are still read by their sources.

In later stages the composition root will construct configured endpoints; the
server will own registration and dispatch; endpoint families will depend on the
contract and relevant domain/data libraries, not the server. These are target
responsibilities, not current crate boundaries.

## Dependency rules

[`tests/workspace_boundaries.rs`](tests/workspace_boundaries.rs) checks these on
every `cargo test`, so a wrong dependency fails `scripts/check.sh` and CI. Its
`LAYERS` table gives each workspace crate its layer. A new crate fails the test
until it is added there.

| Layer | May depend on, in normal and build dependencies |
| --- | --- |
| Library | Libraries only. Never `rmcp`, even in tests |
| Tool contract | No workspace crate |
| Tool | Libraries and the tool contract |
| Server | Libraries and the tool contract |
| Application | Libraries, the tool contract, tools and the server |
| Testkit | The tool contract |

A testkit may only be a development dependency, and the tool contract may not
use its own. Among development dependencies, only the application's may reach a
tool crate or the server, and nothing may reach the application.

## Decisions

- [ADR-0010](docs/adr/0010-public-contract-tests.md): public contracts and reusable
  conformance suites.
- [ADR-0011](docs/adr/0011-typed-mcp-tool-contract.md): typed instance-based
  endpoint contract.
- [ADR-0012](docs/adr/0012-versioned-sqlite-files.md): how versioned SQLite files
  are opened.

## Verification

Run `scripts/check.sh` and `scripts/check.sh audit` from the root to verify the
workspace. The default Cargo member remains `osrs-mcp` for existing developer
and binary commands. Use `cargo test --workspace --locked` for an explicit
workspace test run.
