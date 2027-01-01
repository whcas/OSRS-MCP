# Architecture

This describes the current workspace, not the proposed final crate inventory.
See [migration #200](https://github.com/whcas/OSRS-MCP/issues/200) for the staged
plan; ordinary work still targets `main`.

| Crate | Responsibility | Contract and entry points |
| --- | --- | --- |
| `osrs-mcp` (repository root) | Existing CLI, application composition, MCP server and tool families, domain/data-access implementations | [Library](src/lib.rs), [MCP server](src/mcp/mod.rs), [application tests](tests/) |
| `mcp-tool-contract` | Typed MCP endpoint interface and common route adaptation | [README](crates/mcp-tool-contract/README.md), [public API](crates/mcp-tool-contract/src/lib.rs), [contract tests](crates/mcp-tool-contract/tests/contracts.rs) |
| `serde-diagnostics` | Where and why a JSON value does not fit a Serde type, without its content | [README](crates/serde-diagnostics/README.md), [public API](crates/serde-diagnostics/src/lib.rs), [contract tests](crates/serde-diagnostics/tests/contracts.rs) |

`mcp-tool-contract` depends on `serde-diagnostics`, which is a leaf: it knows
nothing of MCP, schemas or OSRS. The application depends on neither yet. The first
tool adoption will add a dependency from the application to the independent
contract; never the reverse. The contract otherwise depends on the public rmcp SDK
and serialization types, not on application code, domain services or persistence.
Its tests use the SDK client. The existing application, its tools and its data
ownership remain unchanged.

In later stages the composition root will construct configured endpoints; the
server will own registration and dispatch; endpoint families will depend on the
contract and relevant domain/data libraries, not the server. These are target
responsibilities, not current crate boundaries.

- [ADR-0010](docs/adr/0010-public-contract-tests.md): public contracts and reusable
  conformance suites.
- [ADR-0011](docs/adr/0011-typed-mcp-tool-contract.md): typed instance-based
  endpoint contract.
- [ADR-0012](docs/adr/0012-explain-rejected-arguments.md) (proposed): explaining
  rejected arguments.

Run `scripts/check.sh` and `scripts/check.sh audit` from the root to verify the
workspace. The default Cargo member remains `osrs-mcp` for existing developer
and binary commands. Use `cargo test --workspace --locked` for an explicit
workspace test run.
