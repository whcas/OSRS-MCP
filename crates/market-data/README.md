# Market data

Hardcore Grand Exchange data: the prices API client, response parsing, item
search and price freshness. The entry point is [`src/lib.rs`](src/lib.rs); the
executable contract is [`tests/contracts.rs`](tests/contracts.rs).

## Public contract

- `HardcoreClient` reads only the `osrs-hc` endpoint set. The base URL cannot be
  configured, and there is no fallback to standard-world data.
- Each query makes one GET, with no retry, cache or redirect, and bounded time
  and response size. Failures are `MarketDataError` values with fixed text that
  never includes response text.
- Every result carries its provenance: world type, endpoint, exact URL and
  retrieval time.
- Missing data is `None`, never zero. Stale and future-dated observations are
  reported, not errors.
- `search` and `assess_latest` are pure. The caller supplies the data and the
  reference time, and the order of matches does not depend on the source.

The crate documentation states these guarantees in full. The
[investigation](../../docs/investigations/hardcore-ge-data-source.md) records the
API it reads.

## Not in this crate

The MCP tools and their result shapes, and anything stored on disk.

## Dependencies

[`osrs-types`](../osrs-types/README.md), `reqwest` with `rustls`, `serde`,
`serde_json` and `thiserror`, never MCP or the application. Tests also use
`tokio`.

## Verification

```sh
cargo test --locked -p market-data
scripts/check.sh
```

The client's requests and parsing are tested beside their code, against a
loopback server and the sanitised [fixtures](tests/fixtures/hardcore_ge/README.md).
The [live checks](tests/live_hardcore_api.rs) make real requests, so they are
ignored by default and also need `OSRS_MCP_LIVE_API=1`. Run them only by hand.
