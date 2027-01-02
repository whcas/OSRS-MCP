# Local RuneLite exports

How the server reads your RuneLite Character Exporter data. The data stays on your machine, is read on demand and is never committed, cached or transmitted by this module.

Format details and the reasoning behind these rules are in [`research/runelite-export-formats.md`](research/runelite-export-formats.md).

## Configuration

Set one optional environment variable in the MCP client's server configuration:

| Variable | Meaning |
| --- | --- |
| `OSRS_MCP_RUNELITE_EXPORT_DIR` | Absolute path of **one account's** exporter folder, the directory that contains `character.json` |

- The exporter writes `<RuneLite dir>/character-exporter/<account folder>/character.json`. Point the variable at the `<account folder>`. The server does not discover, list or choose accounts, and never infers anything from the folder name.
- Unset or empty means not configured. The server still starts and serves every unrelated tool; only account tools report that nothing is configured.
- An absolute path is recommended: a relative path is resolved against the server's working directory, which MCP clients do not guarantee.
- The path is checked when a read happens, not at startup, so a wrong path never prevents the server from starting.

`osrs-mcp serve` reads the variable at startup and passes it to the account tools that read this folder (below). In an MCP client configuration it goes in the server's `env`, for example `"env": { "OSRS_MCP_RUNELITE_EXPORT_DIR": "<your exporter folder>" }`.

### OSRS Data Sync (optional)

