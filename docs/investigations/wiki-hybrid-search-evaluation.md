# Evaluation: broader and hybrid Wiki search on MCP excerpts

- Status: Results note. Provisional: most credit labels are LLM-judged, not human-reviewed. No production code or default is changed by this note.
- Date: 2026-12-24
- Related issues: #163 (this evaluation), #162 (broader match mode), #130 (earlier dense and fusion experiments), #37 (retrieval benchmark)

## Summary

Run against the real `wiki_search` tool, the broader any-word mode from #162 answers far more of the evaluation questions than strict search on the 334-page snapshot, and a local BGE plus reciprocal-rank-fusion hybrid answers several more than the broader mode. Both gains held when the corpus was reduced to 100 and 32 pages. The evidence for the trial remains provisional, and neither broader nor hybrid has a measured answer gain on the six reviewed questions.

| Question | Result |
| --- | --- |
| Is broader keyword matching good enough for everyday use? | It is a large improvement over strict: 27 of 44 answerable questions answered in the five visible excerpts, against 6 (21 gains, 0 regressions). It still misses 17, 12 of them ranking misses (the evidence is in the top 20 candidates but not the top five). On the six reviewed questions it answers the same three as strict. |
| Does adding embeddings consistently gain answer evidence in the excerpts the client sees? | Mostly. Hybrid answers 34 of 44 (7 gains, 0 regressions over broader). The gain comes from outside the six reviewed questions, where neither broader nor hybrid answers more than strict. |
| Recommendation | Keep the broader mode opt-in for now; it should not become the default under the pre-set rule (it returns 4.9 times the text per query). Pursue a hybrid trial, with its runtime, model distribution and index lifecycle decided in a separate ADR. |

