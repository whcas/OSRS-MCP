"""Score the run files against the benchmark and print the comparison as Markdown.

Reads the JSON that `run.py` wrote (chunk ids only) plus the store and dataset, so it can show
titles and section paths, byte counts and yes/no content checks. It never prints chunk text.
"""
from __future__ import annotations

import argparse
import json
import statistics
from pathlib import Path

import lexical
import scoring
from corpus import Chunk, connect_read_only, load_chunks

POLICIES = {
    "first five": lambda ids, chunks: ids[:5],
    "one chunk per section": lambda ids, chunks: lexical.one_chunk_per_section(ids, chunks)[:5],
}
CELLS = [
    ("lexical", "L  Lexical, original order"),
    ("lexical_rerank", "L+R Lexical shortlist reranked"),
    ("dense", "D  Dense, original order"),
    ("dense_rerank", "D+R Dense shortlist reranked"),
]


def load_runs(out_dir: Path) -> dict[str, dict]:
    return {path.stem: json.loads(path.read_text()) for path in sorted(out_dir.glob("*.json"))}


def merge_rankings(runs: dict[str, dict], primary: str) -> dict[str, dict]:
    """One record per query, taken from the all-cells MPS run; the other profiles must agree on
    the cells they share (same shortlist, same order), which is checked and returned."""
    merged = {row["id"]: row for row in runs[primary]["rankings"]}
    for name, run in runs.items():
        if name == primary or name.endswith("-cpu"):
            continue
        for row in run["rankings"]:
            for cell in ("lexical", "lexical_rerank", "dense", "dense_rerank", "strict_top5", "existing_diversified_cap5"):
                if cell in row and cell in merged[row["id"]] and row[cell] != merged[row["id"]][cell]:
                    raise SystemExit(f"{name} disagrees with {primary} on {cell} for {row['id']}")
    return merged


def describe(chunk: Chunk) -> str:
    return f"{chunk.title} > {chunk.section_path or '(lead)'} [c{chunk.chunk_index}]"


class Context:
    def __init__(self, db: str, dataset_path: str, heldout_path: str | None) -> None:
        self.chunks = load_chunks(connect_read_only(db))
        self.dataset = json.loads(Path(dataset_path).read_text())
        self.aliases = scoring.build_aliases(self.dataset)
        self.heldout = json.loads(Path(heldout_path).read_text())["queries"] if heldout_path else []
        self.queries = {q["id"]: q for q in self.dataset["queries"]}
        self.judgements = {
            qid: scoring.judgements_for(q, self.chunks, self.aliases)
            for qid, q in self.queries.items()
            if q["relevance"] in ("provisional", "reviewed")
        }

    def in_scope(self, group: str, rows: dict[str, dict]) -> list[str]:
        """Queries of a tier that have at least one grade-2 section judgement the corpus can satisfy."""
        return [
            qid for qid, row in rows.items()
            if row["group"] == group and scoring.score([], self.judgements[qid], self.chunks, self.aliases).total > 0
        ]


def evaluate(ctx: Context, qids: list[str], outputs: dict[str, list[int]], ks=(1, 3, 5)) -> dict:
    total = 0
    satisfied = {k: 0 for k in ks}
    hit = {k: 0 for k in ks}
    reciprocal = []
    sizes = []
    for qid in qids:
        result = scoring.score(outputs[qid], ctx.judgements[qid], ctx.chunks, ctx.aliases)
        total += result.total
        for k in ks:
            found = result.satisfied_within(k)
            satisfied[k] += found
            hit[k] += found > 0
        first = result.first()
        reciprocal.append(1 / first if first else 0.0)
        sizes.append(sum(ctx.chunks[i].text_bytes for i in outputs[qid][:5]))
    return {"queries": len(qids), "judgements": total, "satisfied": satisfied, "hit": hit,
            "mrr": statistics.fmean(reciprocal) if reciprocal else 0.0,
            "bytes_mean": statistics.fmean(sizes) if sizes else 0.0, "bytes_max": max(sizes, default=0)}


def cell_outputs(rows: dict[str, dict], cell: str, policy: str, ctx: Context) -> dict[str, list[int]]:
    return {qid: POLICIES[policy](row[cell], ctx.chunks) for qid, row in rows.items() if cell in row}


