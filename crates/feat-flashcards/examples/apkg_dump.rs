#![allow(clippy::unwrap_used)]
// Write a sample .apkg for external validation:
//   cargo run -p feat-flashcards --example apkg_dump -- /tmp/test.apkg
//   python3 -c "import zipfile,sqlite3; ..."
use feat_flashcards::{FlashcardState, Grade, export_apkg, parse_note};

fn main() {
    let out = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "/tmp/test.apkg".into());
    let body: String = (0..300)
        .map(|i| format!("Q:: Question {i}?\nA:: Answer {i}.\n\n"))
        .collect();
    let mut cards = parse_note(
        "Bio/Cells.md",
        "Q:: What is a cell?\nA:: The smallest unit of life.\n\nThe {{c1::mitochondria}} makes {{c2::energy::fuel}}.\n",
        &["exam".to_string()],
    );
    cards.extend(parse_note("Big.md", &body, &[]));
    let today = feat_flashcards::day_number(2027, 1, 2).unwrap();
    let mut state = FlashcardState::default();
    state.grade(&cards[0], Grade::Good, today);
    let bytes = export_apkg(&cards, "MindVault", 1_800_000_000_000, today, Some(&state));
    std::fs::write(&out, &bytes).unwrap();
    println!(
        "wrote {} cards, {} bytes to {out}",
        cards.len(),
        bytes.len()
    );
}
