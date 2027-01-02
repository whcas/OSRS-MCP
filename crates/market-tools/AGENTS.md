# Market tools instructions

Follow the root [AGENTS.md](../../AGENTS.md) and the
[architecture map](../../ARCHITECTURE.md). Read the [public contract](README.md)
and [contract tests](tests/contracts/main.rs) before changing anything here.

- Keep endpoints thin: lookup, ranking and freshness belong in
  [`market-data`](../market-data/README.md). Add no network code, state or
  dependency on the application or server.
- One source request per valid call. The discovery fixtures, error text, results
  and request counts are public behaviour. Changing them needs maintainer
  agreement.
- Test endpoints here with a fake source, never the live API. Publish no fake
  from this crate.