def stage_one_table(ctx: Context, rows: dict[str, dict], group: str) -> list[str]:
    qids = ctx.in_scope(group, rows)
    lines = ["| Shortlist (depth 20) | Queries with expected section in top 20 | Grade-2 sections in top 20 | Mean shortlist size |", "|---|---|---|---|"]
    for cell, label in (("lexical", "Lexical (BM25, zero-hit fallback)"), ("dense", "Dense (BGE)")):
        outputs = {qid: rows[qid][cell] for qid in qids}
        result = evaluate(ctx, qids, outputs, ks=(20,))
        size = statistics.fmean(len(rows[qid][cell]) for qid in qids)
        lines.append(f"| {label} | {result['hit'][20]}/{result['queries']} | {result['satisfied'][20]}/{result['judgements']} | {size:.1f} |")
    return lines


def stage_two_table(ctx: Context, rows: dict[str, dict], group: str, policy: str) -> list[str]:
    qids = ctx.in_scope(group, rows)
    header = "| Cell | R@1 | R@3 | R@5 | Hit@5 | MRR | Mean bytes | Max bytes |"
    lines = [header, "|---|---|---|---|---|---|---|---|"]
    entries = [("Strict BM25 only (no fallback)", {q: rows[q]["strict_top5"] for q in qids}),
               ("Existing diversified cap-5 fallback", {q: rows[q]["existing_diversified_cap5"] for q in qids})]
    entries += [(label, {q: cell_outputs(rows, cell, policy, ctx)[q] for q in qids}) for cell, label in CELLS]
    dense = cell_outputs(rows, "dense", policy, ctx)
    entries.append(("Post hoc, not in the 2×2: strict BM25 hits, else dense", {q: rows[q]["strict_top5"] or dense[q] for q in qids}))
    for label, outputs in entries:
        r = evaluate(ctx, qids, outputs)
        total = r["judgements"]
        lines.append(f"| {label} | {r['satisfied'][1]}/{total} | {r['satisfied'][3]}/{total} | {r['satisfied'][5]}/{total} | {r['hit'][5]}/{r['queries']} | {r['mrr']:.2f} | {r['bytes_mean']:.0f} | {r['bytes_max']} |")
    return lines


def per_query_table(ctx: Context, rows: dict[str, dict], group: str, policy: str) -> list[str]:
    """First rank of the first satisfied grade-2 section, per query and cell ("-" = not in the list)."""
    qids = ctx.in_scope(group, rows)
    labels = ["strict", "existing", "L", "L+R", "D", "D+R", "L top20", "D top20"]
    lines = ["| Query | " + " | ".join(labels) + " |", "|---|" + "---|" * len(labels)]

    def rank(ids: list[int], qid: str) -> str:
        first = scoring.score(ids, ctx.judgements[qid], ctx.chunks, ctx.aliases).first()
        return str(first) if first else "-"

    for qid in qids:
        row = rows[qid]
        cells = [row["strict_top5"], row["existing_diversified_cap5"]]
        cells += [POLICIES[policy](row[c], ctx.chunks) for c, _ in CELLS]
        cells += [row["lexical"], row["dense"]]
        lines.append(f"| {qid} | " + " | ".join(rank(ids, qid) for ids in cells) + " |")
    return lines


def wins_and_regressions(ctx: Context, rows: dict[str, dict], group: str, policy: str) -> list[str]:
    qids = ctx.in_scope(group, rows)
    base = {q: POLICIES[policy](rows[q]["lexical"], ctx.chunks) for q in qids}
    lines = []
    for cell, label in CELLS[1:]:
        outputs = cell_outputs(rows, cell, policy, ctx)
        gained, lost, moved = [], [], []
        for qid in qids:
            before = scoring.score(base[qid], ctx.judgements[qid], ctx.chunks, ctx.aliases)
            after = scoring.score(outputs[qid], ctx.judgements[qid], ctx.chunks, ctx.aliases)
            if after.satisfied_within(5) > before.satisfied_within(5):
                gained.append(qid)
            elif after.satisfied_within(5) < before.satisfied_within(5):
                lost.append(qid)
            elif (before.first() or 99) != (after.first() or 99):
                moved.append(f"{qid} ({before.first() or '-'}→{after.first() or '-'})")
        lines.append(f"- **{label} vs L:** more sections in top 5: {gained or 'none'}; fewer: {lost or 'none'}; first rank moved: {moved or 'none'}")
    return lines


