//! Real Anki `.apkg` export/import.
//!
//! An `.apkg` is a ZIP holding `collection.anki2` (a SQLite
//! database, schema v11) plus a `media` JSON map. This module
//! writes and reads that format directly — a minimal SQLite file
//! writer/reader (table + index B-trees, overflow pages) and a ZIP
//! writer/reader (stored + deflate via `flate2`, already in the
//! workspace lockfile) — so no SQLite/ZIP crate is linked into the
//! app. The output is validated in tests by round-tripping here
//! and, externally, by Python's `sqlite3`/`zipfile`
//! (`PRAGMA integrity_check`, row counts).
//!
//! Export: Basic notes for Q/A and `#flashcard` cards, Cloze notes
//! reconstructed from cloze cards, one deck, tags preserved, SM-2
//! schedule mapped onto Anki's card fields (interval, ease factor,
//! reps, lapses, due day) when the caller supplies state.
//! Import: Basic/Cloze (and any two-field) notes from
//! `collection.anki21`/`collection.anki2`, HTML stripped back to
//! plain text, deck/tag/schedule fields surfaced. Media files in
//! the package are listed but not extracted (notes keep their
//! `[sound:…]`/`<img>` references as text) — stated, not faked.
//! `collection.anki21b` (zstd-compressed, Anki ≥23.10 default for
//! *collection* exports; deck exports still ship `.anki2`) is
//! reported as an error naming the fix, never silently misread.

use std::collections::BTreeMap;
use std::io::Read;

use crate::{Card, CardKind, FlashcardState};

// ------------------------------------------------------------------ public

