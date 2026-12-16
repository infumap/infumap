# Copyright (C) The Infumap Authors
# SPDX-License-Identifier: AGPL-3.0-or-later

"""Compare two decoders of the same PDF text layer at matching locations."""

from __future__ import annotations

import json
import math
import re
import subprocess
import time
import unicodedata
from collections import defaultdict
from pathlib import Path

from PIL import Image

from docling_backend import docling_python
from page_layout import Box, Word, join_numeric_words

MAX_NATIVE_CHARS = 24_000
MAX_PARSE_SECONDS = 10


def _docling_words(data: bytes, number: int, image: Image.Image, deadline: float, stats: dict) -> list[Word]:
    # Reserve at least 90% of the remaining deadline for the actual reading.
    budget = min(MAX_PARSE_SECONDS, (deadline - time.monotonic()) / 10)
    if budget < 0.5:
        stats["status"] = "deadline"
        return []
    args = (math.ceil(budget) + 1, number, image.width, image.height, MAX_NATIVE_CHARS)
    try:
        result = subprocess.run(
            [str(docling_python()), str(Path(__file__).with_name("docling_words.py")), *map(str, args)],
            input=data, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, timeout=budget, check=True,
        )
        parsed = json.loads(result.stdout)
        if parsed["status"] == "geometry":
            stats["status"] = "geometry"
            return []
        words = [Word(text, tuple(box), weak=hidden, turn=turn) for text, box, hidden, turn in parsed["words"]]
        stats["truncated"] = parsed["truncated"]
        stats["status"] = "ok" if words else "empty"
        return join_numeric_words(words)
    except subprocess.TimeoutExpired:
        stats["status"] = "timeout"
    except OSError:
        stats["status"] = "unavailable"
    except subprocess.CalledProcessError as exc:
        stats.update(status="failed", exit_code=exc.returncode)
    except (KeyError, ValueError, TypeError):
        stats["status"] = "invalid"
    return []


