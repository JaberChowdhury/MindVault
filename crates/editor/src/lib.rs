//! A Notion-style block editor for gpui, over the `markdown` document model.
//!
//! ```ignore
//! editor::init(cx);                       // once, at startup
//! let editor = cx.new(|cx| editor::Editor::new("# Title", cx));
//! ```
//!
//! `markdown` holds the document, its markdown wire form, and the painting —
//! all of it testable without a window. What lives here is the half that needs
//! one: focus, keys, the platform input handler, the mouse, undo, and the menus.

mod app;
pub use app::AppExt;

mod anchor;
mod block_menu;
mod document;
mod editor;
mod handles;
mod history;
mod layout;
mod link;
mod mention;
mod paste;
mod slash;
pub(crate) mod spellcheck;
mod tag;
mod text_size;
mod wikilink;

pub use anchor::{Anchor, AnchorId, SourceAnchor, SourceRanges};
pub use block_menu::defaults as block_menu_defaults;
pub use document::{ApplyError, Document, DocumentEvent, SourceEdit};
#[doc(hidden)]
pub use editor::menu::{BLOCK_HANDLE, BLOCK_MENU, SLASH_MENU, TAG_MENU, TEXT_MENU, WIKILINK_MENU};
pub use editor::{
    CONTEXT, Chrome, Editor, EditorEvent, FileDrop, FoldSettings, Formatting, GhostBlockKind,
    GhostContext, GhostProvider, GhostText, HIGHLIGHT_MARK, IndentSettings, Mode, VimMode,
    image::{ImageStore, Source},
    init, keys, quotes, set_vim_suspended, turns,
};
pub use handles::Handles;
pub use history::{DEFAULT_UNDO_LIMIT, EditKind, History, Run, Step};
pub use layout::Layout;
pub use mention::{Mention, MentionInsertion, MentionSource};
pub use paste::{PasteContent, PasteContext, PasteHandler};
pub use slash::{SlashAction, SlashAt, SlashItem, SlashRow, SlashRun, defaults as slash_defaults};
pub use spellcheck::{SpellcheckIgnore, SpellcheckSource};
pub use tag::{TagMenu, TagSource, TagSuggestion};
pub use text_size::TextSize;
pub use wikilink::{WikilinkSource, WikilinkSuggestion};
