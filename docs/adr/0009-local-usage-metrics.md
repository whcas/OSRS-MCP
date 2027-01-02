# ADR-0009: Store local tool usage separately from application data

- Status: Proposed
- Date: 2026-12-26
- Related issues or PRs: #184, #182, ADR-0007

## Context

The maintainer needs to compare tool reliability, latency and result sizes
across server restarts. MCP clients may start the server in different working
directories. Some use neither the Wiki nor gap reports.

## Decision

Use the existing SQLite dependency and a dedicated file under the user's home
directory. This gives the CLI and server a shared location without configuration.
Keep one observation per completed call so the CLI can compute exact ranks
over rolling windows. Keep only completion time, registered tool name or a
fixed unknown label, outcome, elapsed time and optional result byte count.

Collect by default in the stdio server. Hand the observation to a bounded
background writer without waiting for disk access. Preserve the meaning of
tool annotations and `server_info`: they describe the operations requested by
the client. Document the server's internal accounting separately.

## Alternatives considered

Daily totals lose the distribution needed for medians and percentiles.
A request log would retain sensitive material unrelated to these questions.
Sharing a database with the Wiki or gap reports would tie collection and
clearing to unrelated features.

## Consequences

Call times and tool names can reveal activity patterns. Keep data local,
allow collection to be disabled and provide a command to clear history.
Limit reports to 90 days and prune expired rows on writes. An idle database
can retain older rows until the next write or explicit clear.

Counts are best effort. A busy database, full queue or abrupt shutdown can
lose samples. Preserving tool availability takes priority over complete counts.

## Verification and revisit criteria

Check window boundaries and quantiles with known samples. Exercise restarts,
opt-out and unavailable storage with isolated stdio processes. Revisit storage
or aggregation if report cost or dropped observations become significant in
the maintainer's workflow.
