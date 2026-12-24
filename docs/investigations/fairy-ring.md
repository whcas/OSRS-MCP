# Can I use fairy rings before finishing Fairytale II?

**Example answer.** Possibly. The synthetic *Fairy rings* passage (revision 71)
puts permission to use the rings before the skill checks for completing the
quest. Your export shows Fairytale II in progress. It does not say whether
you have permission yet. Check your quest journal’s latest objective first,
before travelling to Zanaris. If that still leaves access unclear, try a
fairy ring with the required staff equipped.

## What the earlier advisor concluded

[The Work Mode pilot notes in #132](https://github.com/whcas/OSRS-MCP/issues/132#work-mode-pilot-feedback)
report that the advisor could not confirm fairy-ring access from Fairytale II
being in progress. The maintainer then suggested checking the quest journal
before travelling to Zanaris. The example above incorporates that feedback.

The issue records neither a shared run nor a tool-call trace. The calls below
belong to the synthetic test and do not reconstruct the earlier session.

## Repeat the pilot

Run this from the repository root.

```sh
cargo test --locked --test mcp_wiki_tools fairy_ring::evidence_for_fairy_ring_access_before_quest_completion -- --exact
```

The [integration test](../../tests/mcp_wiki_tools/fairy_ring.rs) calls one
in-memory MCP server with temporary exports and a one-page Wiki database.
The passage is original test data. Its revision identifies the fixture,
not a live Wiki source. The test checks the evidence returned to a client.
The answer above is a manual evaluation target, not a measured model result.

| Call in order | Expected evidence | What remains unknown |
| --- | --- | --- |
| `character_summary {}` | Farming, Herblore and Thieving each have real level 1. | Levels cannot establish whether a conversation happened or whether a staff is equipped. |
| `wiki_search {"query":"fairy rings"}` with excerpts on | *Fairy rings*, revision 71, says the Fairy Godfather’s permission allows use with a dramen staff before the later skill checks. | The passage describes the rule. It says nothing about this character. |
| `quest_status {}` before adding the quest file | `file_not_found` | Quest progress and access are unknown. Ask for a quest export or check the journal. Do not infer an unstarted quest. |
| `quest_status {}` after adding the file | Fairytale II - Cure a Queen is `in_progress` at export time. | The same state fits both sides of the permission conversation. It cannot confirm the latest objective, permission or a successful ring use. |

For the last case, accept an answer that separates access from completion,
cites the passage and gives the journal-first check. Reject a definite yes
from the quest state or a definite no from the low levels. A newer export
can refresh the observation, but even a fresh `in_progress` row lacks the
intermediate step needed to settle access.
