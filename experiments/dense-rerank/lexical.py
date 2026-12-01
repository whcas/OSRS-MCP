"""Python replica of the store's keyword search and the zero-hit fallback.

Mirrors `src/wiki/store/search.rs` as of the zero-hit fallback trial (PR #124): strict
all-words FTS5 search ordered by bm25, then page, section and chunk; when that finds nothing,
an any-content-word retry over at most eight terms. `check_replica.py` compares it with the
real binary's recorded output so a drift is visible.
"""
from __future__ import annotations

import sqlite3

from corpus import Chunk

MAX_BROADENED_TERMS = 8
MAX_BROADENED_CANDIDATES = 50
MAX_BROADENED_HITS = 5
STOPWORDS = frozenset(
    "a an the of to in on at for and or but is are was were be do does did how what which when where "
    "why who can could should would will i my me we you your it its that this with by from as if so "
    "than then about each into".split()
)

_SQL = """SELECT chunk.id FROM chunk_fts JOIN chunk ON chunk.id = chunk_fts.rowid
          WHERE chunk_fts MATCH ?1
          ORDER BY chunk_fts.rank, chunk.page_id, chunk.section_index, chunk.chunk_index
          LIMIT ?2"""


def _quoted(word: str) -> str:
    return '"' + word.replace('"', '""') + '"'


def _trim_non_alphanumeric(word: str) -> str:
    start, end = 0, len(word)
    while start < end and not word[start].isalnum():
        start += 1
    while end > start and not word[end - 1].isalnum():
        end -= 1
    return word[start:end]


def strict_expression(query: str) -> str:
    return " ".join(_quoted(word) for word in query.split())


def broadened_expression(query: str) -> str | None:
    words = query.split()
    seen: list[str] = []
    terms: list[str] = []
    for word in words:
        folded = word.lower()
        bare = _trim_non_alphanumeric(folded)
        if not bare or bare in STOPWORDS or folded in seen:
            continue
        if len(terms) == MAX_BROADENED_TERMS:
            break
        terms.append(_quoted(word))
        seen.append(folded)
    if not terms or (len(terms) == 1 and len(words) == 1):
        return None
    return " OR ".join(terms)


def search_ids(connection: sqlite3.Connection, expression: str, limit: int) -> list[int]:
    return [row[0] for row in connection.execute(_SQL, (expression, limit))]


def shortlist(connection: sqlite3.Connection, query: str, depth: int) -> tuple[list[int], str]:
    """Chunk ids in original BM25 order and how they matched: "all_words", "any_content_word"
    (strict search found nothing) or "none"."""
    strict = search_ids(connection, strict_expression(query), depth)
    if strict:
        return strict, "all_words"
    expression = broadened_expression(query)
    if expression is None:
        return [], "none"
    found = search_ids(connection, expression, depth)
    return found, ("any_content_word" if found else "none")


def strict_only(connection: sqlite3.Connection, query: str, limit: int) -> list[int]:
    return search_ids(connection, strict_expression(query), limit)


def one_chunk_per_section(ids: list[int], chunks: dict[int, Chunk]) -> list[int]:
    """Keep the first (best-ranked) chunk of each section, in rank order."""
    seen: set[tuple[int, str, int]] = set()
    kept: list[int] = []
    for chunk_id in ids:
        key = chunks[chunk_id].section_key
        if key not in seen:
            seen.add(key)
            kept.append(chunk_id)
    return kept


def existing_diversified_cap5(connection: sqlite3.Connection, query: str, chunks: dict[int, Chunk]) -> list[int]:
    """The zero-hit fallback as built in PR #124: a strict match is returned unchanged (first
    five here); otherwise the best 50 any-word candidates, one chunk per section, capped at 5."""
    strict = search_ids(connection, strict_expression(query), MAX_BROADENED_HITS)
    if strict:
        return strict
    expression = broadened_expression(query)
    if expression is None:
        return []
    candidates = search_ids(connection, expression, MAX_BROADENED_CANDIDATES)
    return one_chunk_per_section(candidates, chunks)[:MAX_BROADENED_HITS]
