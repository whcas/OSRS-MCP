# Usage metrics

Local history of completed MCP tool calls, kept in its own SQLite file. The
crate records, summarises and clears it. The source is
[`src/lib.rs`](src/lib.rs); the executable contract is
[`tests/contracts.rs`](tests/contracts.rs). The design is in
[ADR-0009](../../docs/adr/0009-local-usage-metrics.md).

## Public contract

The crate provides `record`, `summary` and `clear`, the types `Outcome`,
`ToolSummary` and `MetricsError`, and `RETENTION_DAYS` (90).

- **The caller chooses the file.** Every function takes a path. The crate reads
  no environment variable and no home directory, and has no workspace
  dependencies. The application decides where the file is and whether to record.
- **Its own rules.** It does not use `versioned-sqlite`. It never waits for a
  lock: a busy file is an error, and the caller decides whether to drop the
  sample.
- **Recording.** `record` appends one completed call. In the same transaction it
  first deletes calls older than 90 days. A file with another purpose, or a
  version this crate does not know, is refused by all three functions and left
  unchanged.
- **Summary.** Per-tool counts over the last 1 to 90 days, with both endpoints
  included at millisecond precision. The median averages the middle pair for an
  even count. The 95th percentile is nearest rank. Mean bytes averages only the
  known sizes, and is `None` when none are known.
- **Read-only summaries.** `summary` never creates a file or a directory. A
  missing file is empty history.
- **Clear.** `clear` deletes recorded calls only. A missing file is already
  clear, and `clear` never creates one.
- **Stored fields.** Completion time, tool name or a fixed label, outcome,
  elapsed microseconds and an optional result size. Nothing else is stored.
- **Errors.** The message names no path and no file content. The underlying error,
  through `source` or `Debug`, can name both, so callers show only the message.

## Not in this crate

The default location, the `OSRS_MCP_METRICS` switch, the command line, and
recording at the MCP boundary. These are in the application's
[`settings`](../../src/settings/metrics.rs) and [`mcp::usage`](../../src/mcp/usage.rs).

## Dependencies

- `rusqlite`, with bundled SQLite, for the file.
- `thiserror` for the error enum.
- `tempfile`, for the contract tests only.

## Verification

```sh
cargo test --locked -p usage-metrics
```

The application's [metrics CLI tests](../../tests/metrics_cli.rs) and
[stdio tests](../../tests/stdio_server.rs) check the command line and recording
end to end.
