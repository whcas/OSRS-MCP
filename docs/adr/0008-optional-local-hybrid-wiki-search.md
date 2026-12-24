# ADR-0008: Optional local hybrid Wiki search (runtime, model distribution, index lifecycle)

- Status: Proposed. The maintainer's review of #166 supports a bounded local trial and answers the four earlier open questions (recorded below); the ADR should be accepted by the maintainer before implementation starts.
- Date: 2026-12-24
- Related issues or PRs: #163 (evaluation and results note, [wiki-hybrid-search-evaluation.md](../investigations/wiki-hybrid-search-evaluation.md)), #162 (broader match mode), #130, ADR-0002, ADR-0004

## Context

#163 measured a hybrid of the broader any-word lexical search and a local dense retriever (BGE-base-en-v1.5, reciprocal rank fusion) on the excerpts the MCP returns. On the 334-page snapshot it answered 34 of 44 answerable questions against 27 for the broader mode alone (7 gains, 0 regressions), and the gain held on 100 and 32 page subsets. The Python and PyTorch prototype took about 10 ms for a whole warm hybrid query (embedding, vector scan, lexical query, fusion and rendering together; a prototype total, not an increment over the broader mode and not a Rust MCP round trip) and about 1.3 to 1.5 seconds to start. The results are provisional (LLM-judged labels, one snapshot family, six reviewed questions) and the hybrid equalled the broader mode on the six reviewed questions.

The experiment used Python, PyTorch and a locally cached model, none of which the project ships. Production code needs a runtime, a way to obtain the model, and a way to keep a vector index consistent with the SQLite store (ADR-0004), without violating existing constraints: the server is read-only and offline by default, never contacts a site, and the corpus, weights and indexes are never committed.

## Decision (proposed)

Add hybrid search only as an opt-in trial that leaves the default and the broader mode untouched.

