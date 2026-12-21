//! Spellcheck rows in the text menu: suggestions and ignore.
//!
//! The editor itself knows no dictionary. The app marks misspelled
//! words with [`markdown::Annotation::Misspelled`] washes
//! ([`crate::Editor::set_washes`]) and installs a
//! [`SpellcheckSource`] with
//! [`crate::AppExt::set_spellcheck_source`]; a right press on a
//! washed word then opens the text menu with the source's
//! suggestions first, an ignore row, and the ordinary edit rows
//! after. Picking a suggestion replaces the word in place (one undo
//! step); picking ignore hands the word to the app's
//! [`SpellcheckIgnore`], which owns persisting it — the editor
//! cannot know whether ignore means this vault, this document, or
//! forever. With no source installed the menu is exactly the edit
//! menu it always was, washes or not.

use gpui::{App, Global};
use markdown::Selection;
use ui::menu::Item;

/// Corrections for a misspelled word, best first. Asked when the
/// text menu opens over a misspelled word, so it may read app state
/// but must not mutate the editor. An empty answer still shows the
/// ignore row, under a disabled "No suggestions" row.
pub type SpellcheckSource = fn(word: &str, cx: &App) -> Vec<String>;

/// The user chose to ignore `word`. Called after the menu closes
/// and the editor's update ends, so it may freely update the app
/// (persist the word, refresh the washes).
pub type SpellcheckIgnore = fn(word: &str, cx: &mut App);

/// The installed source and ignore callback, if any.
#[derive(Default)]
pub(crate) struct Installed {
    pub(crate) source: Option<SpellcheckSource>,
    pub(crate) ignore: Option<SpellcheckIgnore>,
}

impl Global for Installed {}

impl Installed {
    pub(crate) fn get(cx: &App) -> (Option<SpellcheckSource>, Option<SpellcheckIgnore>) {
        match cx.try_global::<Self>() {
            Some(installed) => (installed.source, installed.ignore),
            None => (None, None),
        }
    }
}

/// The spellcheck half of an open text menu: the word it is about,
/// where it sits, and what the source offered for it. The rows are
/// laid out by [`Self::items`]; [`Self::row`] reads a chosen row
/// back in the same layout, so the two cannot drift.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SpellMenu {
    pub(crate) range: Selection,
    pub(crate) word: String,
    pub(crate) suggestions: Vec<String>,
    pub(crate) ignore: bool,
}

/// What a chosen spellcheck row does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SpellChoice {
    Replace(String),
    Ignore,
}

impl SpellMenu {
    /// Suggestion rows, counting the disabled "No suggestions" row
    /// an empty answer still shows.
    fn suggestion_rows(&self) -> usize {
        self.suggestions.len().max(1)
    }

    /// The row the ignore action sits on, if there is one.
    fn ignore_row(&self) -> Option<usize> {
        self.ignore.then(|| self.suggestion_rows() + 1)
    }

    /// Rows before the edit menu's own: suggestions, a separator,
    /// the ignore row and another separator where present.
    pub(crate) fn edit_offset(&self) -> usize {
        match self.ignore_row() {
            Some(row) => row + 2,
            None => self.suggestion_rows() + 1,
        }
    }

    /// The spellcheck rows, to sit above the edit rows.
    pub(crate) fn items(&self) -> Vec<Item> {
        let mut items: Vec<Item> = if self.suggestions.is_empty() {
            vec![Item::action("No suggestions").disabled(true)]
        } else {
            self.suggestions
                .iter()
                .map(|suggestion| Item::action(suggestion.clone()))
                .collect()
        };
        items.push(Item::Separator);
        if self.ignore {
            items.push(Item::action(format!(
                "Ignore \u{201c}{}\u{201d}",
                self.word
            )));
            items.push(Item::Separator);
        }
        items
    }

    /// What choosing `row` means, or `None` when the row is one of
    /// the edit menu's (or a separator, which is never chosen).
    pub(crate) fn choice(&self, row: usize) -> Option<SpellChoice> {
        if let Some(suggestion) = self.suggestions.get(row) {
            return Some(SpellChoice::Replace(suggestion.clone()));
        }
        if self.ignore_row() == Some(row) {
            return Some(SpellChoice::Ignore);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use markdown::{Cursor, Part};

    fn spell_menu(suggestions: Vec<&str>, ignore: bool) -> SpellMenu {
        SpellMenu {
            range: Selection::new(Cursor::new(0, Part::Body, 0), Cursor::new(0, Part::Body, 3)),
            word: "teh".to_string(),
            suggestions: suggestions.into_iter().map(str::to_string).collect(),
            ignore,
        }
    }

    #[test]
    fn rows_and_choices_agree() {
        let menu = spell_menu(vec!["the", "ten"], true);
        assert_eq!(menu.items().len(), 5);
        assert_eq!(menu.edit_offset(), 5);
        assert_eq!(
            menu.choice(0),
            Some(SpellChoice::Replace("the".to_string()))
        );
        assert_eq!(menu.choice(2), None, "the separator");
        assert_eq!(menu.choice(3), Some(SpellChoice::Ignore));
        assert_eq!(menu.choice(4), None, "the separator");
        assert_eq!(menu.choice(5), None, "the edit rows begin here");

        let menu = spell_menu(vec![], true);
        assert_eq!(menu.items().len(), 4);
        assert_eq!(menu.choice(0), None, "No suggestions is disabled");
        assert_eq!(menu.choice(2), Some(SpellChoice::Ignore));
        assert_eq!(menu.edit_offset(), 4);

        let menu = spell_menu(vec!["the"], false);
        assert_eq!(menu.items().len(), 2);
        assert_eq!(menu.edit_offset(), 2);
        assert_eq!(menu.choice(1), None);
    }
}
