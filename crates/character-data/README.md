# Character data

Reading the local `RuneLite` account exports. The source is in
[`src/runelite/`](src/runelite/mod.rs); the executable contract is
[`tests/contracts.rs`](tests/contracts.rs).

## Public contract

Two sources read from a directory the caller configures:

- `LocalExportSource` reads the Character Exporter's `character.json`,
  `bank.json`, `inventory.json`, `equipment.json`, `quests.json` and
  `diaries.json`.
- `DataSyncSource` reads the diary and combat achievement datasets of OSRS Data
  Sync's `progress.json`.

Each has `new`, `unconfigured` and `from_env` (`OSRS_MCP_RUNELITE_EXPORT_DIR`
and `OSRS_MCP_DATA_SYNC_DIR`; unset or empty means not configured).

- **Read-only and bounded.** Only those fixed file names are opened, and only if
  they are regular files within their byte limit (the `MAX_*_BYTES` constants).
  Nothing is written, scanned, watched or cached.
- **Each file is its own observation**, with its own timestamp (`ExportedAt`).
  Separate files are never presented as one snapshot.
- **A missing file is an error**, never an empty result.
- **Errors and `Debug` output of a source** never contain the configured path,
  file content or operating system messages. `ExportReadError::is_transient`
  says that a file ended early, as it can during a write.

The parsers (`parse_character_export`, `parse_container_export`,
`parse_quest_export`, `parse_diary_export`, `parse_data_sync_diaries` and
`parse_data_sync_combat_achievements`) are pure functions over bytes. They keep
what the file says: disagreements are returned as warnings and never
reconciled, and unknown skills and completed task IDs are kept. Account names
and session identifiers are not retained. Parsed values hold the rest of the
file's content, so treat their `Debug` output as personal.

Formats and their sources are in
[`docs/research/`](../../docs/research/runelite-export-formats.md) and
[`docs/local-exports.md`](../../docs/local-exports.md). All fixtures in
[`tests/fixtures/`](tests/fixtures/) are synthetic.

## Not in this crate

MCP shapes and output bounds, what a combat task is worth
([`combat-achievements`](../combat-achievements/README.md)), market data and any
advice.

## Dependencies

[`osrs-types`](../osrs-types/README.md), `jiff`, `serde`, `serde_json` and
`thiserror`, never MCP or the application.

## Verification

```sh
cargo test --locked -p character-data
scripts/check.sh
```

[`tests/local_export.rs`](tests/local_export.rs) checks an authentic local
export. It is ignored by default and only the maintainer runs it.
