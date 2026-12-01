"""Compare zero-hit fallback strategies on saved rankings (no model is run).

Strict hits are always returned unchanged (the first five strict matches). On a strict miss the
strategies differ only in how the five returned passages are chosen, and all of them use the same
section-diversity policy (one chunk per section, then the first five):

  existing  the fallback of PR #124: best 50 any-word BM25 candidates, diversified, capped at 5
  lexical   the any-word BM25 candidates, depth 20, diversified
  dense     the dense top 20, diversified            ("strict, then dense")
  rrf       reciprocal rank fusion of the lexical and dense depth-20 lists, diversified

Reciprocal rank fusion scores a chunk as the sum over the lists that contain it of 1 / (RRF_K + rank),
ranks starting at 1; ties go to the better best rank, then the lower chunk id.

RRF_K was fixed at 60, the value from the original reciprocal rank fusion paper, before this script
was first run. It was not tuned and there was no sweep. The script is committed before its output.
"""
from __future__ import annotations

import argparse
import json
from pathlib import Path

import lexical
import scoring
from report import H02_FACTS, Context, answer_end, describe, evaluate

RRF_K = 60


def fuse(lists: list[list[int]], k: int = RRF_K) -> list[int]:
    score: dict[int, float] = {}
    best: dict[int, int] = {}
    for ranked in lists:
        for rank, chunk_id in enumerate(ranked, start=1):
            score[chunk_id] = score.get(chunk_id, 0.0) + 1.0 / (k + rank)
            best[chunk_id] = min(best.get(chunk_id, rank), rank)
    return sorted(score, key=lambda i: (-score[i], best[i], i))


def returned(strategy: str, row: dict, ctx: Context) -> list[int]:
    """The five passages a strategy returns for one query."""
    diversified = lambda ids: lexical.one_chunk_per_section(ids, ctx.chunks)[:5]  # noqa: E731
    if strategy == "dense, no strict first":
        return diversified(row["dense"])
    if row["strict_top5"]:
        return row["strict_top5"]
    if strategy == "existing":
        return row["existing_diversified_cap5"]
    if strategy == "lexical":
        return diversified(row["lexical"])
    if strategy == "dense":
        return diversified(row["dense"])
    if strategy == "rrf":
        return diversified(fuse([row["lexical"], row["dense"]]))
    raise ValueError(strategy)


STRATEGIES = ["existing", "lexical", "dense", "rrf", "dense, no strict first"]
LABELS = {
    "existing": "Strict, else existing fallback (#124)",
    "lexical": "Strict, else lexical depth 20",
    "dense": "Strict, else dense",
    "rrf": f"Strict, else RRF of lexical and dense (k={RRF_K})",
    "dense, no strict first": "Dense only, no strict first (reference)",
}


def satisfied_sections(ctx: Context, qids: list[str], outputs: dict[str, list[int]]) -> set[str]:
    found = set()
    for qid in qids:
        for judgement in ctx.judgements[qid]:
            if judgement.grade != 2 or judgement.section is None or judgement.state != "available":
                continue
            if scoring.first_rank(outputs[qid], judgement, ctx.chunks, ctx.aliases):
                found.add(f"{qid}: {judgement.page} > {judgement.section or '(lead)'}")
    return found


def tier_tables(ctx: Context, rows: dict[str, dict], group: str) -> list[str]:
    qids = ctx.in_scope(group, rows)
    out = {s: {q: returned(s, rows[q], ctx) for q in qids} for s in STRATEGIES}
    lines = [f"### {group} ({len(qids)} queries, grade-2 sections the corpus can satisfy)", "",
             "| Strategy | R@1 | R@3 | R@5 | Hit@5 | MRR | Mean / max bytes |", "|---|---|---|---|---|---|---|"]
    for strategy in STRATEGIES:
        r = evaluate(ctx, qids, out[strategy])
        t = r["judgements"]
        lines.append(f"| {LABELS[strategy]} | {r['satisfied'][1]}/{t} | {r['satisfied'][3]}/{t} | {r['satisfied'][5]}/{t} | {r['hit'][5]}/{r['queries']} | {r['mrr']:.2f} | {r['bytes_mean']:.0f} / {r['bytes_max']} |")
    found = {s: satisfied_sections(ctx, qids, out[s]) for s in STRATEGIES}
    lines += ["", "Grade-2 sections returned within five, gained and lost between strategies:", ""]
    for new, old in (("lexical", "existing"), ("dense", "existing"), ("rrf", "existing"), ("rrf", "dense"), ("rrf", "lexical")):
        gained, lost = sorted(found[new] - found[old]), sorted(found[old] - found[new])
        lines.append(f"- **{LABELS[new]}** vs **{LABELS[old]}**: gains {gained or 'none'}; loses {lost or 'none'}")
    return lines