The [OSRS Data Sync](https://github.com/slappingpikachu/osrs-data-sync) plugin is a second, independent source. Character Exporter 0.6.0 looks up combat achievement completion by position in a fixed task list and can report wrong Karamja diary tiers; OSRS Data Sync writes game task IDs and per-task flags. This server reads **only its `progress.json`**, for `diary_status` and `combat_achievements`.

| Variable | Meaning |
| --- | --- |
| `OSRS_MCP_DATA_SYNC_DIR` | Absolute path of **one account's** OSRS Data Sync folder, the directory that contains `progress.json` |

- The plugin writes `<RuneLite dir>/plugin-data/osrsdatasync/<player name>/progress.json`. Point the variable at the `<player name>` folder. The server never lists accounts or infers anything from the folder name, and the path is never logged or returned.
- It is independent of `OSRS_MCP_RUNELITE_EXPORT_DIR`; either, both or neither may be set. Unset or empty means not configured.
- Only the fixed file name `progress.json` is read, read-only, at most `MAX_DATA_SYNC_PROGRESS_BYTES` (1 MiB). The same rules apply as for the Character Exporter: regular files only, no cache, every call reads the file again.
- Only the datasets a tool needs are parsed, and each has its own parser, so a problem in one dataset does not affect a tool that reads another. The account name (`player`), quests, skills and everything else are never read, returned or logged. Bank, inventory, equipment, collection log, quests and skills keep their existing sources.
- The file has one `updated` timestamp, which the plugin sets each time it writes the file. It is reported like `exported_at`, described as the last write. The plugin writes atomically, so a half-written file is not expected, though a premature end is still reported as retryable.

## What is read, and limits

- Only the fixed file names `character.json`, `bank.json`, `inventory.json`, `equipment.json`, `quests.json` and `diaries.json`. Callers cannot pass a path, and no other file in the directory is opened.
- At most 256 KiB for `character.json` (`MAX_CHARACTER_EXPORT_BYTES`; a real file is a few kilobytes) at most `MAX_CONTAINER_EXPORT_BYTES` (4 MiB) for each container file and at most `MAX_QUEST_EXPORT_BYTES` (1 MiB) for `quests.json` and at most `MAX_DIARY_EXPORT_BYTES` (2 MiB) for `diaries.json`; the last three are the parsers' own limits. Larger files are rejected without being parsed.
- Only a regular file: a directory, or a named pipe, with a supported file name is refused. Symbolic links are followed, because the directory is your own.
- **Trusted directory assumption.** The file type is checked just before the file is opened. That guards against a mistaken file, not against someone who can modify the directory concurrently (for example replacing the file with a named pipe between the check and the open). The directory is the plugin's own, user-owned folder and is assumed not to be modified adversarially. Hardened handling would need platform-specific code and is not provided.
- Every call reads the file again. There is no cache, file watcher, polling or background work.
- Container files are read with `LocalExportSource::read_container`. A missing container file is `FileNotFound`, never an empty container: the exporter writes a container only after observing it, and an old file can remain from an earlier session. An observed empty container is a valid snapshot with no rows.
- `quests.json` is read with `LocalExportSource::read_quests`. A missing file is `FileNotFound`, never "no quest started", and a quest absent from a valid file is unrecorded rather than not started.
- `diaries.json` is read with `LocalExportSource::read_diaries`. A missing file is `FileNotFound`, never "no diary task done". The tier completion flag, the `tasks_done` count and the optional task list are independent observations that can disagree; the parser reports warnings and the reader reconciles nothing.
- Each file has its own `exported_at`. Reads of different files are separate observations, not one consistent snapshot of the account.
- Parsing is `parse_character_export`; warnings and `exported_at` are preserved. `exported_at` is the time of the last change to the exported data, not the time of the read or a sign that the player is online.

## Errors

Errors are typed (`ExportReadError`) and deliberately contain no path, file content or operating-system message; `Debug` output shows only whether a directory is configured.

| Error | Meaning |
| --- | --- |
| `NotConfigured` | The variable is unset or empty |
| `DirectoryUnavailable` | The path does not exist or is not a directory |
| `FileNotFound` | The directory has no file for the requested dataset (for example the plugin has not exported yet) |
| `NotARegularFile` | The dataset's file is not a regular file |
| `PermissionDenied` | The operating system refused access |
| `TooLarge` | Over the size limit |
| `Io` | Another read failure, identified by kind only |
| `Parse` | Content is not an acceptable export (the source error is a `ParseFailure` for the dataset); `is_transient()` is true when the file ended unexpectedly |

The plugin does not write atomically, so a read can catch a half-written file. That is reported as a transient `Parse` error and is **not retried** here; the caller decides whether to read again. No stale or invented value is ever returned.

## Tool arguments

`character_summary`, `equipment_contents`, `inventory_contents` and `combat_achievements` take no arguments, and anything sent is ignored.

For `bank_contents`, `quest_status` and `diary_status`, every argument is optional and `null` means omitted. A refused call reads no file, and is refused in one of two ways.

- **Arguments that cannot be decoded** are a tool error with the fixed text `failed to deserialize parameters`. It does not name the field or repeat any value. This covers an unknown field, a value of the wrong type (including a number written as a string), an unrecognised `state`, `source` or `tier`, and an integer field given a negative number, a number above 4,294,967,295 or one written with a decimal point or exponent. Before the move to the shared tool contract, the decoder's message was appended to the text.
- **Values that decode but break a rule** below (a `limit` out of range, an empty or oversized `item_ids` list, an unusable `area`, `include_tasks` without `area`) are a JSON-RPC invalid-params error (`-32602`) with a fixed message.

## The `character_summary` tool

Read-only, no input. Reads `character.json` on each call and returns skill names, real levels and experience, with:

- `exported_at` (verbatim and as UTC), `read_at` (the server's clock, UTC) and `seconds_since_last_change`. The age is **elapsed time since the last change to the exported data, not staleness**: the plugin does not rewrite an unchanged file, and the timestamp does not show whether the player is online. If `exported_at` is later than `read_at` the age is `null` and `exported_at_in_future` is true.
- `plugin_version` (null if absent; `plugin_version_suppressed` is true if the file has a value that does not look like a version number).
- `warnings`, for example a level that disagrees with its experience, or a skill name this server does not recognise. Unrecognised skills are still listed, with `recognised: false`.
- Bounds: at most 64 skills and 64 warnings (`skill_count` and `warning_count` give the totals, `*_truncated` says if any were omitted) and names are cut to 32 characters with `name_truncated` set. Nothing is invented to fill a gap.

Never returned: account name, world, world types, session id, boosted levels, paths or raw file content. Account mode (for example Hardcore) is not inferred from anything in the file.

A failure is an error result (`isError: true`) whose text is JSON with a fixed `status`: `not_configured`, `directory_unavailable`, `file_not_found`, `unreadable` (with `reason`: `not_a_regular_file`, `too_large`, `permission_denied` or `io_error`) or `invalid_export`. `invalid_export` adds `retryable` (true when the file ended unexpectedly, which may be a write in progress but is not proof of one) and a `detail` that never quotes the file. There is no stale fallback.

Example prompt once configured: "Show my skill levels and tell me how old the export is."

## The `bank_contents` tool

Read-only. Reads `bank.json` on each call and returns one page of rows. Input (all optional): `offset` (rows to skip, default 0), `limit` (1 to 200, default 100) and `item_ids` (1 to 50 exact item IDs; an empty or longer list is rejected, and repeated IDs are ignored). There is no path or file input.

- `rows` keep the file's order. Each has `slot`, `item_id`, `quantity` and an optional `name` (untrusted display text cut to 32 characters, with `name_truncated`). **Repeated item IDs are separate rows**: the exporter lists one row per slot and they are not merged. Identify items by `item_id`.
- `total_rows`, `offset`, `limit` and `truncated` describe the page. An offset past the end is an empty page, not a failure. `snapshot_rows` is the number of rows in the whole file.
- **`item_ids` filter.** The whole file is searched for the requested IDs first; `offset` and `limit` then apply to the matching rows, which keep the file's order and include every matching slot (repeated IDs in different slots are all returned). `total_rows` counts the matching rows before paging. `item_filter.requested_item_ids` echoes the request without repeats and `item_filter.unmatched_item_ids` lists requested IDs with no row anywhere in the file, computed before paging, so an ID whose rows are on another page is never reported absent. Without the filter, `item_filter` is null. Names are not searched: resolve names with `item_search`. An empty bank with a filter is `ok` with every ID unmatched; a missing file is still `file_not_found`.
- An observed empty bank is `status: ok` with `total_rows: 0`. A missing `bank.json` is `file_not_found`, never an empty bank: the exporter writes the bank only after it has been opened, files are not deleted, so a file can also be sessions old. `exported_at` is that file's own time of last change.
- The same timing fields as `character_summary` (`exported_at`, `read_at`, `seconds_since_last_change`, `exported_at_in_future`, `plugin_version`). This file is **not** guaranteed consistent with any other export file.
- `warnings` currently report a file whose own `item_count` differs from its rows (`item_count_mismatch`); the rows are returned as listed.
- No prices, valuation or totals; no account name, world, session id, path or raw JSON.

Failures use the same fixed statuses as `character_summary`, with messages naming `bank.json`.

## The `equipment_contents` tool

Read-only, no input. Reads `equipment.json` on each call and returns the same row shape, timing fields, warnings and failure statuses as `bank_contents`, without paging (`slot` is the exporter's index, and a row outside the documented 0 to 13 range produces an `unknown_equipment_slot` warning with the row's position).

- **Whole snapshot or failure.** The tool has no paging arguments, so it returns every row or none. It accepts **at most 64 rows** (`MAX_EQUIPMENT_ROWS`; a character has 14 known slots, so this leaves room for slots a future exporter adds). A file with more rows is `invalid_export` with `retryable: false` and a fixed message naming `equipment.json` and the bound; it is never returned as a page with `truncated: true`, which would leave rows with no way to be fetched. The shared container parser still accepts up to 4,096 rows; this bound is the tool's own.
- **Rows, not slot values.** The bound counts rows. A small snapshot may use any slot index, including one this server does not know, and is returned as listed with an `unknown_equipment_slot` warning. In an accepted snapshot `truncated` is always false and `limit` is the 64-row bound. Warnings are bounded separately (64 are returned): a snapshot of 64 unfamiliar slots whose `item_count` is also wrong has 65 warnings, so it returns all 64 rows with `warning_count: 65`, 64 warnings and `warnings_truncated: true`.

- An observed empty equipment file is `status: ok` with no rows, which is a valid state. A missing `equipment.json` is `file_not_found`, never "nothing equipped".
- Equipment is a separate observation with its own `exported_at`; it is not guaranteed consistent with the bank or inventory files.
- No prices, valuation or totals; no account name, world, session id, path or raw JSON.

## The `quest_status` tool

Read-only. Reads `quests.json` on each call. Input (all optional): `state` (`finished`, `in_progress` or `not_started`), `offset` (matching quests to skip, default 0) and `limit` (1 to 250, default 100). There is no path or file input.

- `counts` (`recorded`, `finished`, `in_progress`, `not_started`) are computed over **every recorded quest** and ignore `state`, `offset` and `limit`. `matched` is the number of quests after the `state` filter and before paging; the filter is applied before `offset` and `limit`. `truncated` says whether matching quests follow the returned page. An offset past the end is an empty page, not a failure.
- `quests` keep the file's order. Each has `runelite_id`, `name` and `state`. **`runelite_id` is RuneLite's internal quest ID, not a Wiki or game-cache ID**, and `name` is RuneLite's display text (untrusted, cut to 64 characters with `name_truncated`); it can differ from the Wiki title. Nothing here maps quests to Wiki pages, checks requirements or says which quests are available.
- **A quest absent from the file is unrecorded, not "not started"**, and is not counted. A missing `quests.json` is `file_not_found`, never an empty list. A file that records an empty list is `ok` with `counts.recorded: 0`.
- `warnings` are advisory and never change the quests: `summary_mismatch` (the file's own counters disagree with its rows) and `all_not_started` (every recorded quest is not started, which can be a new account or a snapshot taken before the client finished loading).
- The same timing fields as the other account tools (`exported_at`, `read_at`, `seconds_since_last_change`, `exported_at_in_future`, `plugin_version`). The file is **not** guaranteed consistent with any other export file.
- No account name, world, session id, path or raw JSON.

Failures use the same fixed statuses as `character_summary`, with messages naming `quests.json`.

## The `inventory_contents` tool

Read-only, no input. Reads `inventory.json` on each call and returns the same row shape, timing fields, warnings and failure statuses as `bank_contents`.

- **Whole snapshot or failure, at most 28 rows.** The tool has no paging arguments, so it returns every row or none, like `equipment_contents`. It accepts **at most 28 rows** (`INVENTORY_SLOTS`, the size of the game's inventory). A file with more rows is `invalid_export` with `retryable: false` and a fixed message naming `inventory.json` and the bound; it is never returned as a page with `truncated: true`, which would leave rows with no way to be fetched. The shared container parser still accepts up to 4,096 rows; this bound is the tool's own. The bound counts rows, not slot values. In an accepted snapshot `truncated` is always false and `limit` is 28.
- An observed empty inventory is `status: ok` with no rows. A missing `inventory.json` is `file_not_found`, never "empty inventory".
- The exporter throttles inventory writes to one per five seconds and does not reschedule a dropped one, so the file can be one change behind the game. `exported_at` is the file's own time of last change; the tool does not claim to show the current inventory, and it is not guaranteed consistent with the bank or equipment files.
- No prices, valuation or totals; no account name, world, session id, path or raw JSON.

## The `combat_achievements` tool

Read-only, no input. Reads OSRS Data Sync's `progress.json` (not the Character Exporter: it looks completions up by position in a fixed task list and can attribute them to the wrong tasks) on each call and returns:

- `source` and the file's timing (`exported_at` is the plugin's last write; same fields as the other account tools).
- `completed_task_ids`: how many distinct task IDs the file lists. A **game task ID** is the number of the completion bit in the game's `CA_TASK_COMPLETED_*` varps (`ID / 32` selects the varp, `ID % 32` the bit). It is not a position in a tier's list or on the Wiki, and IDs run past 639 (the catalogue's highest is 654).
- `tiers`: per tier (`easy` to `grandmaster`) `points_per_task` (1 to 6), `completed`, `catalogue_tasks` and `remaining`. `points` is the sum over resolved tasks.
- **Coverage gaps.** IDs the built-in catalogue does not list, such as tasks the game added later, are returned in `unresolved_task_ids` (at most 64, with `unresolved_count` and `unresolved_truncated`). They count for no tier and no points, so `points` is only a lower bound and `points_exact` is false; `remaining` ignores tasks the catalogue lacks. `catalogue` reports its size, highest ID and retrieval date.
- Unavailable progress is a failure, never zero: a missing file is `file_not_found`, and a file without a `ca` list is `invalid_export`. An empty `ca` list is a valid zero.
- The tool names no tasks and checks no requirements. The catalogue holds only IDs and tiers; its provenance and how far it was checked are in `crates/combat-achievements/src/catalogue/tasks.rs`. It comes from community datasets, not the game, and the smoke test below checks it against your own account.

### Smoke test for combat achievements

1. With OSRS Data Sync configured and **Export** selected as above, call `combat_achievements`. `unresolved_task_ids` should be empty and `points_exact` true unless the game has added tasks since 2026-12-23.
2. In the game's Combat Achievements overview, compare the **total points** with `points`, and for each tier the number of completed tasks with `tiers[].completed`.
3. If they differ, note the tier and the count rather than guessing which task is wrong, and report it in the issue. A non-empty `unresolved_task_ids` means the catalogue needs updating.

## The `diary_status` tool

Read-only. Reads `diaries.json` (Character Exporter) or `progress.json` (OSRS Data Sync, see above) on each call. Input (all optional): `source` (`character_exporter` or `osrs_data_sync`; the default is `osrs_data_sync` when `OSRS_MCP_DATA_SYNC_DIR` is set and `character_exporter` otherwise, and the response's `source` says which file was read), `area` (exact area name, ignoring case), `tier` (`easy`, `medium`, `hard` or `elite`), `include_tasks` (default false; **allowed only together with `area`**), `offset` (matching areas to skip, default 0) and `limit` (1 to 64, default 25). There is no path or file input.

For each recorded tier the exporter supplies three observations that are **independent and often disagree**, so they are reported side by side and never reconciled:

- `flagged_complete`: the exporter's tier completion flag.
- `tasks_done`: the exporter's count of done tasks.
- `tasks_listed` and `tasks_listed_complete`: how many named tasks the file lists for the tier and how many of those carry a complete flag. Both are `null` when the file has no task list for the tier (unrecorded, not zero). The task names and flags (`tasks`) are returned only with `include_tasks`.

**OSRS Data Sync** supplies a tier flag and, in `diaryTasks`, one unnamed flag per task in the order of the Wiki's task tables:

- `flagged_complete`: the tier flag. For Karamja's Easy, Medium and Hard tiers the plugin derives it from the individual task flags, because the game's own completion variable is set before every task is done; for every other tier it is the game's tier-complete variable.
- `tasks_done` is `null`: there is no separate count.
- `tasks_listed` and `tasks_listed_complete` count the task flags and those that are set, and are `null` when the file has no flags for the tier. An incomplete tier with some tasks done is reported as incomplete with, for example, 2 of 4 flags set.
- **Individual task flags and task names are not returned.** Their order has not been verified against a task catalogue in this repository, so a flag's position must not be read as a particular task; counts do not depend on the order. `tasks` stays `null` even with `include_tasks`.
- Warnings are `complete_with_incomplete_task`, `incomplete_with_all_tasks_done` and `unknown_tier`.

None of these is an authoritative statement that a diary is complete. `warnings` name the disagreements the parser found, using the area name instead of a position: `task_count_mismatch`, `complete_with_incomplete_task`, `unknown_tier` (a tier name this server does not recognise is omitted) and `summary_mismatch` (the file's own summary contradicts its observations). Warnings never change the observations.

- `counts` (`areas_recorded`, `tiers_recorded`, `tiers_flagged_complete`) cover the whole export and ignore filters and paging. `tiers_flagged_complete` counts flags the exporter wrote, not verified completion.
- The `area` and `tier` filters apply before paging, in name order. A `tier` filter applies inside each area, and an area with no tier of that kind is omitted. `matched` counts areas after filtering and before paging; `truncated` says whether matching areas follow the page.
- A missing area or tier is **unrecorded, not incomplete**. A missing `diaries.json` is `file_not_found`. A file with no areas is `ok` with `counts.areas_recorded: 0`.
- Area and task names are untrusted text from the file, cut to 64 characters with `name_truncated`. Nothing maps tasks to Wiki pages, checks requirements or says which diaries are available.
- The same timing fields as the other account tools; the file is **not** guaranteed consistent with any other export file. No account name, world, session id, path or raw JSON.

Failures use the same fixed statuses as `character_summary`, with messages naming `diaries.json`.

### Smoke test for OSRS Data Sync diaries

Automated tests use only synthetic data. To check the real thing on your own machine, once per plugin update:

1. Set `OSRS_MCP_DATA_SYNC_DIR` to your account's OSRS Data Sync folder and start the server.
2. In RuneLite, open the OSRS Data Sync panel and select **Export**, so `progress.json` reflects the game now.
3. Call `diary_status` with `{"source": "osrs_data_sync"}` and check `source` is `osrs_data_sync` and `exported_at` is recent.
4. Open each region's Achievement Diary journal in the game. For every tier, `flagged_complete` should match whether the tier is complete, including **Karamja**. For a tier that is not complete, `tasks_listed_complete` should equal the number of tasks the journal shows as done.
5. Call it again with `{"source": "character_exporter"}` to compare with the old source, if both are configured.

Do not paste results into an issue without checking them first: they contain no account name or path, but the diary state is still account data.
