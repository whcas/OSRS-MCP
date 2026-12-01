# ADR-0006: Store the page request queue in its own SQLite file

- Status: Accepted
- Date: 2026-12-01
- Related issues or PRs: #35, #36, #78 (queue rules), ADR-0004 (Wiki store), ADR-0005 (Wiki commands)

## Context

The manual request queue (#35) records which Wiki pages a person still has to
export by hand. Its rules are in `wiki::queue` and hold the queue in memory.
It needs to survive restarts, be read by the command line now and by an
opt-in MCP tool later, and be changed by more than one process.

The Wiki database already holds the corpus. Every tool reads it through a
read-only open path that validates the schema and never creates, migrates or
writes, and the MCP server is meant never to hold a writable handle on it.

## Decision

The queue lives in its own `SQLite` file, chosen by the user like the corpus
database, with its own schema version starting at 1 (`wiki::request_store`).

- A queue is stored per source, keyed by the source's site name, database
  name and base URL, so the same title for two sources is two requests.
- A source's queue is stored whole. `RequestStore::update` runs a change in
  one write transaction that takes the lock, re-reads the queue, applies the
  change and writes it back. Two processes cannot overwrite each other's
  requests, and a change the queue's rules refuse stores nothing.
- Loading rebuilds the queue through `RequestQueue::restore`, which applies the
  queue's own rules, so a file cannot hold a state the queue could not reach.
  Table checks restrict each status to the columns it uses.
- Reading opens the file read-only, never creates, initialises or upgrades it,
  and an absent source is an empty queue.
- A queue belongs to a source, and a source is identified by the export's
  header, so the first request against a corpus needs a page from that source
  to have been imported. A new setup imports one export first; the queue never
  guesses a source.
- Whether a request is satisfied is recorded by applying committed import
  observations to the queue (a later change), not inferred while reading.

## Alternatives considered

- **Tables in the corpus database (schema version 4).** One file and one
  `--db`, and an import could satisfy requests in the same transaction. But it
  bumps the corpus schema, so every existing database would stop opening
  read-only until an import migrated it; and any tool that records a request
  would need a writable handle on the corpus. Rejected because it weakens the
  read-only guarantee for the data that matters most. The cost of a second path
  is small.
- **Tables added to the corpus database without a version bump.** Avoids the
  migration but hides a second schema inside one version number and still
  needs write access to the corpus. Rejected.
- **A JSON or text file.** No dependency, but it needs its own locking,
  atomic replacement and validation, which `SQLite` already provides here.
- **Per-row writes instead of storing the queue whole.** The queue is bounded
  (1,000 requests, 8 reasons each), so rewriting a source's rows is cheap, and
  it keeps the stored state exactly the queue's state.

## Consequences

- Users choose a second path. The commands that use it take it as a flag or an
  environment variable, and nothing is created at a default location.
- Reconciling the queue with the corpus (which imported pages satisfy which
  requests) reads the corpus read-only and writes only the queue file.
- The queue file holds titles and reasons a person typed. It is personal data
  in the same way as the corpus database: it is ignored runtime data, never
  committed, and errors and logs do not quote it.
- With the default rollback journal a writer holds the file for the length of
  one update, so a second writer waits. Updates are milliseconds.

## Verification and revisit criteria

Tests cover round trips of every status across a reopened file, atomic
rejection, two stores on one file, read-only opens that change nothing,
refused schemas, rows the queue could not have reached, and the queue limits.

Revisit if requests need to be satisfied in the same transaction as an import,
or if the corpus moves to a schema where the read-only guarantee no longer
depends on the file being separate.