def rank_of(ctx: Context, ids: list[int], page: str, section: str) -> str:
    for position, cid in enumerate(ids, start=1):
        chunk = ctx.chunks[cid]
        if chunk.title == page and (chunk.section_path == section or chunk.section_path.startswith(section + " > ")):
            return str(position)
    return "-"


def regression_checks(ctx: Context, rows: dict[str, dict]) -> list[str]:
    lines = ["| Check | " + " | ".join(STRATEGIES) + " |", "|---|" + "---|" * len(STRATEGIES)]

    def row_for(label: str, test) -> None:
        lines.append(f"| {label} | " + " | ".join(test(returned(s, rows[label.split()[0].lower()], ctx)) for s in STRATEGIES) + " |")

    row_for("q005 rank of Prayer > Conflicting prayers", lambda ids: rank_of(ctx, ids, "Prayer", "Conflicting prayers"))
    row_for("q027 ranks of Death > Reset / Transfer", lambda ids: f"{rank_of(ctx, ids, 'Hardcore Worlds', 'Death > Reset')} / {rank_of(ctx, ids, 'Hardcore Worlds', 'Death > Transfer')}")
    for qid, what in (("q031", "lead holds the unlock condition"), ("q032", "Details holds the skills note"), ("q033", "AJR row with its destination")):
        def test(ids: list[int], qid: str = qid) -> str:
            hits = [p for p, i in enumerate(ids, start=1) if answer_end(ctx.chunks[i], qid) is not None]
            return str(hits[0]) if hits else "none"
        row_for(f"{qid} rank of passage where {what}", test)
    return lines


def h02_lines(ctx: Context, rows: dict[str, dict]) -> list[str]:
    lines = ["| Strategy | Requirements section returned | Access condition | Fee rule | Do the five jointly answer? |", "|---|---|---|---|---|"]
    for strategy in STRATEGIES:
        ids = returned(strategy, rows["h02"], ctx)
        facts: set[str] = set()
        for cid in ids:
            chunk = ctx.chunks[cid]
            facts |= H02_FACTS.get((chunk.title, chunk.section_path, chunk.chunk_index), set())
        requirements = any(ctx.chunks[i].title == "Blast Furnace" and ctx.chunks[i].section_path == "Requirements" for i in ids)
        grade = "yes (full)" if facts >= {"access", "fee"} else "partial" if facts else "no"
        lines.append(f"| {LABELS[strategy]} | {'yes' if requirements else 'no'} | {'explained' if 'access' in facts else 'missing'} | {'explained' if 'fee' in facts else 'missing'} | {grade} |")
    lines += ["", "Returned passages for h02 (title > section [chunk]):"]
    for strategy in STRATEGIES:
        lines.append(f"- {LABELS[strategy]}: " + "; ".join(describe(ctx.chunks[i]) for i in returned(strategy, rows["h02"], ctx)))
    return lines


def heldout_lines(ctx: Context, rows: dict[str, dict]) -> list[str]:
    specs = {q["id"]: q for q in ctx.heldout}

    def answer_rank(ids: list[int], spec: dict) -> int | None:
        for position, cid in enumerate(ids, start=1):
            chunk = ctx.chunks[cid]
            on_section = chunk.title == spec["page"] and (chunk.section_path == spec["section"] or chunk.section_path.startswith(spec["section"] + " > "))
            if on_section and spec["marker"].lower() in chunk.text.lower():
                return position
        return None

    lines = ["| Strategy | Answer-bearing chunk in five | At rank 1 | Misses |", "|---|---|---|---|"]
    for strategy in STRATEGIES:
        ranks = {q: answer_rank(returned(strategy, rows[q], ctx), s) for q, s in specs.items()}
        found = sum(r is not None for r in ranks.values())
        lines.append(f"| {LABELS[strategy]} | {found}/{len(specs)} | {sum(r == 1 for r in ranks.values())}/{len(specs)} | {sorted(q for q, r in ranks.items() if r is None) or 'none'} |")
    return lines


