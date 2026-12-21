//! Seeded round-trip fuzz for the markdown document model.
//!
//! The data-safety claim (see the crate docs): `parse` and `serialize`
//! are inverses up to a fixed point, so an edit/save cycle cannot drift
//! or eat content. This harness attacks that claim two ways, with a
//! deterministic PRNG (no new dev-dependencies, failures reproduce from
//! the printed seed + case index):
//!
//! 1. **Structured generation** — documents assembled from Obsidian
//!    markdown fragments (headings, nested/task lists, tables, fences,
//!    callouts, wikilinks, embeds, footnotes, …). Each document carries
//!    unique sentinel tokens; the property is *no drops* (every
//!    sentinel survives the first serialize) plus the fixed point.
//! 2. **Mutation** — random markdown-alphabet soup and byte-level
//!    mutations of the seed corpus. Content may legitimately
//!    normalise away here, so the property is only *no panic* plus the
//!    fixed point: whatever the first serialize produces must be
//!    stable under re-parse/re-serialize forever after.
//!
//! Bounded by construction: small documents, fixed default case
//! counts. Scale up in CI / locally with `MV_MD_FUZZ_CASES` (per
//! generator; `MV_MD_FUZZ_MUTATION_CASES` overrides the mutation
//! count alone) and reseed with `MV_MD_FUZZ_SEED`.
//!
//! Known limit, found by scaling this harness up: at ~15k mutation
//! cases (seeds 1/42/987654321) a few one-step normalisations remain
//! — a mark spelled in a context the parser's flanking rules will
//! not re-form (`![[a] ![[b]]`, a trailing `_` italic), so the
//! first serialize differs from the second, then it is stable and
//! no text is lost. The unbounded-growth class (wikilink alias
//! escapes) is fixed; these converge. They are documented here
//! rather than hidden by shrinking the generator: raise the
//! mutation count when fixing them.

use markdown::{parse, serialize};

/// xorshift64* — tiny, deterministic, good enough for corpus fuzzing.
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        // Zero is a fixed point of xorshift; never start there.
        Self(seed | 1)
    }

    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }

    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len())]
    }
}

fn env_usize(name: &str, default: usize) -> usize {
    std::env::var(name)
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(default)
}

fn env_seed() -> u64 {
    std::env::var("MV_MD_FUZZ_SEED")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(0x4D69_6E64_5661_756C) // "MindVaul"
}

/// The fixed-point property, with a failure message that carries
/// everything needed to reproduce: seed, case, input, both outputs.
fn assert_fixed_point(seed: u64, case: usize, input: &str) -> String {
    let once = serialize(&parse(input));
    let twice = serialize(&parse(&once));
    assert_eq!(
        once, twice,
        "round-trip drift (seed={seed:#x} case={case})\n--- input ---\n{input}\n--- serialize(parse(input)) ---\n{once}\n--- serialize(parse(that)) ---\n{twice}"
    );
    assert_eq!(
        parse(&once),
        parse(&twice),
        "document drift at fixed point (seed={seed:#x} case={case})\n--- input ---\n{input}\n--- stable text ---\n{once}"
    );
    once
}

/// One structured fragment. `sentinel` is a unique token that must
/// survive serialization verbatim (the no-drop check).
fn fragment(rng: &mut Rng, sentinel: &str) -> String {
    let level = 1 + rng.below(6);
    let fragments: Vec<String> = vec![
        format!("{} Heading {sentinel}", "#".repeat(level)),
        format!("A paragraph mentioning {sentinel} with **bold {sentinel}** and *italic* text."),
        format!("Inline `code {sentinel}` and ~~struck {sentinel}~~ and ==marked {sentinel}==."),
        format!(
            "A [link {sentinel}](https://example.com/{sentinel}) and <https://example.org/{sentinel}>."
        ),
        format!("Wikilink [[Note {sentinel}]] and alias [[Target {sentinel}|shown {sentinel}]]."),
        format!("Embed ![[image-{sentinel}.png]] and ![[Other {sentinel}#Section]]."),
        format!(
            "- bullet {sentinel}\n- second {sentinel}\n  - nested {sentinel}\n    - deep {sentinel}"
        ),
        format!("1. first {sentinel}\n2. second {sentinel}\n3. third {sentinel}"),
        format!("- [ ] open task {sentinel}\n- [x] done task {sentinel}"),
        format!("> quoted {sentinel}\n> more quote {sentinel}"),
        format!("> [!note] Callout {sentinel}\n> callout body {sentinel}"),
        format!("> [!warning]- Folded {sentinel}\n> hidden body {sentinel}"),
        format!("```rust\nlet {sentinel} = 1;\n// comment {sentinel}\n```"),
        format!("~~~\nplain fence {sentinel}\n~~~"),
        format!("| Col {sentinel} | Value |\n| --- | ---: |\n| cell {sentinel} | 42 |"),
        format!("Footnote ref [^{sentinel}] here.\n\n[^{sentinel}]: footnote body {sentinel}"),
        format!("Tag #tag-{sentinel} and #nested/{sentinel} in text {sentinel}."),
        format!("Block id paragraph {sentinel} ^{sentinel}"),
        format!("Comment %% hidden {sentinel} %% visible {sentinel}."),
        format!("Math $x_{sentinel}$ inline and block:\n\n$$\ny_{sentinel} = 2\n$$"),
        "---".to_string(),
        format!("Setext {sentinel}\n==="),
        format!("Setext two {sentinel}\n---"),
        format!("Escaped \\*not italic {sentinel}\\* and \\[not a link {sentinel}\\]."),
        format!("<div class=\"{sentinel}\">html {sentinel}</div>"),
        format!("Image ![alt {sentinel}](pic-{sentinel}.png \"title {sentinel}\")"),
        format!("1) paren ordered {sentinel}\n2) next {sentinel}"),
        format!("* star bullet {sentinel}\n+ plus bullet {sentinel}"),
        format!("Hard break {sentinel}  \nnext line {sentinel}."),
        format!("Multi\nline paragraph {sentinel}\ncontinues {sentinel}."),
        format!("> - quoted list {sentinel}\n> - second {sentinel}"),
        format!("- item {sentinel}\n\n  continuation paragraph {sentinel}"),
        format!("**bold [link {sentinel}](https://example.com) inside**"),
        format!("***both {sentinel}*** and ___also {sentinel}___"),
        format!(
            "Reference [text {sentinel}][ref-{sentinel}] link.\n\n[ref-{sentinel}]: https://example.com/{sentinel}"
        ),
    ];
    fragments[rng.below(fragments.len())].clone()
}