All figures are measured on one snapshot family with one embedding model. See [Limitations](#limitations).

## Setup

- **Corpus (measured).** S334: 334 pages, 4,736 chunks, 764 template-only chunks and 2,207 chunks longer than 1,000 characters, the primary snapshot. S100 (100 pages, 1,680 chunks) and S32 (32 pages, 838 chunks) are scale checks. No larger manual export exists locally (the other databases are copies of these three), so the issue's "larger snapshot" check could not be done; the scale check goes the other way, to smaller corpora. The corpus text, weights, indexes and raw run outputs stay local and are not in this repository.
- **Methods.** Each returns five chunk hits with no section collapsing, rendered as the MCP renders them (the first 1,000 characters of the chunk).
  - **S, strict:** the real MCP tool at `main` (a8db365).
  - **O, broader:** the real MCP tool with `match_mode: any_word`, #162 at eb823c6c (merged to `main` as 6e107a8, #164). Identical to a Python replica of the same OR query on every query.
  - **H, hybrid:** reciprocal rank fusion (k = 60, equal weights, merged by chunk id, ties by lowest chunk id, depth 20 per leg) of the O list and BGE-base-en-v1.5 dense retrieval (revision a5beb1e3, float32, 512 tokens, the same index recipe as #130). Rendered with the same 1,000-character excerpt rule, proved byte-identical to the MCP on all S and O hits.
  - **Reference rows:** D130c, the original #130 variant D (content-word-filtered lexical leg, one chunk per section); D130, the same fusion without the section collapsing (so it is rendered like S, O and H); and C, dense only.
- **Differences from #130.** Here O and H both keep every query word (as #162 specifies), and nothing is collapsed to one chunk per section. #130's D used the filtered lexical list and collapsed.
- **Gates passed.** The dense index rebuilt bit for bit equal to the saved index for all three snapshots and the saved dense top-20 lists were reproduced. The S, O, filtered and dense pools equal the saved #130 runs. The real MCP (S at `main`, O at #162, and #162's default mode) equals the replica on all 48 queries on all three snapshots (1,538 S and O hits; chunk ids, excerpts and truncation flags identical). #162's default mode equals strict.
- **Queries (no new ones).** 48 reused queries: the reviewed q031 to q036 (headline, n = 6), carried fresh e01 to e15, R r01 to r19, T t01 to t06, and the unanswerable e16, e17, r18 and r19. They cover an exact code (q033), an exclusion (q034), multi-part questions and missing evidence. The decision population on S334 is the 44 answerable questions.
- **Credit rule.** A hit counts only if its visible 1,000 characters supply the fact, and all parts for multi-part questions. Credit is by fact, not by section: a chunk outside the judged section that states the fact in its first 1,000 characters counts, for every method alike.
- **Labels (provisional).** 21 key-quote credits, 208 earlier #130 labels, 1,804 pairs screened out by answer-term patterns written from the frozen answer keys, about 300 hits judged with method and rank hidden, and 354 depth-20 pool chunks screened on S334.
- **Decision rule.** Frozen before any run (see the deviation list below for what changed).

## Results on S334 (44 answerable questions)

| Method | Answered | Reviewed (6) | Fresh (15) | R (17) | T (6) | Mean first rank | Parts supplied / required | Candidate recall@20 | Visible characters per query (48 queries) |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| S strict | 6 | 3 | 3 | 0 | 0 | 1.50 | 7 / 50 | 7 | 783 |
| O broader | 27 | 3 | 11 | 10 | 3 | 2.00 | 31 / 50 | 40 | 3,872 |
| H hybrid | 34 | 3 | 13 | 13 | 5 | 2.15 | 38 / 50 | 44 | 3,771 |
| D130 (reference, uncollapsed) | 36 | 3 | 14 | 14 | 5 | 2.22 | 41 / 50 | 43 | 3,725 |
| D130c (reference, #130 variant D, one chunk per section) | 35 | 3 | 14 | 13 | 5 | 2.20 | 40 / 50 | 42 | 3,723 |
| C dense only (reference) | 32 | 2 | 13 | 13 | 4 | 1.81 | 37 / 50 | 42 | 3,654 |

"Answered" means the question is fully answered by the visible excerpts of the top five. Candidate recall@20 for H by leg: lexical 40, dense 42, fused 44 of 44. Strict returns no hits at all on 32 of the 48 queries. Mean first rank is over the questions each method answers, so it is not comparable between methods that answer different sets.

### Gains and regressions

- **S to O: 21 gains, 0 regressions.** e01, e03, e05, e06, e07, e08, e10, e15, r02, r03, r04, r06, r08, r09, r10, r12, r15, r17, t02, t04, t05. None of the six questions S answers changed rank.
- **O to H: 7 gains, 0 regressions.** The new answers are e04 (rank 3, Farming training > Herb runs > Setup), e14 (5, Hardwood tree run > Equipment and inventory), r05 (5, P2P Cooking training > Levels 1-30: Cooking fish), r07 (2, P2P Crafting training > D'hide bodies), r14 (3, Mark of Grace > Achievement Diary boosts), t01 (4, Zaryte crossbow > Passive effect) and t03 (4, Imp Catcher > Details). Ten questions get an earlier first rank (q031 2 to 1, e01 4 to 2, e05 2 to 1, e06 2 to 1, e07 3 to 1, e10 2 to 1, r04 2 to 1, r08 5 to 1, r10 2 to 1, t02 3 to 2) and five a later one (q034 2 to 4, e03 3 to 4, e08 1 to 2, e13 1 to 4, r09 1 to 2).
- **S to H: 28 gains, 0 regressions.**
- **H against the #130 variant D:** the uncollapsed D130 answers two more than H (e02, r13) and the collapsed D130c, the original #130 variant, one more (35 against 34); both are noise under the pre-set rule (two queries or fewer). Their top five differ from the uncollapsed row on 10 of 48 queries.
- **Reviewed questions (n = 6).** S answers 3 (q031 at rank 2, q033 at rank 1, q034 at rank 2), O answers the same 3 at the same ranks (q034's answer is the Sink (Blast Furnace) page, which says bucket water cools bars without ice gloves), H answers 3 (q031 at rank 1, q033 at rank 1, q034 at rank 4). The reviewed set therefore shows no gain from broader or hybrid over strict. q032, q035 and q036 are answered by no method. Neither O nor H regresses any reviewed question, and H equals O on all six.

### Why the remaining questions are not answered

| Method | Unanswered | (a) Missing evidence | (b) Lost to chunking | (c) Excerpt truncation | (d) Candidate miss | (e) Ranking miss |
| --- | --- | --- | --- | --- | --- | --- |
| S | 38 | 0 | 0 | 1 | 37 | 0 |
| O | 17 | 0 | 0 | 1 | 4 | 12 |
| H | 10 | 0 | 0 | 2 | 0 | 8 |

- **(c) Excerpt truncation:** q032 (Fairytale II - Cure a Queen > Details: a 1,873-character template-only chunk whose skill levels start after character 1,000; it ranks 2 for S and H) and r01 (Learning the Ropes > Walkthrough > Survival Expert: the relevant text starts at about character 1,002). In total, top-five chunks credited with full text but not with the excerpt: S 1, O 1, H 3.
- **(d) Candidate misses for O:** q035, e02, r05, r11. The dense leg recovered all four into the depth-20 pool (hybrid has no candidate misses at depth 20), but only r05 became a top-five answer; q035, e02 and r11 are ranking misses for H.
- **(e) Ranking misses for H:** q035, q036, e02, e09, r11, r13, r16, t06.
- **Never answered by S, O or H:** q032, q035, q036, e02, e09 (two parts split over chunks, no method gets both), r01, r11, r13, r16, t06. These are exactly the ten questions hybrid misses, and neither strict nor broader answers any of them, so no answer is lost in moving from either to hybrid. e02 and r13 are the two the uncollapsed D130 reference answers and H does not (both are ranking misses for H).
- **(b) is 0 by the operational definition:** in all five reviewed grade-2 sections the fact sits inside one chunk. q034 Requirements and q032 Details are cut by the excerpt, not by chunking.
- **Unanswerable questions.** O returns 3,300 to 4,300 characters per query for them (H 2,400 to 4,100). e16 and e17 are marked unanswerable in the frozen keys, which were written against S32, but S334 contains the Vorkath and Cooking pages, so their excerpts legitimately look like answers; they are kept outside the 44-question population. r18 and r19 produce no excerpt that looks like an answer for any method.

## Scale checks (supplementary)

Answer-present questions only; no new labels beyond the same pooling procedure.

| Snapshot (n) | S | O | H | D130 | C | S to O gains / regressions | O to H gains / regressions |
| --- | --- | --- | --- | --- | --- | --- | --- |
| S100 (32) | 5 | 22 | 25 | 27 | 26 | 17 / 0 | 3 / 0 (e14, r08, r14) |
| S32 (27) | 6 | 22 | 23 | 24 | 22 | 16 / 0 | 2 / 1 (gains q036, e14; loss r16) |

Both gains hold. The O to H balance stays positive (+3 and +1), so its sign does not reverse. Depth-20 pool chunks on S100 and S32 were not judged, so candidate recall there is undercounted.

## Latency (measured, Apple M5 Max, macOS 27.2.1, Python 3.12.7, torch 2.15.0, transformers 5.24.1)

Warm: 3 warm-up calls, then 10 repetitions of each of the 48 queries (480 calls per row).

| Path | Median | p95 | Notes |
| --- | --- | --- | --- |
| S via MCP stdio | 0.30 ms | 0.40 ms | Most queries return no hits |
| O via MCP stdio | 2.81 ms | 4.14 ms | |
| H, MPS (Python prototype, whole query) | 10.3 ms | 12.7 ms | Medians: embed 7.34, scan 0.30, FTS 2.75, RRF 0.01, render 0.02 |
| H, CPU (Python prototype, whole query) | 14.3 ms | 16.1 ms | Embed 11.12 |

The H rows are the total of one warm query in a Python and PyTorch prototype (embedding, vector scan, lexical query, fusion and rendering), measured in-process. They are not an increment over O and not a Rust MCP round-trip latency; the S and O rows are MCP stdio round trips.

Cold start, reported separately. MCP spawn to first search response: 5.1 ms (S), 6.1 ms (O). For H, in fresh `python -I` processes (n = 5, OS file cache warm, so this is not a cold disk read): 1.52 s on MPS (import 0.78, model load 0.67, index load 0.0015, first query 0.071) and 1.33 s on CPU (model load 0.51, first query 0.033). The S334 index is 14,548,992 bytes (4,736 x 768 float32). A one-off build took 33 s on MPS; a CPU build was not measured.

## Decision rule, applied literally

Fixed before any run, on S334 over the 44 answerable questions.

- **Broader worth keeping opt-in** (at least 3 gains over strict, no reviewed regression): yes (21 gains, 0 regressions; none of the gain is on a reviewed question).
- **Broader as the default** (additionally: no strict-answered query lost, and at most 1.5 times the visible characters): no. Nothing strict answers is lost, but the mean visible text is 3,872 against 783 characters per query, 4.9 times. Most of that is because strict returns nothing on 32 of 48 queries; over the 16 queries where strict returns hits the ratio is 1.49 times, just inside the limit.
- **Hybrid earns a trial** (at least 3 more answers than broader, gains at least twice regressions, no reviewed answer lost, S100 balance not reversed): yes (+7, gains 7 against 0 regressions, no reviewed loss, S100 balance +3).

## Recommendation

1. **Retain the broader mode as opt-in.** It is a clear gain over strict. A default change is not supported by the pre-set rule because of the volume of text returned; revisit if a result limit, or falling back to broader only when strict returns nothing, is considered. That is a separate decision and was not tested here.
2. **Pursue a hybrid trial**, as an opt-in local option, keeping the broader mode as the lexical leg. Its added gain is concentrated in vocabulary-mismatch and exact-fact questions outside the reviewed set, at about 10 ms for a whole warm query and a roughly 1.3 to 1.5 s one-off startup in the Python prototype (a Rust MCP round trip is not yet measured). The local runtime, model distribution and index lifecycle need a separate design decision record before any production dependency is added.
3. **Do not read the margin as settled.** Hybrid equals broader on the six reviewed questions, the differences come from LLM-judged labels, and the snapshot family is a single one.

## Limitations

- Measured: ranks, excerpts, parity and latency. Assumed: every label beyond key quotes and earlier #130 labels (LLM-judged by a single judge, not blind to the fact that strict is mostly empty).
- Sensitivity using only key quotes and earlier #130 labels: O answers 23, H 27 of 44, O to H has 5 gains and 1 regression, e03 (a fresh query that O answers at rank 4 and H does not). In this variant none of the six reviewed questions is credited for any method, because the reviewed credits (q031, q033, q034) come from the LLM-judged labels. It therefore says nothing about the reviewed-question conditions of the decision rule; it supports only the aggregate gains and the two margins.
- Six reviewed and 44 answerable questions in total; one snapshot family cut by one chunker, with 2,207 of 4,736 chunks longer than the excerpt; BGE-base only; a larger snapshot was not available.
- Credit is by fact, not by section. e09 and r14 depend on how their answers are split into parts. Pool screening could miss answer-bearing duplicates.
- Human spot checks that could change a headline comparison. One label cannot move the aggregate margins (+7 for H over O and +21 for O over S), but the zero-regression gates are more fragile than the margins, so q032 and q034 come first:
  - **q032** (Fairytale II - Cure a Queen > Details, truncated before the skill levels; shown by S and H at rank 2, not by O). Uncredited under the credit rule. If a human credits it, S and H each gain a reviewed answer that O lacks, so strict-to-broader would have a reviewed regression and the opt-in gate (no reviewed regression) would fail on that count, even though the other 21 gains stand.
  - **q034** has two credited chunks: the Sink (Blast Furnace) lead (shown by S and O at rank 2) and Blast Furnace > Operating the Blast Furnace > Blast Furnace worlds (shown by O and H at rank 4). If only the Sink credit is rejected, S loses q034 while O and H keep it, so there is no regression (strict-to-broader gains a reviewed answer instead). If only the Blast Furnace worlds credit is rejected, S and O keep q034 through Sink but H loses it, which fails the hybrid gate (no reviewed answer that O has may be lost). If both are rejected no method answers q034.
  - **e03** (H), **e04** (H), **r05** (H) and **t05** (O, H) are questions outside the six reviewed ones (fresh, R and T); each moves the aggregate counts by one and no gate.
- Not run: the cross-encoder, other embedding models, a larger snapshot, new queries.

## Deviations from the frozen design

1. The #162 branch arrived before labelling, so the real-MCP run for O and the replica comparison ran together with S, before any label existed. All 48 queries on 3 snapshots agreed, so nothing needed relabelling.
2. Earlier #130 labels marked "partly" that carry supported parts (r14, e09) are credited for those parts, with a visible-text check; the frozen text had credited only "answers". Without this r14 and e09 could never be answered. Dropping r14 changes the H minus O difference from 7 to 6, with the same decision.
3. Credit is by fact rather than by section (see the credit rule).
4. Unlabelled chunks were first screened by answer-term patterns written from the frozen keys. Depth-20 pool chunks outside the top five were judged on S334 only.
5. Judging was not fully blind: the judge had seen the list of queries on which strict is empty and the saved #130 summaries. Method names and ranks were hidden in the judging lists.
6. e16 and e17 were kept outside the decision population because S334 contains their answers.
7. Part definitions: e14 and e15 from the frozen keys, e09, r01, r13 and r14 from the local answer pack.
8. MCP hits carry no chunk id, so hits were mapped to chunks by title, section path, occurrence, length, excerpt and truncation flag, with no ambiguous hits.
9. CPU index build time was not measured.
10. A non-frozen sensitivity variant was added (see Limitations).
11. Label correction after maintainer review of this PR: the Sink (Blast Furnace) chunk shown at rank 2 for q034 under both S and O states how to cool bars with bucket water without ice gloves, so it answers q034 under the fact-based credit rule; the earlier "no" was a mistake. All tables above were regenerated from the same saved ranked lists. Effect on S334: S 5 to 6 answered, S to O gains 22 to 21, S to H gains 29 to 28; O (27) and H (34) are unchanged, S100 and S32 are unchanged, and q034 moves from a broader-mode gain to an answer strict already had.

## Reproduction

The harness, frozen configuration and raw outputs are local only (they contain corpus text, weights and indexes) and are not committed. The local entry point is `run_all.sh --skip-latency` in the experiment folder (without the flag it also reruns the latency measurements). Its quality tables rerun in about a minute and reproduced identical results. Its inputs, all frozen and hash-checked before a run:

- private copies of the S32, S100 and S334 databases (the same bytes as the #130 runs);
- the saved BGE-base dense lists and indexes for those snapshots, which the run rebuilds and must reproduce bit for bit, from the pinned model revision;
- the reviewed benchmark `eval/wiki-retrieval/dataset.v1.json` and the two local answer-key files for the fresh, R and T queries (`blind_review.v3` and `v4`, with the local part definitions);
- the earlier #130 pooled labels;
- release builds of `main` (a8db365) and of the #162 branch (eb823c6c), which `run_all.sh` builds with `cargo build --release --locked` if missing;
- the frozen design and deviation log (`config_frozen_163.md`).

The judge lists and LLM judgements are produced once, with method names and ranks hidden, and applied by the script; a rerun reuses them.
