//! Indent, auto-pair and line-break settings: Obsidian's Editor
//! settings "Indent using tabs", "Tab size", "Auto pair brackets",
//! "Auto pair markdown syntax" (one switch here, as the two are
//! rarely apart) and "Strict line breaks".
//!
//! The host owns the values and pushes them in, the way it pushes
//! [`FoldSettings`]; the editor applies them where typing happens
//! (see `typing.rs`). Strict line breaks reach further — they change
//! what a single newline *means* — so setting them re-reads the
//! document under the new dialect.

use super::*;

/// How Tab indents, whether typing pairs, and what a single newline
/// means. Obsidian's defaults: tabs, width 4, pairing on, strict
/// line breaks off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IndentSettings {
    /// Tab inserts a tab character; off, it inserts
    /// [`Self::tab_width`] spaces. In the blocks view Tab nests the
    /// block either way and the serializer spells the nesting; this
    /// governs the source view and smart-list continuation there.
    pub use_tabs: bool,
    /// Spaces per indent level where spaces are used, and the width
    /// Shift-Tab takes back. Clamped to 1–8 where it is used.
    pub tab_width: u8,
    /// Typing an opening bracket, quote or markdown delimiter
    /// inserts its closing half; typing over a closing half steps
    /// over it; typing one over a selection wraps it; backspace in
    /// an empty pair takes both halves. See
    /// [`markdown::edit::pair`].
    pub auto_pair: bool,
    /// A single newline is a space, not a break — see
    /// [`markdown::ParseOptions::strict_line_breaks`].
    pub strict_line_breaks: bool,
}

impl Default for IndentSettings {
    fn default() -> Self {
        Self {
            use_tabs: true,
            tab_width: 4,
            auto_pair: true,
            strict_line_breaks: false,
        }
    }
}

impl IndentSettings {
    /// One indent step as text: a tab, or the spaces that stand for
    /// one.
    pub fn unit(&self) -> String {
        if self.use_tabs {
            "\t".to_string()
        } else {
            " ".repeat(usize::from(self.tab_width.clamp(1, 8)))
        }
    }

    /// The dialect these settings read and write documents in.
    pub fn parse_options(&self) -> markdown::ParseOptions {
        markdown::ParseOptions {
            strict_line_breaks: self.strict_line_breaks,
        }
    }
}

impl Editor {
    /// The indent settings this editor types with.
    pub fn indent_settings(&self) -> IndentSettings {
        self.indent_settings
    }

    /// Set them. A strict-line-breaks change re-reads the document
    /// (see [`Document::set_parse_options`]); the caret is clamped
    /// into the re-read blocks.
    ///
    /// [`Document::set_parse_options`]: crate::Document::set_parse_options
    pub fn set_indent_settings(&mut self, settings: IndentSettings, cx: &mut Context<Self>) {
        if self.indent_settings == settings {
            return;
        }
        let strict_changed = self.indent_settings.strict_line_breaks != settings.strict_line_breaks;
        self.indent_settings = settings;
        if strict_changed {
            let options = settings.parse_options();
            self.document
                .update(cx, |document, cx| document.set_parse_options(options, cx));
            // The re-read arrives through the document subscription
            // as a reload; clamp now too, so nothing paints a caret
            // past the end of a block that flowed together.
            self.selection = Selection::new(
                self.selection.anchor.clamp(&self.doc),
                self.selection.head.clamp(&self.doc),
            );
        }
        cx.notify();
    }

    /// Whether markdown delimiters pair at the caret: everywhere
    /// except a fence's body and a picture's caption in the blocks
    /// view, where `*` is literal. The source view is markdown, so
    /// it pairs in full.
    pub(super) fn pairs_markdown(&self) -> bool {
        !self.blocks() || !matches!(self.cursor().part, Part::Code | Part::Caption)
    }
}
