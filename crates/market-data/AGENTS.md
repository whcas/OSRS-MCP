# Market data instructions

Follow the root [AGENTS.md](../../AGENTS.md) and the
[architecture map](../../ARCHITECTURE.md). Read the [public contract](README.md)
and [contract tests](tests/contracts.rs) before changing anything here.

- Never add a way to point a client at another base URL, or any fallback to
  standard-world data.
- Never add a dependency on MCP or the application.
- Error text, the `User-Agent`, timeouts, limits and request counts are
  public behaviour. Changing them needs maintainer agreement.
- Tests use loopback and synthetic data. Never run the live checks unasked.
