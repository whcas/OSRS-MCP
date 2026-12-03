# Experiment: dense retrieval and cross-encoder reranking for the Wiki search

Status: exploratory, local-only, **not for merge into the product**. It is a draft PR so the method and numbers can be reviewed. It changes no Rust code and no production default.

Question: is it practical to add dense retrieval (BGE embeddings), cross-encoder reranking, or both to the Wiki MCP search, compared with the strict BM25 search plus the zero-hit fallback?

Nothing from the Wiki is in this directory. Model weights, the Wiki store, embeddings, run files and the held-out query file live outside the repository (see [Running](#running)); the scripts only read them. Results below are counts, ranks, sizes and timings.

## What was compared

Corpus: the 32-page / 838-chunk store built from the four manual exports (a copy of the earlier smoke-test database with the 18-title export imported; the original database was not touched). Benchmark: dataset v0.2.0 from PR #122 (`q031` to `q033` are maintainer-reviewed; the other scorable queries are provisional). Baselines come from the strict search in `main` and the diversified zero-hit fallback in draft PR #124 (50 candidates examined, one chunk per section, cap 5). The Python lexical code in `lexical.py` replicates that Rust search; `check_replica.py` compares it with recorded binary output. On the 28 recorded queries it agrees except `q023` (excluded from scoring), where the recording predates the removal of `without` from the stopword list in the last #124 commit.

| Candidate list (depth 20, or all matches if fewer) | First five, original order | Same candidates reranked, first five |
|---|---|---|
| Lexical: strict BM25, else the any-content-word fallback | **L** | **L+R** |
| Dense: BGE query embedding against every stored chunk | **D** | **D+R** |

- Models: `BAAI/bge-base-en-v1.5` (revision `a5beb1e3`, 438 MB safetensors, fp32) and `BAAI/bge-reranker-base` (revision `2cfc18c9`, 1.11 GB). Sensitivity runs: `bge-small-en-v1.5` (`5c38ec7c`, 133 MB) and `bge-reranker-v2-m3` (`953dc6f6`, 2.27 GB).
- Input to both models: page title, section path, then the stored chunk text (raw wikitext, as the lexical search returns it). Embeddings use CLS pooling, L2 normalisation and the documented query instruction (`Represent this sentence for searching relevant passages: `) on queries only. The cross-encoder scores (query, passage) pairs. Both truncate at 512 tokens.
- The 20-chunk shortlist is kept intact for the reranker. Two output policies are applied to every cell afterwards: **first five** (headline) and **one chunk per section** then first five (the filter from #124, applied after ordering or reranking). The existing diversified cap-5 baseline is reported separately.
- Scoring follows `eval/wiki-retrieval/README.md` as in #122: section matching, the lead as the empty path, template-only sections not creditable (so `q032` Details cannot be scored, a known limitation), reviewed and provisional tiers never mixed. Figures are "available grade-2 sections satisfied / available grade-2 sections" over queries that have at least one available grade-2 section: **2 reviewed queries** (`q031`, `q033`) and **16 provisional queries (20 sections)**. `q023` and `q025` are excluded as ambiguous and unresolved.
- Ten self-written held-out queries (checksum prefix `964bc281`, not human-reviewed) are reported separately, by whether the expected section holds an answer-bearing chunk.

Everything here was inspected before. Differences of one or two queries are noise.

## Results

### Stage 1: did the expected section enter the top 20?

| Shortlist | Provisional queries | Provisional sections | Reviewed queries |
|---|---|---|---|
| Lexical (strict, else fallback) | 13/16 | 15/20 | 2/2 |
| Dense | 16/16 | 20/20 | 2/2 |

On the provisional queries the lexical shortlist averages 17.8 chunks (strict matches are often few); the dense shortlist is always 20. Held-out: the answer-bearing chunk is in the top 20 for 10/10 under both.

### Stage 2: five returned passages (headline policy: first five)

Provisional (16 queries, 20 grade-2 sections):

| Cell | R@1 | R@3 | R@5 | Hit@5 | MRR | Mean / max bytes returned |
|---|---|---|---|---|---|---|
| Strict BM25 only | 1/20 | 1/20 | 1/20 | 1/16 | 0.06 | 314 / 3714 |
| Existing diversified cap-5 fallback | 5/20 | 13/20 | 14/20 | 12/16 | 0.51 | 5309 / 7837 |
| L | 5/20 | 12/20 | 13/20 | 11/16 | 0.48 | 5823 / 8490 |
| L+R | 9/20 | 13/20 | 13/20 | 11/16 | 0.61 | 5717 / 8468 |
| D | 9/20 | 15/20 | 17/20 | 15/16 | 0.70 | 5355 / 8489 |
| D+R | 9/20 | 13/20 | 14/20 | 12/16 | 0.63 | 6293 / 8468 |

With the one-chunk-per-section policy: L 5/13/14 (hit@5 12/16, MRR 0.51), L+R 9/14/14 (12/16, 0.65), D 9/16/17 (15/16, 0.70), D+R 9/14/15 (13/16, 0.66). Reviewed (`q031`, `q033`; `q032` is not creditable): strict, existing, L and L+R satisfy both within three results (R@3 2/2); D needs five for `q031` (R@3 1/2, R@5 2/2); D+R loses `q031` (R@5 1/2). Held-out (10): answer-bearing chunk in the five, strict 1, existing 8, L 8, L+R 10, D 8, D+R 10; at rank 1, 1, 4, 4, 7, 8, 7.

Three figures are easy to confuse, so they are kept apart (provisional, five returned, one chunk per section for fallbacks; first-five gives the same counts):

| Strategy | R@5 | Hit@5 | MRR | What it is |
|---|---|---|---|---|
| Dense only (D) | **17/20** | 15/16 | 0.70 | Dense for every query, including those strict BM25 already answers. Not a candidate: it drops reviewed `q031` to rank 4 to 5 |
| Strict, then dense | **16/20** | 14/16 | 0.67 | Strict BM25 hits unchanged; dense only on a strict miss. Reviewed results intact (R@5 2/2, MRR 0.75) |
| Existing fallback (#124) | **14/20** | 12/16 | 0.51 | Strict, else any-word BM25 candidates, one chunk per section, cap 5 |

The strict-then-dense and fusion variants are compared in detail [below](#follow-up-fusing-the-lexical-and-dense-fallback-lists).

Sensitivity (exploratory): `bge-reranker-v2-m3` raises D+R to R@5 15/20 (first five) or 17/20 (one chunk per section, hit@5 15/16) and recovers reviewed `q031` (2/2) with the diversified policy, but is 3.2 times slower (see below). `bge-small` as the embedder gives R@5 15/20 (first five), 16/20 (diversified), versus 17/20 for base, and loses reviewed `q031` (1/2).

### Individual wins and regressions (provisional, vs L; first rank of the expected section)

- Dense finds sections the lexical shortlist never ranks in its top five: `q009` (4), `q017` (2), `q019` (1; lexical has it at 20), `q024` (1). These are the "lexical gap" queries. In the dense shortlist all 16 are present.
- Reranking reorders better than BM25 on many: `q008`, `q011`, `q012`, `q013`, `q020` move from rank 2 to rank 1 for L+R, `q027` 4 to 2; regression `q022` 1 to 3 (the expected Fast foods chunk is outscored by two other Food chunks).
- D+R loses sections that D alone ranked in its first five: `q009`, `q017`, `q019`, and the reviewed `q031` lead. Examples: `q019` (Venom damage, a table chunk) is dense rank 1 but scored well below the lead and other sections; `q031`'s lead chunk is scored 3.09 but chunks of "Using fairy rings" and the combination tables score about 5.5. `q024` is the only dense-only gain that D+R keeps.
- **q005 (protection prayers):** dense finds Prayer > Conflicting prayers only at rank 12 (lexical: 9). Reranking promotes it to 6 in both L+R and D+R, still below five chunks of the monster list, so `q005` stays a miss under first five. Under one chunk per section, L+R and D+R return it at rank 2 (the existing fallback has it at 4; plain D has it outside the five). The expected chunk is a table; the embedder reads 98% of it and the cross-encoder 92% (token limit), so truncation does not explain the ranking.
- **q027 (Hardcore death):** every cell, and the existing fallback, keeps both Death > Reset and Death > Transfer inside five results under both policies (L+R and D+R: Reset 2, Transfer 4; D: Transfer 2, Reset 3; existing: Reset 3, Transfer 4).
- **q031 (fairy ring requirements):** the lead chunk states the unlock condition; the text lies inside both models' 512-token window. Returned by strict, existing, L, L+R and D (ranks 2, 2, 2, 3 and 5; 4 with the diversified filter). Not returned by D+R.
- **q032 (fairytale skill requirements):** the Details chunk holds the note separating the quest's skill levels from the fairy ring unlock, and every cell returns it (rank 2; rank 1 for L+R and D+R). The scorer cannot credit it (template-only); the check here is of the passage text.
- **q033 (AJR):** every cell returns the chunk holding the AJR row with its destination at rank 1. The row survived the 512-token cutoff for both models (see [table survival](#table-answer-row-and-the-token-cutoff)). The risk is for rows late in a long table.

### h02 (blast furnace requirements) answer quality

Per the maintainer's rubric, graded separately from the frozen marker result, counting only passages actually returned. The marker rule (section Requirements, marker present) is unchanged. Requirements is a section miss for strict, existing, L and D, but it **is** returned by L+R and D+R (rank 3), so those two are marker hits; the expected section sits at rank 6 in both shortlists. Access condition = starting the quest that unlocks Keldagrim; fee rule = a payment every ten minutes below 60 Smithing, waived at 60.

| Cell | Requirements section | Access condition | Fee rule | Grade |
|---|---|---|---|---|
| Strict BM25 only | miss (nothing returned) | missing | missing | insufficient |
| Existing diversified cap-5 | miss | explained | explained | full |
| L | miss | explained | explained | full |
| L+R | hit | explained | explained | full |
| D | miss | **missing** | explained | partial |
| D+R | hit | explained | explained | full |

The access condition comes from a Smithing-training passage in the existing and lexical sets; D returns the fee rule (money-making guide) but no passage stating the quest condition. One grader (Claude) read the passages; it is not human-reviewed.

### Truncation (512-token limit, both models)

| Embedding input | Chunks | Truncated |
|---|---|---|
| prose | 449 | 51 (11%) |
| table | 315 | 231 (73%) |
| template-only | 74 | 7 (9%) |
| all | 838 | 289 (34%), median 560 characters dropped |

Of 975 distinct query–chunk pairs the cross-encoder scored, 353 (36%) were truncated, 212 of 281 table pairs (75%). Table rows beyond the cut are invisible to dense scoring and reranking, though BM25 indexes the full chunk. This is a reason to chunk tables differently before any model-based retrieval.

### Practicality (Mac Studio, Apple M5 Max, 36 GiB, macOS 27.2.1, torch 2.15.0 on MPS, transformers 5.24.1, Python 3.12.7)

Warm end-to-end query latency (candidate generation, query embedding, reranking, all in one resident process, 36 queries repeated five times, 180 samples; CPU: 72 samples). SQLite and MCP/stdio overhead outside the process are excluded:

| Configuration | Median ms | p95 ms | Peak RSS | Weights on disk |
|---|---|---|---|---|
| L (BM25 + fallback) | 0.25 | 0.51 | 228 MB | none |
| D, MPS | 7.0 | 8.3 | 510 MB (+1.0 GB MPS) | 438 MB |
| L+R, MPS | 204.5 | 206.2 | 906 MB (+2.1 GB MPS) | 1.11 GB |
| D+R, MPS | 212.5 | 214.7 | 843 MB (+2.8 GB MPS) | 1.55 GB |
| D+R, CPU | 1437.6 | 1481.7 | 2885 MB | 1.55 GB |
| D+R with `bge-reranker-v2-m3`, MPS | 685.2 | 696.2 | 792 MB (+4.1 GB MPS) | 2.7 GB |

Reranking is about 96% of D+R time (query embedding about 8 ms; dense search over 838 chunks is negligible). Padding to 512 tokens makes reranking time nearly independent of shortlist size.

Start-up for a resident process (MPS): import 0.8 s, load embedder 0.7 to 0.9 s, load reranker 1.2 to 1.5 s, first rerank of 20 about 0.2 to 0.3 s. **Loaded per call**, a fresh process answering one query (median wall time including interpreter start; MPS five runs, CPU three runs):

| Models loaded in the process | MPS | peak RSS | CPU | peak RSS |
|---|---|---|---|---|
| **Dense only** | **1.90 s** (import 0.84, load 0.70, first query 0.07) | 491 MB | 1.66 s | 692 MB |
| **Dense plus reranker** | **3.13 s** (import 0.84, load 1.57, first query 0.32) | 927 MB | 3.89 s | 1.93 GB |

(An earlier measurement of dense plus reranker gave 3.15 s on MPS and 4.09 s on CPU.) A resident server pays this once; a per-call launcher pays it every call, which already makes dense-only about 1.9 s per call.

Index: the embeddings of all 838 chunks are 2.57 MB in fp32 (store file 3.31 MB), built in 6.7 s on MPS (44.4 s on CPU), about 8 ms per chunk. Scaling to a larger Wiki is linear extrapolation only; it has not been measured. The index loads in about 1 ms.

## Follow-up: fusing the lexical and dense fallback lists

Question: on a strict miss, does combining the any-word BM25 candidates and the dense candidates with reciprocal rank fusion (RRF) earn its complexity over using dense alone? Strict hits stay unchanged (the first five strict matches). Every fallback variant uses the same policy: one chunk per section, then five. Nothing is re-run: `fallback_comparison.py` works from the saved rankings of the all-cells run, and the fixed setting (`RRF_K = 60`, equal weights, depth-20 lists) was committed before the script's first run (commit `f2fcbf3`); there was no sweep.

Provisional (16 queries, 20 grade-2 sections):

| Strategy | R@1 | R@3 | R@5 | Hit@5 | MRR | Mean / max bytes |
|---|---|---|---|---|---|---|
| Strict, else existing fallback (#124) | 5/20 | 13/20 | 14/20 | 12/16 | 0.51 | 5309 / 7837 |
| Strict, else lexical depth 20 | 5/20 | 13/20 | 14/20 | 12/16 | 0.51 | 5309 / 7837 |
| Strict, else dense | 9/20 | 15/20 | 16/20 | 14/16 | 0.67 | 5102 / 8520 |
| Strict, else RRF (k=60) | 9/20 | 14/20 | 16/20 | 14/16 | 0.67 | 5372 / 8625 |
| Dense only, no strict first (reference) | 9/20 | 16/20 | 17/20 | 15/16 | 0.70 | 5245 / 8520 |

The two reviewed queries (`q031`, `q033`) are identical for the first four rows (R@5 2/2, MRR 0.75); dense only reaches R@3 1/2 and MRR 0.62.

Grade-2 sections gained and lost (within five):

- Dense vs existing: gains `q009` Aggressiveness > Mechanics > Hunt range, `q019` Venom > Venom damage, `q024` Money making guide > Recurring methods; **loses** `q005` Prayer > Conflicting prayers.
- RRF vs existing: gains `q019` and `q024`; loses nothing.
- RRF vs dense: gains `q005`; **loses** `q009` Hunt range.
- Lexical depth 20 vs existing: no difference (the 20-candidate window does not change the five).

Regression checks (rank within the five):

| Check | Existing | Dense | RRF |
|---|---|---|---|
| q005 Conflicting prayers | 4 | not returned | 3 |
| q027 Reset / Transfer | 3 / 4 | 3 / 2 | 3 / 2 |
| q031 lead with the unlock condition | 2 | 2 | 2 |
| q032 Details with the skills note | 2 | 2 | 2 |
| q033 AJR row with destination | 1 | 1 | 1 |

(All strategies return strict hits for q031 to q033, so those rows cannot differ between fallbacks; they check that nothing upstream changed.) q027 has both Reset and Transfer for every strategy.

**h02, do the five passages jointly answer?** Existing fallback and lexical: yes (full). Dense: partial (fee rule, no passage stating the quest condition). RRF: yes (full), and it returns the Requirements section at rank 3, which neither existing nor dense returns. Held-out (10, not human-reviewed), answer-bearing chunk in the five: existing 8, dense 8, RRF 9 (h02 is the extra one; `h07` is missed by all). At rank 1: existing 4, dense 8, **RRF 6**: fusion gains h02 but pushes some answers down from first place.

### Table answer row and the token cutoff

The only table chunk with a known answer row is `q033` (the AJR row with its destination), and none of the ten held-out markers sits in a table chunk. The chunk is 790 embedder tokens, so it is truncated, but the answer ends at character 681 of the model input while the embedder reads up to character 1300 and the cross-encoder (query plus passage) up to 1235, so the row survived both. The other table of interest, `q005` Prayer > Conflicting prayers, has no known answer row; the embedder reads 98% of it and the cross-encoder 92%. In general 73% of table chunks are truncated by the embedder, so a late row would be lost; the AJR result does not show otherwise. `bge-small` shares the base embedder's tokenizer and `bge-reranker-v2-m3` the base reranker's, so the cutoff is the same for the sensitivity models (token limit fixed at 512 for all).

### Does fusion earn its complexity?

Not on this evidence. RRF ties strict-then-dense on R@5 (16/20), hit@5 (14/16) and MRR (0.67), and swaps one section for another (`q005` for `q009`); it returns about 270 more bytes on average and moves some held-out answers off rank 1. Its distinctive advantage is that it loses nothing against the existing fallback and fully answers h02, which rests on one self-graded held-out query and one provisional query. Dense alone after a strict miss is the simpler change: one retriever, no fusion constant, and the lexical fallback code can go. Fusion becomes worth testing again if lexical wins such as `q005` are treated as protected, or once a larger human-reviewed set can tell a one-section difference from noise. Production defaults remain unchanged.

## Recommendation

On this small, already-inspected corpus:

- **Keep strict BM25 first.** It answers the reviewed queries (`q031` to `q033`) at ranks 1 to 2, in 0.25 ms. No model-based cell did better on them.
- **Trial dense retrieval, as a fallback (and perhaps a fusion) after strict BM25.** It is the only change that finds sections BM25 does not (`q009`, `q019`, `q024` after a strict miss, plus `q017` if dense is used even when strict has hits; shortlist recall 16/16 vs 13/16; dense only reaches hit@5 15/16 against 12/16 for the existing fallback, and strict-then-dense 14/16) and it is cheap: 7 ms warm, about 510 MB, a 2.6 MB index, a 438 MB download. Strict-first-then-dense gave R@5 16/20 with the reviewed results intact. The costs to watch: the embedding model must stay resident (1.9 s to start in a fresh process, 3.1 s with a reranker), and tables are truncated. Compared with the existing fallback, strict-then-dense gains `q009` (Hunt range), `q019` and `q024` and loses `q005`.
- **Prefer strict-then-dense over fusion for the first trial** (see the follow-up above): same recall, simpler. Revisit fusion only on a larger reviewed set.
- **Do not add reranking by default.** `bge-reranker-base` improves BM25 ordering (MRR 0.48 to 0.61), and recovers `q005` with the diversified policy and `h02` Requirements, but it costs about 205 ms per query, 1.1 GB of weights and 2 GB of GPU memory, and on dense results it regresses `q009`, `q017`, `q019` and reviewed `q031`. The larger `bge-reranker-v2-m3` removes most regressions but is 685 ms and 2.3 GB. Revisit it only if a table-aware chunking change and a larger reviewed set show reranking helps where it matters, or only for an opt-in "deep search" tool.
- Queries that justify the added cost: `q009` (Hunt range), `q019` and `q024` for dense after a strict miss (`q017` only if dense also runs when strict BM25 has hits: strict returns three wrong chunks there); `q005` and `h02` for reranking (both depend on the diversified output policy or on a deeper shortlist).
- None of this is a measured improvement in advice quality, the production default is unchanged, and an integration would have to be written in Rust or run as a separate local service (a design decision for an ADR).

## Limitations

- 32 pages, 16 provisional and 2 reviewed scorable queries: differences of one or two queries are noise. Provisional grades come from titles. A larger real corpus makes dense retrieval harder than here.
- The corpus and several queries were inspected before this experiment. The 10 held-out queries were self-written before searching, not human-reviewed.
- The lexical replica is Python, not the Rust code (see the check above). The fallback examines 50 candidates in #124 and 20 here.
- Latency excludes MCP transport and SQLite startup. One machine, fp32 weights, no quantisation or ONNX.
- Raw wikitext (templates, markup) was embedded; cleaning it is untested.

## Running

Developed with Python 3.12.7 and the pinned packages in `requirements.txt`. The four models (`bge-base-en-v1.5`, `bge-reranker-base`, `bge-small-en-v1.5`, `bge-reranker-v2-m3`) are pinned to the Hugging Face commits in `pins.py`; `models.py` refuses any repository without a pin, and `python models.py` downloads the pinned snapshots. Re-running the primary configuration with the pinned harness reproduced the saved rankings and reranker scores exactly (difference 0.0 on the same machine; other machines or devices may differ slightly). Keep the virtual environment, `HF_HOME`, the store, the dataset and all outputs outside the repository.

```sh
python -m venv ~/osrs-mcp-experiments/venv && . ~/osrs-mcp-experiments/venv/bin/activate
pip install -r requirements.txt
export HF_HOME=~/osrs-mcp-experiments/hf
# per profile: lexical | rerank | dense | both  (see run.py)
python run.py --db STORE.db --dataset dataset.v1.json --heldout HELDOUT.json \
  --profile both --device mps --index-dir INDEX_DIR --out OUT/both-mps.json
python report.py --db STORE.db --dataset dataset.v1.json --heldout HELDOUT.json --out-dir OUT
python cold_call.py --db STORE.db --index INDEX_DIR/bge-base-en-v1.5-mps.npy --device mps
python check_replica.py --db STORE.db --dataset dataset.v1.json --recorded RECORDED.json
python cold_call.py --db STORE.db --index INDEX_DIR/bge-base-en-v1.5-mps.npy --device mps --mode dense   # dense only; the default mode is dense_rerank
python fallback_comparison.py --db STORE.db --dataset dataset.v1.json --heldout HELDOUT.json --run OUT/both-mps.json
```

`dataset.v1.json` is the v0.2.0 file from PR #122. Run `lexical`, `rerank`, `dense`, `both` (MPS) and `both` (CPU) into one `OUT` directory so `report.py` can print the practicality tables.
