#!/usr/bin/env python3
"""Generate data/words.bin from a frequency-ordered English word list.

Input: one word per line, most frequent first (tab-separated extra
columns are ignored), plus an optional Hunspell .dic whose stems
filter the list: a frequency corpus contains common misspellings
("seperate" ranks ~19k), so below the top 3,000 a word is kept
only if it is a dictionary stem or a regular inflection of one.
The shipped list is the top 30,000 words of
arstgit/high-frequency-vocabulary (MIT, Copyright (c) 2018 Derek H),
itself derived from Peter Norvig's compilation of the 1/3 million
most frequent English words (Google Books n-gram counts). See
data/README.md for provenance.

Output format (front-coded, sorted): for each word in alphabetical
order, one packed byte (shared-prefix length in the high nibble,
suffix length in the low nibble; 0xFF escapes to two full bytes),
the suffix bytes, and one rank-bucket byte (log-scaled frequency
rank, 0 = most frequent). Decoded by `dict::decode` in src/dict.rs;
the two must stay in step.
"""
import math
import re
import sys

src, dst = sys.argv[1], sys.argv[2]
known = set()
for dic_arg in sys.argv[3:]:
    # Expand the Hunspell dictionary (stems + affix rules) into
    # every word it knows; that set is the filter. The .aff path
    # is the .dic path with the suffix swapped.
    import os

    dic_path = dic_arg
    aff_path = os.path.splitext(dic_path)[0] + ".aff"
    # flag -> (cross_product, [(strip, add, condition_regex)])
    prefixes, suffixes = {}, {}
    for line in open(aff_path, encoding="utf-8", errors="replace"):
        parts = line.split()
        if len(parts) < 4 or parts[0] not in ("PFX", "SFX"):
            continue
        kind, flag = parts[0], parts[1]
        table = prefixes if kind == "PFX" else suffixes
        if len(parts) == 4:  # header: PFX A Y 1
            table[flag] = (parts[2] == "Y", [])
        else:  # rule: PFX A 0 re .
            strip = "" if parts[2] == "0" else parts[2]
            add = "" if parts[3] == "0" else parts[3].split("/")[0]
            cond = parts[4] if len(parts) > 4 else "."
            table.setdefault(flag, (False, []))[1].append((strip, add, cond))

    def cond_ok(cond, word, at_start):
        if cond == ".":
            return True
        pattern = cond if at_start else cond + "$"
        return re.search(pattern, word) is not None

    def apply(word, flag, table, at_start):
        out = []
        for strip, add, cond in table.get(flag, (False, []))[1]:
            if not cond_ok(cond, word, at_start):
                continue
            if at_start:
                if strip and not word.startswith(strip):
                    continue
                out.append(add + word[len(strip):])
            else:
                if strip and not word.endswith(strip):
                    continue
                out.append(word[:len(word) - len(strip)] + add)
        return out

    for line in open(dic_path, encoding="utf-8", errors="replace"):
        stem, _, flags = line.strip().partition("/")
        stem = stem.lower()
        if not re.fullmatch(r"[a-z][a-z'-]*", stem):
            continue
        known.add(stem)
        prefixed = []
        for flag in flags:
            if flag in prefixes:
                forms = apply(stem, flag, prefixes, True)
                known.update(forms)
                if prefixes[flag][0]:
                    prefixed.extend(forms)
            if flag in suffixes:
                known.update(apply(stem, flag, suffixes, False))
        # Cross-product: prefix + suffix where both allow it.
        for form in prefixed:
            for flag in flags:
                if flag in suffixes and suffixes[flag][0]:
                    known.update(apply(form, flag, suffixes, False))

words = []
seen = set()
for line in open(src, encoding="utf-8"):
    word = line.split("\t")[0].strip().lower()
    if not re.fullmatch(r"[a-z][a-z'-]*[a-z]|[a-z]", word):
        continue
    if len(word) > 24 or word in seen:
        continue
    seen.add(word)
    # Top 3,000 are exempt (irregulars like "went"/"mice" live
    # there and misspellings do not); below that, a word the
    # dictionary does not know is junk, a name, or a misspelling.
    if known and len(words) >= 3000 and word not in known:
        continue
    words.append(word)
rank = {w: i for i, w in enumerate(words)}
out = bytearray()
prev = ""
for word in sorted(words):
    shared = 0
    while shared < min(len(prev), len(word)) and prev[shared] == word[shared]:
        shared += 1
    suffix = word[shared:]
    if shared < 15 and len(suffix) < 15:
        out.append((shared << 4) | len(suffix))
    else:
        out += bytes([0xFF, shared, len(suffix)])
    out += suffix.encode()
    bucket = int(math.log(rank[word] + 1) / math.log(len(words) + 1) * 255)
    out.append(min(bucket, 255))
    prev = word
open(dst, "wb").write(out)
print(f"{len(words)} words -> {len(out)} bytes")
