# OSRS Wiki retrieval evaluation dataset

A small, versioned benchmark for comparing future keyword and semantic retrieval over OSRS Wiki sections. It measures **retrieval** only: whether the right article sections come back, how much text comes back and how fast. It does not measure whether a model's final advice is correct (see [Limitations](#limitations)).

No retrieval engine, index or Wiki download exists yet, so this directory holds the dataset, its format and the evaluation procedure, and no results.

## Files

| File | Purpose |
| --- | --- |
| `dataset.v1.json` | Queries, relevance judgements and the page records they refer to |
| `README.md` | This document: format, metrics, procedure, limitations |
| `../../src/eval.rs` | Dataset types and format validation |
| `../../tests/eval_dataset.rs` | Offline checks for the committed benchmark, run by `scripts/check.sh` |

Dataset content is original: query wording is written for this project, and the references are page titles, section heading names and revision identifiers. No Wiki prose is copied, which keeps the file clear of share-alike questions (see [issue #6](https://github.com/whcas/OSRS-MCP/issues/6) on Wiki acquisition and licensing). No personal data or account exports are included.

## Format (`format_version` 1)

Top-level fields:

| Field | Meaning |
| --- | --- |
| `format_version` | Integer. Changes only for breaking format changes |
| `dataset_id`, `dataset_version` | Identity of the benchmark, and a semantic version for its content |
| `created` | Creation date (`YYYY-MM-DD`) |
| `source` | Site, observation date, method used to check references, and a licence note |
| `modes` | The game modes a query can concern (see [Modes](#modes)) |
| `grades` | Meaning of relevance grades `1` and `2` |
| `pages` | Page records referred to by judgements |
| `queries` | The benchmark queries |
| `retired_query_ids` | Ids removed from the set, with the reason. A retired id is never reused |

### Page record

| Field | Meaning |
| --- | --- |
| `title` | Canonical page title after redirects, as observed |
| `requested_as` | Redirect source titles that were requested and resolved to this page |
| `oldid`, `last_modified` | Permanent revision id and date, both `null` when not observed |
| `revision_basis` | `footer` if `oldid` and `last_modified` were read from the page footer text, otherwise `not_observed`. Revision ids reported only by a summarising fetch tool are deliberately **not** recorded, because such tools can get them wrong |
| `headings_complete` | `true` if the page's whole heading list was seen; `false` if only part of it was. This describes the page, whereas `references` (below) describes the judged sections only |
| `observed_sections` | Section paths seen on the page |
| `note` | Optional caveat |

A **section path** is heading texts from the top level down, joined by ` > `, for example `Walkthrough > Preparing for the fight`. A section path names a section by heading text, which can change between revisions; the revision fields say which text was observed. The empty string names the **lead**, the text before the first heading, so a lead can be judged apart from the sections below it; list it in `observed_sections` as `""` when judged.

### Query record

| Field | Meaning |
| --- | --- |
| `id` | Stable identifier `qNNN`; never reused |
| `category` | `exact_name`, `multi_entity`, `game_mechanic`, `quest`, `skilling`, `hardcore_safety` or `money_making` |
| `mode` | `hardcore_worlds`, `hardcore_ironman` or `mode_independent` |
| `query` | The text given to the retrieval system |
| `intent` | Why the query is in the set |
| `references` | Whether the judged pages and sections were seen to exist: `verified`, `partial` or `unverified` |
| `relevance` | How far the grades have been checked: `provisional`, `reviewed`, `ambiguous` or `unresolved` |
| `tags` | Free labels such as `redirect`, `lexical_gap` (the query avoids the page's own words), `cross_page`, `numeric_range`, `exploratory` |
| `judgements` | List of `{page, section, grade}`, with an optional `argument` naming the template argument that holds the evidence (see [Template arguments](#template-arguments)). `section` is a section path, or `null` for the page as a whole |
| `notes` | Required unless `references` is `verified` and `relevance` is `provisional` or `reviewed` |

**Grades:** `2` means the section directly answers the query; `1` means useful supporting context. Anything not listed is treated as not relevant. A query's judgements never overlap: no two judgements on one page may name the same section, a section and its ancestor, or a whole page and any of its sections. This keeps a single result from satisfying two judgements.

**Two separate checks.** Existence and relevance are tracked apart because they have different evidence:

- `references` records whether the page and section **exist**. `verified` means every judged page and section heading was seen in the page's verbatim contents block, even if the page's full heading list was not (`headings_complete: false`); `partial` means some judged headings were only inferred from a tool summary; `unverified` means none could be observed. For pages with `revision_basis: not_observed` (most of them), "verified" says the headings existed on the observation date, not which revision they came from.
- `relevance` records whether the **grades are right**. The original queries (`q002` to `q030`) are `provisional`: they are the author's judgement from page and section titles, and no section text has been read or reviewed by a person. `reviewed` is reserved for a query whose grades a human has checked; the six queries added in 0.2.0 and 0.3.0 (`q031` to `q036`) are the only ones, and the revision the maintainer reviewed is unconfirmed. `ambiguous` means several answers are defensible or the answer lies in pages not checked. `unresolved` means no reference could be established.

Provisional grades are not verified ground truth. Do not describe a score computed from them as a measure of correctness.

**Scoring tiers:**

| `relevance` | `references` | How to report |
| --- | --- | --- |
| `reviewed` | `verified` | Headline figures (only `q031` to `q036` qualify) |
| `reviewed` or `provisional` | `verified` or `partial` | Provisional figures, always labelled provisional and reported separately from reviewed ones |
| `ambiguous` or `unresolved` | any | Excluded from scores; list them separately |

Only the three reviewed queries can produce headline figures; every other score from this dataset is provisional.

Ambiguous and unresolved queries are kept so the gaps stay visible, rather than inventing ground truth.

### Modes

The project targets **Hardcore Worlds**, the fresh-economy, one-life mode. **Hardcore Ironman** is a different, older account mode with a similar name, and a retrieval system must not conflate them. Each query carries a `mode`:

- `hardcore_worlds`: concerns the targeted mode.
- `hardcore_ironman`: included only as explicit contrast or disambiguation (`q003`, `q018`). The test suite requires these queries to be tagged `disambiguation` and to stay a minority.
- `mode_independent`: general game knowledge that applies in any mode.

Report results for the `hardcore_worlds` queries separately, as well as overall, because that subset is the closest to the project's goal. It is small, so treat it as a smoke signal.

### Coverage

31 queries: 4 exact-name, 4 multi-entity, 5 game-mechanic, 4 quest, 3 skilling, 8 Hardcore safety and 3 money-making. By mode: 6 Hardcore Worlds, 2 Hardcore Ironman contrast and 23 mode-independent. By checks: 6 `verified`/`reviewed` (`q031` to `q033` added in 0.2.0 and `q034` to `q036` in 0.3.0, all with maintainer-reviewed expectations), 18 `verified`/`provisional`, 5 `partial`/`provisional`, 1 `ambiguous` (`q023`) and 1 `unresolved` (`q025`, the Hardcore Worlds economy, which has no dedicated section on the Hardcore Worlds page). Several queries deliberately test redirects (`fairy rings`), wording that avoids the page's own terms (`lexical_gap`) and answers spread over more than one page. `retired_query_ids` lists four earlier queries that were replaced by Hardcore Worlds queries to stay near 25.

## Matching rules

A retrieval result is `(page, section path)`, with the page title resolved through redirects to the canonical title in the dataset.

- **Section match:** the result matches a judgement if it is on the same page and its section path equals the judged path or is a descendant of it. A judgement whose `section` is `null` matches any section of that page, including the lead. A judgement whose `section` is `""` matches only results with no heading, and no headed section matches it.
- **Whole-page judgements.** A judgement whose `section` is `null` is satisfied by any section of that page, so section recall on a query whose grade-2 judgements are all page-level is effectively page recall. Leave such queries out of section-level aggregates and report them at page level only.
- **Page match:** the result is on the same page as the judgement, regardless of section. Use this for engines that return whole pages.
- A result that is an ancestor of the judged section (a larger chunk containing it) counts as a page match only.
- **No double counting.** Judgements in a query never overlap (checked by the tests), so a result matches at most one judgement. A judgement is satisfied once, however many results match it: several chunks from the same section count as one hit for recall. Duplicate results still occupy ranks, so they lower the rank of everything behind them.

## Metrics

Compute each metric over the scored queries and report it per category and per mode as well as overall; label all figures provisional (see [Scoring tiers](#coverage)). Relevant items for a query are its judgements with grade `2`, unless stated.

| Metric | Definition |
| --- | --- |
| Section recall@k (k = 1, 3, 5, 10) | Grade-2 judgements satisfied within the top k results, divided by the number of grade-2 judgements |
| Page recall@k | **Distinct** grade-2 pages seen within the top k results, divided by the number of **distinct** grade-2 pages. A page counts once however many grade-2 sections it has |
| Hit@k | 1 if any grade-2 judgement is satisfied in the top k, else 0 |
| Reciprocal rank | 1 / rank of the first result matching any grade-2 judgement, 0 if none. The mean over queries is MRR |
| nDCG@10 (optional) | Grades 1 and 2 as gains, section-level matching, each judgement counted once at the rank of its first matching result |
| Response size | Characters (and, when available, model tokens) in the text returned for the top k results; report mean and the largest |
| Latency | Wall-clock time per query. Report the median and the 95th percentile, separately for cold start and warm runs, with the measurement machine described |
| Index metadata | Corpus revision or fetch date, index size and build time, recorded once per run |

A single number across all metrics is deliberately not defined; compare engines on quality and cost together.

### Worked examples

Rankings below are invented to show the counting rules.

**Two grade-2 sections on one page (`q009`).** The grade-2 judgements are `Aggressiveness > Mechanics > Aggression range` and `Aggressiveness > Mechanics > Hunt range`. That is 2 section judgements and 1 distinct page. Suppose the top 3 results are:

1. `Aggressiveness > Mechanics > Aggression range`
2. `Aggressiveness > Mechanics > Aggression range` (a second chunk of the same section)
3. `Aggressiveness > Notes`

- Section recall@3 = 1/2 = 0.5. The repeated chunk does not satisfy a second judgement, and `Notes` matches nothing at section level.
- Page recall@3 = 1/1 = 1.0, because the distinct grade-2 page was found once.
- Reciprocal rank = 1/1 = 1.0. Hit@1 = 1.

**Two grade-2 pages (`q004`).** The grade-2 judgements are `Rune crossbow > Comparison between other ranged weapons` and `Armadyl crossbow > Comparison between other ranged weapons`. Suppose the top 3 results are:

1. `Rune crossbow > Comparison between other ranged weapons`
2. `Rune crossbow > Combat stats` (grade 1, not counted for recall)
3. `Armadyl crossbow > Comparison between other ranged weapons`

- Section recall@1 = 1/2 and recall@2 = 1/2 (rank 2 is only grade 1); recall@3 = 2/2 = 1.0.
- Page recall@3 = 2/2 = 1.0; page recall@1 = 1/2.
- Reciprocal rank = 1.0.

**A result that is too coarse.** If an engine returns the whole page `Aggressiveness` as one result for `q009`, it is an ancestor of the judged sections: page recall counts it (1/1) and section recall does not (0/2).

## Coverage-aware evaluation

The real corpus is expected to grow incrementally from manually exported Wiki XML (see [issue #6](https://github.com/whcas/OSRS-MCP/issues/6) and the acquisition investigation in PR #22), so a judged page or section may simply not have been imported yet. A plain recall score would blame the engine for that. Evaluation therefore separates two questions:

- **Corpus coverage:** was the expected page and section actually imported, is a redirect's target present, and is the expected content usable text rather than only unexpanded templates?
- **Ranking quality over available material:** given that the expected material is in the corpus, does the engine rank it well?

This dataset stays the same for every corpus. Availability is **computed by the scorer against a given corpus** and is never stored in the dataset.

### Availability of a judgement

For each judgement, the scorer assigns one state against the corpus under test:

| State | Meaning |
| --- | --- |
| `available` | The page (after redirect resolution) is in the corpus and, for a section judgement, the section path is present with usable text |
| `redirect_target_missing` | The expected title is a known redirect, but its target page was not imported |
| `page_missing` | Neither the page nor a redirect to it was imported |
| `section_missing` | The page was imported but the section path was not found, for example because of a renamed heading or a different revision |
| `template_only` | The section exists, but its substance sits in unexpanded templates or dynamically generated tables that are not searchable text |
| `template_arguments` | The section is only template calls, but the named argument the judgement cites holds at least five words of its own text outside nested templates (see [Template arguments](#template-arguments)). Scored as available; reported apart so the credit stays visible |
| `unknown` | Availability cannot be determined (for example, the corpus carries no record of what was requested) |

Rules:

1. **Never drop an unavailable judgement silently**, and never count one as a ranking success. It stays in the denominator of every end-to-end figure.
2. **Report three views side by side:**
   - *Coverage:* grade-2 judgements that are `available`, divided by all grade-2 judgements, with a count for each unavailable state.
   - *Conditional* recall@k, hit@k and MRR: computed over `available` grade-2 judgements only. A query with none available is left out of conditional figures and is counted in coverage.
   - *End-to-end* recall@k, hit@k and MRR: computed over all grade-2 judgements, with unavailable ones counted as not satisfied and marked as caused by coverage, not ranking.
3. **Report title resolution separately.** For queries that test names and redirects (category `exact_name`, tag `redirect`), report whether the title resolves to the canonical page, resolves only to a redirect with a missing target, or does not resolve. This is distinct from section results and from page-level deduplication, which follow the matching rules above.
4. **Keep section and page levels apart.** A page can be available while one of its judged sections is not.
5. **Produce a missing-material report:** two separate parts, with no Wiki text.
   - *Missing pages:* the deduplicated titles behind every `redirect_target_missing` and `page_missing` state, plus any specific missing template or page that a `template_only` section depends on and that is known to be relevant. One title per line, paste-ready for a human. It may feed the demand-driven request list in the application, but the scorer only reports: it never fetches anything, never changes the queue, and never queues outgoing links recursively.
   - *Unsupported or unresolved content:* `template_only` sections whose page is already imported are listed separately, by page and section, as a rendering or expansion limitation. Re-exporting an article that is already in the corpus does not fix this, so these entries are not request titles.
6. **Keep provisional labels.** Coverage figures count grade-2 judgements, whose grades are provisional for every query except `q031` to `q036` (see above), so every coverage, conditional and end-to-end figure is labelled provisional unless it covers only reviewed queries. Report the reviewed and provisional tiers separately.
7. **Say what the corpus is.** Every run records whether the corpus is `real` or `synthetic`. A synthetic corpus needs its own ground truth and must not reuse these references. Real-corpus scoring is opt-in and subject to the permissions that apply to using Wiki content; nothing here acquires pages automatically or sends excerpts to hosted models.

### Coverage worked examples

Rankings and corpora below are invented to show the counting rules.

**Redirect target missing (`q009`).** The corpus has a redirect from `Aggression` but not its target page `Aggressiveness`. Both grade-2 judgements are `redirect_target_missing`. Coverage is 0/2. The query is left out of conditional recall. End-to-end recall@k is 0 for every k, and it is reported as a coverage gap, not a ranking failure. `Aggressiveness` appears in the missing-material report.

**One page missing (`q004`).** The corpus has `Rune crossbow` but not `Armadyl crossbow`. Coverage is 1/2. If the engine returns `Rune crossbow > Comparison between other ranged weapons` at rank 1, conditional recall@3 is 1/1 = 1.0 and end-to-end recall@3 is 1/2 = 0.5. The gap between the two figures is the cost of missing material, not of ranking.

**Template-only section.** A judged section exists, but its content is only a template call. It is `template_only`, so it counts against coverage even though the page was found. It goes in the unsupported-content part of the report as a limitation of the imported article. A title is added to the missing-pages part only when the specific template or page it depends on is known and not yet imported.

### Template arguments

An infobox such as `{{Quest details|requirements = ...}}` is a template call, yet its named arguments can hold sentences that search sees as written. A readable argument is not evidence by itself: the same infobox can hold a readable `description` beside a `reward` that is a nested template's output. So the scorer credits a template-only section only for the argument a judgement names, with no template expansion:

- **Named, readable argument (`template_arguments`).** The judgement carries `"argument": "<name>"` and the section, or one of its subsections, has a `|name = value` argument of that name with at least five words of its own text. Words inside nested templates do not count (a `{{SCP|Farming|49}}` is not a word), a link counts by its label, comments do not count, and a bare URL, the value of a media field (`image`, `file`, `sound`, `icon`, `link` and similar, with or without a trailing number) or a value that starts with `File:` or `Image:` is metadata however many words it spells; a sentence that merely ends in a file name is still text. The section is scored as available, which puts the judgement in the conditional denominator. A hit satisfies it only when the returned text itself carries the named readable argument, so a hit on a sibling chunk or subsection with only generated values is a miss.
- **Everything else (`template_only`).** A judgement with no `argument`, a named argument that is absent or unreadable (a generated `reward = {{Quest reward table|...}}` has no words of its own), and every other template-only section: positional arguments (page names, titles, numbers that a template looks up), short named values such as names, dates and quantities, and calls with no arguments. These stay in the end-to-end denominator and cannot be credited.

`argument` is optional, needs a `section`, and holds one plain argument name of at most 40 bytes (no `=`, `|`, braces, brackets, angle brackets or line breaks). It is ignored when the section has prose of its own, which is already available. The name is matched exactly, as the wikitext spells it. The marker names where the evidence sits, not what it says: it does not check that the argument contains the particular fact, so the reviewer who adds it reads the argument first.

The threshold of five words is a judgement call: on a real 334-page snapshot four words already admitted name-like arguments (a `mobname` of four words, sound-file names), while higher thresholds start removing note-like arguments. It applies only to the argument a judgement names. A section takes the arguments of its own chunks and of its subsections' chunks.

Effect on reports: `available` counts both prose and readable-argument sections, the coverage line shows how many of the available are template arguments, and `template_only` keeps listing only the sections that are bare calls. A judgement that moves from `template_only` to `template_arguments` enters the conditional denominator and can be matched; the end-to-end denominator is unchanged.

## Evaluation procedure

1. Build or load the engine's index from a corpus whose kind (`real` or `synthetic`) and import date are recorded. Do not use the benchmark pages to tune the engine and then report the same queries as the result; keep a held-out split if tuning begins.
2. Resolve each query's `query` text through the engine's public retrieval entry point, with a fixed result limit (use 10).
3. Write a run file (below), including timing.
4. Score with the rules above. Assign an availability state to each judgement first, and report coverage, conditional and end-to-end figures together. Exclude `ambiguous` and `unresolved` queries, list them separately, and label every figure provisional unless it covers only queries with `relevance: reviewed`.
5. Record the engine version, the corpus date, the dataset version and the machine.

Because the Wiki changes with game updates, a judged section may be renamed or removed. A section that is absent from the corpus is reported as `section_missing`, not as a ranking failure. If it was renamed, update the dataset (new `dataset_version`) and keep the old query id's meaning unchanged.

### Run file (proposed, not yet consumed by any code)

```json
{
  "dataset_version": "0.1.0",
  "engine": "name and version",
  "corpus": { "kind": "real or synthetic", "id": "identifier", "imported_at": "date" },
  "results": [
    {
      "query_id": "q001",
      "latency_ms": 12.3,
      "hits": [
        { "page": "Abyssal whip", "section": null, "text_chars": 480 }
      ]
    }
  ]
}
```

`hits` are in rank order. Availability states are not part of the run file: the scorer derives them from the corpus and reports them. This shape may change when the first engine and scorer exist (tracked in #37); any change is recorded here.

## How future implementations use the dataset

- `osrs_mcp::eval::Dataset::parse` validates the dataset. `osrs_mcp::eval::scorer::score_query` scores ranked hits for one query from explicit corpus observations and a rank cutoff. It reports judgement availability, revision mismatches, separate page and section recall, hit rate and reciprocal rank for both denominators, and section nDCG where it applies.
- `osrs_mcp::eval::run::run` is the offline runner core. For a database and one of its sources it observes which judged pages and sections were imported (including template-only sections and alternative titles), searches every scorable query once with the strict-AND keyword search, maps hits onto the dataset's titles and scores them at cutoffs 1, 3, 5 and 10 (those that fit within k) and at k. Queries excluded as ambiguous or unresolved are not searched; a query whose text has no searchable word is scored as a miss and listed. `osrs_mcp::eval::summary::summarise` then aggregates by tier (provisional and reviewed never mixed), then overall, per category and per mode: page and section means under both denominators, coverage by state, response size, latency (median and 95th percentile of single warm-process searches) and title resolution; `missing_pages` and `template_only_sections` give the two parts of the missing-material report.
- The first keyword engine is run against the dataset to set a baseline. Semantic retrieval or other additions are justified only if they improve the metrics that matter at acceptable cost, as the README principle says.
- Tests that depend on the Wiki must use synthetic fixtures and not this dataset's references, so unit tests stay offline and independent of the live site.

## Running the evaluation

`osrs-mcp wiki eval --dataset <PATH> --corpus-kind <real|synthetic> --db <PATH> [--k N] [--site NAME] [--missing-titles]` runs the dataset against a database you built with `wiki import`. It is offline, read-only and opt-in: nothing runs it automatically, CI uses only the synthetic tests, and it needs a corpus you supplied yourself. It never fetches pages, queues requests, calls a hosted model or writes a file; the database is opened read-only.

- `--corpus-kind` is required and recorded in the output, so a report always says whether it describes real or invented pages. Do not use `real` for a synthetic corpus: the dataset's references describe the real Wiki.
- `--k` (default 10, at most 50) is how many hits are kept per query. Figures are also given at cutoffs 1, 3, 5 and 10 where they fit.
- `--site` chooses a source when the database holds several.
- `--missing-titles` prints only the paste-ready list of titles to consider exporting (essential judgements whose page or redirect target was not imported), one per line, and nothing else.
- Output is plain text on stdout, with coverage by state, both denominators, response size, latency, title resolution, the template-only sections and one line per query. Exit code 1 means the evaluation could not run (missing database or dataset, unreadable file); 2 means incorrect arguments.

Latency is one pass in one process, so it is not split into cold and warm runs, and it measures the search call only. Results depend on the database: BM25 statistics are corpus-wide, so figures from different corpora are not comparable.

## Extending the dataset

- Add queries with a new `qNNN` id; do not renumber or repurpose ids. Increase `dataset_version` (minor for additions, major when existing meanings change).
- Record every judged page in `pages` with the title observed after redirects, and every judged section in `observed_sections`. If a section cannot be observed, set the query's `references` to `partial` or `unverified` (and `relevance` to `unresolved` if no reference exists) and explain why in `notes`. Grades start as `provisional`; use `reviewed` only after a person has read the section text.
- Keep text short and original. Do not paste Wiki text into any field. The structural test rejects strings longer than 500 characters, but a length bound cannot show that a short string is not copied text, so a reviewer confirms originality by reading the diff.
- Check references from manually supplied exports (where the licensing gate in [issue #6](https://github.com/whcas/OSRS-MCP/issues/6) allows it) or by a person reading the page. Do not fetch Wiki pages with scripts or tools, and do not contact the operator, in line with the human-only acquisition policy in the [investigation](../../docs/investigations/wiki-acquisition.md).
- The 15 to 35 query range checked by the test describes the 0.1.0 to 0.3.0 benchmarks. It is not a limit of the format; larger datasets are fine, and the dataset-specific scope checks stay separate from format validation and scoring.

## Limitations

- **Retrieval, not answers.** A system can retrieve the right section and still give bad advice, or retrieve nothing relevant and answer from memory. Answer quality needs a separate evaluation with human or model grading, which is out of scope here.
- **Small and hand-built.** 31 queries, written by one author, cover a narrow slice of the Wiki. Differences between engines on a few queries are noise. Treat results as a smoke signal, not a ranking with statistical weight.
- **Most grades are provisional.** The 25 original queries' grades come from page and section titles. No section text was read or human-reviewed for them, so a high score may reflect the author's title-based guesses. Only `q031` to `q036` were reviewed by the maintainer, against revisions that are unconfirmed, so even those are one person's judgement on six queries. Some page headings were also observed only partially (see `references: partial` and `headings_complete`).
- **Heading text drifts.** Section identity is heading text, which edits can change. Revision fields help but cover only some pages (`oldid` is `null` for several).
- **Observed through a model-assisted fetch tool**, not by reading raw pages in a browser; re-verify before relying on any single reference.
- **Relevance is not safety.** Grades measure whether a section is relevant to a query. Some relevant sections describe risky options (for example `q017` lists a Wilderness course as grade 2). Nothing here implies that retrieval should rank safe options first; advice on risk belongs to the advisor and the account's constraints.
- **Coverage depends on manual selection.** Real-corpus results reflect which pages a human exported, and unexpanded templates and generated tables can hide content. `q032` was the known case: its primary target is a section made of one infobox call. The scorer used to treat it as template-only and could not credit it even though search returns the passage containing the answer; the judgement now names its `requirements` argument and is credited while that argument holds readable text (see [Template arguments](#template-arguments)), while generated text still is not. That is why coverage is reported next to ranking quality, and a high conditional score with low coverage says little about the advisor as a whole.
- **Time-sensitive content.** Game updates change both pages and the right answers (for example, rates, requirements and prices).
- **No Hardcore Worlds economy reference.** The Hardcore Worlds page has no heading devoted to the economy, and no other page was identified (`q025`), so that area cannot be scored from the Wiki.
- **Small mode-specific subset.** Only five queries concern Hardcore Worlds, and their grades rest on section titles. The Hardcore Worlds page is recent and may change quickly.
