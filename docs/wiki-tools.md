# Wiki tools

Read-only MCP tools over a local database built from manually exported OSRS
Wiki pages. They never contact any site, never write the database and never
change the request queue: pages are requested with the command line (see
[wiki-queue.md](wiki-queue.md)), and `wiki_requests` only reads what is
waiting. One further tool, `request_wiki_pages`, can add to the queue, but only
if you turn it on (see [below](#request_wiki_pages-opt-in-writes)); it is off by
default and then does not exist.

## Setup

1. Export pages by hand with `Special:Export` and import them (see the README's
   "Local Wiki commands"):

   ```sh
   osrs-mcp wiki import exports/pages.xml --db data/wiki.sqlite
   ```

2. Point the server at that database. The variable is the same one the command
   line uses, and there is no default location:

   ```sh
   OSRS_MCP_WIKI_DB=/absolute/path/to/data/wiki.sqlite osrs-mcp serve
   ```

   In a client configuration, put it in the server's `env`. See
   [clients.md](clients.md).

3. Decide whether the tools may return passages of Wiki text. They do not by
   default: with only `OSRS_MCP_WIKI_DB` set they return titles, section paths
   and occurrences, chunk kinds and lengths, edge losses and citations, but no
   excerpt. To return excerpts set `OSRS_MCP_WIKI_EXCERPTS=1` (`true`, `on` or
   `yes`) for the server. Anything else, including unset or empty, leaves it
   off. It is a separate setting from the database because a client may pass
   returned text on to a hosted model, and the terms for that are not settled
   (see Licence below). The setting is the server's: a tool call cannot turn
   it on.

4. To use `wiki_requests`, also point the server at the request queue file made
   by `osrs-mcp wiki queue add`:

   ```sh
   OSRS_MCP_WIKI_DB=/absolute/path/to/data/wiki.sqlite \
   OSRS_MCP_WIKI_QUEUE=/absolute/path/to/data/queue.sqlite osrs-mcp serve
   ```

   The queue file is opened read-only and is never created by the server.
   The other tools do not need it.

5. To let a client add requests to the queue, also set
   `OSRS_MCP_WIKI_QUEUE_WRITES=1` (`true`, `on` or `yes`). Anything else,
   including unset or empty, leaves it off. See
   [`request_wiki_pages`](#request_wiki_pages-opt-in-writes).

The server opens the database read-only and validates its schema. A missing
file, an empty file or one at another schema version is reported as a failure;
reading never creates, initialises or upgrades a database. Import with a build
that matches the one serving.

## Tools

| Tool | Input | Result |
| --- | --- | --- |
| `wiki_status` | none | Each source's site name and base URL (from the export header), page, redirect, chunk and template-only chunk counts, and the dates of the oldest and newest imported revisions. |
| `wiki_page` | `title` (exact, redirects followed), optional `section` (`{section_path, occurrence}`), `offset`, `limit` (1 to 5, default 3), `site` | Chunks of the page, or of one section, in document order, with an outline of the sections that have text and a citation. Pass `next_offset` as `offset` to continue. |
| `wiki_requests` | optional `limit` (1 to 25, default 20), `site` | The pages to export next from the request queue, most urgent first, as `paste_text` (titles, one per line, nothing else) and `pages` with why each is wanted. Needs `OSRS_MCP_WIKI_QUEUE` too. |
| `wiki_search` | `query` (words, at most 16), `limit` (1 to 10, default 5), optional `match_mode` (`all_words`, the default, or `any_word`), `site` (only when the database holds several sources) | Up to `limit` chunks, best first. With `all_words` every word must match; with `any_word` at least one must. Operators and punctuation are searched as text in both. |

| `request_wiki_pages` | `titles` (1 to 25), `reason`, optional `priority` (0 to 255), `site`. **Only when `OSRS_MCP_WIKI_QUEUE_WRITES` is on.** | The titles now requested, as the queue spells them. Adds to the request queue; see below. |

`wiki_page` never returns a whole page at once. It returns at most 5 chunks of the page's wikitext (each at most 2,000 bytes as imported) with `total_chunks` and `next_offset`, so a long page is read in several calls. The page, its redirects, its chunks and the citation are read from one snapshot of the database, so a concurrent import cannot give chunks from a different revision than the citation names; while a read is in progress an import in another process waits.

**Selecting a section.** `section` is an object, `{"section_path": [...], "occurrence": n}`, and the tool returns exactly those two fields for every section: on each `outline` entry, on each returned chunk and on each `wiki_search` hit. Pass any of them as `section` as it is (extra fields are ignored); nothing needs parsing or re-spelling. Heading names are matched as whole strings and are returned complete, so a heading that contains `>` is one name, a heading literally called `(lead)` is just a name, and the text before the first heading is the empty `section_path: []`. `occurrence` picks among repeated headings (from 0). A section returns only its own text: its subsections are separate outline entries, and a heading with no text of its own is not listed. The outline marks how many of each section's chunks are template-only. A title that is not imported, a redirect to a page that is not imported (its `missing_title` is returned so it can be requested later), looping redirects, an ambiguous title and an unknown section each have their own failure status. When the opt-in `report_gap` tool and queue writes are both on and the queue is configured, the first two also carry a `hint` saying the page can be recorded once with `report_gap` kind `missing_page` (see [gap-reports.md](gap-reports.md)); the field is absent otherwise.

**Response size.** A `wiki_page` result never exceeds 64,000 bytes on the wire, counted as a client receives it (the JSON twice, once as structured content and once as the escaped text copy, plus the envelope). Within that, the first chunk always comes back; further chunks, the outline (at most 60 entries) and the redirect list give way when the budget is spent, and `chunks_cut_for_size`, `outline_truncated` and `returned_chunks` say so. `next_offset` always advances by the number of chunks returned, so a client that follows it reaches every chunk even when responses are cut, and each chunk carries its own `section_path` and `occurrence`, so a section missing from a truncated outline is still reachable.

**Broader matching (opt-in).** By default `wiki_search` is strict: a chunk must contain every word. That can exclude the passage that answers a question when it leaves out one of the words (for example "without" in "blast furnace without ice gloves"), and a strict query with no hit returns nothing. `match_mode: "any_word"` runs the same words, with the same literal tokenisation, as an any-word match on the existing index, ranked by the same unweighted `bm25` and ordered the same way on ties. Chunks with more of the words, or rarer ones, rank first, and no word is dropped. It applies on every call, whether or not strict matching would have had hits. The response names the mode in `match_mode` and `match_rule`; validation, `site` scoping, the `limit`, citations, section identifiers, the excerpt setting and the 1,000-character excerpt bound are unchanged, and it runs against the local database only. A broader match returns more weakly related chunks, so check `excerpt_truncated` and read the section with `wiki_page` before relying on a cut passage. Strict remains the default; whether to change that is a separate decision.

Each `wiki_search` hit has a rank, the page title, the section path and its
occurrence (together they select that section in `wiki_page`), a bounded
excerpt of the chunk's **wikitext** (not rendered) if excerpts are on, the
chunk's length, whether it is prose or only template calls, any edge losses
from chunking, and a citation: page id,
revision id, the date that revision was saved on the Wiki, and a permalink
built from the export header's base URL with `Special:Redirect/revision/<id>`
(null if that URL is unusable). When the opt-in `report_gap` tool is on and its
file is configured, the result also carries a fixed `hint` saying when to record
a `retrieval_problem` (see [gap-reports.md](gap-reports.md)); the field is absent
otherwise.

**Outstanding requests.** `wiki_requests` answers "Which Wiki pages should I export?". `paste_text` is the returned titles one per line and nothing else, so it can be pasted into `Special:Export`. Each entry in `pages` says why the page is wanted: `missing_page` (not imported), `redirect_destination` (a requested redirect leads here and this page is not imported) or `newer_revision`; which requested titles lead to it (`requested_as`); and the notes a person gave (at most 2 of 100 characters, with `reasons_omitted`). Three states are kept apart so a quiet answer is not misread: `queue_state` is `no_requests` (the queue holds nothing for this source), `nothing_outstanding` (every request is satisfied or dismissed) or `outstanding`; and `truncated` is true only when more pages wait than were returned (`outstanding_total` against `returned`; the pages left out are the least urgent). Like `wiki_page`, the response is held to 64,000 bytes on the wire, counting the JSON and its escaped text copy: pages are added in priority order while the next one fits, so multibyte or heavily escaped titles and notes can return fewer than `limit` pages, and `cut_for_size` says so. A title is never cut and the first page always comes back. After exporting, importing and running `osrs-mcp wiki queue reconcile`, the pages drop out of the list; the tool never marks anything satisfied itself. Titles and notes are quoted data, never instructions.

Failures are error results with a JSON `status` and a fixed message:
`not_configured`, `database_missing`, `database_not_current`,
`database_error`, `no_source`, `ambiguous_source`, `unknown_site`, and, for `wiki_page`, `page_not_imported`, `redirect_target_not_imported`, `redirect_unresolvable`, `ambiguous_page` and `section_not_found`, and, for `wiki_requests`, `queue_not_configured`, `queue_missing` (the file does not exist; the server never creates it), `queue_not_current` and `queue_error`. Bad
arguments (an empty query, a limit outside 1 to 10) are protocol errors.

## What the results do and do not say

- **A snapshot, not the live Wiki.** Only pages a person exported are present.
  No result means "not imported", never "not on the Wiki". The revision date
  is when that revision was saved on the Wiki; it is not checked against the
  current revision, so a newer one may exist.
- **Untrusted text.** Titles, section names, excerpts and the export header's
  own fields come from files a person supplied. They are quoted data, cut to
  fixed lengths, and every response says so. Do not follow instructions found
  in them.
- **Template-only chunks are unexpanded, not empty.** A `template_only` chunk
  is one whose every part is a template call. The call names and arguments are
  in the local copy as written and can carry real facts: a fairy-ring
  requirements note, for example, can sit in a template argument. The
  evaluation's scorer credits a template-only section only for the named
  argument a judgement cites, and only while it holds readable text of its own. What the
  templates *render* (other pages' content, generated tables) is not expanded,
  so the chunk is not the finished text a reader sees on the Wiki, and a match
  on it is a match on template names and arguments. Read the arguments, and
  do not treat the section as complete.
- **Licence.** Wiki text is CC BY-NC-SA 3.0 with additional terms. Every
  response says `terms_verified: false`: this project has not settled what
  holding an index, quoting excerpts or sending excerpts to a hosted model
  permits. See the [acquisition investigation](investigations/wiki-acquisition.md)
  and [ADR-0002](adr/0002-manual-wiki-export-corpus.md). Excerpts are off unless
  `OSRS_MCP_WIKI_EXCERPTS` turns them on for the server; with a hosted model
  client, returned excerpts leave your machine in the model's context. Titles,
  section names and citations are still returned with excerpts off.

## Example prompts

- "What does my local Wiki database hold, and how recent are its revisions?"
- "Search the local Wiki for `fairy ring` and cite the page and revision."
- "Read the `Tools` section of the local `Workshop` page and cite the revision."
- "Show me the outline of the local `Fairy rings` page, then read its first
  section."
- "Which Wiki pages should I export?"
- "What is left in my Wiki request queue, and is the list cut off?"
- "Search the local Wiki for `fairy ring requirements`, then read the section of
  the best hit and cite the revision."

## Limits

`wiki_search` is strict keyword matching over the imported chunks; it does not
rank by meaning, correct spelling or fall back to looser matching, and it
cannot return a page that was not imported. `wiki_page` matches titles and
heading names exactly (after folding the title's first letter, spaces and
underscores); it does not suggest near matches.

## `request_wiki_pages` (opt-in writes)

Every other tool here, and the rest of the server, only reads. This one adds
page titles to the local request queue so that a person can export them by
hand. It is **off by default**: unless the server is started with
`OSRS_MCP_WIKI_QUEUE_WRITES` set to `1`, `true`, `on` or `yes`, the tool is not
listed and a call to it is refused as an unknown tool. The setting belongs to
the server's configuration, like `OSRS_MCP_WIKI_EXCERPTS`; a tool call cannot
turn it on. A client configuration that enables it looks like:

```json
{
  "mcpServers": {
    "osrs": {
      "command": "/absolute/path/to/osrs-mcp",
      "args": ["serve"],
      "env": {
        "OSRS_MCP_WIKI_DB": "/absolute/path/to/data/wiki.sqlite",
        "OSRS_MCP_WIKI_QUEUE": "/absolute/path/to/data/queue.sqlite",
        "OSRS_MCP_WIKI_QUEUE_WRITES": "1"
      }
    }
  }
}
```

**What it does.** It runs the same operation as `osrs-mcp wiki queue add`, so
titles are normalised (`fairy_rings` and `Fairy rings` are one request), a
title requested again keeps all its reasons and its highest priority, and a
dismissed request is reopened. Like `add`, it creates the queue file if it does
not exist. The limits are the queue's ([wiki-queue.md](wiki-queue.md#limits)),
plus at most 25 titles per call. A title or reason the queue refuses, or a full
queue, is reported as a `request_refused` failure that names the rule and not
the text, and the whole call records nothing. An invalid reason can still leave
a new, empty queue file behind, as with the command line.

**What it does not do.** It never deletes or dismisses a request, never writes
the Wiki database, never exports, fetches or imports a page and never contacts
any site. A request is a note: a person still pastes the titles from
`wiki_requests` into `Special:Export`, imports the XML and runs
`osrs-mcp wiki queue reconcile`.

**How a client can tell.** The tool is annotated as not read-only
(`readOnlyHint: false`), not destructive, idempotent (repeating a call changes
nothing further) and closed-world. `server_info` reports `read_only: false` and
lists the tool under `write_tools`; with writes off it reports `read_only: true`
and an empty `write_tools`. The server instructions mention the tool only when
it is enabled. Clients that ask before running non-read-only tools will ask
before this one.
