"""Read-only view of a Wiki store built by `osrs-mcp wiki import`.

Wiki text never leaves this process: nothing here writes chunk text anywhere.
"""
from __future__ import annotations

import sqlite3
from dataclasses import dataclass

SECTION_SEPARATOR = " > "


@dataclass(frozen=True)
class Chunk:
    id: int
    page_id: int
    title: str
    section_path: str  # "" is the lead (text before the first heading)
    section_index: int
    chunk_index: int
    occurrence: int
    kind: str  # "prose" or "template_only"
    text: str

    @property
    def section_key(self) -> tuple[int, str, int]:
        """One section: a page, its full heading path and which of several
        same-named sections it is (the key the zero-hit fallback diversifies on)."""
        return (self.page_id, self.section_path, self.occurrence)

    @property
    def is_table(self) -> bool:
        return "{|" in self.text or "\n|-" in self.text

    @property
    def text_bytes(self) -> int:
        return len(self.text.encode("utf-8"))

    def model_document(self) -> tuple[str, int]:
        """Title, section path and chunk text as one model input, and the
        character offset at which the chunk text starts inside it."""
        header = self.title + "\n" + (self.section_path + "\n" if self.section_path else "")
        return header + self.text, len(header)


def connect_read_only(path: str) -> sqlite3.Connection:
    return sqlite3.connect(f"file:{path}?mode=ro", uri=True)


def load_chunks(connection: sqlite3.Connection) -> dict[int, Chunk]:
    rows = connection.execute(
        """SELECT chunk.id, chunk.page_id, page.title, chunk.section_path, chunk.section_index,
                  chunk.chunk_index, chunk.section_occurrence, chunk.kind, chunk.text
           FROM chunk JOIN page ON page.source_id = chunk.source_id AND page.page_id = chunk.page_id
           ORDER BY chunk.id"""
    ).fetchall()
    return {
        row[0]: Chunk(row[0], row[1], row[2], row[3].replace("\n", SECTION_SEPARATOR), row[4], row[5], row[6], row[7], row[8])
        for row in rows
    }