def heldout_table(ctx: Context, rows: dict[str, dict], policy: str) -> list[str]:
    specs = {q["id"]: q for q in ctx.heldout}

    def answer_rank(ids: list[int], spec: dict, require_marker: bool) -> int | None:
        for position, cid in enumerate(ids, start=1):
            chunk = ctx.chunks[cid]
            if chunk.title != spec["page"] or not (chunk.section_path == spec["section"] or chunk.section_path.startswith(spec["section"] + " > ")):
                continue
            if not require_marker or spec["marker"].lower() in chunk.text.lower():
                return position
        return None

    qids = [qid for qid in rows if qid in specs]
    entries = [("Strict BM25 only", lambda r: r["strict_top5"]),
               ("Existing diversified cap-5 fallback", lambda r: r["existing_diversified_cap5"])]
    entries += [(label, (lambda c: lambda r: POLICIES[policy](r[c], ctx.chunks))(cell)) for cell, label in CELLS]
    lines = ["| Cell | Expected section in 5 | Answer-bearing chunk in 5 | Answer-bearing at rank 1 |", "|---|---|---|---|"]
    for label, take in entries:
        section = answer = first = 0
        for qid in qids:
            ids = take(rows[qid])
            section += answer_rank(ids, specs[qid], False) is not None
            rank = answer_rank(ids, specs[qid], True)
            answer += rank is not None
            first += rank == 1
        lines.append(f"| {label} | {section}/{len(qids)} | {answer}/{len(qids)} | {first}/{len(qids)} |")
    shortlist = ["| Shortlist (depth 20) | Answer-bearing chunk in top 20 |", "|---|---|"]
    for cell, label in (("lexical", "Lexical"), ("dense", "Dense")):
        found = sum(answer_rank(rows[q][cell], specs[q], True) is not None for q in qids)
        shortlist.append(f"| {label} | {found}/{len(qids)} |")
    return lines + [""] + shortlist


def show(ctx: Context, rows: dict[str, dict], qid: str, policy: str) -> list[str]:
    lines = [f"**{qid}** (output policy: {policy})"]
    row = rows[qid]
    for label, ids in [("strict", row["strict_top5"]), ("existing cap-5", row["existing_diversified_cap5"])] + [(l, POLICIES[policy](row[c], ctx.chunks)) for c, l in CELLS]:
        lines.append(f"- {label}: " + "; ".join(describe(ctx.chunks[i]) for i in ids))
    return lines


def rank_in(ids: list[int], ctx: Context, page: str, section: str) -> str:
    for position, cid in enumerate(ids, start=1):
        chunk = ctx.chunks[cid]
        if chunk.title == page and (chunk.section_path == section or chunk.section_path.startswith(section + " > ")):
            return str(position)
    return "-"


def answer_end(chunk: Chunk, qid: str) -> int | None:
    """Offset in the chunk text of the last character the answer needs, or None when the chunk
    does not hold it. Markers are names, codes and two-word fragments, not Wiki prose."""
    text = chunk.text
    if qid == "q031":
        if chunk.title == "Fairy ring" and chunk.section_path == "" and "Fairy Godfather" in text:
            return text.index("Fairy Godfather") + len("Fairy Godfather")
    elif qid == "q032":
        if chunk.title == "Fairytale II - Cure a Queen" and chunk.section_path == "Details" and "unlock access" in text:
            return text.index("unlock access") + len("unlock access")
    elif qid == "q033":
        if chunk.title == "Fairy ring" and 'id="AJR"' in text:
            start = text.index('id="AJR"')
            end = text.find("\n|- id=", start)
            end = len(text) if end == -1 else end
            destination = text.find("Rellekka", start, end)
            return destination + len("Rellekka") if destination != -1 else None
    return None


def survival(ctx: Context, qid: str, chunk_id: int, truncation: dict) -> str:
    """Whether the text the answer needs was inside what each model read."""
    chunk = ctx.chunks[chunk_id]
    needed = chunk.model_document()[1] + answer_end(chunk, qid)
    parts = []
    embedder = truncation.get("embedder_chunks", {}).get(str(chunk_id))
    if embedder:
        parts.append("embedding " + ("kept" if needed <= embedder["retained_chars"] else "CUT OFF"))
    pair = truncation.get("reranker_pairs", {}).get(f"{qid}:{chunk_id}")
    if pair:
        parts.append("cross-encoder " + ("kept" if needed <= pair["retained_chars"] else "CUT OFF"))
    return "; ".join(parts) or "not scored by a model"


