#!/usr/bin/env python3
"""Build Spoke's offline English search vocabulary from minishlab/potion-base-8M.

Run with Python 3 and NumPy. Pass the directory containing model.safetensors
and vocab.txt from the pinned revision. Only this maintainer tool needs them.
No mailbox data is used to build or update the vocabulary.
"""

import argparse
import hashlib
import json
from pathlib import Path
import re

import numpy as np

REVISION = "bf8b056651a2c21b8d2565580b8569da283cab23"
MODEL = "f65d0f325faadc1e121c319e2faa41170d3fa07d8c89abd48ca5358d9a223de2"
VOCAB = "1394523a67ddd404a825428018c0582a6998bcfa044ecbcbf1f4d71adb94c61c"
OUTPUT = Path(__file__).resolve().parents[1] / "crates/store/src/query/neighbors.tsv"

# Similar dates and quantities usually mean different things in a mail search.
LITERAL = set("""
monday tuesday wednesday thursday friday saturday sunday january february march april
may june july august september october november december today yesterday tomorrow
morning afternoon evening tonight daily weekly monthly yearly annual this that these
those with from about what where when there then through once before after next last
some more other many most should your mine just were will have having need want please
could would which than their our them they only myself been also into cannot must without
over under between never always true false left right first second third fourth fifth
sixth seventh eighth ninth tenth single double triple zero one two three four five six
seven eight nine ten eleven twelve hundred thousand million billion
""".split())


def source(path, digest):
    data = path.read_bytes()
    if hashlib.sha256(data).hexdigest() != digest:
        raise ValueError(f"{path} does not match minishlab/potion-base-8M at {REVISION}")
    return data


def generate(directory):
    data = source(directory / "model.safetensors", MODEL)
    words = source(directory / "vocab.txt", VOCAB).decode().splitlines()
    start = 8 + int.from_bytes(data[:8], "little")
    tensor = json.loads(data[8:start])["embeddings"]
    if tensor["dtype"] != "F32" or tensor["shape"] != [len(words), 256]:
        raise ValueError("unexpected embedding layout")
    vectors = np.frombuffer(data, dtype="<f4", offset=start).reshape(tensor["shape"])
    entries = sorted((word, i) for i, word in enumerate(words)
                     if re.fullmatch("[a-z]{4,}", word) and word not in LITERAL)
    terms, indices = zip(*entries)
    # Normalize in double precision and compare rounded scores for reproducible ties.
    vectors = vectors[list(indices)].astype(np.float64)
    vectors /= np.linalg.norm(vectors, axis=1, keepdims=True)
    for offset in range(0, len(terms), 256):
        similarity = np.rint((vectors[offset:offset + 256] @ vectors.T) * 1000)
        for i, scores in enumerate(similarity, offset):
            word = terms[i]
            # Full-text search already finds every completion of the literal prefix.
            near = [j for j in np.flatnonzero(scores >= 710) if not terms[j].startswith(word)]
            near.sort(key=lambda j: -scores[j])
            if near:
                yield "\t".join([word, *(terms[j] for j in near[:5])]) + "\n"


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    parser.add_argument("--output", type=Path, default=OUTPUT)
    args = parser.parse_args()
    args.output.write_bytes("".join(generate(args.directory)).encode("ascii"))
