"""Run the retrieval cells for one model profile and write rankings, truncation and timing.

A profile fixes which models are loaded, so peak memory and start-up cost are those of that
configuration alone:

  lexical  no model          cells: strict baseline, existing fallback, lexical
  rerank   cross-encoder     adds: lexical + rerank
  dense    embedding model   adds: dense
  both     both models       all cells, including dense + rerank

Output is a JSON file of chunk ids, ranks, scores, token counts and milliseconds. It holds no
Wiki text. Scoring against the benchmark is a separate step (`report.py`).
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
import platform
import resource
import statistics
import subprocess
import sys
import time
from pathlib import Path

PROCESS_START = time.perf_counter()

import numpy as np  # noqa: E402

import lexical  # noqa: E402
from pins import DEFAULT_EMBEDDER, DEFAULT_RERANKER  # noqa: E402
from corpus import Chunk, connect_read_only, load_chunks  # noqa: E402

CELLS_BY_PROFILE = {
    "lexical": ["lexical"],
    "rerank": ["lexical", "lexical_rerank"],
    "dense": ["dense"],
    "both": ["lexical", "lexical_rerank", "dense", "dense_rerank"],
}
LATENCY_CELL = {"lexical": "lexical", "rerank": "lexical_rerank", "dense": "dense", "both": "dense_rerank"}


def peak_rss_mb() -> float:
    peak = resource.getrusage(resource.RUSAGE_SELF).ru_maxrss
    return peak / (1024 * 1024) if sys.platform == "darwin" else peak / 1024


def sha_prefix(path: str, length: int = 12) -> str:
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()[:length]


def load_queries(dataset_path: str, heldout_path: str | None) -> list[dict]:
    dataset = json.loads(Path(dataset_path).read_text())
    queries = [
        {"id": q["id"], "query": q["query"], "group": q["relevance"]}
        for q in dataset["queries"]
        if q["relevance"] in ("provisional", "reviewed")
    ]
    if heldout_path:
        held = json.loads(Path(heldout_path).read_text())
        queries += [{"id": q["id"], "query": q["query"], "group": "heldout"} for q in held["queries"]]
    return queries


class Engine:
    """The four cells plus baselines, on one open store. Timings accumulate per call."""

    def __init__(self, connection, chunks: dict[int, Chunk], depth: int, embedder=None, reranker=None, index=None):
        self.connection, self.chunks, self.depth = connection, chunks, depth
        self.embedder, self.reranker = embedder, reranker
        self.index_ids = np.array(sorted(chunks))
        self.index = index
        self.documents = {cid: c.model_document()[0] for cid, c in chunks.items()}
        self.stage: dict[str, float] = {}

    def _tick(self, name: str, started: float) -> None:
        self.stage[name] = self.stage.get(name, 0.0) + (time.perf_counter() - started) * 1000.0

    def lexical_shortlist(self, query: str) -> tuple[list[int], str]:
        started = time.perf_counter()
        result = lexical.shortlist(self.connection, query, self.depth)
        self._tick("candidates_ms", started)
        return result

    def dense_shortlist(self, query: str) -> tuple[list[int], list[float]]:
        started = time.perf_counter()
        vector = self.embedder.encode_query(query)
        self._tick("query_embedding_ms", started)
        started = time.perf_counter()
        similarity = self.index @ vector
        order = np.argsort(-similarity, kind="stable")[: self.depth]
        self._tick("candidates_ms", started)
        return [int(self.index_ids[i]) for i in order], [float(similarity[i]) for i in order]

    def rerank(self, query: str, ids: list[int]) -> tuple[list[int], list[float]]:
        if not ids:
            return [], []
        started = time.perf_counter()
        scores = self.reranker.score(query, [self.documents[i] for i in ids])
        self._tick("rerank_ms", started)
        order = sorted(range(len(ids)), key=lambda i: (-scores[i], i))  # ties keep original order
        return [ids[i] for i in order], [scores[i] for i in order]

    def run_cell(self, cell: str, query: str) -> list[int]:
        """The ids a cell would return before the five-result output policy."""
        if cell == "lexical":
            return self.lexical_shortlist(query)[0]
        if cell == "lexical_rerank":
            return self.rerank(query, self.lexical_shortlist(query)[0])[0]
        if cell == "dense":
            return self.dense_shortlist(query)[0]
        if cell == "dense_rerank":
            return self.rerank(query, self.dense_shortlist(query)[0])[0]
        raise ValueError(cell)

    def record(self, spec: dict, cells: list[str]) -> dict:
        query = spec["query"]
        row: dict = {
            "id": spec["id"],
            "group": spec["group"],
            "strict_top5": lexical.strict_only(self.connection, query, 5),
            "existing_diversified_cap5": lexical.existing_diversified_cap5(self.connection, query, self.chunks),
        }
        lexical_ids, row["lexical_match"] = self.lexical_shortlist(query)
        row["lexical"] = lexical_ids
        if "lexical_rerank" in cells:
            row["lexical_rerank"], row["lexical_rerank_scores"] = self.rerank(query, lexical_ids)
        if "dense" in cells:
            dense_ids, row["dense_similarity"] = self.dense_shortlist(query)
            row["dense"] = dense_ids
            if "dense_rerank" in cells:
                row["dense_rerank"], row["dense_rerank_scores"] = self.rerank(query, dense_ids)
        return row


def truncation_tables(engine: Engine, rows: list[dict], queries: dict[str, str]) -> dict:
    """Token counts and surviving characters for every model input seen: all chunks as the
    embedding index sees them, and each (query, chunk) pair the cross-encoder scored."""
    from models import retention

    out: dict = {}
    if engine.embedder is not None:
        out["embedder_chunks"] = {
            str(cid): vars(retention(engine.embedder.tokenizer, doc)) for cid, doc in engine.documents.items()
        }
    if engine.reranker is not None:
        pairs: dict[str, dict] = {}
        for row in rows:
            for key in ("lexical", "dense"):
                if key in row and f"{key}_rerank" in row:
                    for cid in row[key]:
                        pairs[f"{row['id']}:{cid}"] = vars(retention(engine.reranker.tokenizer, engine.documents[cid], queries[row["id"]]))
        out["reranker_pairs"] = pairs
    return out


def latency_samples(engine: Engine, cell: str, queries: list[dict], reps: int, warmups: int) -> dict:
    for _ in range(warmups):
        for spec in queries:
            engine.run_cell(cell, spec["query"])
    totals, stages = [], []
    for _ in range(reps):
        for spec in queries:
            engine.stage = {}
            started = time.perf_counter()
            returned = engine.run_cell(cell, spec["query"])
            elapsed = (time.perf_counter() - started) * 1000.0
            totals.append(elapsed)
            stages.append(dict(engine.stage))
            _ = sum(engine.chunks[i].text_bytes for i in returned[:5])  # the bytes handed back
    ordered = sorted(totals)
    p95 = ordered[min(len(ordered) - 1, int(round(0.95 * (len(ordered) - 1))))]
    names = sorted({name for stage in stages for name in stage})
    return {
        "cell": cell,
        "samples": len(totals),
        "median_ms": statistics.median(totals),
        "p95_ms": p95,
        "max_ms": ordered[-1],
        "stage_median_ms": {n: statistics.median(s.get(n, 0.0) for s in stages) for n in names},
    }


def environment(args) -> dict:
    import torch
    import transformers

    chip = subprocess.run(["sysctl", "-n", "machdep.cpu.brand_string"], capture_output=True, text=True).stdout.strip()
    memory = int(subprocess.run(["sysctl", "-n", "hw.memsize"], capture_output=True, text=True).stdout.strip() or 0)
    return {
        "python": platform.python_version(),
        "torch": torch.__version__,
        "transformers": transformers.__version__,
        "machine": f"{platform.machine()} {chip}, {memory / 2**30:.0f} GiB",
        "os": platform.platform(),
        "device": args.device,
        "db_sha256_12": sha_prefix(args.db),
        "dataset_sha256_12": sha_prefix(args.dataset),
        "heldout_sha256_8": sha_prefix(args.heldout, 8) if args.heldout else None,
    }


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--db", required=True)
    parser.add_argument("--dataset", required=True)
    parser.add_argument("--heldout")
    parser.add_argument("--profile", choices=CELLS_BY_PROFILE, required=True)
    parser.add_argument("--device", default="mps", choices=["mps", "cpu"])
    parser.add_argument("--embedder", default=None)
    parser.add_argument("--reranker", default=None)
    parser.add_argument("--depth", type=int, default=20)
    parser.add_argument("--reps", type=int, default=5)
    parser.add_argument("--warmups", type=int, default=1)
    parser.add_argument("--index-dir", required=True)
    parser.add_argument("--out", required=True)
    args = parser.parse_args()

    cells = CELLS_BY_PROFILE[args.profile]
    args.embedder = args.embedder or DEFAULT_EMBEDDER
    args.reranker = args.reranker or DEFAULT_RERANKER
    timings: dict = {}
    memory: dict = {}
    result: dict = {"profile": args.profile, "cells": cells, "depth": args.depth}

    started = time.perf_counter()
    if args.profile != "lexical":
        import models  # imports torch and transformers

        result["models"] = {}
        device = models.pick_device(args.device)
    timings["import_ms"] = (time.perf_counter() - started) * 1000.0
    memory["after_import_mb"] = peak_rss_mb()

    connection = connect_read_only(args.db)
    chunks = load_chunks(connection)
    queries = load_queries(args.dataset, args.heldout)
    query_text = {q["id"]: q["query"] for q in queries}

    embedder = reranker = index = None
    if "dense" in cells:
        started = time.perf_counter()
        embedder = models.Embedder(args.embedder, device)
        timings["load_embedder_ms"] = (time.perf_counter() - started) * 1000.0
        result["models"]["embedder"] = {"repo": args.embedder, "revision": models.model_revision(args.embedder)}
    if "lexical_rerank" in cells:
        started = time.perf_counter()
        reranker = models.Reranker(args.reranker, device)
        timings["load_reranker_ms"] = (time.perf_counter() - started) * 1000.0
        result["models"]["reranker"] = {"repo": args.reranker, "revision": models.model_revision(args.reranker)}
    memory["after_load_mb"] = peak_rss_mb()

    engine = Engine(connection, chunks, args.depth, embedder, reranker)
    if embedder is not None:
        documents = [engine.documents[i] for i in engine.index_ids]
        started = time.perf_counter()
        engine.index = embedder.encode(documents)
        models.synchronise(device)
        timings["initial_embedding_ms"] = (time.perf_counter() - started) * 1000.0  # first call: includes kernel set-up
        started = time.perf_counter()
        again = embedder.encode(documents)
        timings["repeat_embedding_ms"] = (time.perf_counter() - started) * 1000.0
        result["index_reproducible_max_abs_diff"] = float(np.abs(again - engine.index).max())
        index_path = Path(args.index_dir) / f"{args.embedder.split('/')[-1]}-{args.device}.npy"
        np.save(index_path, engine.index)
        result["index_bytes_fp32"] = index_path.stat().st_size
        started = time.perf_counter()
        engine.index = np.load(index_path)
        timings["index_load_ms"] = (time.perf_counter() - started) * 1000.0
        # first query of each kind pays any remaining one-off cost
        started = time.perf_counter()
        embedder.encode_query("warm up")
        timings["first_query_embedding_ms"] = (time.perf_counter() - started) * 1000.0
    if reranker is not None:
        started = time.perf_counter()
        reranker.score("warm up", [engine.documents[i] for i in engine.index_ids[:20]])
        timings["first_rerank_of_20_ms"] = (time.perf_counter() - started) * 1000.0
    memory["after_index_mb"] = peak_rss_mb()

    result["rankings"] = [engine.record(spec, cells) for spec in queries]
    result["truncation"] = truncation_tables(engine, result["rankings"], query_text)
    memory["after_quality_mb"] = peak_rss_mb()

    result["latency"] = latency_samples(engine, LATENCY_CELL[args.profile], queries, args.reps, args.warmups)
    memory["peak_rss_mb"] = peak_rss_mb()
    if args.profile != "lexical" and args.device == "mps":
        import torch

        memory["mps_driver_allocated_mb"] = torch.mps.driver_allocated_memory() / 2**20
        memory["mps_current_allocated_mb"] = torch.mps.current_allocated_memory() / 2**20

    result["timings"] = timings
    result["memory"] = memory
    result["process_wall_s"] = time.perf_counter() - PROCESS_START
    result["environment"] = environment(args) if args.profile != "lexical" else {"device": "none", "db_sha256_12": sha_prefix(args.db), "dataset_sha256_12": sha_prefix(args.dataset), "heldout_sha256_8": sha_prefix(args.heldout, 8) if args.heldout else None}
    Path(args.out).write_text(json.dumps(result))
    print(f"{args.profile}/{args.device}: wrote {args.out} ({result['latency']['median_ms']:.1f} ms median)")


if __name__ == "__main__":
    os.environ.setdefault("TOKENIZERS_PARALLELISM", "false")
    main()
