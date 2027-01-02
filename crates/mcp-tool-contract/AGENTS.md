# MCP tool contract instructions

Follow the root [AGENTS.md](../../AGENTS.md) and
[architecture map](../../ARCHITECTURE.md). Read the [public contract](README.md),
[ADR-0011](../../docs/adr/0011-typed-mcp-tool-contract.md), and
[contract tests](tests/contracts.rs) before changing the interface.

- Own the typed endpoint contract and common SDK conversion only. Do not add
  registries, transport, configuration, domain logic, persistence, or
  dependencies on the root application or future endpoint crates.
- Reuse rmcp/Serde conventions; preserve tool vs protocol failures and safe
  diagnostics. Endpoint schemas may narrow configured capabilities, never
  replace endpoint validation. Do not change public guarantees without the
  architect/maintainer's agreement and consumer verification.
- Keep fixtures/test wiring in tests. The contract must not depend on its own
  [testkit](../mcp-tool-contract-testkit/README.md). Run the named public contract suite and workspace checks.
