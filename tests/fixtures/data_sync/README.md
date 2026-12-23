# OSRS Data Sync fixtures

| File | Provenance |
| --- | --- |
| `progress.synthetic.json` | **Synthetic.** Hand-written to follow the `progress.json` shape documented in the OSRS Data Sync README (`updated`, `diaries`, `diaryTasks`, `ca`; see `docs/local-exports.md`). Every value is invented: the player name, region names and task counts are placeholders, not derived from any real account. `ca` lists IDs that exercise tier resolution (0, 7, 640 and 654 are in the catalogue; 640 and 654 are above 639) and one (9999) that no catalogue lists. `Karamja` mirrors the case that Character Exporter 0.6.0 got wrong: Medium is incomplete although some of its tasks are done. |

No authentic export, personal identifier, account name or path may be committed here. Authentic exports are only inspected read-only on the maintainer's machine.
