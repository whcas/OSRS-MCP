# ADR-0012: Share how versioned SQLite files are opened, not the files

- Status: Accepted (design approved in #229)
- Date: 2027-01-01
- Related issues or PRs: #229, #232, #155, #158, ADR-0004, ADR-0006, ADR-0007

## Context

The Wiki database, the request queue and the gap reports each had their own copy
of the code that opens a file, reads its version and creates or migrates it. Two
data-safety bugs, a lost first write (#155) and writing into an unrelated
database (#158), had to be fixed in all three.

## Decision

`crates/versioned-sqlite` owns opening, checking and migrating a versioned file.
Its [contract](../../crates/versioned-sqlite/README.md) is three functions that
take a path and plain lists of migrations and table names.

- **Each store keeps its file, schema, migrations, table list, queries and error
  type**, and translates the crate's errors into its own.
- **The stores still do not share a database.** The reasons in ADR-0006 and
  ADR-0007 stand: a tool that writes the queue or a report must not hold a
  writable handle on the Wiki text, and one schema must be able to change
  without the others.
- **Differences between the stores are kept and named.** `CurrentFile` says
  whether opening a current file to write checks its tables, as only the gap
  reports do, or rewrites its version, as only the Wiki database does. Nothing
  shows the rewrite was intended. Its one visible effect is that a
  write-protected Wiki database is refused when it is opened, where the other
  stores fail at the first write. Removing it would be safe for the data but
  would change that message.
- **A store cannot refuse its own older versions when it opens to create.** The
  queue and gap reports have one version, so there is none between new and
  current. Their second version will need a migration.
- **Usage metrics stay separate** (ADR-0009). They identify their file by
  application id and never wait for a lock.

## Alternatives considered

- **Leave the three copies.** Nothing was broken, but the next fix or store
  would repeat the same careful code.
- **One database for all stores.** Rejected for the reasons above.
- **A store trait or a described schema.** More to learn than three functions,
  for three callers.
- **Functions that take an open connection.** A caller could open the file the
  wrong way or forget the check.

## Consequences

- A fix to these rules is made and tested once. A mistake in them now reaches
  all three stores, so the contract tests cover races and refused files.
- Each store still has about twenty lines that translate errors, because their
  variants and text are public.

## Verification and revisit criteria

The contract tests fail if #155 or #158 is put back. `tests/store_files.rs` pins
each store's outcomes and text. Revisit if a store needs a rule that the others
must not have.