def content_checks(ctx: Context, rows: dict[str, dict], truncation: dict, policy: str) -> list[str]:
    """Does the returned passage hold the answer, and did the models read that part of it?"""
    what = {
        "q031": "the lead states how the rings are unlocked (quest start plus permission from its named NPC)",
        "q032": "Details holds the note separating quest skills from the unlock",
        "q033": "a chunk holds the AJR row with its destination",
    }
    lines = ["| Query | Cell | Returned passage holds the answer | Rank | Answer text inside model input |", "|---|---|---|---|---|"]
    for qid in what:
        row = rows[qid]
        for label, ids in [("strict", row["strict_top5"]), ("existing cap-5", row["existing_diversified_cap5"])] + [(l, POLICIES[policy](row[c], ctx.chunks)) for c, l in CELLS]:
            winners = [(p, i) for p, i in enumerate(ids, start=1) if answer_end(ctx.chunks[i], qid) is not None]
            read = survival(ctx, qid, winners[0][1], truncation) if winners else "n/a"
            lines.append(f"| {qid} | {label} | {'yes' if winners else 'no'} | {winners[0][0] if winners else '-'} | {read} |")
    lines += ["", "Checks: " + "; ".join(f"{q}: {w}" for q, w in what.items())]
    return lines


# Facts about the blast furnace chunks, from reading them (no text kept): which of the two
# conditions each explains. "access": the quest to reach Keldagrim must be started. "fee": a
# payment is due every ten minutes below level 60 Smithing, waived at 60. Chunks absent here
# state neither.
H02_FACTS = {
    ("Blast Furnace", "Requirements", 0): {"access", "fee"},
    ("Pay-to-play Smithing training", "Fastest experience > Levels 40–99: Blast Furnace gold bars", 0): {"access", "fee"},
    ("Money making guide/Smelting steel bars at Blast Furnace", "", 1): {"fee"},
}


def h02_quality(ctx: Context, rows: dict[str, dict], policy: str) -> list[str]:
    """Answer quality for the blast furnace requirements query: full when the passages returned
    explain both conditions, partial when one, insufficient when neither."""
    row = rows["h02"]
    lines = ["| Cell | Requirements section returned | Marker result (frozen rule) | Access condition | Fee rule | Grade |", "|---|---|---|---|---|---|"]
    entries = [("Strict BM25 only", row["strict_top5"]), ("Existing diversified cap-5 fallback", row["existing_diversified_cap5"])]
    entries += [(label, POLICIES[policy](row[cell], ctx.chunks)) for cell, label in CELLS]
    for label, ids in entries:
        facts: set[str] = set()
        for cid in ids:
            chunk = ctx.chunks[cid]
            facts |= H02_FACTS.get((chunk.title, chunk.section_path, chunk.chunk_index), set())
        requirements = any(ctx.chunks[i].title == "Blast Furnace" and ctx.chunks[i].section_path == "Requirements" for i in ids)
        grade = "full" if facts >= {"access", "fee"} else "partial" if facts else "insufficient"
        lines.append(f"| {label} | {'yes' if requirements else 'section miss'} | {'hit' if requirements else 'miss'} | {'explained' if 'access' in facts else 'missing'} | {'explained' if 'fee' in facts else 'missing'} | {grade} |")
    return lines


def truncation_summary(ctx: Context, truncation: dict) -> list[str]:
    def split(chunk: Chunk) -> str:
        return "template-only" if chunk.kind == "template_only" else ("table" if chunk.is_table else "prose")

    lines = []
    chunks_trunc = truncation["embedder_chunks"]
    lines += ["| Embedding input (all chunks, 512-token limit) | Chunks | Truncated | Median chars dropped when truncated |", "|---|---|---|---|"]
    for name in ("prose", "table", "template-only", "all"):
        ids = [int(i) for i in chunks_trunc if name == "all" or split(ctx.chunks[int(i)]) == name]
        cut = [i for i in ids if chunks_trunc[str(i)]["truncated"]]
        dropped = [len(ctx.chunks[i].model_document()[0]) - chunks_trunc[str(i)]["retained_chars"] for i in cut]
        lines.append(f"| {name} | {len(ids)} | {len(cut)} ({100 * len(cut) / max(len(ids), 1):.0f}%) | {statistics.median(dropped) if dropped else 0:.0f} |")
    pairs = truncation.get("reranker_pairs", {})
    if pairs:
        lines += ["", "| Cross-encoder input (distinct query–chunk pairs scored) | Pairs | Truncated |", "|---|---|---|"]
        for name in ("prose", "table", "template-only", "all"):
            keys = [k for k in pairs if name == "all" or split(ctx.chunks[int(k.split(":")[1])]) == name]
            cut = [k for k in keys if pairs[k]["truncated"]]
            lines.append(f"| {name} | {len(keys)} | {len(cut)} ({100 * len(cut) / max(len(keys), 1):.0f}%) |")
    return lines


