# Profit tools instructions

Follow the root [AGENTS.md](../../AGENTS.md) and the
[architecture map](../../ARCHITECTURE.md). Read the [public contract](README.md)
and [contract tests](tests/contracts.rs) before changing anything here.

- Keep endpoints thin: arithmetic and rounding belong in
  [`profit`](../profit/README.md). Add no I/O, clocks, state or dependency on the
  application or server.
- The discovery fixture, error text and results are public behaviour. Changing
  them needs maintainer agreement.
- The application keeps only a test that it offers and routes to the tool. Test
  the endpoint's behaviour here.
