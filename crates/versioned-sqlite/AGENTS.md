# Versioned SQLite instructions

Follow the root [AGENTS.md](../../AGENTS.md) and
[architecture map](../../ARCHITECTURE.md). Read the [public contract](README.md),
[ADR-0012](../../docs/adr/0012-versioned-sqlite-files.md) and
[contract tests](tests/contracts.rs) before changing anything.

- Own only how a versioned file is opened, checked and migrated. Do not add a
  store trait, connection pool, query helper or builder, or depend on the
  application.
- A mistake here can overwrite someone's data in every store. Keep the lock
  before the version read, and every check before the first write. Put a new
  contract test with any change to them, and check that it fails without it.
- Do not add an option unless two stores need different behaviour.
