//! Ghost text: a faint host-supplied completion after the caret,
//! accepted with Tab and ignored by every other key.
//!
//! The editor knows nothing about where suggestions come from.
//! The host installs a [`GhostProvider`]; each render the editor
//! asks it about the caret (cached on document revision +
//! selection, so blink frames are free), paints the answer in the
//! theme's muted token at the provider's opacity, and:
//!
//! * Tab accepts it (before indent, after the wikilink/tag menus
//!   that also claim Tab) — replacing `replace_len` bytes before
//!   the caret with `insert`, one undo step;
//! * typing a character that does not continue the ghost, Enter,
//!   Esc and Backspace refuse it, reported through `on_reject` so
//!   the host can learn;
//! * Enter is never stolen: with no Tab, the ghost simply goes
//!   away and the key does what it always did.
//!
//! No provider, no ghost, no cost: hosts that never install one
//! pay a single `Option` check per render.

use super::*;
use gpui::AnyElement;

/// Which kind of text the caret sits in, for the provider's
/// suppression rules.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GhostBlockKind {
    #[default]
    Prose,
    Code,
    Math,
    Html,
    Other,
}

/// What the provider is asked about.
#[derive(Clone, Debug)]
pub struct GhostContext {
    /// Text before the caret: the block's text in blocks mode,
    /// the whole markdown source up to the caret otherwise.
    pub before: String,
    /// First char after the caret, if any.
    pub after: Option<char>,
    pub kind: GhostBlockKind,
    /// `before` is markdown source (source / live preview), so
    /// fences and frontmatter are the provider's to detect.
    pub source: bool,
    /// A code/link/wikilink mark covers the caret.
    pub marked: bool,
}

/// One ghost: paint `display` after the caret; Tab replaces the
/// `replace_len` bytes before the caret with `insert`.
/// `prefix`/`word` are the learning key handed back to
/// `on_accept`/`on_reject`.
#[derive(Clone, Debug, PartialEq)]
pub struct GhostText {
    pub display: SharedString,
    pub insert: SharedString,
    pub replace_len: usize,
    pub prefix: SharedString,
    pub word: SharedString,
    /// Opacity over the theme's muted text token, 0.0–1.0.
    pub opacity: f32,
}

/// The host's suggestion source and learning callbacks.
#[derive(Clone)]
pub struct GhostProvider {
    pub suggest: Rc<dyn Fn(&GhostContext) -> Option<GhostText>>,
    pub on_accept: Rc<dyn Fn(&str, &str)>,
    pub on_reject: Rc<dyn Fn(&str, &str)>,
}

impl Editor {
    /// Install (or remove) the ghost-text provider. Removing it
    /// clears any ghost at once.
    pub fn set_ghost_provider(&mut self, provider: Option<GhostProvider>, cx: &mut Context<Self>) {
        self.ghost_provider = provider;
        self.ghost = None;
        self.ghost_key = None;
        cx.notify();
    }

    pub fn has_ghost_provider(&self) -> bool {
        self.ghost_provider.is_some()
    }

    /// Recompute the ghost for this frame. Called from render;
    /// the provider is only asked when the document or the caret
    /// actually moved.
    pub(super) fn refresh_ghost(&mut self, focused: bool) {
        let Some(provider) = self.ghost_provider.clone() else {
            self.ghost = None;
            return;
        };
        let menus_open = self.slash.is_some()
            || self.mention.is_some()
            || self.wikilink.is_some()
            || self.tag.is_some()
            || self.pasted.is_some()
            || self.url_prompt.is_some();
        let vim_insert = !self.vim.enabled || self.vim.mode == VimMode::Insert;
        if !focused
            || menus_open
            || !vim_insert
            || !self.selection.is_collapsed()
            || !self.extra.is_empty()
            || self.marked.is_some()
        {
            self.ghost = None;
            self.ghost_key = None;
            return;
        }
        let key = (self.doc.revision(), self.selection, self.mode);
        if self.ghost_key == Some(key) {
            return;
        }
        self.ghost_key = Some(key);
        let Some(context) = self.ghost_context() else {
            self.ghost = None;
            return;
        };
        self.ghost = (provider.suggest)(&context);
    }

