# Combat achievements

The combat achievement task catalogue, with the points and tiers of completed
tasks. The source is [`src/catalogue.rs`](src/catalogue.rs); the executable contract is
[`tests/contracts.rs`](tests/contracts.rs).

## Public contract

The crate provides `Catalogue`, `CombatTier`, `TierAssessment` and
`CombatAssessment`.

- A completed task is identified by its game task ID, not by its position in a
  tier's list. A task is worth its tier's points: 1 for Easy to 6 for
  Grandmaster.
- `Catalogue::embedded` is the catalogue compiled into the crate. Its sources
  and how far they were checked are in [`src/catalogue/tasks.rs`](src/catalogue/tasks.rs).
  `Catalogue::from_tiers` builds another one.
- `assess` takes distinct IDs. IDs the catalogue does not list are returned,
  ascending, and count for no tier and no points. While there are any, the
  points are a lower bound and `points_are_exact` is false.
- Pure: no I/O, clock or state. It has no dependencies.

## Not in this crate

Reading the completed IDs from a file
([`character-data`](../character-data/README.md)) and any MCP shape.

## Verification

```sh
cargo test --locked -p combat-achievements
scripts/check.sh
```