/// One card read back from an `.apkg`.
#[derive(Clone, Debug, PartialEq)]
pub struct ImportedCard {
    pub front: String,
    pub back: String,
    pub tags: Vec<String>,
    pub deck: String,
    /// Anki card type: 0 new, 1 learning, 2 review, 3 relearning.
    pub card_type: i64,
    /// Interval in days (review cards).
    pub interval_days: i64,
    /// Ease factor ×1000 (2500 = 2.5), 0 for new cards.
    pub factor: i64,
    pub reps: i64,
    pub lapses: i64,
    /// Due: position for new cards, days since collection creation
    /// for review cards (Anki's own convention).
    pub due: i64,
    pub cloze: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ImportedDeck {
    pub cards: Vec<ImportedCard>,
    /// Media filenames listed in the package (not extracted).
    pub media: Vec<String>,
}

/// Export `cards` as a real `.apkg` (ZIP + `collection.anki2`).
/// `now_ms` stamps note/card ids and mod times; `today` is a day
/// number (see [`crate::day_number`]) used for due-day mapping.
/// With `state`, reviewed cards export as Anki review cards.
pub fn export_apkg(
    cards: &[Card],
    deck_name: &str,
    now_ms: i64,
    today: i64,
    state: Option<&FlashcardState>,
) -> Vec<u8> {
    let deck_name = if deck_name.trim().is_empty() {
        "MindVault"
    } else {
        deck_name.trim()
    };
    let deck_id = 1_700_000_000_000i64 + i64::from(crc32(deck_name.as_bytes()) % 1_000_000);
    // Collection creation day: earliest due day, so review dues
    // (days since crt) are never negative.
    let mut crt_day = today;
    if let Some(state) = state {
        for card in cards {
            if let Some(s) = state.schedules.get(&card.id) {
                crt_day = crt_day.min(s.due_day);
            }
        }
    }
    let crt = crt_day * 86_400;

    let mut notes: Vec<(i64, Vec<Value>)> = Vec::new();
    let mut card_rows: Vec<(i64, Vec<Value>)> = Vec::new();
    for (i, card) in cards.iter().enumerate() {
        let note_id = now_ms + i as i64 * 2;
        let card_id = note_id + 1;
        let (mid, fields, sfld) = match cloze_fields(card) {
            Some(text) => (
                CLOZE_MODEL_ID,
                vec![text.clone(), String::new()],
                strip_html(&text),
            ),
            None => (
                BASIC_MODEL_ID,
                vec![text_to_html(&card.front), text_to_html(&card.back)],
                card.front.clone(),
            ),
        };
        let mut tags: Vec<String> = card.tags.iter().map(|t| t.replace(' ', "_")).collect();
        if !card.folder.is_empty() {
            tags.push(card.folder.replace(' ', "_"));
        }
        tags.sort();
        tags.dedup();
        let tag_str = if tags.is_empty() {
            String::new()
        } else {
            format!(" {} ", tags.join(" "))
        };
        notes.push((
            note_id,
            vec![
                Value::Int(note_id),
                Value::Text(guid(&card.id)),
                Value::Int(mid),
                Value::Int(now_ms / 1000),
                Value::Int(-1),
                Value::Text(tag_str),
                Value::Text(fields.join("\u{1f}")),
                Value::Text(sfld.clone()),
                Value::Int(csum(&sfld)),
                Value::Int(0),
                Value::Text(String::new()),
            ],
        ));
        let schedule = state.and_then(|s| s.schedules.get(&card.id));
        let (ctype, queue, due, ivl, factor, reps, lapses) = match schedule {
            Some(s) if s.reviews > 0 => (
                2,
                2,
                s.due_day - crt_day,
                i64::from(s.interval_days.max(1)),
                (s.easiness * 1000.0).round() as i64,
                i64::from(s.reviews),
                i64::from(s.lapses),
            ),
            _ => (0, 0, i as i64 + 1, 0, 0, 0, 0),
        };
        card_rows.push((
            card_id,
            vec![
                Value::Int(card_id),
                Value::Int(note_id),
                Value::Int(deck_id),
                Value::Int(0), // ord
                Value::Int(now_ms / 1000),
                Value::Int(-1),
                Value::Int(ctype),
                Value::Int(queue),
                Value::Int(due),
                Value::Int(ivl),
                Value::Int(factor),
                Value::Int(reps),
                Value::Int(lapses),
                Value::Int(0), // left
                Value::Int(0), // odue
                Value::Int(0), // odid
                Value::Int(0), // flags
                Value::Text(String::new()),
            ],
        ));
    }

    let col = vec![(
        1i64,
        vec![
            Value::Int(1),
            Value::Int(crt),
            Value::Int(now_ms),
            Value::Int(now_ms),
            Value::Int(11), // ver: schema v11 (collection.anki2)
            Value::Int(0),
            Value::Int(0),
            Value::Int(0),
            Value::Text(conf_json(deck_id)),
            Value::Text(models_json(now_ms / 1000, deck_id)),
            Value::Text(decks_json(deck_id, deck_name, now_ms / 1000)),
            Value::Text(dconf_json()),
            Value::Text(tags_json(&notes)),
        ],
    )];

    let db = sqlite_write(
        &[
            Table {
                name: "col",
                sql: "CREATE TABLE col (id integer primary key, crt integer not null, mod integer not null, scm integer not null, ver integer not null, dty integer not null, usn integer not null, ls integer not null, conf text not null, models text not null, decks text not null, dconf text not null, tags text not null)",
                rows: col,
            },
            Table {
                name: "notes",
                sql: "CREATE TABLE notes (id integer primary key, guid text not null, mid integer not null, mod integer not null, usn integer not null, tags text not null, flds text not null, sfld integer not null, csum integer not null, flags integer not null, data text not null)",
                rows: notes.clone(),
            },
            Table {
                name: "cards",
                sql: "CREATE TABLE cards (id integer primary key, nid integer not null, did integer not null, ord integer not null, mod integer not null, usn integer not null, type integer not null, queue integer not null, due integer not null, ivl integer not null, factor integer not null, reps integer not null, lapses integer not null, left integer not null, odue integer not null, odid integer not null, flags integer not null, data text not null)",
                rows: card_rows.clone(),
            },
            Table {
                name: "revlog",
                sql: "CREATE TABLE revlog (id integer primary key, cid integer not null, usn integer not null, ease integer not null, ivl integer not null, lastIvl integer not null, factor integer not null, time integer not null, type integer not null)",
                rows: Vec::new(),
            },
            Table {
                name: "graves",
                sql: "CREATE TABLE graves (usn integer not null, oid integer not null, type integer not null)",
                rows: Vec::new(),
            },
        ],
        &[
            Index {
                name: "ix_notes_usn",
                table: "notes",
                sql: "CREATE INDEX ix_notes_usn on notes (usn)",
                cols: &[4],
                rows: &notes,
            },
            Index {
                name: "ix_cards_usn",
                table: "cards",
                sql: "CREATE INDEX ix_cards_usn on cards (usn)",
                cols: &[5],
                rows: &card_rows,
            },
            Index {
                name: "ix_revlog_usn",
                table: "revlog",
                sql: "CREATE INDEX ix_revlog_usn on revlog (usn)",
                cols: &[2],
                rows: &[],
            },
            Index {
                name: "ix_cards_nid",
                table: "cards",
                sql: "CREATE INDEX ix_cards_nid on cards (nid)",
                cols: &[1],
                rows: &card_rows,
            },
            Index {
                name: "ix_cards_sched",
                table: "cards",
                sql: "CREATE INDEX ix_cards_sched on cards (did, queue, due)",
                cols: &[2, 7, 8],
                rows: &card_rows,
            },
            Index {
                name: "ix_revlog_cid",
                table: "revlog",
                sql: "CREATE INDEX ix_revlog_cid on revlog (cid)",
                cols: &[1],
                rows: &[],
            },
            Index {
                name: "ix_notes_csum",
                table: "notes",
                sql: "CREATE INDEX ix_notes_csum on notes (csum)",
                cols: &[8],
                rows: &notes,
            },
        ],
    );

    zip_write(&[("collection.anki2", &db), ("media", b"{}")])
}

/// Import an `.apkg` produced by Anki (or by [`export_apkg`]).
pub fn import_apkg(bytes: &[u8]) -> Result<ImportedDeck, String> {
    let entries = zip_read(bytes)?;
    let mut media = Vec::new();
    if let Some(raw) = entries.get("media") {
        if let Ok(map) = serde_json::from_slice::<BTreeMap<String, String>>(raw) {
            media = map.into_values().collect();
        }
    }
    let db = entries
        .get("collection.anki21")
        .or_else(|| entries.get("collection.anki2"))
        .ok_or_else(|| {
            if entries.contains_key("collection.anki21b") {
                "This package uses collection.anki21b (zstd), which MindVault \
                 cannot read yet. In Anki, export with \"Support older Anki \
                 versions\" checked to get a .anki2 package."
                    .to_string()
            } else {
                "Not an Anki package: no collection.anki2 inside".to_string()
            }
        })?;
    let tables = sqlite_read(db)?;
    let notes = tables.get("notes").ok_or("Package has no notes table")?;
    let card_rows = tables.get("cards").cloned().unwrap_or_default();

    // Deck names + model types from the col row, when present.
    let mut deck_names: BTreeMap<i64, String> = BTreeMap::new();
    let mut cloze_models: Vec<i64> = Vec::new();
    if let Some(col) = tables.get("col").and_then(|rows| rows.first()) {
        if let Some(Value::Text(decks)) = col.1.get(10) {
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(decks) {
                if let Some(obj) = v.as_object() {
                    for (id, deck) in obj {
                        if let (Ok(id), Some(name)) =
                            (id.parse::<i64>(), deck.get("name").and_then(|n| n.as_str()))
                        {
                            deck_names.insert(id, name.to_string());
                        }
                    }
                }
            }
        }
        if let Some(Value::Text(models)) = col.1.get(9) {
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(models) {
                if let Some(obj) = v.as_object() {
                    for (id, model) in obj {
                        if model.get("type").and_then(|t| t.as_i64()) == Some(1) {
                            if let Ok(id) = id.parse::<i64>() {
                                cloze_models.push(id);
                            }
                        }
                    }
                }
            }
        }
    }

    // note id -> (fields, tags, is_cloze)
    let mut note_map: BTreeMap<i64, (Vec<String>, Vec<String>, bool)> = BTreeMap::new();
    for (rowid, cols) in notes {
        let id = as_int(cols.first()).unwrap_or(*rowid);
        let mid = as_int(cols.get(2)).unwrap_or(0);
        let tags = as_text(cols.get(5))
            .split_whitespace()
            .map(str::to_string)
            .collect();
        let fields: Vec<String> = as_text(cols.get(6))
            .split('\u{1f}')
            .map(str::to_string)
            .collect();
        note_map.insert(id, (fields, tags, cloze_models.contains(&mid)));
    }

    let mut out = ImportedDeck {
        cards: Vec::new(),
        media,
    };
    if card_rows.is_empty() {
        // Notes-only package: one card per note.
        for (fields, tags, cloze) in note_map.values() {
            push_imported(&mut out.cards, fields, tags, "", *cloze, 0, None);
        }
        return Ok(out);
    }
    for (_, cols) in &card_rows {
        let nid = as_int(cols.get(1)).unwrap_or(0);
        let Some((fields, tags, cloze)) = note_map.get(&nid) else {
            continue;
        };
        let deck = deck_names
            .get(&as_int(cols.get(2)).unwrap_or(0))
            .cloned()
            .unwrap_or_default();
        let ord = as_int(cols.get(3)).unwrap_or(0);
        let sched = (
            as_int(cols.get(6)).unwrap_or(0),
            as_int(cols.get(9)).unwrap_or(0),
            as_int(cols.get(10)).unwrap_or(0),
            as_int(cols.get(11)).unwrap_or(0),
            as_int(cols.get(12)).unwrap_or(0),
            as_int(cols.get(8)).unwrap_or(0),
        );
        push_imported(
            &mut out.cards,
            fields,
            tags,
            &deck,
            *cloze,
            ord,
            Some(sched),
        );
    }
    Ok(out)
}

fn push_imported(
    out: &mut Vec<ImportedCard>,
    fields: &[String],
    tags: &[String],
    deck: &str,
    cloze: bool,
    ord: i64,
    sched: Option<(i64, i64, i64, i64, i64, i64)>,
) {
    let (ctype, ivl, factor, reps, lapses, due) = sched.unwrap_or_default();
    let base = ImportedCard {
        front: String::new(),
        back: String::new(),
        tags: tags.to_vec(),
        deck: deck.to_string(),
        card_type: ctype,
        interval_days: ivl,
        factor,
        reps,
        lapses,
        due,
        cloze,
    };
    if cloze {
        let text = fields.first().cloned().unwrap_or_default();
        let extra = fields.get(1).cloned().unwrap_or_default();
        let number = (ord + 1).max(1) as u32;
        let (front, back) = render_cloze(&text, number);
        let mut back = html_to_text(&back);
        let extra = html_to_text(&extra);
        if !extra.trim().is_empty() {
            back.push('\n');
            back.push_str(extra.trim());
        }
        out.push(ImportedCard {
            front: html_to_text(&front),
            back,
            ..base
        });
    } else {
        let front = html_to_text(fields.first().map_or("", String::as_str));
        // Extra fields beyond Front/Back are kept, joined — never dropped.
        let back = fields[1.min(fields.len())..]
            .iter()
            .map(|f| html_to_text(f))
            .filter(|f| !f.trim().is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        if front.trim().is_empty() && back.trim().is_empty() {
            return;
        }
        out.push(ImportedCard {
            front,
            back,
            ..base
        });
    }
}

/// `{{cN::hidden::hint}}` -> (blanked front, full back) for cloze N.
fn render_cloze(text: &str, number: u32) -> (String, String) {
    let mut front = String::new();
    let mut back = String::new();
    let mut rest = text;
    while let Some(at) = rest.find("{{c") {
        front.push_str(&rest[..at]);
        back.push_str(&rest[..at]);
        let after = &rest[at + 3..];
        let digits: usize = after.chars().take_while(|c| c.is_ascii_digit()).count();
        let parsed: Option<u32> = after[..digits].parse().ok();
        if digits == 0 || !after[digits..].starts_with("::") {
            front.push_str("{{c");
            back.push_str("{{c");
            rest = after;
            continue;
        }
        let inner_start = digits + 2;
        let Some(end) = after[inner_start..].find("}}") else {
            front.push_str(&rest[at..]);
            back.push_str(&rest[at..]);
            rest = "";
            break;
        };
        let inner = &after[inner_start..inner_start + end];
        let (hidden, hint) = match inner.split_once("::") {
            Some((h, hint)) => (h, Some(hint)),
            None => (inner, None),
        };
        back.push_str(hidden);
        if parsed == Some(number) {
            match hint {
                Some(hint) if !hint.is_empty() => front.push_str(&format!("[{hint}]")),
                _ => front.push_str("[...]"),
            }
        } else {
            front.push_str(hidden);
        }
        rest = &after[inner_start + end + 2..];
    }
    front.push_str(rest);
    back.push_str(rest);
    (front, back)
}

/// Reconstruct a Cloze note's Text field from a parsed cloze card:
/// front has `[...]`/`[hint]` where back has the hidden text.
fn cloze_fields(card: &Card) -> Option<String> {
    if card.kind != CardKind::Cloze {
        return None;
    }
    let front = &card.front;
    let open = front.find('[')?;
    let close = front[open..].find(']')? + open;
    let hint = &front[open + 1..close];
    let prefix = &front[..open];
    let suffix = &front[close + 1..];
    let back = &card.back;
    if !back.starts_with(prefix)
        || !back.ends_with(suffix)
        || back.len() < prefix.len() + suffix.len()
    {
        return None;
    }
    let hidden = &back[prefix.len()..back.len() - suffix.len()];
    if hidden.is_empty() || hidden.contains("}}") {
        return None;
    }
    let cloze = if hint == "..." || hint.is_empty() {
        format!("{{{{c1::{}}}}}", escape_html(hidden))
    } else {
        format!("{{{{c1::{}::{}}}}}", escape_html(hidden), escape_html(hint))
    };
    Some(format!(
        "{}{}{}",
        escape_html(prefix).replace('\n', "<br>"),
        cloze,
        escape_html(suffix).replace('\n', "<br>")
    ))
}

// ------------------------------------------------------------------ Anki JSON

const BASIC_MODEL_ID: i64 = 1_700_000_000_101;
const CLOZE_MODEL_ID: i64 = 1_700_000_000_102;

fn conf_json(deck_id: i64) -> String {
    serde_json::json!({
        "nextPos": 1, "estTimes": true, "activeDecks": [deck_id],
        "sortType": "noteFld", "timeLim": 0, "sortBackwards": false,
        "addToCur": true, "curDeck": deck_id, "newBury": true,
        "newSpread": 0, "dueCounts": true, "curModel": BASIC_MODEL_ID.to_string(),
        "collapseTime": 1200
    })
    .to_string()
}

fn models_json(mod_s: i64, deck_id: i64) -> String {
    let field = |name: &str, ord: i64| {
        serde_json::json!({"name": name, "ord": ord, "sticky": false, "rtl": false,
            "font": "Arial", "size": 20, "description": "", "plainText": false,
            "collapsed": false, "excludeFromSearch": false})
    };
    let css = ".card { font-family: arial; font-size: 20px; text-align: center; color: black; background-color: white; }";
    serde_json::json!({
        BASIC_MODEL_ID.to_string(): {
            "id": BASIC_MODEL_ID, "name": "Basic (MindVault)", "type": 0,
            "mod": mod_s, "usn": -1, "sortf": 0, "did": deck_id,
            "tmpls": [{"name": "Card 1", "ord": 0, "qfmt": "{{Front}}",
                "afmt": "{{FrontSide}}\n\n<hr id=answer>\n\n{{Back}}",
                "bqfmt": "", "bafmt": "", "did": null, "bfont": "", "bsize": 0}],
            "flds": [field("Front", 0), field("Back", 1)],
            "css": css, "latexPre": "", "latexPost": "", "latexsvg": false,
            "req": [[0, "all", [0]]], "tags": [], "vers": []
        },
        CLOZE_MODEL_ID.to_string(): {
            "id": CLOZE_MODEL_ID, "name": "Cloze (MindVault)", "type": 1,
            "mod": mod_s, "usn": -1, "sortf": 0, "did": deck_id,
            "tmpls": [{"name": "Cloze", "ord": 0, "qfmt": "{{cloze:Text}}",
                "afmt": "{{cloze:Text}}<br>\n{{Extra}}",
                "bqfmt": "", "bafmt": "", "did": null, "bfont": "", "bsize": 0}],
            "flds": [field("Text", 0), field("Extra", 1)],
            "css": css, "latexPre": "", "latexPost": "", "latexsvg": false,
            "req": [[0, "all", [0]]], "tags": [], "vers": []
        }
    })
    .to_string()
}

fn decks_json(deck_id: i64, name: &str, mod_s: i64) -> String {
    let deck = |id: i64, name: &str| {
        serde_json::json!({"id": id, "name": name, "mod": mod_s, "usn": -1,
            "desc": "", "dyn": 0, "collapsed": false, "browserCollapsed": false,
            "extendNew": 0, "extendRev": 50, "conf": 1,
            "newToday": [0, 0], "revToday": [0, 0], "lrnToday": [0, 0],
            "timeToday": [0, 0]})
    };
    serde_json::json!({
        "1": deck(1, "Default"),
        deck_id.to_string(): deck(deck_id, name)
    })
    .to_string()
}

fn dconf_json() -> String {
    serde_json::json!({
        "1": {"id": 1, "name": "Default", "mod": 0, "usn": 0, "maxTaken": 60,
            "autoplay": true, "timer": 0, "replayq": true,
            "new": {"bury": false, "delays": [1, 10], "initialFactor": 2500,
                "ints": [1, 4, 0], "order": 1, "perDay": 20, "separate": true},
            "lapse": {"delays": [10], "leechAction": 1, "leechFails": 8,
                "minInt": 1, "mult": 0},
            "rev": {"bury": false, "ease4": 1.3, "fuzz": 0.05, "ivlFct": 1,
                "maxIvl": 36500, "minSpace": 1, "perDay": 200},
            "dyn": false}
    })
    .to_string()
}

fn tags_json(notes: &[(i64, Vec<Value>)]) -> String {
    let mut tags = serde_json::Map::new();
    for (_, cols) in notes {
        if let Some(Value::Text(t)) = cols.get(5) {
            for tag in t.split_whitespace() {
                tags.insert(tag.to_string(), serde_json::json!(1));
            }
        }
    }
    serde_json::Value::Object(tags).to_string()
}

// ------------------------------------------------------------------ text/html

fn escape_html(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn text_to_html(text: &str) -> String {
    escape_html(text).replace('\n', "<br>")
}

fn strip_html(html: &str) -> String {
    html_to_text(html)
}

/// Anki fields are HTML; recover plain text (`<br>`/block ends ->
/// newline, tags dropped, entities decoded).
pub fn html_to_text(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(at) = rest.find('<') {
        out.push_str(&rest[..at]);
        let Some(end) = rest[at..].find('>') else {
            out.push_str(&rest[at..]);
            rest = "";
            break;
        };
        let tag = rest[at + 1..at + end].trim().to_ascii_lowercase();
        let name = tag
            .trim_start_matches('/')
            .split_whitespace()
            .next()
            .unwrap_or("");
        if matches!(name, "br" | "div" | "p" | "li" | "tr") {
            out.push('\n');
        }
        rest = &rest[at + end + 1..];
    }
    out.push_str(rest);
    let decoded = out
        .replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&amp;", "&");
    // Collapse 3+ newlines, trim edges.
    let mut cleaned = String::with_capacity(decoded.len());
    let mut newlines = 0;
    for ch in decoded.chars() {
        if ch == '\n' {
            newlines += 1;
            if newlines <= 2 {
                cleaned.push(ch);
            }
        } else {
            newlines = 0;
            cleaned.push(ch);
        }
    }
    cleaned.trim().to_string()
}

// ------------------------------------------------------------------ hashes

/// Anki guid: 10 chars, base91-ish alphabet, from the card id.
fn guid(seed: &str) -> String {
    const ALPHABET: &[u8] =
        b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789!#$%&()*+,-./:;<=>?@[]^_`{|}~";
    let mut state = 0xcbf2_9ce4_8422_2325u64;
    for byte in seed.bytes() {
        state ^= u64::from(byte);
        state = state.wrapping_mul(0x0000_0100_0000_01b3);
    }
    (0..10)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            ALPHABET[(state % ALPHABET.len() as u64) as usize] as char
        })
        .collect()
}

/// Anki note checksum: first 8 hex digits of SHA-1(sort field).
fn csum(sfld: &str) -> i64 {
    let digest = sha1(sfld.as_bytes());
    i64::from(u32::from_be_bytes([
        digest[0], digest[1], digest[2], digest[3],
    ]))
}

/// Minimal SHA-1 (FIPS 180-1) — only for the Anki checksum.
fn sha1(input: &[u8]) -> [u8; 20] {
    let mut h: [u32; 5] = [0x67452301, 0xEFCDAB89, 0x98BADCFE, 0x10325476, 0xC3D2E1F0];
    let bit_len = (input.len() as u64) * 8;
    let mut msg = input.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 80];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let (mut a, mut b, mut c, mut d, mut e) = (h[0], h[1], h[2], h[3], h[4]);
        for (i, &word) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A827999u32),
                20..=39 => (b ^ c ^ d, 0x6ED9EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDC),
                _ => (b ^ c ^ d, 0xCA62C1D6),
            };
            let tmp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(word);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = tmp;
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
    }
    let mut out = [0u8; 20];
    for (i, v) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&v.to_be_bytes());
    }
    out
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut table = [0u32; 256];
    for (i, slot) in table.iter_mut().enumerate() {
        let mut c = i as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 {
                0xEDB8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
        }
        *slot = c;
    }
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in bytes {
        crc = table[((crc ^ u32::from(byte)) & 0xFF) as usize] ^ (crc >> 8);
    }
    crc ^ 0xFFFF_FFFF
}

