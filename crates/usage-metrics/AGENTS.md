# Usage metrics instructions

Follow the root [AGENTS.md](../../AGENTS.md) and the
[architecture map](../../ARCHITECTURE.md). Read the [public contract](README.md),
[ADR-0009](../../docs/adr/0009-local-usage-metrics.md) and the
[contract tests](tests/contracts.rs) before changing anything here.

- Keep it free of settings. Add no environment variable, home-directory lookup,
  default path or workspace dependency. The application decides where the file
  is and whether to record.
- Keep its own file rules. Do not use `versioned-sqlite`. Busy handling, refusal
  of unrelated and newer files, and 90-day pruning on write are part of the
  contract.
- Store only what ADR-0009 allows. Do not add arguments, result content, error
  text or client identifiers without a decision in the ADR.
- Error messages must not carry paths or file contents. `source` and `Debug` can,
  so do not print them.
- For a change to recording or reports, also run the application's
  [metrics CLI](../../tests/metrics_cli.rs) and [stdio](../../tests/stdio_server.rs) tests.
