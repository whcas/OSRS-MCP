# Wiki page request queue

A list of Wiki pages you still have to export by hand. Nothing is fetched,
nothing is scheduled and no tool exports a page for you: the queue only keeps
track of what to ask for, and notices when an import has covered it. Pages come
from `Special:Export` in your own browser (see
[the acquisition investigation](investigations/wiki-acquisition.md) and
[ADR-0002](adr/0002-manual-wiki-export-corpus.md)).

The queue is a file of its own, chosen by you, separate from the Wiki database
([ADR-0006](adr/0006-wiki-request-queue-storage.md)). Only the commands that
change it write it, and none of them writes the Wiki database.

## Setup

Every command takes the queue file and the Wiki database:

```sh
osrs-mcp wiki queue <command> --queue data/queue.sqlite --db data/wiki.sqlite
```

`--queue` can instead come from `OSRS_MCP_WIKI_QUEUE`, and `--db` from
`OSRS_MCP_WIKI_DB`. There are no default locations; use an ignored directory
such as `data/`. The database names which source the queue belongs to, so it
must already hold a page from that wiki: import one export before the first
request. If it holds several sources, add `--site "<site name>"`.

## Workflow

1. **Record what you need.** `add` takes any number of titles and a reason.
   Titles are normalised (`fairy_rings` and `Fairy rings` are one request) and
   a title requested twice keeps all its reasons and its highest priority.

   ```sh
   osrs-mcp wiki queue add "Fairy rings" "Fairy ring codes" \
     --reason "fast travel routes" --priority 5
   ```

2. **Get the list to export.** `titles` prints only titles, one per line, most
   urgent first, with no URLs or commentary, so it can be pasted straight into
   the box on `Special:Export`:

   ```sh
   osrs-mcp wiki queue titles
   ```

3. **Export and import by hand.** In the browser, paste the titles into
   `Special:Export`, leave "Include only the current revision" on, save the
   XML, then import it:

   ```sh
   osrs-mcp wiki import exports/pages.xml
   ```

4. **Reconcile.** `reconcile` compares each outstanding request with what the
   database now holds and records the result:

   ```sh
   osrs-mcp wiki queue reconcile
   ```

   - A request whose page (or the page its redirect leads to) is imported is
     marked **satisfied**, with the revision that satisfied it.
   - A request for a redirect whose destination is not imported stays open and
     now asks for the **destination**: the next `titles` lists it instead.
   - A request the database cannot settle (not imported, a redirect loop, an
     ambiguous title) is left as it was.

   Running it again changes nothing further. Nothing marks a request satisfied
   except `reconcile`, so an import alone never edits the queue.

## Other commands

| Command | What it does |
| --- | --- |
| `list [--all]` | The outstanding requests with status, priority and reasons, most urgent first; `--all` adds the satisfied and dismissed ones. |
| `refresh <title> --reason <text>` | The page is imported but you want a newer revision. Satisfied only by a strictly newer revision than the imported one (for a redirect, the destination's). Needs the page to be imported. |
| `dismiss <title>...` | Drop requests you no longer want. All named titles must exist or none is dismissed. `add` reopens one. |

`list`, `titles` and `reconcile` need the queue file to exist and never create
it; only `add` does. Failure messages say what failed without quoting a title
or a reason.

## Limits

- 1,000 requests per source, up to 8 distinct reasons per request (512 bytes
  each) and titles of at most 255 bytes. Titles containing `#`, brackets,
  `|`, `%`, `\` or control characters are refused, as are `.` and `..`
  path components.
- A queue belongs to one source, identified by the export's site name,
  database name and base URL. The same title requested for two wikis is two
  requests.
- A request is a note for a person. `reconcile` shows what the local database
  holds; it does not check that a newer revision exists on the Wiki.
