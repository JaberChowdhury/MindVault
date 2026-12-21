# Bundled spellcheck dictionaries

Hunspell-format (`.aff` + `.dic`) dictionaries embedded into the binary
with `include_str!` (see `app/src/spellcheck.rs`), so spellcheck works
fully offline with no system dictionary installed.

| Directory | Variant | Stems | Bytes (aff+dic) |
| --- | --- | ---: | ---: |
| `en_US/` | English (United States) | 49,568 | 554,848 |
| `en_GB/` | English (United Kingdom, -ise) | 49,601 | 555,192 |

## Provenance

Copied 2026-12-21 from the [wooorm/dictionaries] monorepo at commit
`8cfea406b505e4d7df52d5a19bce525df98c54ab` (`dictionaries/en` 4.0.0 and
`dictionaries/en-GB` 3.0.0), which normalizes the SCOWL-derived English
Hunspell dictionaries to UTF-8. The upstream dictionary version in each
`LICENSE.txt` header is 2020.12.07. Files are renamed `index.*` →
`en_US.*` / `en_GB.*`; contents are byte-identical to upstream.

## License

Each dictionary is `(MIT AND BSD)` per its package metadata: the word
lists are SCOWL (Kevin Atkinson's permissive notice) and the affix file
derives from Geoff Kuenning's Ispell (BSD). The full upstream notice is
kept beside each dictionary as `LICENSE.txt` and must ship with them.

The checker itself is the `spellbook` crate (MPL-2.0, pure Rust,
Hunspell-compatible); see `app/Cargo.toml`.

To update: re-copy from a newer wooorm/dictionaries commit (or SCOWL
directly), keep `LICENSE.txt` in step, and update the table above.
Adding a language means adding a directory here plus a
`DictionaryKind` variant — check that language's dictionary license
first; several wooorm dictionaries are GPL/LGPL/CC-BY-SA, unlike these.

[wooorm/dictionaries]: https://github.com/wooorm/dictionaries
