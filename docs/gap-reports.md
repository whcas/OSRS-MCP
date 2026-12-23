# Gap reports

A gap report is a short note that an agent could not get something from this
server and had to look elsewhere. The notes stay in a local file so repeated
gaps can guide what to import, fix or build next. Nothing is sent anywhere,
filed as an issue or fetched: you read the list and decide
([ADR-0007](adr/0007-gap-report-store.md), #153).

This part covers the local file and the commands that triage it. Clients cannot
record reports yet; a later change adds an opt-in tool for that.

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