- **Opt-in surface.** A further `match_mode` value (for example `hybrid`) on `wiki_search`, so the runtime is opt-in per call as well as at build and configuration time. It is available only when the server is built with the trial feature and configured with a model and index, as excerpts are gated by `OSRS_MCP_WIKI_EXCERPTS`. Otherwise the value is rejected with a typed error naming the missing setting, and strict remains the default. The lexical leg is the any-word list from #162, depth 20, fused with the dense list by reciprocal rank fusion with k = 60 and equal weights, ties by lowest chunk id, returning chunk hits and the existing 1,000 character excerpts.
- **Source scoping.** The tool resolves `site` before searching. The same resolved source scopes dense candidate selection, fusion and hit hydration, so the dense top 20 is chosen among that source's chunks, never filtered afterwards (a global top 20 filtered after the fact could be crowded out entirely by better-scoring chunks of another site). The evaluation used a single-source snapshot, so this is untested so far.
- **Runtime.** An in-process Rust embedding of the query only (documents are embedded at index build time), prototyped with `candle` (pure Rust, no native runtime to ship) loading the BERT architecture from safetensors, behind an off-by-default Cargo feature. The default build and its dependency tree are unchanged. The model, tokenizer and embedding recipe are pinned together: input formatting (the document is the title, the section path and the chunk text, the query carries BGE's retrieval prefix), CLS pooling, L2 normalisation and truncation at 512 tokens. The pilot is gated on ranking parity as well as numerical agreement with the PyTorch prototype: tolerances for embedding differences and the required agreement of top-20 lists and fused top-5 lists on the evaluation queries are recorded before the comparison is run. ONNX Runtime through `ort` is the fallback if `candle` cannot meet them.
- **Model distribution.** The model is not committed. MCP startup, indexing and querying stay offline and never download anything. Manual installation stays available: the user places a pinned revision (BAAI/bge-base-en-v1.5, revision a5beb1e3e68b9ab74eb54cfd186867f64f240e1a, safetensors, tokenizer and config) in a user-chosen directory, and the configuration names that directory. A project-pinned manifest lists the expected files and their hashes, and the server refuses a mismatch. A separately invoked download helper is acceptable, but only after the maintainer approves it and the model licence and host terms have been verified; it fetches only the manifest's pinned files and checks each against it.
- **Index lifecycle.** The index is a separate sidecar file next to the database, never inside it, built by an explicit command (for example `osrs-mcp wiki index build`) and never by the server. It stores the model identifier and revision, the embedding dimension, a fingerprint of the chunk set it was built from (page revision ids and chunk contents, not chunk ids alone), and the vectors, in a layout that can be memory mapped.
  - **One snapshot per call.** SQLite can reuse a chunk id after the old chunks are deleted, so an open-time check is not enough: an import that commits afterwards could leave a stale vector pointing at a different passage under the same id. Freshness validation, lexical candidate selection and hit hydration for one call all happen inside one SQLite read snapshot (the existing snapshot mechanism, with a generation check inside it if needed), so a call never fuses vectors with chunks from another generation.
  - **Coherent, atomic build.** The builder reads one coherent snapshot and publishes the complete sidecar atomically (write a temporary file, then rename), so a reader never sees a partial index. An import that changes nothing (the same revision with the same content, a no-op under ADR-0004) must not invalidate an index of an unchanged chunk set.
  - **Staleness.** An explicit `hybrid` call against a stale or mismatched index returns a typed stale-index error, never silently stale or lexical-only results. `wiki_status` reports freshness. The caller chooses whether to retry with `any_word`; a rebuild is always an explicit command.
  - Measured at 4,736 chunks: about 14.5 MB for 768-dimension float32 vectors and a 33 second build on an Apple M5 Max GPU; build time on a CPU was not measured.

## Alternatives considered

- **Python sidecar (as in the experiment).** Fastest to ship, but it adds an interpreter, PyTorch and model management to a Rust tool that is otherwise a single binary.
- **Local embedding service (for example Ollama).** Avoids linking a runtime, but adds a running process and a network interface to a tool that is currently offline and local; embedding drift between service versions would also need pinning.
- **Hosted embedding API.** Rejected: it would send Wiki text to an outside service, which the project has not approved (ADR-0002, wiki-tools licence section).
- **Embeddings only in the index, lexical search as today.** Does not give hybrid retrieval, and the evaluation found the fused list recovered the answers that the lexical list missed.
- **Doing nothing beyond the broader mode.** Remains valid if the maintainer judges the margin too uncertain; the evaluation shows no gain on the six reviewed queries.

## Consequences

- A new heavy dependency or runtime, a model of several hundred megabytes to obtain and verify, and a second on-disk artifact that can go stale. In return a measured gain on questions with vocabulary mismatch.
- Startup of about 1.3 to 1.5 seconds in the Python prototype (warm file cache) when the model is loaded; a lazy load on the first hybrid call would keep other modes unaffected. The Rust trial must measure its own excerpt-level quality and MCP round-trip latency before any wider use is considered; the prototype figures do not stand in for them.
- Results remain advisory and read-only; nothing is written by the server.
- Retrieved text is still untrusted data. The index and model stay out of Git, and tests must use a small synthetic model or recorded vectors, never Wiki text.

## Maintainer answers to the earlier open questions (review of #166)

1. A Rust runtime is acceptable as a `candle` prototype behind an off-by-default Cargo feature, with the runtime also opt-in per call.
2. A separately invoked download helper is reasonable once the maintainer approves it and the licence and host terms are verified; manual installation remains, and the server itself stays offline.
3. The provisional margin is enough for a bounded trial. Strict stays the default, and the Rust trial measures the same excerpt-level quality and MCP round-trip latency before any wider use.
4. A stale index gives a typed error on an explicit hybrid call, with freshness in `wiki_status`; the caller decides on a separate `any_word` retry.

## Verification and revisit criteria

- Before acceptance: reproduce the prototype's embeddings and rankings in the chosen runtime on the same snapshot, with the evaluation's decision rule rerun on the Rust implementation.
- Tests, all with synthetic data: index fingerprint validation (stale, wrong model, wrong dimension); a typed error when unconfigured or stale; deterministic fusion and tie-breaks; a two-source store in which the other site has the better-scoring chunks, so that dense selection scoped after the fact would return nothing for the requested site; an import that commits after the sidecar is opened (including chunk id reuse) that must not yield a hit from a different generation; a no-op import that must leave an unchanged chunk set's index valid; atomic publication of the sidecar; and no private input in error messages.
- Ranking parity with the PyTorch prototype on the evaluation queries, against tolerances recorded before the comparison.
- Revisit if a larger or different corpus changes the results, if CPU-only latency or startup is unacceptable, or if the model licence or hosting terms change.