// ------------------------------------------------------------------ ZIP

fn zip_write(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, data) in entries {
        let offset = out.len() as u32;
        let crc = crc32(data);
        // Local header, stored (no compression: collections are
        // small and every unzip reads stored).
        out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes()); // version needed
        out.extend_from_slice(&0x0800u16.to_le_bytes()); // UTF-8 names
        out.extend_from_slice(&0u16.to_le_bytes()); // stored
        out.extend_from_slice(&0u16.to_le_bytes()); // time
        out.extend_from_slice(&0x21u16.to_le_bytes()); // date 1980-01-01
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&(name.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(data);

        central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&0x0800u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0x21u16.to_le_bytes());
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&(data.len() as u32).to_le_bytes());
        central.extend_from_slice(&(data.len() as u32).to_le_bytes());
        central.extend_from_slice(&(name.len() as u16).to_le_bytes());
        central.extend_from_slice(&[0u8; 8]); // extra, comment, disk, int attrs
        central.extend_from_slice(&0u32.to_le_bytes()); // ext attrs
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name.as_bytes());
    }
    let central_offset = out.len() as u32;
    out.extend_from_slice(&central);
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&(central.len() as u32).to_le_bytes());
    out.extend_from_slice(&central_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

fn zip_read(bytes: &[u8]) -> Result<BTreeMap<String, Vec<u8>>, String> {
    // Find End Of Central Directory (scan last 64KiB + 22).
    let scan = bytes.len().min(65_557);
    let start = bytes.len() - scan;
    let mut eocd = None;
    for i in (start..bytes.len().saturating_sub(21)).rev() {
        if bytes[i..i + 4] == [0x50, 0x4b, 0x05, 0x06] {
            eocd = Some(i);
            break;
        }
    }
    let eocd = eocd.ok_or("Not a ZIP file (no end-of-central-directory)")?;
    let u16le = |at: usize| -> Result<u16, String> {
        bytes
            .get(at..at + 2)
            .map(|b| u16::from_le_bytes([b[0], b[1]]))
            .ok_or_else(|| "Truncated ZIP".to_string())
    };
    let u32le = |at: usize| -> Result<u32, String> {
        bytes
            .get(at..at + 4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
            .ok_or_else(|| "Truncated ZIP".to_string())
    };
    let count = u16le(eocd + 10)? as usize;
    let mut at = u32le(eocd + 16)? as usize;
    let mut out = BTreeMap::new();
    for _ in 0..count {
        if bytes.get(at..at + 4) != Some(&[0x50, 0x4b, 0x01, 0x02]) {
            return Err("Corrupt ZIP central directory".into());
        }
        let method = u16le(at + 10)?;
        let comp_len = u32le(at + 20)? as usize;
        let name_len = u16le(at + 28)? as usize;
        let extra_len = u16le(at + 30)? as usize;
        let comment_len = u16le(at + 32)? as usize;
        let local = u32le(at + 42)? as usize;
        let name = String::from_utf8_lossy(
            bytes
                .get(at + 46..at + 46 + name_len)
                .ok_or("Truncated ZIP")?,
        )
        .into_owned();
        // Local header: skip its name/extra to reach the data.
        if bytes.get(local..local + 4) != Some(&[0x50, 0x4b, 0x03, 0x04]) {
            return Err("Corrupt ZIP local header".into());
        }
        let lname = u16le(local + 26)? as usize;
        let lextra = u16le(local + 28)? as usize;
        let data_at = local + 30 + lname + lextra;
        let comp = bytes
            .get(data_at..data_at + comp_len)
            .ok_or("Truncated ZIP entry")?;
        let data = match method {
            0 => comp.to_vec(),
            8 => {
                let mut buf = Vec::new();
                flate2::read::DeflateDecoder::new(comp)
                    .read_to_end(&mut buf)
                    .map_err(|e| format!("Deflate failed for {name}: {e}"))?;
                buf
            }
            other => return Err(format!("Unsupported ZIP compression method {other}")),
        };
        out.insert(name, data);
        at += 46 + name_len + extra_len + comment_len;
    }
    Ok(out)
}

// ------------------------------------------------------------------ SQLite

#[derive(Clone, Debug, PartialEq)]
enum Value {
    Null,
    Int(i64),
    Text(String),
}

fn as_int(v: Option<&Value>) -> Option<i64> {
    match v {
        Some(Value::Int(n)) => Some(*n),
        Some(Value::Text(s)) => s.parse().ok(),
        _ => None,
    }
}

fn as_text(v: Option<&Value>) -> String {
    match v {
        Some(Value::Text(s)) => s.clone(),
        Some(Value::Int(n)) => n.to_string(),
        _ => String::new(),
    }
}

struct Table {
    name: &'static str,
    sql: &'static str,
    rows: Vec<(i64, Vec<Value>)>,
}

struct Index<'a> {
    name: &'static str,
    table: &'static str,
    sql: &'static str,
    cols: &'a [usize],
    rows: &'a [(i64, Vec<Value>)],
}

const PAGE: usize = 4096;

fn varint(mut n: u64) -> Vec<u8> {
    if n <= 0x7F {
        return vec![n as u8];
    }
    let mut buf = Vec::new();
    // SQLite varint: 7 bits/byte big-endian, 9th byte full 8 bits.
    let mut tmp = [0u8; 9];
    let mut i = 9;
    if n > 0x00FF_FFFF_FFFF_FFFF {
        tmp[8] = n as u8;
        n >>= 8;
        i = 8;
    }
    loop {
        i -= 1;
        tmp[i] = (n & 0x7F) as u8;
        n >>= 7;
        if n == 0 {
            break;
        }
    }
    for (j, byte) in tmp[i..].iter().enumerate() {
        let last = i + j == 8;
        buf.push(if last { *byte } else { byte | 0x80 });
    }
    // The 9-byte form's first 8 bytes all carry the high bit.
    if buf.len() == 9 {
        for byte in &mut buf[..8] {
            *byte |= 0x80;
        }
    }
    buf
}

fn read_varint(bytes: &[u8], at: usize) -> Option<(u64, usize)> {
    let mut result: u64 = 0;
    for i in 0..9 {
        let byte = *bytes.get(at + i)?;
        if i == 8 {
            result = (result << 8) | u64::from(byte);
            return Some((result, 9));
        }
        result = (result << 7) | u64::from(byte & 0x7F);
        if byte & 0x80 == 0 {
            return Some((result, i + 1));
        }
    }
    None
}

fn record(values: &[Value]) -> Vec<u8> {
    let mut header = Vec::new();
    let mut body = Vec::new();
    for value in values {
        match value {
            Value::Null => header.extend(varint(0)),
            Value::Int(n) => {
                let (serial, bytes): (u64, Vec<u8>) = match n {
                    0 => (8, Vec::new()),
                    1 => (9, Vec::new()),
                    -128..=127 => (1, vec![*n as u8]),
                    -32768..=32767 => (2, (*n as i16).to_be_bytes().to_vec()),
                    -8_388_608..=8_388_607 => (3, (*n as i32).to_be_bytes()[1..].to_vec()),
                    -2_147_483_648..=2_147_483_647 => (4, (*n as i32).to_be_bytes().to_vec()),
                    _ => (6, n.to_be_bytes().to_vec()),
                };
                header.extend(varint(serial));
                body.extend(bytes);
            }
            Value::Text(s) => {
                header.extend(varint(13 + 2 * s.len() as u64));
                body.extend(s.as_bytes());
            }
        }
    }
    let header_len = header.len() + varint((header.len() + 1) as u64).len();
    let mut out = varint(header_len as u64);
    out.extend(header);
    out.extend(body);
    out
}

fn parse_record(payload: &[u8]) -> Vec<Value> {
    let Some((header_len, used)) = read_varint(payload, 0) else {
        return Vec::new();
    };
    let header_len = header_len as usize;
    let mut serials = Vec::new();
    let mut at = used;
    while at < header_len.min(payload.len()) {
        let Some((serial, n)) = read_varint(payload, at) else {
            break;
        };
        serials.push(serial);
        at += n;
    }
    let mut body_at = header_len;
    let mut out = Vec::new();
    for serial in serials {
        let (value, len): (Value, usize) = match serial {
            0 => (Value::Null, 0),
            1..=6 => {
                let len = [1usize, 2, 3, 4, 6, 8][(serial - 1) as usize];
                let mut n: i64 = 0;
                for i in 0..len {
                    n = (n << 8) | i64::from(payload.get(body_at + i).copied().unwrap_or(0));
                }
                // Sign-extend.
                let shift = 64 - len * 8;
                (Value::Int((n << shift) >> shift), len)
            }
            7 => {
                let mut b = [0u8; 8];
                b.copy_from_slice(payload.get(body_at..body_at + 8).unwrap_or(&[0; 8]));
                (Value::Text(f64::from_be_bytes(b).to_string()), 8)
            }
            8 => (Value::Int(0), 0),
            9 => (Value::Int(1), 0),
            10 | 11 => (Value::Null, 0),
            s if s % 2 == 0 => {
                let len = ((s - 12) / 2) as usize;
                let bytes = payload.get(body_at..body_at + len).unwrap_or(&[]);
                (
                    Value::Text(String::from_utf8_lossy(bytes).into_owned()),
                    len,
                )
            }
            s => {
                let len = ((s - 13) / 2) as usize;
                let bytes = payload.get(body_at..body_at + len).unwrap_or(&[]);
                (
                    Value::Text(String::from_utf8_lossy(bytes).into_owned()),
                    len,
                )
            }
        };
        body_at += len;
        out.push(value);
    }
    out
}

/// Page allocator: pages[0] is page 1 (schema root, reserved first).
struct DbWriter {
    pages: Vec<Vec<u8>>,
}

impl DbWriter {
    fn alloc(&mut self) -> usize {
        self.pages.push(vec![0u8; PAGE]);
        self.pages.len() // 1-based page number
    }

    /// Write overflow chain for `rest`, return first overflow page.
    fn overflow(&mut self, rest: &[u8]) -> u32 {
        let per = PAGE - 4;
        let chunks: Vec<&[u8]> = rest.chunks(per).collect();
        let mut first = 0u32;
        let mut prev: Option<usize> = None;
        for chunk in chunks {
            let page = self.alloc();
            if first == 0 {
                first = page as u32;
            }
            if let Some(prev) = prev {
                self.pages[prev - 1][..4].copy_from_slice(&(page as u32).to_be_bytes());
            }
            self.pages[page - 1][4..4 + chunk.len()].copy_from_slice(chunk);
            prev = Some(page);
        }
        first
    }

    /// Local payload length for a cell, per SQLite file format:
    /// table leaf X=U-35, index X=((U-12)*64/255)-23.
    fn local_len(payload: usize, index: bool) -> usize {
        let usable = PAGE;
        let x = if index {
            ((usable - 12) * 64 / 255) - 23
        } else {
            usable - 35
        };
        if payload <= x {
            return payload;
        }
        let m = ((usable - 12) * 32 / 255) - 23;
        let k = m + (payload - m) % (usable - 4);
        if k <= x { k } else { m }
    }

    /// Build one B-tree page from ready cells; returns page number.
    /// `header_offset` is 100 for page 1, else 0.
    fn write_page(
        &mut self,
        page: usize,
        kind: u8,
        cells: &[Vec<u8>],
        rightmost: Option<u32>,
        header_offset: usize,
    ) {
        let interior = kind == 0x05 || kind == 0x02;
        let header_len = if interior { 12 } else { 8 };
        let mut content_at = PAGE;
        let mut pointers = Vec::new();
        let mut body = vec![0u8; PAGE];
        for cell in cells {
            content_at -= cell.len();
            body[content_at..content_at + cell.len()].copy_from_slice(cell);
            pointers.push(content_at as u16);
        }
        body[header_offset] = kind;
        body[header_offset + 1..header_offset + 3].copy_from_slice(&0u16.to_be_bytes());
        body[header_offset + 3..header_offset + 5]
            .copy_from_slice(&(cells.len() as u16).to_be_bytes());
        let content_start = if cells.is_empty() {
            PAGE as u16
        } else {
            content_at as u16
        };
        body[header_offset + 5..header_offset + 7].copy_from_slice(&content_start.to_be_bytes());
        body[header_offset + 7] = 0; // fragmented free bytes
        if interior {
            body[header_offset + 8..header_offset + 12]
                .copy_from_slice(&rightmost.unwrap_or(0).to_be_bytes());
        }
        let ptr_at = header_offset + header_len;
        for (i, ptr) in pointers.iter().enumerate() {
            body[ptr_at + i * 2..ptr_at + i * 2 + 2].copy_from_slice(&ptr.to_be_bytes());
        }
        // Preserve the 100-byte database header on page 1.
        if header_offset == 100 {
            body[..100].copy_from_slice(&self.pages[page - 1][..100]);
        }
        self.pages[page - 1] = body;
    }

    /// Pack cells into leaf pages, then interior levels until one
    /// root remains. `make_interior(child_page, separator_cell_key)`
    /// builds an interior cell for a child. When `root_page` is
    /// given (page 1), the final root is written there.
    fn build_tree(
        &mut self,
        leaf_kind: u8,
        interior_kind: u8,
        leaf_cells: Vec<Vec<u8>>,
        separators: Vec<Vec<u8>>,
        root_page: Option<usize>,
    ) -> usize {
        // Leaves: greedy pack (cell + 2-byte pointer <= usable).
        let mut level: Vec<(usize, Vec<u8>)> = Vec::new(); // (page, separator after)
        if leaf_cells.is_empty() {
            let page = root_page.unwrap_or_else(|| self.alloc());
            let offset = if page == 1 { 100 } else { 0 };
            self.write_page(page, leaf_kind, &[], None, offset);
            return page;
        }
        let mut i = 0;
        while i < leaf_cells.len() {
            let mut used = 8usize;
            let start = i;
            while i < leaf_cells.len() {
                let need = leaf_cells[i].len() + 2;
                if i > start && used + need > PAGE {
                    break;
                }
                used += need;
                i += 1;
            }
            let page = self.alloc();
            self.write_page(page, leaf_kind, &leaf_cells[start..i], None, 0);
            // Separator key for this leaf = key of its last cell
            // (interior cell points at child, key bounds it above).
            let sep = separators[i - 1].clone();
            level.push((page, sep));
        }
        if level.len() == 1 && root_page.is_none() {
            return level[0].0;
        }
        // Interior levels.
        loop {
            if level.len() == 1 {
                // Single child but root must be a given page (page 1
                // with one leaf): root interior points right at it.
                let page = root_page.unwrap_or_else(|| self.alloc());
                let offset = if page == 1 { 100 } else { 0 };
                self.write_page(page, interior_kind, &[], Some(level[0].0 as u32), offset);
                return page;
            }
            let mut next: Vec<(usize, Vec<u8>)> = Vec::new();
            let mut j = 0;
            while j < level.len() {
                // Group children into one interior page: cells for
                // all but the group's last child (rightmost ptr).
                let start = j;
                let mut used = 12usize;
                while j < level.len() {
                    // Cell for child j exists unless j ends group.
                    let cell_len = 4 + level[j].1.len() + 2;
                    if j > start && used + cell_len > PAGE {
                        break;
                    }
                    used += cell_len;
                    j += 1;
                    // Keep groups modest so separators stay small.
                    if j - start >= 200 {
                        break;
                    }
                }
                let group = &level[start..j];
                let is_final = start == 0 && j == level.len();
                let page = if is_final {
                    root_page.unwrap_or_else(|| self.alloc())
                } else {
                    self.alloc()
                };
                let cells: Vec<Vec<u8>> = group[..group.len() - 1]
                    .iter()
                    .map(|(child, sep)| {
                        let mut cell = (*child as u32).to_be_bytes().to_vec();
                        cell.extend_from_slice(sep);
                        cell
                    })
                    .collect();
                let offset = if page == 1 { 100 } else { 0 };
                self.write_page(
                    page,
                    interior_kind,
                    &cells,
                    Some(group[group.len() - 1].0 as u32),
                    offset,
                );
                if is_final {
                    return page;
                }
                next.push((page, group[group.len() - 1].1.clone()));
            }
            level = next;
        }
    }

    fn table_tree(&mut self, rows: &[(i64, Vec<Value>)], root_page: Option<usize>) -> usize {
        let mut sorted: Vec<&(i64, Vec<Value>)> = rows.iter().collect();
        sorted.sort_by_key(|(rowid, _)| *rowid);
        let mut cells = Vec::new();
        let mut separators = Vec::new();
        for (rowid, values) in sorted {
            let payload = record(values);
            let local = Self::local_len(payload.len(), false);
            let mut cell = varint(payload.len() as u64);
            cell.extend(varint(*rowid as u64));
            cell.extend_from_slice(&payload[..local]);
            if local < payload.len() {
                let first = self.overflow(&payload[local..]);
                cell.extend_from_slice(&first.to_be_bytes());
            }
            cells.push(cell);
            separators.push(varint(*rowid as u64));
        }
        self.build_tree(0x0D, 0x05, cells, separators, root_page)
    }

    fn index_tree(&mut self, index: &Index) -> usize {
        let mut entries: Vec<Vec<Value>> = index
            .rows
            .iter()
            .map(|(rowid, cols)| {
                let mut key: Vec<Value> = index
                    .cols
                    .iter()
                    .map(|c| cols.get(*c).cloned().unwrap_or(Value::Null))
                    .collect();
                key.push(Value::Int(*rowid));
                key
            })
            .collect();
        entries.sort_by(|a, b| cmp_values(a, b));
        let mut cells = Vec::new();
        for key in &entries {
            let payload = record(key);
            let local = Self::local_len(payload.len(), true);
            let mut cell = varint(payload.len() as u64);
            cell.extend_from_slice(&payload[..local]);
            if local < payload.len() {
                let first = self.overflow(&payload[local..]);
                cell.extend_from_slice(&first.to_be_bytes());
            }
            cells.push(cell);
        }
        // Index B-trees differ from table B-trees: an interior
        // cell IS an index entry (promoted out of the leaves),
        // not a copy of a leaf entry. Duplicating the separator
        // makes integrity_check report wrong entry counts.
        // Partition into leaf groups, promoting the entry between
        // groups, then group interior pages the same way.
        if cells.is_empty() {
            let page = self.alloc();
            self.write_page(page, 0x0A, &[], None, 0);
            return page;
        }
        // (page, promoted entry after this subtree)
        let mut level: Vec<(usize, Option<Vec<u8>>)> = Vec::new();
        let mut i = 0usize;
        while i < cells.len() {
            let start = i;
            let mut used = 8usize;
            while i < cells.len() {
                let need = cells[i].len() + 2;
                if i > start && used + need > PAGE {
                    break;
                }
                used += need;
                i += 1;
            }
            if i >= cells.len() {
                let page = self.alloc();
                self.write_page(page, 0x0A, &cells[start..i], None, 0);
                level.push((page, None));
            } else if cells.len() - i == 1 && i - start >= 2 {
                // Only the promoted entry would remain: promote
                // this group's last entry instead, leaving one
                // entry for the final leaf.
                let page = self.alloc();
                self.write_page(page, 0x0A, &cells[start..i - 1], None, 0);
                level.push((page, Some(cells[i - 1].clone())));
            } else {
                let page = self.alloc();
                self.write_page(page, 0x0A, &cells[start..i], None, 0);
                level.push((page, Some(cells[i].clone())));
                i += 1;
            }
        }
        while level.len() > 1 {
            let mut next: Vec<(usize, Option<Vec<u8>>)> = Vec::new();
            let mut j = 0usize;
            while j < level.len() {
                let start = j;
                let mut used = 12usize;
                while j < level.len() {
                    // Interior cell for item j (unless it ends the
                    // group): child pointer + promoted entry.
                    let sep_len = level[j].1.as_ref().map_or(0, |s| s.len());
                    let need = 4 + sep_len + 2;
                    if j > start && used + need > PAGE {
                        break;
                    }
                    used += need;
                    j += 1;
                    if j - start >= 200 {
                        break;
                    }
                }
                let group = &level[start..j];
                let page = self.alloc();
                let interior_cells: Vec<Vec<u8>> = group[..group.len() - 1]
                    .iter()
                    .map(|(child, sep)| {
                        let mut cell = (*child as u32).to_be_bytes().to_vec();
                        if let Some(sep) = sep {
                            cell.extend_from_slice(sep);
                        }
                        cell
                    })
                    .collect();
                self.write_page(
                    page,
                    0x02,
                    &interior_cells,
                    Some(group[group.len() - 1].0 as u32),
                    0,
                );
                next.push((page, group[group.len() - 1].1.clone()));
            }
            level = next;
        }
        level[0].0
    }
}

fn cmp_values(a: &[Value], b: &[Value]) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    for (x, y) in a.iter().zip(b) {
        let ord = match (x, y) {
            (Value::Null, Value::Null) => Ordering::Equal,
            (Value::Null, _) => Ordering::Less,
            (_, Value::Null) => Ordering::Greater,
            (Value::Int(m), Value::Int(n)) => m.cmp(n),
            (Value::Int(_), Value::Text(_)) => Ordering::Less,
            (Value::Text(_), Value::Int(_)) => Ordering::Greater,
            (Value::Text(s), Value::Text(t)) => s.cmp(t),
        };
        if ord != Ordering::Equal {
            return ord;
        }
    }
    a.len().cmp(&b.len())
}

