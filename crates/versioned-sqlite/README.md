# Versioned SQLite files

The rules for safely opening a SQLite file whose schema version is in
`PRAGMA user_version`. See
[ADR-0012](../../docs/adr/0012-versioned-sqlite-files.md) and
[the executable contract](tests/contracts.rs).

## Public contract

| Function | Guarantee |
| --- | --- |
| `open_or_create` | Takes the write lock before reading the version, so first opens that race all succeed. Creates or migrates in one transaction, so a failure leaves the file as it was |
| `open_for_update` | Never creates, initialises or migrates |
| `open_read_only` | Never creates the database, and the connection cannot write |
| All three | Refuse a newer file, and an unrelated one, without changing it |

- An unrelated file is at version 0 with a table, index, view or trigger of its
  own, or at a negative version.
- A store passes an ordered list of migrations. The current version is how many
  there are. A migration must not begin, commit or roll back a transaction.
- `open_for_update` and `open_read_only` always check the store's tables. A
  caller of `open_or_create` says with `CurrentFile` what happens to a file that
  is already current: require its tables, accept it, or accept it and rewrite
  its version.
- Foreign keys are enforced on writable connections, during migrations too.
- `OpenError` separates a database failure and its `Step`, a newer version, a
  file that is not current, and a missing table. Its messages hold no path or
  file content. The SQLite error kept as the source may name the path.
- "Unchanged" covers what this crate writes. SQLite may still finish recovering
  a file that another program left mid-write, as it does on any open.

Not here: schemas, queries, domain data, file locations, permission to write,
user-facing messages, and retry or sharing policy. Two stores never share a
file, connection or schema through this crate.

## Verification

```sh
cargo test --locked -p versioned-sqlite --test contracts
scripts/check.sh
```

`opener_process` is listed as ignored because the separate-process test runs it.
The application's [store tests](../../tests/store_files.rs) check each store's own
errors and text.