def table_survival(ctx: Context, run: dict) -> list[str]:
    """For table chunks that hold a known answer, whether that text lay inside what each model read."""
    truncation = run["truncation"]
    cases: list[tuple[str, int, int]] = []  # label, chunk id, offset in chunk text where the answer ends
    for qid in ("q033",):
        for chunk in ctx.chunks.values():
            end = answer_end(chunk, qid)
            if end is not None and chunk.is_table:
                cases.append((f"{qid} AJR row and destination", chunk.id, end))
    for spec in ctx.heldout:
        for chunk in ctx.chunks.values():
            on_section = chunk.title == spec["page"] and (chunk.section_path == spec["section"] or chunk.section_path.startswith(spec["section"] + " > "))
            marker = spec["marker"].lower()
            if on_section and chunk.is_table and marker in chunk.text.lower():
                cases.append((f"{spec['id']} marker", chunk.id, chunk.text.lower().index(marker) + len(marker)))
    lines = ["| Case | Chunk tokens (embedder) | Answer ends at char | Embedder reads up to char | Cross-encoder reads up to char | Survived |", "|---|---|---|---|---|---|"]
    for label, cid, end in cases:
        chunk = ctx.chunks[cid]
        needed = chunk.model_document()[1] + end
        emb = truncation["embedder_chunks"][str(cid)]
        pair = next((v for k, v in truncation["reranker_pairs"].items() if k.endswith(f":{cid}") and k.split(":")[0] == label.split()[0]), None)
        reads_pair = f"{pair['retained_chars']}" if pair else "not scored"
        ok = [f"embedder {'yes' if needed <= emb['retained_chars'] else 'NO'}"]
        if pair:
            ok.append(f"cross-encoder {'yes' if needed <= pair['retained_chars'] else 'NO'}")
        lines.append(f"| {label} | {emb['tokens']} | {needed} | {emb['retained_chars']} | {reads_pair} | {'; '.join(ok)} |")
    lines += ["", "A table without a known answer row, for context (how much of the chunk each model read):", "",
              "| Case | Chunk tokens | Chunk characters in model input | Embedder reads | Cross-encoder reads |", "|---|---|---|---|---|"]
    for chunk in ctx.chunks.values():
        if chunk.title == "Prayer" and chunk.section_path == "Conflicting prayers":
            document = chunk.model_document()[0]
            emb = truncation["embedder_chunks"][str(chunk.id)]
            pair = truncation["reranker_pairs"].get(f"q005:{chunk.id}")
            lines.append(f"| q005 Prayer > Conflicting prayers | {emb['tokens']} | {len(document)} | {emb['retained_chars']} ({100 * emb['retained_chars'] // len(document)}%) | {pair['retained_chars'] if pair else 'not scored'} ({100 * pair['retained_chars'] // len(document) if pair else 0}%) |")
    return lines


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--db", required=True)
    parser.add_argument("--dataset", required=True)
    parser.add_argument("--heldout", required=True)
    parser.add_argument("--run", required=True, help="the all-cells run file written by run.py (both-mps.json)")
    parser.add_argument("--out")
    args = parser.parse_args()
    ctx = Context(args.db, args.dataset, args.heldout)
    run = json.loads(Path(args.run).read_text())
    rows = {row["id"]: row for row in run["rankings"]}
    out = [f"## Fallback strategies (RRF k={RRF_K}, fixed beforehand)", ""]
    for group in ("reviewed", "provisional"):
        out += tier_tables(ctx, rows, group) + [""]
    out += ["### Regression checks (first rank within the five returned; none = not returned)", ""] + regression_checks(ctx, rows) + [""]
    out += ["### h02: do the five returned passages jointly answer?", ""] + h02_lines(ctx, rows) + [""]
    out += ["### Held-out (10 self-written, not human-reviewed)", ""] + heldout_lines(ctx, rows) + [""]
    out += ["### Table chunks with a known answer: did it survive the token cutoff?", ""] + table_survival(ctx, run)
    text = "\n".join(out)
    if args.out:
        Path(args.out).write_text(text)
    print(text)


if __name__ == "__main__":
    main()