fn sqlite_write(tables: &[Table], indexes: &[Index]) -> Vec<u8> {
    let mut writer = DbWriter {
        pages: vec![vec![0u8; PAGE]],
    };
    let mut schema: Vec<(i64, Vec<Value>)> = Vec::new();
    let mut rowid = 0i64;
    for table in tables {
        let root = writer.table_tree(&table.rows, None);
        rowid += 1;
        schema.push((
            rowid,
            vec![
                Value::Text("table".into()),
                Value::Text(table.name.into()),
                Value::Text(table.name.into()),
                Value::Int(root as i64),
                Value::Text(table.sql.into()),
            ],
        ));
    }
    for index in indexes {
        let root = writer.index_tree(index);
        rowid += 1;
        schema.push((
            rowid,
            vec![
                Value::Text("index".into()),
                Value::Text(index.name.into()),
                Value::Text(index.table.into()),
                Value::Int(root as i64),
                Value::Text(index.sql.into()),
            ],
        ));
    }
    writer.table_tree(&schema, Some(1));

    let total = writer.pages.len();
    let header = &mut writer.pages[0];
    header[..16].copy_from_slice(b"SQLite format 3\0");
    header[16..18].copy_from_slice(&(PAGE as u16).to_be_bytes());
    header[18] = 1; // write version (legacy)
    header[19] = 1; // read version
    header[20] = 0; // reserved bytes per page
    header[21] = 64; // max embedded payload fraction
    header[22] = 32; // min embedded payload fraction
    header[23] = 32; // leaf payload fraction
    header[24..28].copy_from_slice(&1u32.to_be_bytes()); // change counter
    header[28..32].copy_from_slice(&(total as u32).to_be_bytes());
    header[40..44].copy_from_slice(&1u32.to_be_bytes()); // schema cookie
    header[44..48].copy_from_slice(&4u32.to_be_bytes()); // schema format
    header[56..60].copy_from_slice(&1u32.to_be_bytes()); // UTF-8
    header[92..96].copy_from_slice(&1u32.to_be_bytes()); // version-valid-for
    header[96..100].copy_from_slice(&3_045_001u32.to_be_bytes());
    writer.pages.concat()
}

