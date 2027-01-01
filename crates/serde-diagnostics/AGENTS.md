# Serde diagnostics instructions

Follow the root [AGENTS.md](../../AGENTS.md). Read the [public contract](README.md),
[ADR-0012](../../docs/adr/0012-explain-rejected-arguments.md) and
[contract tests](tests/contracts.rs) before changing the crate.

- Report facts only. Wording, limits and what may be published belong to the
  caller. Do not add MCP, schema, OSRS or transport knowledge.
- Keep `serde_json::from_value` the only authority on acceptance and values.
- Never store input text, or a lifetime tied to the input, in a `Rejection`.
- Prefer a less specific reason to a guess. Add any new type or value shape to the
  agreement test.
