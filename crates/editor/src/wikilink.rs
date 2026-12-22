//! The wikilink menu: notes an app offers on `[[`, linked inline.
//!
//! The app installs a [`WikilinkSource`] with
//! [`crate::AppExt::set_wikilink_source`]; with none installed `[[` opens
//! nothing. The editor keeps focus while it is open and the query is the
//! text typed after the brackets, the way the slash and mention menus work —
//! except that a note's name may hold spaces, so the query may too. Picking
//! a row replaces the brackets and query with a [`markdown::Mark::Wikilink`]
//! over the row's display text.

use gpui::{App, Global, SharedString};
use ui::menu::{self, Item};

use markdown::Cursor;

/// One row of the wikilink menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WikilinkSuggestion {
    /// What the row shows: a note's title, or an alias that names it.
    pub label: SharedString,
    /// Where the note lives, or what the label is an alias of.
    pub description: Option<SharedString>,
    /// The destination written between the brackets: a title, or a
    /// vault-relative path where the title alone would be ambiguous.
    pub target: String,
    /// The text the link shows. Where it differs from `target` — an alias,
    /// or a title whose target is a path — the serializer writes the pipe
    /// form, `[[target|display]]`.
    pub display: String,
    /// Write a standard Markdown link (`[display](target)`)
    /// instead of a wikilink. The target is then a path the
    /// serializer writes verbatim.
    pub markdown: bool,
}

/// The rows for what has been typed after `[[`, best first. Asked at paint.
pub type WikilinkSource = fn(query: &str, cx: &App) -> Vec<WikilinkSuggestion>;

/// The installed source, if any.
#[derive(Default)]
pub(crate) struct Installed(pub Option<WikilinkSource>);

impl Global for Installed {}

impl Installed {
    pub(crate) fn source(cx: &App) -> Option<WikilinkSource> {
        cx.try_global::<Self>()?.0
    }
}

/// An open menu: where the `[[` sits, what was typed after it, and the rows
/// the source last gave for that.
pub struct WikilinkMenu {
    /// The first `[`. Backspacing onto the brackets closes the menu.
    pub at: Cursor,
    source: WikilinkSource,
    query: String,
    /// The query `rows` answer, `None` until they are read.
    asked: Option<String>,
    rows: Vec<WikilinkSuggestion>,
    pub cursor: menu::Cursor,
}

impl WikilinkMenu {
    pub fn open(at: Cursor, source: WikilinkSource) -> Self {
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

    /// Whether the source has rows for the query as last asked. Enter and
    /// Tab only confirm a menu that has some; with none they keep their
    /// ordinary meanings.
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
    pub fn row(&self, ix: Option<usize>) -> Option<&WikilinkSuggestion> {
        self.rows.get(ix.or(self.cursor.row())?)
    }
}