/// Read all tables: name -> rows of (rowid, column values).
type Tables = BTreeMap<String, Vec<(i64, Vec<Value>)>>;

fn sqlite_read(db: &[u8]) -> Result<Tables, String> {
    if db.len() < 100 || &db[..16] != b"SQLite format 3\0" {
        return Err("collection file is not a SQLite database".into());
    }
    let page_size = {
        let raw = u16::from_be_bytes([db[16], db[17]]) as usize;
        if raw == 1 { 65_536 } else { raw }
    };
    if page_size == 0 || !page_size.is_power_of_two() {
        return Err("Bad SQLite page size".into());
    }
    let schema = read_table(db, page_size, 1)?;
    let mut out = BTreeMap::new();
    for (_, cols) in schema {
        if as_text(cols.first()) != "table" {
            continue;
        }
        let name = as_text(cols.get(1));
        let root = as_int(cols.get(3)).unwrap_or(0);
        if root > 0 && !name.starts_with("sqlite_") {
            out.insert(name, read_table(db, page_size, root as usize)?);
        }
    }
    Ok(out)
}

fn page_slice(db: &[u8], page_size: usize, page: usize) -> Result<&[u8], String> {
    let start = (page - 1) * page_size;
    db.get(start..start + page_size)
        .ok_or_else(|| format!("SQLite page {page} out of range"))
}

