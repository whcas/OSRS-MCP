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
     now asks for the **destination**: the next `titles` lists it instead. If
     that destination turns out to be a redirect itself, the request moves on
     to the next missing page, and is satisfied when the chain reaches a page.
   - A request the database cannot settle (not imported, a redirect loop, an
     ambiguous title) is left as it was.

   Running it again changes nothing further. Nothing marks a request satisfied
   except `reconcile`, so an import alone never edits the queue.

## Which request to make

- **`add`: a page you do not have.** Use it for a page that is not imported,
  including a dependency you know is missing: a page the text you are reading
  links to or transcludes, or a redirect destination. Name that page by its
  own title. A redirect you did request is followed for you: once `reconcile`
  finds its destination missing, `titles` lists the destination.
- **`refresh`: a page you have, in an older revision.** Use it when a page is
  imported but you want a newer copy, for example after the Wiki has changed.
  It needs the page to be imported, and it is satisfied only by a strictly
  newer revision, so exporting the same revision again does not settle it.
  `refresh` on a redirect asks for the page the redirect leads to, because
  that is where a newer revision comes from. Exporting or importing only the
  redirect page does not settle it, and `titles` prints the destination. The
  request keeps waiting for that page even if the redirect later moves to
  another one: a newer revision of some other page does not settle it, and only
  a strictly newer import of the page `titles` printed does.

Neither command can tell that an imported page is incomplete. The queue does
not look at page text, so it cannot track template output, transcluded pages or
other content that the local copy lacks (see the limitation below); a request
is satisfied by a page or revision arriving, never by content being complete.

## Asking an MCP client

With `OSRS_MCP_WIKI_DB` and `OSRS_MCP_WIKI_QUEUE` set for the server, a client
can answer "Which Wiki pages should I export?" with the read-only
`wiki_requests` tool ([wiki-tools.md](wiki-tools.md)). It returns the same
titles `titles` prints, at most 25 per call, most urgent first, as paste-ready
text plus why each is wanted, and it tells an empty queue, a finished one and
a cut list apart. It cannot add, dismiss, refresh or reconcile: queue changes
stay explicit commands you run.

If you want a client to be able to record requests itself, you can opt in to
the `request_wiki_pages` tool, which does what `add` does and nothing else
(see [wiki-tools.md](wiki-tools.md#request_wiki_pages-opt-in-writes)). It is
off unless you start the server with `OSRS_MCP_WIKI_QUEUE_WRITES=1`.

## Other commands

| Command | What it does |
| --- | --- |
| `list [--all]` | The outstanding requests with status, priority and reasons, most urgent first; `--all` adds the satisfied and dismissed ones. |
| `refresh <title> --reason <text>` | A newer revision of an imported page; see above. The first request against a corpus may be a refresh and creates the queue file. |
| `dismiss <title>...` | Drop requests you no longer want. All named titles must exist or none is dismissed. `add` reopens one. |

`list`, `titles`, `dismiss` and `reconcile` need the queue file to exist and
never create it; only `add` and `refresh` do (a refresh refused because the
page is not imported creates nothing). Failure messages say what failed
without quoting a title or a reason.

## Limits

- 1,000 requests per source, up to 8 distinct reasons per request (512 bytes
  each) and titles of at most 255 bytes. Titles containing `#`, brackets,
  `|`, `%`, `\` or control characters are refused, as are `.` and `..`
  path components.
- A queue belongs to one source, identified by the export's site name,
  database name and base URL. The same title requested for two wikis is two
  requests.
- **Unexpanded content is not tracked.** Wikitext in the local copy can call
  templates or transclude pages whose rendered output is not there, and the
  Wiki tools say when a chunk is template-only. The queue does not detect or
  record that. If you know which page is missing, `add` that page by title; if
  you only want a newer revision of a page you have, `refresh` it. Requesting
  an imported page again with a reason does not track missing content: it is
  satisfied by the page that is already imported.
- A request is a note for a person. `reconcile` shows what the local database
  holds; it does not check that a newer revision exists on the Wiki.
