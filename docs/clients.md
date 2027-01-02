# Connecting MCP clients

How to run the local `osrs-mcp` server from Claude Code and Claude Desktop, and
what has and has not been verified.

The client launches `osrs-mcp serve` as a child process and talks JSON-RPC
over its standard input and output. Nothing is exposed on the network.
Check `server_info.write_tools` for tools that can write to the local
[Wiki queue](wiki-tools.md) or [gap report file](gap-reports.md).

## Prerequisites

Build the binary once (see the README for toolchain details):

```sh
cargo build --release --locked
```

The binary is `target/release/osrs-mcp`. Use its **absolute path** in client
configuration; GUI clients do not start in the repository directory and do not
inherit your shell `PATH`. Rebuild after pulling changes; clients keep using the
old binary until the server process is restarted.

## Optional local Wiki database

To use [Wiki tools](wiki-tools.md), add an `env` entry alongside `command` and
`args` in the client configuration and restart the server.

```json
{
  "env": {
    "OSRS_MCP_WIKI_DB": "/absolute/path/to/data/wiki.sqlite"
  }
}
```

With just this path, `wiki_search` and `wiki_page` return bounded excerpts by
default. The server reads the database locally, but your client may forward
excerpts to a hosted model. Reuse terms remain unverified. For metadata and
citations only, add `"OSRS_MCP_WIKI_EXCERPTS": "0"` inside `env` before launch.

## Claude Code

Register the server for the current project (stored in your local, per-project
Claude Code config; nothing is committed):

```sh
claude mcp add osrs -- /absolute/path/to/OSRS-MCP/target/release/osrs-mcp serve
claude mcp list        # runs a health check: expect "✓ Connected"
```

Or share a project-scoped configuration with a `.mcp.json` at the project root
(this repository does not commit one, because the path is machine-specific):

```json
{
  "mcpServers": {
    "osrs": {
      "command": "/absolute/path/to/OSRS-MCP/target/release/osrs-mcp",
      "args": ["serve"]
    }
  }
}
```

Claude Code asks you to approve project-scoped servers the first time; until
then `claude mcp list` shows "Pending approval". Inside a session, `/mcp` lists
connected servers and their tools. The tool is exposed as `mcp__osrs__server_info`.

Remove with `claude mcp remove osrs`.

## Claude Desktop

> The Claude Desktop steps below follow Anthropic's published configuration
> format but have **not yet been run** against the app (see the verification
> record); menu names and log paths may differ between app versions.

Edit the Claude Desktop configuration file (**Settings → Developer → Edit
Config** opens it):

| OS | File |
| --- | --- |
| macOS | `~/Library/Application Support/Claude/claude_desktop_config.json` |
| Windows | `%APPDATA%\Claude\claude_desktop_config.json` |

```json
{
  "mcpServers": {
    "osrs": {
      "command": "/absolute/path/to/OSRS-MCP/target/release/osrs-mcp",
      "args": ["serve"]
    }
  }
}
```

If the file already has other keys or servers, merge the `osrs` entry into the
existing `mcpServers` object. Fully quit and restart Claude Desktop (closing the
window is not enough on macOS). The server should appear under **Settings →
Developer** as running, and the tool under the chat's tools menu. Ask: "Use the
osrs server_info tool and show me the result." Claude Desktop asks for approval
before the first tool call.

If it does not connect, check the MCP log: `~/Library/Logs/Claude/mcp*.log` on
macOS (`%APPDATA%\Claude\logs` on Windows). The server writes a startup line to
stderr, which clients capture in these logs.

## Expected result

Calling `server_info` returns this structured content (version follows
`Cargo.toml`):

```json
{
  "name": "osrs-mcp",
  "version": "0.1.0",
  "commit": "7ede2560d0e1b82544910fd252fff67b85bc7b4f",
  "dirty": false,
  "read_only": true,
  "write_tools": [],
  "capabilities": ["tools"]
}
```

Compare `commit` with `git rev-parse HEAD` to check which build the client
launched. The example hash is illustrative. `dirty` is true when the checkout
had staged or unstaged changes to tracked files at build time. Untracked files
do not count. Unavailable Git fields are `null`, including in source archives.
The server never runs Git when answering a request.

`write_tools` lists the available write tools in order by name. When the
list is nonempty, `read_only` is false. A writable Wiki queue enables
`request_wiki_pages` and the `missing_page` kind of `report_gap`. A configured
gap file enables the other [report kinds](gap-reports.md).
`OSRS_MCP_GAP_REPORT_WRITES=0` disables all of `report_gap` while leaving
`request_wiki_pages` available.
Set `OSRS_MCP_WIKI_DB` and `OSRS_MCP_WIKI_QUEUE` to configure the queue.
Set `OSRS_MCP_WIKI_QUEUE_WRITES=0` to keep it read-only.

## Verification record

Automated checks and manual client verification are listed separately. A client
is only marked verified when the result was actually observed.

### Automated (run in CI via `scripts/check.sh`)