    fn ghost_context(&self) -> Option<GhostContext> {
        let at = self.cursor();
        let text = self.caret_text()?;
        let offset = at.offset.min(text.text.len());
        if !text.text.is_char_boundary(offset) {
            return None;
        }
        let (kind, source) = if self.blocks() {
            let kind = match self.doc.blocks.get(at.block).map(|block| &block.kind) {
                Some(BlockKind::Code { .. }) => GhostBlockKind::Code,
                Some(BlockKind::Math { .. }) => GhostBlockKind::Math,
                Some(BlockKind::Html(_)) => GhostBlockKind::Html,
                Some(
                    BlockKind::Paragraph(_)
                    | BlockKind::Heading { .. }
                    | BlockKind::Bullet(_)
                    | BlockKind::Ordered { .. }
                    | BlockKind::Task { .. }
                    | BlockKind::Table { .. }
                    | BlockKind::FootnoteDefinition { .. },
                ) => GhostBlockKind::Prose,
                _ => GhostBlockKind::Other,
            };
            (kind, false)
        } else {
            (GhostBlockKind::Prose, true)
        };
        let marked = self.blocks()
            && text.marks.iter().any(|span| {
                span.range.start < offset
                    && offset <= span.range.end
                    && matches!(
                        span.mark,
                        Mark::Code | Mark::Link(_) | Mark::Wikilink(_) | Mark::Mention { .. }
                    )
            });
        Some(GhostContext {
            before: text.text[..offset].to_string(),
            after: text.text[offset..].chars().next(),
            kind,
            source,
            marked,
        })
    }

    /// The ghost overlay element, painted after the document so
    /// it sits over the caret's row. Position comes from the
    /// previous frame's layouts, like the extra carets; a ghost
    /// that has just appeared lands one frame late, which the
    /// caret blink already hides.
    pub(super) fn ghost_element(
        &self,
        focused: bool,
        theme: &Theme,
        cx: &App,
    ) -> Option<AnyElement> {
        if !focused {
            return None;
        }
        let ghost = self.ghost.as_ref()?;
        let (point, line) = self
            .layouts
            .position(self.selection.head, self.selection.affinity)?;
        let typography = self.resolved_typography(cx);
        Some(
            div()
                .absolute()
                .left(point.x - self.origin.x)
                .top(point.y - self.origin.y)
                .h(line)
                .flex()
                .items_center()
                .text_size(gpui::px(typography.body.size()))
                .when_some(self.font_family.clone(), |el, family| {
                    el.font_family(family)
                })
                .text_color(theme.ghost_text(ghost.opacity))
                .child(ghost.display.clone())
                .into_any_element(),
        )
    }

    /// Tab with a ghost up: accept it. `false` when there is no
    /// ghost, so Tab falls through to indent untouched.
    pub(super) fn accept_ghost(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(ghost) = self.ghost.take() else {
            return false;
        };
        self.ghost_key = None;
        let at = self.cursor();
        if ghost.replace_len > at.offset {
            return false;
        }
        if let Some(provider) = &self.ghost_provider {
            (provider.on_accept)(&ghost.prefix, &ghost.word);
        }
        let insert = ghost.insert.to_string();
        self.edit(EditKind::Insert, cx, |this| {
            let from = Cursor::new(at.block, at.part, at.offset - ghost.replace_len);
            let splice = this
                .doc
                .edit()
                .replace(Selection::new(from, at), Text::plain(insert));
            this.selection = Selection::at(splice.caret.clamp(&this.doc));
            vec![Delta::Spliced(splice)]
        });
        true
    }

    /// The user did something other than Tab with a ghost up:
    /// report the refusal and drop the ghost. Typing the ghost's
    /// own next character is not a refusal — the ghost simply
    /// recomputes shorter — so `typed` exempts that case.
    pub(super) fn refuse_ghost(&mut self, typed: Option<&str>) {
        let Some(ghost) = self.ghost.take() else {
            return;
        };
        self.ghost_key = None;
        if let Some(typed) = typed
            && ghost.replace_len == 0
            && ghost.display.starts_with(typed)
        {
            return;
        }
        if let Some(provider) = &self.ghost_provider {
            (provider.on_reject)(&ghost.prefix, &ghost.word);
        }
    }
}
