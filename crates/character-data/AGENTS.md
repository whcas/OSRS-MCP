# Character data instructions

Follow the root [AGENTS.md](../../AGENTS.md) and the
[architecture map](../../ARCHITECTURE.md). Read the [public contract](README.md)
and [contract tests](tests/contracts.rs) before changing anything here.

- Exports are personal and read-only. Keep paths and file content out of errors,
  logs, test output and `Debug` output of the sources.
- Use synthetic fixtures only. Never open a real export or run the ignored test.
- Keep parsers free of I/O, and keep files independent of each other.
- Add no dependency on MCP or the application.
