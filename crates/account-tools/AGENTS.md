# Account tools instructions

Follow the root [AGENTS.md](../../AGENTS.md) and the
[architecture map](../../ARCHITECTURE.md). Read the [public contract](README.md)
and [contract tests](tests/contracts/main.rs) before changing anything here.

- Keep endpoints thin: parsing belongs in
  [`character-data`](../character-data/README.md) and task points in
  [`combat-achievements`](../combat-achievements/README.md). Add no dependency
  on the application or server.
- The discovery fixtures, status messages and results are public behaviour.
  Changing them needs maintainer agreement.
- Results carry only what the tool describes: no account name, session, path or
  raw file content. Use synthetic exports only.
- The application keeps tests of what it assembles. Test a tool's behaviour
  here.