def practicality(runs: dict[str, dict], db: str) -> list[str]:
    lines = ["| Run | Device | Cell timed | Median ms | p95 ms | Peak RSS MB | MPS allocated MB |", "|---|---|---|---|---|---|---|"]
    for name, run in runs.items():
        latency, memory = run["latency"], run["memory"]
        lines.append(f"| {name} | {run['environment']['device']} | {latency['cell']} | {latency['median_ms']:.1f} | {latency['p95_ms']:.1f} | {memory['peak_rss_mb']:.0f} | {memory.get('mps_driver_allocated_mb', 0):.0f} |")
    lines += ["", "Stage medians (ms):"]
    for name, run in runs.items():
        lines.append(f"- {name}: " + ", ".join(f"{k} {v:.2f}" for k, v in run["latency"]["stage_median_ms"].items()))
    lines += ["", "Start-up and indexing (ms):"]
    for name, run in runs.items():
        lines.append(f"- {name}: " + ", ".join(f"{k.removesuffix('_ms')} {v:.0f}" for k, v in run["timings"].items()))
    lines.append(f"- store file: {Path(db).stat().st_size / 1e6:.2f} MB")
    return lines


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--db", required=True)
    parser.add_argument("--dataset", required=True)
    parser.add_argument("--heldout")
    parser.add_argument("--out-dir", required=True)
    parser.add_argument("--primary", default="both-mps")
    args = parser.parse_args()

    runs = load_runs(Path(args.out_dir))
    rows = merge_rankings(runs, args.primary)
    ctx = Context(args.db, args.dataset, args.heldout)
    truncation = runs[args.primary]["truncation"]
    out: list[str] = []
    for policy in POLICIES:
        out.append(f"## Output policy: {policy}\n")
        for group in ("reviewed", "provisional"):
            qids = ctx.in_scope(group, rows)
            out += [f"### {group} queries ({len(qids)} with an available grade-2 section)\n"]
            if policy == "first five":
                out += stage_one_table(ctx, rows, group) + [""]
            out += stage_two_table(ctx, rows, group, policy) + ["", "First satisfied rank per query:", ""] + per_query_table(ctx, rows, group, policy) + ["", *wins_and_regressions(ctx, rows, group, policy), ""]
        out += ["### held-out (self-written, not human-reviewed; local only)\n"] + heldout_table(ctx, rows, policy) + [""]
        out += ["### specific queries\n"]
        for qid in ("q005", "q027"):
            out += show(ctx, rows, qid, policy) + [""]
        out += content_checks(ctx, rows, truncation, policy) + [""]
        out += ["### h02 answer quality (blast furnace requirements; held-out, not human-reviewed)\n"] + h02_quality(ctx, rows, policy) + [""]
    out += ["## Shortlist position of named targets\n", "| Query | Target | L top 20 | D top 20 | L+R | D+R |", "|---|---|---|---|---|---|"]
    for qid, page, section in (("q005", "Prayer", "Conflicting prayers"), ("q027", "Hardcore Worlds", "Death > Reset"), ("q027", "Hardcore Worlds", "Death > Transfer")):
        row = rows[qid]
        out.append(f"| {qid} | {page} > {section} | {rank_in(row['lexical'], ctx, page, section)} | {rank_in(row['dense'], ctx, page, section)} | {rank_in(row['lexical_rerank'], ctx, page, section)} | {rank_in(row['dense_rerank'], ctx, page, section)} |")
    out += ["", "## Truncation\n"] + truncation_summary(ctx, truncation) + ["", "## Practicality\n"] + practicality(runs, args.db)
    text = "\n".join(out)
    (Path(args.out_dir) / "report.md").write_text(text)
    print(text)


if __name__ == "__main__":
    main()
