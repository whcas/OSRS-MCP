"""The models the experiment may load, pinned to the Hugging Face commit each was run with."""

# Adding a model means adding its revision here; an unpinned repository is refused so results stay
# reproducible.
PINNED_REVISIONS = {
    "BAAI/bge-base-en-v1.5": "a5beb1e3e68b9ab74eb54cfd186867f64f240e1a",
    "BAAI/bge-reranker-base": "2cfc18c9415c912f9d8155881c133215df768a70",
    "BAAI/bge-small-en-v1.5": "5c38ec7c405ec4b44b94cc5a9bb96e735b38267a",
    "BAAI/bge-reranker-v2-m3": "953dc6f6f85a1b2dbfca4c34a2796e7dde08d41e",
}
DEFAULT_EMBEDDER = "BAAI/bge-base-en-v1.5"
DEFAULT_RERANKER = "BAAI/bge-reranker-base"
