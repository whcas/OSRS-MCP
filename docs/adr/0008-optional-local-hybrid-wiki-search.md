# ADR-0008: Optional local hybrid Wiki search (runtime, model distribution, index lifecycle)

- Status: Proposed. Needs maintainer decisions on the open questions below before any implementation.
- Date: 2026-12-24
- Related issues or PRs: #163 (evaluation and results note, [wiki-hybrid-search-evaluation.md](../investigations/wiki-hybrid-search-evaluation.md)), #162 (broader match mode), #130, ADR-0002, ADR-0004

## Context

#163 measured a hybrid of the broader any-word lexical search and a local dense retriever (BGE-base-en-v1.5, reciprocal rank fusion) on the excerpts the MCP returns. On the 334-page snapshot it answered 34 of 44 answerable questions against 27 for the broader mode alone (7 gains, 0 regressions), and the gain held on 100 and 32 page subsets. It added about 10 ms warm per query and a startup of about 1.3 to 1.5 seconds, measured through a Python and PyTorch prototype. The results are provisional (LLM-judged labels, one snapshot family, six reviewed questions) and the hybrid equalled the broader mode on the six reviewed questions.

The experiment used Python, PyTorch and a locally cached model, none of which the project ships. Production code needs a runtime, a way to obtain the model, and a way to keep a vector index consistent with the SQLite store (ADR-0004), without violating existing constraints: the server is read-only and offline by default, never contacts a site, and the corpus, weights and indexes are never committed.

## Decision (proposed)

Add hybrid search only as an opt-in trial that leaves the default and the broader mode untouched.

- **Opt-in surface.** A further `match_mode` value (for example `hybrid`) on `wiki_search`, available only when the server is configured with a model and index, as excerpts are gated by `OSRS_MCP_WIKI_EXCERPTS`. Without that configuration the value is rejected with a typed error naming the missing setting, and strict remains the default. The lexical leg is the any-word list from #162, depth 20, fused with the dense list by reciprocal rank fusion with k = 60 and equal weights, ties by lowest chunk id, returning chunk hits and the existing 1,000 character excerpts.
- **Runtime.** An in-process Rust embedding of the query only (documents are embedded at index build time). The candidate to prototype first is `candle` (pure Rust, no native runtime to ship) loading the BERT architecture from safetensors; ONNX Runtime through `ort` is the alternative. The choice, and whether the dependency is acceptable at all, is for the maintainer (AGENTS.md: substantial dependencies need approval). It must reproduce the experiment's embeddings to within a stated tolerance on a fixed set of queries, since the evaluation was done with PyTorch.
- **Model distribution.** The model is not committed and is not downloaded by the server. A documented command or manual step places a pinned revision (BAAI/bge-base-en-v1.5, revision a5beb1e3e68b9ab74eb54cfd186867f64f240e1a, safetensors, tokenizer and config) in a user-chosen directory; the configuration names that directory and the expected file hashes, and the server refuses a mismatch. Whether a download helper may contact the model host is a new external data transfer and needs explicit maintainer approval; the licence of the weights must be confirmed before any distribution.
- **Index lifecycle.** The index is a separate file next to the database, never inside it, built by an explicit command (for example `osrs-mcp wiki index build`) and never by the server. It stores the model identifier and revision, the embedding dimension, a fingerprint of the chunk set it was built from (chunk ids, page revision ids), and the vectors, in a layout that can be memory mapped. The server opens it read-only, validates the fingerprint against the database on open and refuses to serve `hybrid` on a mismatch rather than silently using a stale index; the other modes keep working. Re-running an import makes the index stale, which is reported by `wiki_status`. Measured at 4,736 chunks: about 14.5 MB for 768-dimension float32 vectors and a 33 second build on an Apple M5 Max GPU; build time on a CPU was not measured.

## Alternatives considered

- **Python sidecar (as in the experiment).** Fastest to ship, but it adds an interpreter, PyTorch and model management to a Rust tool that is otherwise a single binary.
- **Local embedding service (for example Ollama).** Avoids linking a runtime, but adds a running process and a network interface to a tool that is currently offline and local; embedding drift between service versions would also need pinning.
- **Hosted embedding API.** Rejected: it would send Wiki text to an outside service, which the project has not approved (ADR-0002, wiki-tools licence section).
- **Embeddings only in the index, lexical search as today.** Does not give hybrid retrieval, and the evaluation found the fused list recovered the answers that the lexical list missed.
- **Doing nothing beyond the broader mode.** Remains valid if the maintainer judges the margin too uncertain; the evaluation shows no gain on the six reviewed queries.

## Consequences

- A new heavy dependency or runtime, a model of several hundred megabytes to obtain and verify, and a second on-disk artifact that can go stale. In return a measured gain on questions with vocabulary mismatch.
- Startup of about 1.3 to 1.5 seconds (prototype figures, warm file cache) when the model is loaded; a lazy load on first hybrid call would keep other modes unaffected.
- Results remain advisory and read-only; nothing is written by the server.
- Retrieved text is still untrusted data. The index and model stay out of Git, and tests must use a small synthetic model or recorded vectors, never Wiki text.

## Open questions for the maintainer

1. Is a Rust embedding runtime (`candle` or `ort`) acceptable, or should the trial stay out of the main binary, for example behind a Cargo feature?
2. May a helper download the pinned model from its host, or must the user place it manually?
3. Is a 7 query gain on LLM-judged labels enough to justify the trial, or should the six reviewed spot-check items and a second labeller come first?
4. Should `hybrid` fall back to the broader mode when the index is stale, or refuse?

## Verification and revisit criteria

- Before acceptance: reproduce the prototype's embeddings and rankings in the chosen runtime on the same snapshot, with the evaluation's decision rule rerun on the Rust implementation.
- Tests: index fingerprint validation (stale, wrong model, wrong dimension), refusal when unconfigured, deterministic fusion and tie-breaks, and no private input in error messages, all with synthetic data.
- Revisit if a larger or different corpus changes the results, if CPU-only latency or startup is unacceptable, or if the model licence or hosting terms change.
