# OSRS Hardcore Worlds Advisor MCP

A model-agnostic advisory service for Old School RuneScape Hardcore worlds, built in Rust and exposed via the Model Context Protocol (MCP).

## Purpose

Provide LLM clients with reliable, efficient access to game knowledge, live Hardcore Grand Exchange data and player-specific information. Move factual retrieval and deterministic calculations into software while leaving strategic reasoning and recommendations to the model and player.

## Intended capabilities

- Import and query RuneLite character, quest, inventory and bank exports.
- Retrieve Hardcore-world prices, volumes and timestamps; identify stale or missing data.
- Discover shop arbitrage, trading and processing opportunities, accounting for liquidity, fees and capital requirements.
- Query structured quest requirements, rewards, unlocks, shops and recipes.
- Retrieve relevant OSRS Wiki sections from a local index, retaining source and revision provenance.
- Support account-specific progression, objectives, constraints and history.

## Principles

- Advisory only: no gameplay automation, client input or automated trading.
- Prioritise accurate data and Hardcore survival; account-specific restrictions are configurable.
- Never silently substitute standard-world market data for Hardcore-world data.
- Keep domain logic independent of MCP clients and LLM providers.
- Keep personal data local and out of version control.
- Start simple; measure retrieval quality before adding embeddings or more complex infrastructure.

## Local feature defaults

The maintainer is the sole intended user of OSRS-MCP. Design local features to work in the maintainer’s everyday workflow as soon as their prerequisites are available. For example, Wiki search needs the database location. Local usage metrics work without setup and can be disabled.

The server can maintain its own local files while remaining advisory in game. A writable [Wiki queue](docs/wiki-tools.md) lets clients request pages directly or through `report_gap`. Configure a [gap report file](docs/gap-reports.md) to record missing capabilities and retrieval problems.

## Contributing