fn read_table(db: &[u8], page_size: usize, root: usize) -> Result<Vec<(i64, Vec<Value>)>, String> {
    let mut rows = Vec::new();
    read_table_page(db, page_size, root, &mut rows, 0)?;
    Ok(rows)
}

fn read_table_page(
    db: &[u8],
    page_size: usize,
    page: usize,
    rows: &mut Vec<(i64, Vec<Value>)>,
    depth: usize,
) -> Result<(), String> {
    if depth > 64 {
        return Err("SQLite B-tree too deep (corrupt?)".into());
    }
    let bytes = page_slice(db, page_size, page)?;
    let offset = if page == 1 { 100 } else { 0 };
    let kind = *bytes.get(offset).ok_or("Truncated SQLite page")?;
    let count = u16::from_be_bytes([
        *bytes.get(offset + 3).ok_or("Truncated SQLite page")?,
        *bytes.get(offset + 4).ok_or("Truncated SQLite page")?,
    ]) as usize;
    let interior = kind == 0x05;
    if kind != 0x05 && kind != 0x0D {
        return Err(format!("Unexpected SQLite page type {kind:#x}"));
    }
    let ptr_at = offset + if interior { 12 } else { 8 };
    for i in 0..count {
        let at = ptr_at + i * 2;
        let cell_at = u16::from_be_bytes([
            *bytes.get(at).ok_or("Truncated cell pointer")?,
            *bytes.get(at + 1).ok_or("Truncated cell pointer")?,
        ]) as usize;
        if interior {
            let child = u32::from_be_bytes(
                bytes
                    .get(cell_at..cell_at + 4)
                    .ok_or("Truncated interior cell")?
                    .try_into()
                    .map_err(|_| "Truncated interior cell")?,
            ) as usize;
            read_table_page(db, page_size, child, rows, depth + 1)?;
        } else {
            let (payload_len, n1) = read_varint(bytes, cell_at).ok_or("Bad cell payload length")?;
            let (rowid, n2) = read_varint(bytes, cell_at + n1).ok_or("Bad cell rowid")?;
            let payload = read_payload(
                db,
                page_size,
                bytes,
                cell_at + n1 + n2,
                payload_len as usize,
                false,
            )?;
            rows.push((rowid as i64, parse_record(&payload)));
        }
    }
    if interior {
        let rightmost = u32::from_be_bytes(
            bytes
                .get(offset + 8..offset + 12)
                .ok_or("Truncated interior page")?
                .try_into()
                .map_err(|_| "Truncated interior page")?,
        ) as usize;
        if rightmost > 0 {
            read_table_page(db, page_size, rightmost, rows, depth + 1)?;
        }
    }
    Ok(())
}

