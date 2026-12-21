//! The tag menu: tags an app offers on `#`, completed inline.
//!
//! The app installs a [`TagSource`] with
//! [`crate::AppExt::set_tag_source`]; with none installed `#` opens
//! nothing. The editor keeps focus while it is open and the query is
//! the text typed after the `#`, the way the wikilink menu works —
//! except that a tag is one word (`project/alpha` keeps its `/`), so
//! anything that cannot be in a tag closes it. Picking a row
//! replaces the `#` and query with `#tag` as plain text: a tag is
//! spelled in the markdown itself, not carried by a mark.

use gpui::{App, Global, SharedString};
use ui::menu::{self, Item};

use markdown::Cursor;

/// One row of the tag menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TagSuggestion {
    /// What the row shows, `#` included: `#project/alpha`.
    pub label: SharedString,
    /// How much of the vault carries the tag, or the like.
    pub description: Option<SharedString>,
    /// The tag written after the `#`: `project/alpha`.
    pub tag: String,
}

/// The rows for what has been typed after `#`, best first. Asked at
/// paint.
pub type TagSource = fn(query: &str, cx: &App) -> Vec<TagSuggestion>;

/// The installed source, if any.
#[derive(Default)]
pub(crate) struct Installed(pub Option<TagSource>);

impl Global for Installed {}

impl Installed {
    pub(crate) fn source(cx: &App) -> Option<TagSource> {
        cx.try_global::<Self>()?.0
    }
}

/// An open menu: where the `#` sits, what was typed after it, and the
/// rows the source last gave for that.
pub struct TagMenu {
    /// The `#`. Backspacing onto it closes the menu.
    pub at: Cursor,
    source: TagSource,
    query: String,
    /// The query `rows` answer, `None` until they are read.
    asked: Option<String>,
    rows: Vec<TagSuggestion>,
    pub cursor: menu::Cursor,
}

impl TagMenu {
    pub fn open(at: Cursor, source: TagSource) -> Self {
        Self {
            at,
            source,
            query: String::new(),
            asked: None,
            rows: Vec::new(),
            cursor: menu::Cursor::default(),
        }
    }

    pub fn set_query(&mut self, query: String) {
        self.query = query;
    }

    /// Ask the source again when the query moved since it last answered.
    pub fn refresh(&mut self, cx: &App) {
        if self.asked.as_ref() == Some(&self.query) {
            return;
        }
        self.rows = (self.source)(&self.query, cx);
        self.asked = Some(self.query.clone());
        self.cursor.clear();
        self.cursor.step(&self.menu(), 1);
    }

    /// Whether the source has rows for the query as last asked. Enter
    /// and Tab only confirm a menu that has some; with none they keep
    /// their ordinary meanings (a heading's `#`, an issue's `#123`).
    pub fn has_rows(&self) -> bool {
        !self.rows.is_empty()
    }

    /// The rows as [`ui::menu::card`] paints them.
    pub fn menu(&self) -> Vec<Item> {
        self.rows
            .iter()
            .map(|row| {
                let item = Item::action(row.label.clone());
                match &row.description {
                    Some(description) => item.with_description(description.clone()),
                    None => item,
                }
            })
            .collect()
    }

    pub fn step(&mut self, delta: isize) {
        let menu = self.menu();
        self.cursor.step(&menu, delta);
    }

    /// The row at `ix`, or the live one.
    pub fn row(&self, ix: Option<usize>) -> Option<&TagSuggestion> {
        self.rows.get(ix.or(self.cursor.row())?)
    }
}