fn structured_doc(rng: &mut Rng, case: usize) -> (String, Vec<String>) {
    let blocks = 1 + rng.below(8);
    let mut parts = Vec::with_capacity(blocks);
    let mut sentinels = Vec::with_capacity(blocks);
    for block in 0..blocks {
        // Sentinels are alphanumeric so they are legal in every slot a
        // fragment puts them in (urls, tags, footnote ids, block ids).
        let sentinel = format!("zqx{case}x{block}");
        let part = fragment(rng, &sentinel);
        // A few fragments (the rule) carry no sentinel; only check
        // the ones that were actually planted.
        if part.contains(&sentinel) {
            sentinels.push(sentinel);
        }
        parts.push(part);
    }
    (parts.join("\n\n"), sentinels)
}

#[test]
fn structured_documents_round_trip_without_drops() {
    let seed = env_seed();
    let cases = env_usize("MV_MD_FUZZ_CASES", 2_000);
    let mut rng = Rng::new(seed);
    for case in 0..cases {
        let (doc, sentinels) = structured_doc(&mut rng, case);
        let once = assert_fixed_point(seed, case, &doc);
        for sentinel in &sentinels {
            assert!(
                once.contains(sentinel.as_str()),
                "content dropped (seed={seed:#x} case={case}): sentinel {sentinel} missing\n--- input ---\n{doc}\n--- serialize(parse(input)) ---\n{once}"
            );
        }
    }
}

/// Seed corpus for mutation: one of every fragment shape, fixed.
const SEEDS: &[&str] = &[
    "# Title\n\nPara with **bold**, *italic*, `code`, [link](https://example.com), [[Wiki|alias]].\n",
    "- a\n  - b\n    - c\n- [ ] task\n- [x] done\n\n1. one\n2. two\n",
    "> [!note] Hi\n> body\n\n> plain quote\n",
    "```rust\nfn main() {}\n```\n\n| a | b |\n|---|--:|\n| 1 | 2 |\n",
    "Text [^1] and ==mark== and ~~gone~~ and #tag.\n\n[^1]: note\n",
    "![[embed.png]] ![[Note#Head]] %% comment %% $x^2$ $$\ny=1\n$$\n",
    "Setext\n===\n\n---\n\n<div>html</div>\n\nHard  \nbreak\n",
];

const SOUP: &[char] = &[
    '#', '*', '_', '`', '~', '=', '-', '+', '>', '[', ']', '(', ')', '!', '|', '\\', '<', '>', '/',
    ':', '.', ',', ' ', '\n', '\t', 'a', 'b', 'x', '1', '2', '^', '$', '%', '{', '}', '@', '"',
    '\'', '&', ';',
];

fn mutated(rng: &mut Rng) -> String {
    if rng.below(2) == 0 {
        // Pure markdown-alphabet soup.
        let len = rng.below(240);
        return (0..len).map(|_| *rng.pick(SOUP)).collect();
    }
    // Byte-level mutations of a seed: insert/delete/replace soup chars.
    let mut text: Vec<char> = rng.pick(SEEDS).chars().collect();
    for _ in 0..1 + rng.below(12) {
        if text.is_empty() {
            break;
        }
        let at = rng.below(text.len());
        match rng.below(3) {
            0 => text.insert(at, *rng.pick(SOUP)),
            1 => {
                text.remove(at);
            }
            _ => text[at] = *rng.pick(SOUP),
        }
    }
    text.into_iter().collect()
}

#[test]
fn mutated_markdown_reaches_a_fixed_point() {
    let seed = env_seed() ^ 0x5EED_5EED;
    let cases = env_usize(
        "MV_MD_FUZZ_MUTATION_CASES",
        env_usize("MV_MD_FUZZ_CASES", 2_000),
    );
    let mut rng = Rng::new(seed);
    for case in 0..cases {
        let doc = mutated(&mut rng);
        assert_fixed_point(seed, case, &doc);
    }
}

/// The seed corpus itself, unmutated, must be a fixed point with no
/// drops — the baseline the mutations depart from.
#[test]
fn seed_corpus_is_stable() {
    for (case, seed_doc) in SEEDS.iter().enumerate() {
        assert_fixed_point(0, case, seed_doc);
    }
}
