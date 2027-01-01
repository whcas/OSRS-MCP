# MCP tool contract testkit instructions

Follow the root [AGENTS.md](../../AGENTS.md) and
[architecture map](../../ARCHITECTURE.md). Read the [public contract](README.md),
[ADR-0010](../../docs/adr/0010-public-contract-tests.md) and
[contract tests](tests/contracts.rs) before changing anything here.

- Add only checks that more than one crate uses. Keep data sources, fixtures,
  expected values and application assumptions out.
- Use it only as a dev-dependency. Never depend on an endpoint or the
  application, and never add it to `mcp-tool-contract`.
- Every check needs a test that it accepts a conforming endpoint and one that it
  rejects a wrong one. A weaker check affects every consumer.
