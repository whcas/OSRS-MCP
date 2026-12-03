"""Check the Python lexical replica against recorded output of the real `osrs-mcp wiki search`.

`--recorded` is a JSON file {query_id: {"hits": [[title, section_or_null], ...]}} made by running
the zero-hit-fallback build over the benchmark queries (titles and section paths only).
Prints a mismatch for every query whose first five hits differ, then a summary.
"""
from __future__ import annotations

import argparse
import json
from pathlib import Path

import lexical
from corpus import connect_read_only, load_chunks


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--db", required=True)
    parser.add_argument("--dataset", required=True)
    parser.add_argument("--recorded", required=True)
    args = parser.parse_args()
    connection = connect_read_only(args.db)
    chunks = load_chunks(connection)
    queries = {q["id"]: q["query"] for q in json.loads(Path(args.dataset).read_text())["queries"]}
    recorded = json.loads(Path(args.recorded).read_text())
    compared = mismatched = 0
    for query_id, entry in sorted(recorded.items()):
        ids = lexical.existing_diversified_cap5(connection, queries[query_id], chunks)
        mine = [(chunks[i].title, chunks[i].section_path or None) for i in ids]
        theirs = [tuple(hit) for hit in entry["hits"][:5]]
        compared += 1
        if mine != theirs:
            mismatched += 1
            print(f"MISMATCH {query_id}: replica returned {len(mine)} hits, binary {len(theirs)}")
    print(f"{compared} queries compared, {mismatched} differ")


if __name__ == "__main__":
    main()