fn read_payload(
    db: &[u8],
    page_size: usize,
    page_bytes: &[u8],
    at: usize,
    payload_len: usize,
    index: bool,
) -> Result<Vec<u8>, String> {
    // Same local-length formula as the writer, for this page size.
    let usable = page_size;
    let x = if index {
        ((usable - 12) * 64 / 255) - 23
    } else {
        usable - 35
    };
    let local = if payload_len <= x {
        payload_len
    } else {
        let m = ((usable - 12) * 32 / 255) - 23;
        let k = m + (payload_len - m) % (usable - 4);
        if k <= x { k } else { m }
    };
    let mut payload = page_bytes
        .get(at..at + local)
        .ok_or("Truncated cell payload")?
        .to_vec();
    if local < payload_len {
        let mut next = u32::from_be_bytes(
            page_bytes
                .get(at + local..at + local + 4)
                .ok_or("Truncated overflow pointer")?
                .try_into()
                .map_err(|_| "Truncated overflow pointer")?,
        ) as usize;
        while payload.len() < payload_len && next > 0 {
            let overflow = page_slice(db, page_size, next)?;
            let take = (payload_len - payload.len()).min(page_size - 4);
            payload.extend_from_slice(&overflow[4..4 + take]);
            next = u32::from_be_bytes(
                overflow[..4]
                    .try_into()
                    .map_err(|_| "Truncated overflow page")?,
            ) as usize;
        }
        if payload.len() < payload_len {
            return Err("SQLite overflow chain ended early".into());
        }
    }
    Ok(payload)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::{FlashcardState, Grade, parse_note};

    fn sample_cards() -> Vec<Card> {
        let mut cards = parse_note(
            "Bio/Cells.md",
            "Q:: What is a cell?\nA:: The smallest unit of life.\n\n\
             Q:: Capital of France, really? A:: Paris \"quoted\"\n\n\
             The mitochondria is the {{c1::powerhouse}} of the {{c2::cell::hint text}} #flashcard\n",
            &["exam prep".to_string()],
        );
        cards.extend(parse_note(
            "Long.md",
            &format!("Q:: Long?\nA:: {}\n", "word ".repeat(3000)),
            &[],
        ));
        cards
    }

    #[test]
    fn sha1_and_crc_known_vectors() {
        assert_eq!(
            sha1(b"abc")
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>(),
            "a9993e364706816aba3e25717850c26c9cd0d89d"
        );
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(varint(0), vec![0]);
        assert_eq!(read_varint(&varint(300), 0), Some((300, 2)));
        assert_eq!(read_varint(&varint(u64::MAX), 0), Some((u64::MAX, 9)));
    }

    #[test]
    fn apkg_round_trip() {
        let cards = sample_cards();
        assert!(cards.len() >= 5, "cards: {}", cards.len());
        let mut state = FlashcardState::default();
        let today = crate::day_number(2027, 1, 2).unwrap();
        state.grade(&cards[0], Grade::Good, today);
        state.grade(&cards[0], Grade::Good, today + 1);
        let bytes = export_apkg(
            &cards,
            "MindVault::Bio",
            1_800_000_000_000,
            today,
            Some(&state),
        );
        // ZIP magic + entries.
        assert_eq!(&bytes[..4], b"PK\x03\x04");
        let entries = zip_read(&bytes).unwrap();
        assert!(entries.contains_key("collection.anki2"));
        assert!(entries.contains_key("media"));
        assert_eq!(&entries["collection.anki2"][..16], b"SQLite format 3\0");

        let imported = import_apkg(&bytes).unwrap();
        assert_eq!(imported.cards.len(), cards.len());
        let first = &imported.cards[0];
        assert_eq!(first.front, "What is a cell?");
        assert_eq!(first.back, "The smallest unit of life.");
        assert_eq!(first.deck, "MindVault::Bio");
        assert!(first.tags.contains(&"exam_prep".to_string()));
        assert!(first.tags.contains(&"Bio".to_string()));
        // Schedule survived: review card, interval 6, reps 2.
        assert_eq!(first.card_type, 2);
        assert_eq!(first.interval_days, 6);
        assert_eq!(first.reps, 2);
        assert!(first.factor >= 1300);
        // Cloze reconstructed and re-rendered.
        let cloze: Vec<_> = imported.cards.iter().filter(|c| c.cloze).collect();
        assert_eq!(cloze.len(), 2, "cloze cards: {cloze:?}");
        assert!(cloze.iter().any(|c| c.front.contains("[...]")));
        assert!(cloze.iter().all(|c| c.back.contains("powerhouse")));
        // Long answer (overflow pages) intact.
        let long = imported
            .cards
            .iter()
            .find(|c| c.front == "Long?")
            .expect("long card");
        assert_eq!(long.back.matches("word").count(), 3000);
    }

    #[test]
    fn apkg_many_cards_btree() {
        // 1500 cards forces interior B-tree pages in notes/cards/indexes.
        let body: String = (0..1500)
            .map(|i| {
                format!(
                    "Q:: Question number {i}?\nA:: Answer {i} with some text to fill the page.\n\n"
                )
            })
            .collect();
        let cards = parse_note("Big.md", &body, &[]);
        assert_eq!(cards.len(), 1500);
        let bytes = export_apkg(&cards, "Big", 1_800_000_000_000, 20_000, None);
        let imported = import_apkg(&bytes).unwrap();
        assert_eq!(imported.cards.len(), 1500);
        assert_eq!(imported.cards[1499].front, "Question number 1499?");
        assert_eq!(imported.cards[0].card_type, 0);
    }

    #[test]
    fn import_rejects_garbage_and_anki21b() {
        assert!(import_apkg(b"not a zip").is_err());
        let fake = zip_write(&[("collection.anki21b", b"zstd-bytes")]);
        let err = import_apkg(&fake).unwrap_err();
        assert!(err.contains("anki21b"), "{err}");
    }

    #[test]
    fn html_text_round_trip() {
        assert_eq!(
            html_to_text("<b>Bold</b><br>next &amp; &lt;tag&gt;"),
            "Bold\nnext & <tag>"
        );
        assert_eq!(text_to_html("a<b>\nc"), "a&lt;b&gt;<br>c");
    }
}