def _tiles(box: Box):
    left, top, right, bottom = box
    for y in range(top // 48, (bottom - 1) // 48 + 1):
        for x in range(left // 48, (right - 1) // 48 + 1):
            yield x, y


def _same_place(a: Box, b: Box) -> bool:
    # One decoder may include ascenders and descenders in every box.
    # Require most of the smaller cell on both axes, allowing a split word.
    x, y, r, s = a
    u, v, w, z = b
    return (min(r, w) - max(x, u) >= 0.6 * min(r - x, w - u)
            and min(s, z) - max(y, v) >= 0.6 * min(s - y, z - v))


def _groups(primary: list[Word], other: list[Word]):
    # Connected components allow one-to-many and many-to-one boundaries.
    # Never pair by text alone: the same number can occur in several cells.
    grid = defaultdict(list)
    edges = defaultdict(set)
    direction_conflicts = set()
    budget = 200_000
    for i, word in enumerate(primary):
        for tile in _tiles(word.box):
            budget -= 1
            if budget < 0:
                return None
            grid[tile].append(i)
    for j, word in enumerate(other, len(primary)):
        for tile in _tiles(word.box):
            candidates = grid.get(tile, ())
            budget -= 1 + len(candidates)
            if budget < 0:
                return None
            for i in candidates:
                if not _same_place(primary[i].box, word.box):
                    continue
                if primary[i].turn == word.turn:
                    edges[i].add(j)
                    edges[j].add(i)
                elif primary[i].text == word.text:
                    # A decoder may have flattened the rotated rectangle.
                    # Do not add a horizontal copy of the same margin text.
                    direction_conflicts.add(j - len(primary))
    groups = []
    seen = set()
    for first in edges:
        if first in seen:
            continue
        pending = [first]
        left, right = [], []
        while pending:
            index = pending.pop()
            if index in seen:
                continue
            seen.add(index)
            pending.extend(edges[index] - seen)
            if index < len(primary):
                left.append(index)
            else:
                right.append(index - len(primary))
        groups.append((sorted(left), sorted(right)))
    return groups, direction_conflicts


def _text(words: list[Word]) -> str:
    return "".join(w.space_before + w.text for w in sorted(words, key=lambda w: w.local_box[0])).strip()


def _compact(text: str) -> str:
    return "".join(unicodedata.normalize("NFKC", text).split())


# Retain printed punctuation. A separator does not tell us the locale.
# Include non-breaking grouping spaces, but never join adjacent table cells.
_PRINTED = re.compile(
    r"(?:[+−﹣－＋-][^\S\r\n]*)?(?:\d+|[.,٫，．]\d+)(?:[.,'’٫٬，．\u00a0\u2009\u202f]\d+)*"
    r"(?:[^\S\r\n]*[%％٪‰‱])?"
)
# Treat an ASCII dash between numeric endpoints like an en dash when
# attached on the left or spaced on both sides. In "5 -25", the second
# value still has a sign. Never look across a cell divider or a line break.
_RANGE_DASH = re.compile(r"(?<=[\d%％٪‰‱])(?:-[ \t]*|[ \t]+-[ \t]+)(?=\d|[.,٫，．]\d)")


def printed_numbers(text: str) -> list[str]:
    return _PRINTED.findall(_RANGE_DASH.sub("–", text))


def number_key(printed: str) -> str:
    # Only fold typographic variants. Keep decimal position, precision,
    # sign and percent marks even when all digits are identical.
    key = "".join(
        str(unicodedata.decimal(c)) if c.isdecimal() else c
        for c in unicodedata.normalize("NFKC", printed).replace("−", "-").replace("٪", "%")
    )
    return re.sub(r"(?<!\d)\s+|\s+(?!\d)", "", key)


def _numbers(text: str) -> list[str]:
    return [number_key(value) for value in printed_numbers(text)]


def _ink(gray: Image.Image, box: Box) -> bool:
    with gray.crop(box) as area:
        lo, hi = area.getextrema()
    return hi - lo >= 8


def _combine(
    primary: list[Word], other: list[Word], gray: Image.Image, stats: dict,
) -> list[Word]:
    matches = _groups(primary, other)
    if matches is None:
        stats["status"] = "comparison_limit"
        return primary
    groups, direction_conflicts = matches
    # Rotation, nonzero crop origins or different coordinate conventions
    # can displace every word. Do not append a second copy of the page.
    matched = {j for _, right in groups for j in right}
    covered = sum(len(left) for left, _ in groups)
    if primary and max(covered / len(primary), len(matched) / len(other)) < 0.5:
        stats["status"] = "misaligned"
        return primary

    replacements: dict[int, list[Word]] = {}
    conflicts = 0
    for left, right in groups:
        a = [primary[i] for i in left]
        b = [other[j] for j in right]
        if len(a) + len(b) > 32:
            # A stack of overlapping layers cannot identify individual cells.
            continue
        pdf, doc = _text(a), _text(b)
        if any(w.weak for w in b):
            for i in left:
                replacements[i] = [primary[i]] if _ink(gray, primary[i].box) else []
            stats["invisible"] += 1
            continue
        if "\ufffd" in doc:
            continue
        if _numbers(pdf) != _numbers(doc):
            # A combined string of digits could be one value or two columns.
            # Withhold both hints so the model reads the image directly.
            xs, ys, rs, ss = zip(*(word.box for word in a + b))
            box = min(xs), min(ys), max(rs), max(ss)
            if _ink(gray, box):
                conflicts += 1
            chosen = []
        elif "\ufffd" in pdf:
            chosen = b
            stats["replaced"] += 1
        else:
            # Ignore harmless ligature and word splits.
            if _compact(pdf) == _compact(doc):
                stats["agreed"] += 1
            else:
                stats["different"] += 1
            continue
        for i in left:
            replacements[i] = []
        replacements[left[0]] = chosen

    # A displaced dense text layer can have many geometric overlaps by
    # chance. Require some textual anchors before accepting that mapping.
    if len(groups) >= 10 and stats["agreed"] + stats["invisible"] + stats["replaced"] < len(groups) / 4:
        stats.update(status="misaligned", replaced=0)
        return primary

    words = [w for i, word in enumerate(primary) for w in replacements.get(i, [word])]
    length = sum(len(w.text) for w in words)
    for j, word in enumerate(other):
        if j in matched or j in direction_conflicts or "\ufffd" in word.text or not _ink(gray, word.box):
            continue
        length += len(word.text)
        if length > MAX_NATIVE_CHARS:
            stats["truncated"] = True
            break
        words.append(word)
        stats["added"] += 1
    stats["conflicts"] = conflicts
    return words


def consolidate(
    data: bytes, number: int, image: Image.Image, primary: list[Word], deadline: float, metadata: dict,
) -> list[Word]:
    started = time.monotonic()
    stats = dict(pdfium_words=len(primary), agreed=0, different=0, replaced=0, added=0, conflicts=0, invisible=0)
    metadata["native_comparison"] = stats
    try:
        other = _docling_words(data, number, image, deadline, stats)
        stats["docling_words"] = len(other)
        if not other:
            return primary
        with image.convert("L") as gray:
            return _combine(primary, other, gray, stats)
    finally:
        stats["elapsed_ms"] = round((time.monotonic() - started) * 1000)