These test the protocol, not any specific client:

- `tests/mcp_server.rs`: an rmcp client completes the handshake, discovers the
  read-only `server_info` tool and calls it.
- `tests/stdio_server.rs`: the real binary, driven over stdio with raw JSON-RPC;
  stdout contains protocol messages only and diagnostics go to stderr.

### Manual client verification

| Client | Status | Evidence |
| --- | --- | --- |
| Claude Code | Verified in a Linux cloud container and on the maintainer's Apple Silicon Mac (headless, temporary MCP config) | See below |
| Claude Desktop | **Not verified** | Blocked: needs the maintainer's desktop app. See "Pending" below. |

#### Claude Code (verified, 2026-11-26)

- Client: Claude Code 2.1.332, Ubuntu 24.04 x86_64 cloud container, headless
  (`claude -p`) mode.
- Server: `osrs-mcp` 0.1.0 built from commit `de855be` of the #3 branch
  (release build), launched over stdio.
- Discovery: `claude mcp add osrs -- <path>/osrs-mcp serve` then
  `claude mcp list` reported `osrs: … - ✓ Connected`.
- Invocation: `claude -p "Call the osrs MCP server's server_info tool and reply
  with exactly the JSON it returned" --allowedTools mcp__osrs__server_info`
  returned `{"capabilities":["tools"],"name":"osrs-mcp","read_only":true,"version":"0.1.0"}`
  after a tool-using turn (3 turns, no error).
- Direct tool-call evidence: a second run with `--output-format stream-json
  --verbose` (project `.mcp.json` via `--mcp-config`) produced these events,
  sanitised (paths and session ids removed). The model's final answer is not
  the evidence; the `tool_use` and `tool_result` events are:

  ```text
  system/init   mcp_servers: [{"name":"osrs","status":"connected"}]  claude_code_version 2.1.332
  tool_use      name: mcp__osrs__server_info   input: {}
  tool_result   "{\"capabilities\":[\"tools\"],\"name\":\"osrs-mcp\",\"read_only\":true,\"version\":\"0.1.0\"}"   (no error)
  assistant     "0.1.0"
  result        num_turns 3, is_error false
  ```

  (An earlier `ToolSearch` call that loaded the deferred tool is omitted.)
  The result string comes from the server, not from the prompt or README: the
  prompt asked only for the `version` field.
- Project-scoped `.mcp.json` (shown above) was also exercised: `claude mcp list`
  reported "Pending approval" until approved, which is expected, and the same
  call via `--mcp-config` returned version `0.1.0`.
- Restrictions: headless mode needs the tool allow-listed (`--allowedTools`);
  interactive sessions prompt for permission instead. The interactive `/mcp`
  screen was not exercised, and this was not run on the maintainer's own
  machine or Claude Code installation.

#### Claude Code on the maintainer's Mac (verified, 2026-11-26)

- Client: Claude Code 2.1.326, macOS on Apple Silicon (arm64), headless `claude -p`, model `haiku`.
- Server: `osrs-mcp` 0.1.0, `cargo build --release --locked` from the head of the #3 branch (`3e394e3`), run over stdio.
- Registration: **no user or project configuration was modified.** The server was supplied with
  `--mcp-config <temporary file> --strict-mcp-config`, so `claude mcp add` was not run on this machine.
  `claude mcp add` / `.mcp.json` registration was therefore not re-verified locally; it was verified in the cloud container above.
- Command: `claude -p "Call the osrs MCP server's server_info tool and reply with exactly the JSON it returned" --mcp-config <file> --strict-mcp-config --allowedTools mcp__osrs__server_info --output-format stream-json --verbose`
- Sanitised events (paths removed):

  ```text
  system/init   mcp_servers: [{"name":"osrs","status":"connected","source":"dynamic"}]  claude_code_version 2.1.326
  tool_use      name: ToolSearch  (loads the deferred tool)
  tool_use      name: mcp__osrs__server_info   input: {}
  tool_result   "{\"capabilities\":[\"tools\"],\"name\":\"osrs-mcp\",\"read_only\":true,\"version\":\"0.1.0\"}"   (no error)
  result        num_turns 3, is_error false
  ```

- Not exercised: the interactive `/mcp` screen and interactive approval prompts.

#### Claude Desktop (pending maintainer action)

Not verified: Claude Desktop is a GUI application on the maintainer's computer
and the server must be built for that machine's OS and architecture. To close
this out, follow "Claude Desktop" above, then record here:

- [ ] Claude Desktop version (Claude menu → About) and OS:
- [ ] `osrs-mcp` version and commit built:
- [ ] Server shows as running under Settings → Developer: yes / no
- [ ] `server_info` listed among the chat's tools: yes / no
- [ ] Tool call result observed (paste or screenshot; mask any private paths):
- [ ] Restrictions encountered (approval prompts, restart needed, log locations):

If the server does not connect, include the relevant lines from the MCP log in
the issue (#4) so the cause can be diagnosed.
