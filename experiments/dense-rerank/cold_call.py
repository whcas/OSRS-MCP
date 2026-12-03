"""The cost of loading the models on every call: start a fresh process N times, answer one
query with dense retrieval alone or with dense + rerank, and report wall time and the child's peak memory.

Each phase is timed inside the child; the parent adds process start-up (interpreter and
imports) by measuring wall time around the whole child.
"""
from __future__ import annotations

import argparse
import json
import resource
import statistics
import subprocess
import sys
import time

from pins import DEFAULT_EMBEDDER, DEFAULT_RERANKER

CHILD = r"""
import json, sys, time
t0 = time.perf_counter()
import numpy as np
import models
from corpus import connect_read_only, load_chunks
import lexical
device = models.pick_device(sys.argv[1])
t_import = time.perf_counter()
embedder = models.Embedder(sys.argv[2], device)
reranker = models.Reranker(sys.argv[3], device) if sys.argv[7] == "dense_rerank" else None
t_load = time.perf_counter()
chunks = load_chunks(connect_read_only(sys.argv[4]))
index = np.load(sys.argv[5])
ids = np.array(sorted(chunks))
t_index = time.perf_counter()
query = sys.argv[6]
vector = embedder.encode_query(query)
top = [int(ids[i]) for i in np.argsort(-(index @ vector), kind="stable")[:20]]
if reranker is not None:
    reranker.score(query, [chunks[i].model_document()[0] for i in top])
t_done = time.perf_counter()
print(json.dumps({"import_ms": (t_import - t0) * 1e3, "load_models_ms": (t_load - t_import) * 1e3,
                  "load_store_and_index_ms": (t_index - t_load) * 1e3, "first_query_ms": (t_done - t_index) * 1e3,
                  "in_process_total_ms": (t_done - t0) * 1e3}))
"""


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--db", required=True)
    parser.add_argument("--index", required=True)
    parser.add_argument("--device", default="mps")
    parser.add_argument("--embedder", default=DEFAULT_EMBEDDER)
    parser.add_argument("--reranker", default=DEFAULT_RERANKER)
    parser.add_argument("--mode", choices=["dense", "dense_rerank"], default="dense_rerank", help="models loaded for the one query")
    parser.add_argument("--query", default="how do quick prayers work")
    parser.add_argument("--runs", type=int, default=5)
    args = parser.parse_args()

    wall, peaks, phases = [], [], []
    for _ in range(args.runs):
        started = time.perf_counter()
        done = subprocess.run([sys.executable, "-c", CHILD, args.device, args.embedder, args.reranker, args.db, args.index, args.query, args.mode],
                              capture_output=True, text=True, check=True)
        wall.append((time.perf_counter() - started) * 1000.0)
        peaks.append(resource.getrusage(resource.RUSAGE_CHILDREN).ru_maxrss)  # running maximum over children
        phases.append(json.loads(done.stdout.strip().splitlines()[-1]))
    divisor = 1024 * 1024 if sys.platform == "darwin" else 1024
    summary = {"mode": args.mode, "device": args.device, "runs": args.runs, "wall_ms": wall,
               "wall_median_ms": statistics.median(wall), "child_peak_rss_mb_max": max(peaks) / divisor,
               "phase_median_ms": {k: statistics.median(p[k] for p in phases) for k in phases[0]}}
    print(json.dumps(summary, indent=1))


if __name__ == "__main__":
    main()
