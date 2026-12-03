"""The benchmark's matching and availability rules, applied to chunk ids.

Follows `eval/wiki-retrieval/README.md` (dataset v0.2.0): a hit satisfies a judgement when it is
on the judged page and its section path equals the judged path or lies beneath it; the empty
path is the lead and matches only the lead; a `null` section matches any section of the page. A
judgement is satisfied once however many chunks match it, and only judgements whose section has
usable prose can be satisfied (template-only sections are a known coverage gap, not a ranking
result). Reviewed and provisional queries are never mixed.
"""
from __future__ import annotations

from dataclasses import dataclass

from corpus import SECTION_SEPARATOR, Chunk


def title_key(title: str) -> str:
    title = title.replace("_", " ").strip()
    return title[:1].lower() + title[1:]


@dataclass(frozen=True)
class Judgement:
    page: str  # canonical title
    section: str | None  # None: any section; "": the lead
    grade: int
    state: str  # available, page_missing, section_missing or template_only


def _covers(judged: str, path: str) -> bool:
    if judged == "":
        return path == ""
    return path == judged or path.startswith(judged + SECTION_SEPARATOR)


def matches(judgement: Judgement, chunk: Chunk, aliases: dict[str, str]) -> bool:
    if aliases.get(title_key(chunk.title), title_key(chunk.title)) != title_key(judgement.page):
        return False
    return judgement.section is None or _covers(judgement.section, chunk.section_path)


def build_aliases(dataset: dict) -> dict[str, str]:
    """Every requested or canonical title of a judged page, folded, mapped to the canonical one."""
    aliases: dict[str, str] = {}
    for page in dataset["pages"]:
        canonical = title_key(page["title"])
        aliases[canonical] = canonical
        for requested in page.get("requested_as", []):
            aliases[title_key(requested)] = canonical
    return aliases


def judgements_for(query: dict, chunks: dict[int, Chunk], aliases: dict[str, str]) -> list[Judgement]:
    by_page: dict[str, list[Chunk]] = {}
    for chunk in chunks.values():
        by_page.setdefault(aliases.get(title_key(chunk.title), title_key(chunk.title)), []).append(chunk)
    judged = []
    for raw in query["judgements"]:
        canonical = aliases.get(title_key(raw["page"]), title_key(raw["page"]))
        page_chunks = by_page.get(canonical, [])
        section = raw["section"]
        judged.append(Judgement(raw["page"], section, raw["grade"], _state(page_chunks, section)))
    return judged


def _state(page_chunks: list[Chunk], section: str | None) -> str:
    if not page_chunks:
        return "page_missing"
    if section is None:
        return "available"
    beneath = [c for c in page_chunks if _covers(section, c.section_path)]
    if not beneath:
        return "section_missing"
    return "available" if any(c.kind == "prose" for c in beneath) else "template_only"


def first_rank(ids: list[int], judgement: Judgement, chunks: dict[int, Chunk], aliases: dict[str, str]) -> int | None:
    for position, chunk_id in enumerate(ids, start=1):
        if matches(judgement, chunks[chunk_id], aliases):
            return position
    return None


@dataclass
class QueryScore:
    """Grade-2 section judgements that are available, and where each was first satisfied."""

    ranks: list[int | None]  # one per available grade-2 section judgement
    unavailable: int  # grade-2 section judgements the corpus cannot satisfy

    def satisfied_within(self, k: int) -> int:
        return sum(1 for rank in self.ranks if rank is not None and rank <= k)

    @property
    def total(self) -> int:
        return len(self.ranks)

    def first(self) -> int | None:
        found = [rank for rank in self.ranks if rank is not None]
        return min(found) if found else None


def score(ids: list[int], judgements: list[Judgement], chunks: dict[int, Chunk], aliases: dict[str, str]) -> QueryScore:
    section_grade2 = [j for j in judgements if j.grade == 2 and j.section is not None]
    available = [j for j in section_grade2 if j.state == "available"]
    return QueryScore([first_rank(ids, j, chunks, aliases) for j in available], len(section_grade2) - len(available))
