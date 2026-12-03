"""BGE embedding model and BGE cross-encoder, used exactly as their model cards document.

Embedding (bge-*-en-v1.5): CLS pooling, L2 normalisation, the query instruction on queries only.
Reranker (bge-reranker-*): (query, passage) pairs, one relevance logit each, max length 512.
Both truncate to 512 tokens; `retained_chars` reports how much of a passage that keeps.
"""
from __future__ import annotations

import time
from dataclasses import dataclass

import numpy as np
import torch
from huggingface_hub import snapshot_download
from transformers import AutoModel, AutoModelForSequenceClassification, AutoTokenizer

from pins import PINNED_REVISIONS

QUERY_INSTRUCTION = "Represent this sentence for searching relevant passages: "
MAX_LENGTH = 512
_WEIGHT_PATTERNS = ["*.json", "*.txt", "model.safetensors", "*.model", "tokenizer*", "sentencepiece*"]


def local_snapshot(repo: str) -> str:
    """Path of the pinned revision of `repo`, downloading it first if it is not cached."""
    if repo not in PINNED_REVISIONS:
        raise SystemExit(f"{repo} has no pinned revision in pins.PINNED_REVISIONS")
    return snapshot_download(repo, revision=PINNED_REVISIONS[repo], allow_patterns=_WEIGHT_PATTERNS)


def pick_device(name: str) -> torch.device:
    if name == "mps" and not torch.backends.mps.is_available():
        raise SystemExit("MPS is not available on this machine")
    return torch.device(name)


def synchronise(device: torch.device) -> None:
    if device.type == "mps":
        torch.mps.synchronize()


def model_revision(repo: str) -> str:
    return local_snapshot(repo).rstrip("/").split("/")[-1]


@dataclass
class Retention:
    """How much of a passage survives truncation."""

    tokens: int  # model tokens the full input would need (special tokens included)
    truncated: bool
    retained_chars: int  # characters of the passage kept; the whole passage when not truncated


def retention(tokenizer, passage: str, query: str | None = None) -> Retention:
    """Truncate as the model does and report what is kept of `passage`. Embedding passes only
    the passage; the cross-encoder passes (query, passage) with the default longest-first rule."""
    full = tokenizer(query, passage, truncation=False) if query is not None else tokenizer(passage, truncation=False)
    tokens = len(full["input_ids"])
    if tokens <= MAX_LENGTH:
        return Retention(tokens, False, len(passage))
    cut = (
        tokenizer(query, passage, truncation=True, max_length=MAX_LENGTH, return_offsets_mapping=True)
        if query is not None
        else tokenizer(passage, truncation=True, max_length=MAX_LENGTH, return_offsets_mapping=True)
    )
    sequence_ids = cut.sequence_ids()
    passage_sequence = 1 if query is not None else 0
    ends = [end for (start, end), seq in zip(cut["offset_mapping"], sequence_ids) if seq == passage_sequence and end > start]
    return Retention(tokens, True, max(ends) if ends else 0)


class Embedder:
    def __init__(self, repo: str, device: torch.device) -> None:
        self.repo, self.device = repo, device
        path = local_snapshot(repo)
        self.tokenizer = AutoTokenizer.from_pretrained(path)
        self.model = AutoModel.from_pretrained(path).to(device).eval()
        self.dimension = self.model.config.hidden_size

    @torch.inference_mode()
    def encode(self, texts: list[str], batch_size: int = 16) -> np.ndarray:
        order = sorted(range(len(texts)), key=lambda i: len(texts[i]))  # similar lengths per batch
        out = np.zeros((len(texts), self.dimension), dtype=np.float32)
        for start in range(0, len(order), batch_size):
            indexes = order[start : start + batch_size]
            batch = self.tokenizer([texts[i] for i in indexes], padding=True, truncation=True, max_length=MAX_LENGTH, return_tensors="pt").to(self.device)
            vectors = self.model(**batch).last_hidden_state[:, 0]
            vectors = torch.nn.functional.normalize(vectors, p=2, dim=1)
            out[indexes] = vectors.float().cpu().numpy()
        return out

    def encode_query(self, query: str) -> np.ndarray:
        return self.encode([QUERY_INSTRUCTION + query])[0]


class Reranker:
    def __init__(self, repo: str, device: torch.device) -> None:
        self.repo, self.device = repo, device
        path = local_snapshot(repo)
        self.tokenizer = AutoTokenizer.from_pretrained(path)
        self.model = AutoModelForSequenceClassification.from_pretrained(path).to(device).eval()

    @torch.inference_mode()
    def score(self, query: str, passages: list[str], batch_size: int = 20) -> list[float]:
        scores: list[float] = []
        for start in range(0, len(passages), batch_size):
            part = passages[start : start + batch_size]
            batch = self.tokenizer([query] * len(part), part, padding=True, truncation=True, max_length=MAX_LENGTH, return_tensors="pt").to(self.device)
            scores.extend(self.model(**batch).logits.view(-1).float().cpu().tolist())
        return scores


def timed(function, *args):
    start = time.perf_counter()
    result = function(*args)
    return result, (time.perf_counter() - start) * 1000.0


if __name__ == "__main__":
    # `python models.py` downloads (or verifies the cache of) every pinned model; run it online once.
    for pinned in PINNED_REVISIONS:
        print(pinned, local_snapshot(pinned))
