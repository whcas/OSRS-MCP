# Combat achievements instructions

Follow the root [AGENTS.md](../../AGENTS.md) and the
[architecture map](../../ARCHITECTURE.md). Read the [public contract](README.md)
and [contract tests](tests/contracts.rs) before changing anything here.

- Keep the crate pure, with no dependencies.
- Change the catalogue only with the provenance notes in
  [`src/catalogue/tasks.rs`](src/catalogue/tasks.rs). Never guess the tier of an unknown ID.
