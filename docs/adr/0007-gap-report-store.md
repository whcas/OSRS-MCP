# ADR-0007: Keep gap reports in their own SQLite file

- Status: Accepted
- Date: 2026-12-23
- Related issues or PRs: #153 (part 1), ADR-0006 (request queue storage)

## Context

#153 lets an agent that fell back to another source say what the MCP server
could not do, so repeated gaps can guide Wiki imports, retrieval fixes and new
tools. There are two kinds of report that need somewhere to live: a **missing
capability** (a task, the tools that could help, what was still needed) and a
**Wiki retrieval problem** (a query and the page and section that answered it).
A confirmed missing Wiki page is not a third kind: it goes to the existing
request queue (#35, #36).

Reports must be deduplicated with a count and last-seen time, listed locally for
triage, kept short, and never hold chat transcripts, character exports or raw
tool results. Writes stay off by default and reports never leave the machine.

The request queue file is the obvious neighbour, but it holds one queue per
Wiki source and nothing else (ADR-0006), and a capability gap has no source.

## Decision

Reports live in a `SQLite` file of their own, chosen by the user like the corpus
database and the queue (`OSRS_MCP_GAP_REPORTS`; no default location), with its
own schema version starting at 1 (`gaps::store`).

- **Rules are separate from storage.** `gaps::report` holds the report types and
  their bounds. A report can only be built through constructors that refuse
  control and bidirectional-override characters, empty or over-long text, and
  more than eight tool names, so neither a caller nor a row in the file can
  hold something the rules would not allow. Loading rebuilds every row through
  the same constructors and treats a failure as a corrupt file.
- **Deduplication is by a normalised key.** A missing capability is identified
  by what was still *needed* (whitespace-collapsed, lower-cased), not by the
  task or the tools, because the same gap shows up in different tasks. A
  retrieval problem is identified by its query, page and section. A repeated
  report adds one to `report_count` and moves `last_seen`; the first report's
  wording is kept. Exact normalised matching will not join two phrasings of one
  gap; triage joins those by hand.
- **Triage state is `open` or `dismissed`.** A dismissed report stays dismissed
  when it is reported again, but its count and last-seen time still advance, so
  a gap that was filed as an issue does not keep reappearing. Nothing is
  deleted. At most 1,000 reports may be open; a new gap is refused beyond that,
  while a repeat of an existing one is still counted.
- **One write transaction per change**, taken before the row is read, so two
  processes cannot lose each other's counts. Reading opens the file read-only
  and never creates, initialises or upgrades it.
- **Times are stored as whole seconds since the Unix epoch** and supplied by the
  caller, so the store has no clock and tests are deterministic.
- **Errors are fixed text.** They never quote a report.

The `gaps list` and `gaps dismiss` commands in the command line are the local
triage path. The opt-in MCP tool `report_gap` (#153, part 2) records through the
same store and cannot read or dismiss reports, so an agent never reads back what
earlier agents wrote.

## Alternatives considered

- **Tables in the request queue file.** One file, but ADR-0006's queue is keyed
  by source and rewritten whole per source. Gap reports are not per source, and
  coupling them would make a queue schema change a gap schema change. Rejected.
- **Tables in the Wiki database.** Rejected for the reason ADR-0006 gives: it
  would give a tool a writable handle on the corpus.
- **A JSON or text log.** No dependency, but it needs its own locking,
  deduplication and validation, which `SQLite` already provides here.
- **Deduplicating on task text or tool list.** Tasks are too specific and tool
  lists vary between agents, so the same gap would never merge.
- **Reopening a dismissed report when it recurs.** A recurring gap that is
  already an open GitHub issue would flood the list. The count on a dismissed
  report still shows that it recurs.

## Consequences

- A fourth configured path next to the export directory, Wiki database and
  queue; nothing is created at a default location.
- The file holds short task summaries and tool or page names an agent chose.
  A summary can still mention something private that the agent should have
  left out, which no rule can detect. The file is personal data: ignored
  runtime data, never committed, never quoted in errors or logs, and printed
  only after control characters are replaced.
- The store duplicates a few lines of schema bootstrap that
  `wiki::request_store` also has. They are small and the two schemas version
  independently, so sharing them was not worth coupling the files' formats.

## Verification and revisit criteria

Tests cover the report rules, deduplication by key, counts and times across a
reopened file, sticky dismissal, the open-report cap, read-only opens that
change nothing, refused and newer schemas, and rows the rules would refuse.

Revisit if reports need more than exact-match joining (for example if triage
shows many near-duplicates), or if a second consumer needs to be satisfied in
the same transaction as another store.
