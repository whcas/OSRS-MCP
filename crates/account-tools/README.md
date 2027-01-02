# Account tools

The seven MCP endpoints over local `RuneLite` exports. The source is in
[`src/tools/`](src/tools/); the executable contract is
[`tests/contracts/`](tests/contracts/main.rs).

## Public contract

Each endpoint implements `McpTool` from
[`mcp-tool-contract`](../mcp-tool-contract/README.md) and is built with `new`
from only the [`character-data`](../character-data/README.md) sources it reads.
A server registers it with `into_route`.

| Endpoint | Tool | Reads |
| --- | --- | --- |
| `CharacterSummaryTool` | `character_summary` | Character Exporter |
| `BankContentsTool` | `bank_contents` | Character Exporter |
| `EquipmentContentsTool` | `equipment_contents` | Character Exporter |
| `InventoryContentsTool` | `inventory_contents` | Character Exporter |
| `QuestStatusTool` | `quest_status` | Character Exporter |
| `DiaryStatusTool` | `diary_status` | Character Exporter or Data Sync |
| `CombatAchievementsTool` | `combat_achievements` | Data Sync |

The request, response and failure types are public only because they are the
endpoints' associated types; they have no public fields or constructors.

- Names, descriptions, annotations and schemas are those in the
  [discovery fixtures](tests/fixtures/).
- Each call reads its file again, off the async threads. Nothing is written.
- A read that fails is a tool error holding a fixed status and message. It
  reveals no path, file content or operating system message.
- An argument that breaks a rule is a protocol error and nothing is read.
  Arguments that cannot be decoded never reach the endpoint.
- Lists and names are bounded, and a result says when something was cut.
- No tool presents two files as one snapshot, and an unrecorded value is never
  reported as zero or as not done.

[`docs/local-exports.md`](../../docs/local-exports.md) describes each argument
and result.

## Not in this crate

Finding and parsing the files (`character-data`), the combat task catalogue
([`combat-achievements`](../combat-achievements/README.md)), the settings that
name the directories, registration and usage metrics.

## Dependencies

`character-data`, `combat-achievements`, `mcp-tool-contract`,
[`osrs-types`](../osrs-types/README.md), `rmcp`, `serde`, `jiff` and `tokio`,
never the application or the server. Tests also use
[`mcp-tool-contract-testkit`](../mcp-tool-contract-testkit/README.md).

## Verification

```sh
cargo test --locked -p account-tools
scripts/check.sh
```
