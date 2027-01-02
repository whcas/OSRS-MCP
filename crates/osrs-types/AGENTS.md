# Shared value types instructions

Follow the root [AGENTS.md](../../AGENTS.md) and the
[architecture map](../../ARCHITECTURE.md). Read the [public contract](README.md)
and [contract tests](tests/contracts.rs) before changing anything here.

- Keep this crate a leaf. Do not add I/O, clocks, runtime, serialisation,
  provenance, or any dependency other than `thiserror`.
- Names, behaviour and error text are part of the contract. Changing them needs
  maintainer agreement and a check of every consumer (`profit`, `profit-tools`,
  `market-data`, `market-tools` and the application).
- Test through the public API in `tests/contracts.rs`.