Read [AGENTS.md](AGENTS.md) for engineering conventions. Use a scoped [GitHub issue](https://github.com/whcas/OSRS-MCP/issues), a short-lived branch and a pull request into the applicable integration branch: `main` for ordinary development, or `architecture-v2` for work explicitly scoped to [the architecture migration (#200)](https://github.com/whcas/OSRS-MCP/issues/200). Human review, maintainer approval and passing applicable checks are expected before merging. Design cross-component contracts in issues before implementation and record significant architectural decisions under [docs/adr](docs/adr/).

## Local Wiki commands

Offline commands work on a database built from manual `Special:Export` XML files; nothing is downloaded. Choose the database path with `--db` or `OSRS_MCP_WIKI_DB` (use an ignored location such as `data/`).

```sh
osrs-mcp wiki import exports/pages.xml --db data/wiki.sqlite   # whole file or nothing; repeat imports change nothing
osrs-mcp wiki search fairy ring --limit 5 --db data/wiki.sqlite  # every word must match
osrs-mcp wiki page "Dragon axe" --db data/wiki.sqlite            # follows redirects
osrs-mcp wiki eval --dataset eval/wiki-retrieval/dataset.v1.json --corpus-kind real --db data/wiki.sqlite
```

`wiki eval` scores the strict keyword search against an evaluation dataset on your own imported corpus: it prints coverage-aware figures (all provisional while the grades are unreviewed) and, with `--missing-titles`, only the titles of pages the dataset expects but the corpus lacks, one per line, for you to export by hand. See the [evaluation README](eval/wiki-retrieval/README.md#running-the-evaluation).

A manual page request queue (`osrs-mcp wiki queue add|list|titles|refresh|dismiss|reconcile`) keeps track of pages to export by hand and prints paste-ready titles for `Special:Export`; see [docs/wiki-queue.md](docs/wiki-queue.md).

Gap reports (`osrs-mcp gaps list|dismiss`, and the `report_gap` tool that records them) are a local file of short notes about what a client could not get from the server, for triage; see [docs/gap-reports.md](docs/gap-reports.md).

`search` and `page` open the database read-only and never create, initialise or upgrade it. The MCP server's [Wiki tools](docs/wiki-tools.md) read the same database through `OSRS_MCP_WIKI_DB`. See [ADR-0005](docs/adr/0005-wiki-command-line.md) and [ADR-0004](docs/adr/0004-wiki-store-sqlite.md).

## Local usage metrics

Run `osrs-mcp metrics summary --since 30d` to inspect tool usage in `~/.osrs-mcp/metrics.sqlite3` from any working directory. Missing or empty history reports no calls and creates no files.

`osrs-mcp serve` records completed tool calls automatically. Set `OSRS_MCP_METRICS=0` in the server environment and restart it to stop collection without deleting history. The in-memory server used by library clients does not start a recorder.

Each sample contains the completion time, registered tool name (or `<unknown>`), outcome, elapsed time and result size when available. No arguments, results, error messages or client identifiers are saved. Nothing is sent externally. Tool names and timestamps can still reveal activity patterns.

Read-only tools also generate metrics. The `server_info` fields and tool annotations describe what the tool itself does. Discovery and handshakes are excluded. Recording runs in the background and may lose samples if storage is unavailable or busy, the queue fills or the process exits abruptly. For a clean reset, stop running servers before clearing history.

Example with synthetic data:

```text
Tool usage over the last 30d
Tool                    Calls  Success  Tool errors  Protocol errors  Median ms   P95 ms  Mean bytes
wiki_page                   8        7            1                0      3.500    5.000       942.5
```

- `--since` accepts `1d` through `90d` and defaults to `30d`. The window includes both endpoints, from that many 24-hour periods ago through now. Recording a call removes entries older than 90 days.
- Success, tool errors and protocol errors count completed calls. An empty successful search counts as a success. These counts cannot tell whether the player’s task was solved.
- Dispatch latency includes every outcome. The median averages the two middle values for even counts. P95 uses nearest rank, rounding 95% of the count up to the next whole rank.
- Mean bytes averages known UTF-8 sizes of serialised tool results, excluding transport framing. A dash means no sizes were available. Byte counts do not measure model tokens.

`osrs-mcp metrics clear` permanently removes all recorded metrics, regardless of age. It leaves Wiki data, gap reports and account exports untouched.

## Running the MCP server

Build the binary (the pinned toolchain is installed by rustup automatically):

```sh
cargo build --release --locked
```

The server speaks MCP over stdio: an MCP client launches the process and exchanges newline-delimited JSON-RPC on stdin and stdout. Only protocol messages are written to stdout; diagnostics go to stderr.

```sh
target/release/osrs-mcp serve     # serve MCP on stdio until stdin closes
target/release/osrs-mcp --version # print the version
```

Run it from source without a release build with `cargo run --locked -- serve`. (Cargo's own build output goes to stderr, so stdout stays clean.)

Client setup and verification status: [docs/clients.md](docs/clients.md).

### Quick manual check without an MCP client

This pipes an initialise handshake and a `server_info` call into the server and prints the responses:

```sh
{ printf '%s\n' \
  '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"manual","version":"0"}}}' \
  '{"jsonrpc":"2.0","method":"notifications/initialized"}' \
  '{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"server_info","arguments":{}}}'
  sleep 1; } | target/release/osrs-mcp serve
```

The `sleep` keeps stdin open long enough for the server to answer before it sees end of input. The second response includes the Cargo version, Git commit and tracked working tree state in `structuredContent`. Compare `commit` with `git rev-parse HEAD` to check which build the client started. A source archive without Git metadata reports `null` for both `commit` and `dirty`.

### Tools

| Tool | Description |
| --- | --- |
| `server_info` | Read-only. Returns the server name, version, build commit, dirty state, whether the server is read-only, any `write_tools` (empty unless a write tool is enabled) and MCP capabilities. Uses no external data. |
| `character_summary` | Read-only. Skill levels and experience from the local RuneLite Character Exporter file, with the exporter timestamp and import warnings. Needs `OSRS_MCP_RUNELITE_EXPORT_DIR`; see [docs/local-exports.md](docs/local-exports.md). |
| `bank_contents` | Read-only. Bank rows (slot, item id, quantity, optional name) from the local RuneLite Character Exporter `bank.json`, paged with `offset` and `limit` or filtered with up to 50 exact `item_ids` (searched across the whole bank, with absent IDs reported), with the exporter timestamp and import warnings. No prices or totals. Needs `OSRS_MCP_RUNELITE_EXPORT_DIR`; see [docs/local-exports.md](docs/local-exports.md). |
| `quest_status` | Read-only. Quest states (finished, in progress, not started) from the local RuneLite Character Exporter `quests.json`, with counts over the whole export, an optional state filter and offset/limit paging. IDs are RuneLite's own, not Wiki IDs. Needs `OSRS_MCP_RUNELITE_EXPORT_DIR`; see [docs/local-exports.md](docs/local-exports.md). |
| `diary_status` | Read-only. Achievement diary observations kept side by side and never reconciled: from the local RuneLite Character Exporter `diaries.json` (tier completion flag, `tasks_done` count and optional task list) or from OSRS Data Sync's `progress.json` (tier flags, including Karamja, and counts of unnamed task flags), chosen with `source`, with area and tier filters, offset/limit paging, area-scoped task names (Character Exporter only) and warnings for disagreements. Needs `OSRS_MCP_RUNELITE_EXPORT_DIR` or `OSRS_MCP_DATA_SYNC_DIR`; see [docs/local-exports.md](docs/local-exports.md). |
| `combat_achievements` | Read-only. Combat achievement progress from OSRS Data Sync's `progress.json`: completed game task IDs resolved to tiers by a built-in catalogue, per-tier completed and remaining counts and points. IDs the catalogue lacks are returned as `unresolved_task_ids` and make the points a lower bound; unavailable progress is a failure, never zero. Needs `OSRS_MCP_DATA_SYNC_DIR`; see [docs/local-exports.md](docs/local-exports.md). |
| `equipment_contents` | Read-only. Equipped items (slot, item id, quantity, optional name) from the local RuneLite Character Exporter `equipment.json`, with the exporter timestamp and import warnings. No prices or totals. Needs `OSRS_MCP_RUNELITE_EXPORT_DIR`; see [docs/local-exports.md](docs/local-exports.md). |
| `inventory_contents` | Read-only. Inventory rows (slot, item id, quantity, optional name), whole or a failure if the file lists more than 28, from the local RuneLite Character Exporter `inventory.json`, with the exporter timestamp and import warnings. The file can be one change behind. No prices or totals. Needs `OSRS_MCP_RUNELITE_EXPORT_DIR`; see [docs/local-exports.md](docs/local-exports.md). |
| `wiki_status` | Read-only, local. What the local Wiki database holds: sources, page, redirect and chunk counts, and the dates of the oldest and newest imported revisions. Needs `OSRS_MCP_WIKI_DB`; see [docs/wiki-tools.md](docs/wiki-tools.md). |
| `wiki_page` | Read-only, local. One imported page by exact title (redirects followed), or one of its sections (pass an outline entry, chunk or `wiki_search` hit as `section`): up to 5 chunks of wikitext per call with `next_offset` paging, a bounded response size, an outline of the sections that have text, and a citation read from one database snapshot. Text is included by default. Set `OSRS_MCP_WIKI_EXCERPTS=0` for metadata only. Needs `OSRS_MCP_WIKI_DB`; see [docs/wiki-tools.md](docs/wiki-tools.md). |
| `wiki_requests` | Read-only, local. Which Wiki pages to export next, from the local request queue: a bounded list (at most 25), most urgent first, with `paste_text` (titles one per line, ready for `Special:Export`), why each is wanted, and `queue_state`/`truncated` to tell an empty queue from a finished one from a cut list. Never changes the queue (requests are made with `osrs-mcp wiki queue`, or with `request_wiki_pages` when available). Needs `OSRS_MCP_WIKI_DB` and `OSRS_MCP_WIKI_QUEUE`; see [docs/wiki-tools.md](docs/wiki-tools.md). |
| `request_wiki_pages` | **Writes the local request queue.** Listed in discovery and `server_info.write_tools` when both paths are configured unless writes are disabled. Adds up to 25 page titles with a one-line reason and optional priority, with the same rules as `osrs-mcp wiki queue add` (repeats merge). Exports, fetches and imports nothing and contacts no site. Needs `OSRS_MCP_WIKI_DB` and `OSRS_MCP_WIKI_QUEUE`; see [docs/wiki-tools.md](docs/wiki-tools.md#request_wiki_pages). |
| `report_gap` | **Writes to the configured local destination.** `OSRS_MCP_GAP_REPORTS` enables `missing_capability` and `retrieval_problem`. A writable Wiki queue enables `missing_page` even without a gap file. The server checks the exact title before queuing it. Set `OSRS_MCP_GAP_REPORT_WRITES=0` to disable all three kinds. Nothing is fetched or filed externally. See [gap reports and triage](docs/gap-reports.md). |
| `wiki_search` | Read-only, local. Searches imported pages for all words, then retries with any word only on zero hits. Set `match_mode: "all_words"` to force strict matching. Returns up to 10 chunks with title, section path, chunk kind and a citation (page id, revision id, save date, permalink), plus a bounded wikitext excerpt by default. Set `OSRS_MCP_WIKI_EXCERPTS=0` for metadata only. Excerpts are untrusted text; the licence terms are not verified; the copy is never checked against the live Wiki. Needs `OSRS_MCP_WIKI_DB`; see [docs/wiki-tools.md](docs/wiki-tools.md). |
| `item_search` | Read-only. Finds Hardcore items by id or name, with source and retrieval time. One request to the Hardcore prices API per call. See [docs/market-tools.md](docs/market-tools.md). |
| `calculate_profit` | Read-only, no network. Deterministic profit, fees and ROI for a trade or processing recipe from explicit prices, quantities and an explicit fee policy. See [docs/calculate-profit.md](docs/calculate-profit.md). |
| `item_prices` | Read-only. Latest observed Hardcore instant-buy and instant-sell trades for one item id, each with price, trade time, age and per-side freshness, plus source and retrieval time. One request per call. See [docs/market-tools.md](docs/market-tools.md). |
| `calculate_profit` | Read-only, no network. Deterministic profit, fees and ROI for a trade from explicit prices, quantity and an explicit fee policy. See [docs/calculate-profit.md](docs/calculate-profit.md). |

## Development

### Toolchain policy

The Rust toolchain is pinned to an exact stable release in [`rust-toolchain.toml`](rust-toolchain.toml) (currently 1.100.0), and `rust-version` in `Cargo.toml` matches it. rustup installs the pinned version automatically, so local and CI results agree. Bump the pin deliberately in its own pull request, usually to the latest stable every six-week release or when a dependency needs it. Dependabot does not update this file.

### Checks

Run all local checks with:

```sh
scripts/check.sh
```

CI and local checks use the same script. It runs these commands across the workspace in order.

```sh
cargo fmt --all --check
cargo clippy --workspace --locked --all-targets --all-features -- -D warnings
cargo build --workspace --locked --all-targets
cargo test --workspace --locked
```

Run individual steps with `scripts/check.sh fmt`, `scripts/check.sh clippy` or `scripts/check.sh test`. A plain `cargo test` at the repository root selects only the default package, `osrs-mcp`.

The dependency audit runs separately because it needs [cargo-deny](https://github.com/EmbarkStudios/cargo-deny) and network access to the RustSec advisory database. Install the same version CI uses (set in `.github/workflows/ci.yml`):

```sh
cargo install --locked --version 0.20.2 cargo-deny
scripts/check.sh audit
```

It checks advisories, banned crates and crate sources for every workspace member, configured in [`deny.toml`](deny.toml). Licence checks are not enabled yet because the project licence has not been decided.

### Git hooks (optional)

Native Git hooks give quick local feedback before CI. They are opt-in, repository-local and require no framework. The hooks live in [`.githooks/`](.githooks/); enable them in your clone with:

```sh
scripts/install-hooks.sh            # install
scripts/install-hooks.sh uninstall  # remove
```

Installing sets `core.hooksPath=.githooks` in this repository's local Git config only; global and system config are never touched, and running it again is harmless. `.githooks/` and `./.githooks` count as the same directory; an absolute path to it does not. If `core.hooksPath` is already set to something else (in any config scope), the script refuses and explains; pass `--replace` to override it in this repository. Hooks already in `.git/hooks` stop running while `.githooks` is active, and the installer lists any it finds.

Prerequisites: a POSIX shell, Git and the pinned Rust toolchain (see "Toolchain policy"). Unix-like systems only; on Windows use WSL or Git Bash.

| Hook | Runs | Notes |
| --- | --- | --- |
| `pre-commit` | `git diff --cached --check`, then `scripts/check.sh fmt` if any `.rs` file is staged | Fast and non-mutating: it never formats or re-stages files. |
| `pre-push` | `scripts/check.sh` (fmt, Clippy, build, tests) | Excludes `audit`, which needs the network. Skipped when only deleting remote refs. |

Hooks check your working tree, not a snapshot of what will be committed or pushed:

- The whitespace check in `pre-commit` reads the staged changes only. The formatting check reads working-tree files, so with partial staging (`git add -p`) it can pass or fail on content that is not in the commit.
- `pre-push` always runs the full `scripts/check.sh` (build, Clippy and all tests), even for a docs-only push, so the first run after a change can take minutes; `--no-verify` skips it. Pushing a tag also runs the checks and prints the "not the checked-out commit" warning.
- `pre-push` tests the working tree. If it has uncommitted changes, untracked files, or the pushed ref is not the checked-out commit, the hook prints a warning because the result may not describe what is pushed.
- Neither hook replaces CI, which checks the pushed commits and remains authoritative, as do branch protections.

Bypass a hook once with `git commit --no-verify` or `git push --no-verify`. The hooks are tested in throwaway repositories by `tests/git_hooks.rs`, which runs under `cargo test`.

### Lints

`Cargo.toml` sets a strict baseline, and CI denies all warnings:

- **Clippy groups:** `all`, `pedantic` and `nursery` are enabled.
- **Restriction lints:** the restriction group is not enabled wholesale. A selected set targets panics in production code (`unwrap_used`, `expect_used`, `panic`, `todo`, `unimplemented`, `unreachable` and related lints), direct printing (`print_stdout`, `print_stderr`, `dbg_macro`), keeping stdout free for protocol output, and suppressions that don't say why (`allow_attributes`, `allow_attributes_without_reason`).
- **rustc lints:** unsafe code is forbidden. Several extra lints are on, including `missing_docs`, `missing_debug_implementations`, `unreachable_pub` and `unused_qualifications`.

`clippy.toml` allows panics, unwraps and printing in tests only. When a lint must be silenced elsewhere, use a narrowly scoped `#[expect(lint, reason = "...")]` rather than `#[allow]`. Cargo metadata lints wait until the package metadata and licence are settled (#8).

### CI

[`.github/workflows/ci.yml`](.github/workflows/ci.yml) runs on pull requests, pushes to `main`, a weekly schedule and manual dispatch. It uses read-only repository permissions and needs no secrets. Scheduled runs execute only the dependency audit.

| Check name | Runs | Required on `main` |
| --- | --- | --- |
| `Format` | `scripts/check.sh fmt` | Yes |
| `Clippy` | `scripts/check.sh clippy` | Yes |
| `Test` | `scripts/check.sh test` | Yes |
| `Dependency audit` | `scripts/check.sh audit` | Not yet; a new advisory can fail it on an unrelated change |

The maintainer configures required checks in the branch ruleset; contributors and agents do not change repository protections.

The `Clippy` and `Test` jobs restore a Cargo dependency and build cache ([`Swatinem/rust-cache`](https://github.com/Swatinem/rust-cache)). Only runs on `main` save the cache, so pull requests cannot write to it. CI builds also set `CARGO_INCREMENTAL=0` and `CARGO_PROFILE_DEV_DEBUG=line-tables-only` to shorten compile and link time; these change no lint or test.

## Retrieval evaluation

[`eval/wiki-retrieval/`](eval/wiki-retrieval/README.md) holds a small benchmark dataset, metrics and procedure for comparing future Wiki retrieval. Its structure is checked by `scripts/check.sh`; it contains no Wiki text and no results yet.

## Licensing and data

Application licensing is not yet established. Third-party game data and Wiki content have separate terms; investigate and document those before acquiring or redistributing substantial datasets. See the [Wiki acquisition and licensing investigation](docs/investigations/wiki-acquisition.md) for current findings and open questions. This is an unofficial project, not affiliated with Jagex or the OSRS Wiki.
