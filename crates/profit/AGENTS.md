# Profit instructions

Follow the root [AGENTS.md](../../AGENTS.md) and the
[architecture map](../../ARCHITECTURE.md). Read the [public contract](README.md)
and [contract tests](tests/contracts.rs) before changing anything here.

- Keep it pure. Add no I/O, clocks, market or item data, world-specific rules,
  or dependencies beyond `osrs-types` and `thiserror`.
- Rounding, overflow and missing-data behaviour are part of the contract. Changing
  them needs maintainer agreement and a check of the `calculate_profit` tests in
  [`profit-tools`](../profit-tools/README.md).
- Keep the documented provenance of the Hardcore no-fee assertion.
