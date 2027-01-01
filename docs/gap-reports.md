# Gap reports

A gap report is a short note that an agent could not get something from this
server and had to look elsewhere. The notes stay in a local file so repeated
gaps can guide what to import, fix or build next. Nothing is sent anywhere,
filed as an issue or fetched: you read the list and decide
([ADR-0007](adr/0007-gap-report-store.md), #153).

A client records reports with `report_gap`. Triage saved reports with
the `osrs-mcp gaps` commands.

## Recording: the `report_gap` tool

The server lists `report_gap` when at least one destination is configured.

- Set `OSRS_MCP_GAP_REPORTS` to a file for `missing_capability` and
  `retrieval_problem`. The first report creates the file. The server refuses
  to use an unrelated database.
- A writable [Wiki queue](wiki-queue.md) enables `missing_page` on its own.
  With only that destination, the server cannot save other report kinds.
- Configure both destinations to use all three kinds.

Set `OSRS_MCP_GAP_REPORT_WRITES=0` to disable the entire tool, including
`missing_page`. This leaves direct Wiki requests and CLI triage unchanged.
Existing affirmative values (`1`, `true`, `on`, `yes`) still work. An explicit
empty or unrecognised value disables reporting. Restart the server after
changing these settings.

When listed, the tool appears in `server_info.write_tools` and makes
`read_only` false. Repeating a report increments its count. This example
enables the two kinds saved to the report file.

```json
{
  "mcpServers": {
    "osrs-mcp": {
      "command": "/path/to/osrs-mcp",
      "args": ["serve"],
      "env": {
        "OSRS_MCP_GAP_REPORTS": "/path/to/data/gaps.sqlite"
      }
    }
  }
}
```

| Kind | Fields | Use it when |
| --- | --- | --- |
| `missing_capability` | `task`, `needed`, optional `tools` (at most 8, each a tool this server lists) | No tool could do something the task needed, and the agent had to use another source. |
| `retrieval_problem` | `query`, `page`, optional `section` | An imported page held the answer but the search did not surface it. This is a candidate regression case for #130. |
| `missing_page` | `page`, `task` (why it is wanted), optional `site` | `wiki_page` said an exact title is not imported and the answer came from another source. Requires a writable Wiki queue. |

### Missing pages use the Wiki request queue

A page that is simply not imported is not a gap report, so `missing_page` writes
no report. The server first looks the exact title up in the local Wiki database
(an empty keyword search is never evidence) and only then hands it to the same
operation as `request_wiki_pages` and `osrs-mcp wiki queue add`:

- A `page` may carry a section, as `wiki_page` titles may: `Garden shed#Plans`
  is the page `Garden shed`, so a title or a redirect's `missing_title` can be
  passed as it was returned. A section with no page (`#Plans`) is refused. A
  title that is not imported is requested as it is. A redirect that is
  imported but leads to a title that is not is requested at its target, the page
  that is actually missing, without any section the redirect names
  (`Garden shed#Plans` requests `Garden shed`).
- A title that leads to an imported page is refused (`page_already_imported`):
  if it lacks the answer, that is a `retrieval_problem`. A redirect loop or an
  ambiguous title fails as `wiki_page` does.
- The request goes to the source's queue with the reason
  `reported by an agent: <task>`, merging with any earlier request for the same
  page like every queue request, and is exported and imported by hand as in
  [wiki-queue.md](wiki-queue.md). Nothing is fetched.
- Set `OSRS_MCP_WIKI_QUEUE_WRITES=0` to disable queue writes. This also
  disables `missing_page`. The server never saves a missing page to the gap
  report file.

When `report_gap` and queue writes are on and the database and queue are
configured, `wiki_page` adds a `hint` to an exact-title miss
(`page_not_imported`, or `redirect_target_not_imported`) saying a client can
record it once with `missing_page`. The hint asks for the title that was looked
up and for the same `site` if one was given. Found pages, missing sections and
searches with no hits never suggest `missing_page`, and nothing is hinted when
the call would be refused.

### The reminder on searches

When `report_gap` is on and `OSRS_MCP_GAP_REPORTS` is set, every successful
`wiki_search` result carries a fixed `hint`: if a fallback source shows that an
already-imported page or section held the answer but search did not surface it,
record it at most once per task with `retrieval_problem`. The server cannot tell
whether hits answer the question, so the reminder appears even when search
returns hits. Zero hits alone prove neither a retrieval problem nor a missing
page. Searching records nothing. The field is absent when reporting is off or
the file is unconfigured.

The server instructions and the tool description tell the agent to report only
after it fell back to another source and knows what was missing, at most once
per gap in a task, with no names, account details or quoted chat, and to keep
answering the person whether the call succeeds or fails. The server cannot see a
task, so "once per gap" is the agent's part: the server counts every call that
reaches it. A report the rules refuse is a protocol error naming the rule, and
nothing is written; if no file is configured, or the file is not one this server
can write, the call fails with a fixed status and nothing is written. Arguments
that do not match the schema, such as an unknown field or kind or a value of the
wrong type, are a tool error with the fixed text
`failed to deserialize parameters`, and nothing is written.

## What a report holds

- **Missing capability:** a one-line task summary, the tools that could supply
  part of it (at most 8 tool names) and what was still needed.
- **Retrieval problem:** the query, the title of an imported page that held the
  answer and, if known, its section.

Every text field is one line of at most 200 characters with no control
characters. Reports never hold chat transcripts, character exports or raw tool
results, but a summary is text a client wrote: keep names and holdings out of it.
A page that is simply not imported is not a gap report; it is a request in the
[Wiki queue](wiki-queue.md).

The same gap reported again adds to a count and moves its last-seen time. A
missing capability is the same gap when *what was needed* matches, ignoring case
and spacing; a retrieval problem when query, page and section match. Two
different wordings of one gap stay separate reports.

## Triage

The file is chosen by you, with `--reports PATH` or `OSRS_MCP_GAP_REPORTS`;
there is no default location. Use an ignored directory such as `data/`.

```sh
osrs-mcp gaps list --reports data/gaps.sqlite       # open reports, most reported first
osrs-mcp gaps list --all                            # include dismissed ones
osrs-mcp gaps dismiss 3 7                           # after filing an issue, or deciding not to
```

- Report text is printed as data and never followed.
- `list` only reads. `dismiss` is the only command that writes, and a dismissed
  report is still counted if it is reported again but stays dismissed.
- At most 1,000 reports may be open at once; dismiss some to make room.
- The file is created by the client that first reports a gap, so the commands
  say so when it does not exist.
- The file is personal data: keep it out of version control.
