"""Score the dense cell of any run file (for example a smaller embedding model) with the same
rules as report.py, under both output policies, and print one line per tier."""
from __future__ import annotations

import argparse
import json
from pathlib import Path

from report import POLICIES, Context, evaluate


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--db", required=True)
    parser.add_argument("--dataset", required=True)
    parser.add_argument("--heldout", required=True)
    parser.add_argument("--run", required=True)
    args = parser.parse_args()
    ctx = Context(args.db, args.dataset, args.heldout)
    run = json.loads(Path(args.run).read_text())
    rows = {row["id"]: row for row in run["rankings"]}
    for policy in POLICIES:
        for group in ("reviewed", "provisional"):
            qids = ctx.in_scope(group, rows)
            outputs = {q: POLICIES[policy](rows[q]["dense"], ctx.chunks) for q in qids}
            r = evaluate(ctx, qids, outputs)
            top20 = evaluate(ctx, qids, {q: rows[q]["dense"] for q in qids}, ks=(20,))
            print(f"{policy} | {group}: in top 20 {top20['hit'][20]}/{r['queries']} queries; R@1 {r['satisfied'][1]}/{r['judgements']} R@3 {r['satisfied'][3]}/{r['judgements']} R@5 {r['satisfied'][5]}/{r['judgements']} hit@5 {r['hit'][5]}/{r['queries']} MRR {r['mrr']:.2f}")


if __name__ == "__main__":
    main()
