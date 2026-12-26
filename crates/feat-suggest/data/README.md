# Embedded frequency dictionary

`words.bin` is the most frequent English words, front-coded
and sorted (see `scripts/gen_words.py` for the format), with a
log-scaled frequency-rank bucket per word. Of the source's
30,000, 24,798 survive the generator's filter; the blob is
109,852 bytes (~4.4 bytes per word, against ~262 KB for the
plain list).

The filter matters: a frequency corpus contains common
misspellings (`seperate` ranks ~19k, `teh` ~19k), names and
junk. Below the top 3,000 (where irregulars like `went` live
and misspellings do not), a word is kept only if the bundled
Hunspell dictionaries (`app/dictionaries/en_US` + `en_GB`,
SCOWL-derived) know it as a stem or a regular affix expansion
of one. That is also why British spellings (`favourite`,
`organisation`) complete alongside American ones.

Provenance: the word list is `30k.txt` from
[arstgit/high-frequency-vocabulary](https://github.com/arstgit/high-frequency-vocabulary)
(MIT License, Copyright (c) 2018 Derek H), which derives it from
Peter Norvig's compilation of the 1/3 million most frequent English
words (Google Books n-gram counts). Only the words and their
frequency order are used; the repository's dictionary explanations
are not included.

Regenerate with:

```sh
python3 scripts/gen_words.py /path/to/30k.txt data/words.bin \
    ../../app/dictionaries/en_US/en_US.dic \
    ../../app/dictionaries/en_GB/en_GB.dic
```
