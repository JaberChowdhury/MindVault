//! Ghost-text suggestions (built-in plugin `suggestions`): the
//! app half. The engine is `feat-suggest` (pure logic); this
//! module owns the shared state the editor provider reads, the
//! vault index lifecycle, learned rejections on disk
//! (`.mindvault/suggest.json`) and the plugin's settings section.
//!
//! Off means off: with the plugin disabled the provider returns
//! before touching the engine, the index is dropped, and note
//! edits do not even snapshot text for it.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use editor::{GhostBlockKind, GhostProvider, GhostText};
use feat_suggest::{BlockKind, Config, Context, Engine, Learning, NoteText, Sources};
use gpui::{AnyElement, Context as GpuiContext, Entity, SharedString, prelude::*};

use crate::app::NotesApp;

/// Rebuild the vault index at most this often while typing; the
/// dictionary and the stale index carry suggestions meanwhile.
const REBUILD_EVERY: Duration = Duration::from_secs(8);
/// Learned rejections are written at most this often.
const SAVE_EVERY: Duration = Duration::from_secs(2);

pub(crate) struct SuggestState {
    engine: Engine,
    /// (title, source) per note, snapshotted for indexing.
    notes: Vec<(String, String)>,
    dirty: bool,
    built_at: Option<Instant>,
    vault: Option<PathBuf>,
    learning_dirty: bool,
    saved_at: Option<Instant>,
}

impl Default for SuggestState {
    fn default() -> Self {
        Self {
            engine: Engine::new(Config::default()),
            notes: Vec::new(),
            dirty: true,
            built_at: None,
            vault: None,
            learning_dirty: false,
            saved_at: None,
        }
    }
}

impl SuggestState {
    fn maybe_rebuild(&mut self) {
        if !self.dirty {
            return;
        }
        if let Some(built) = self.built_at
            && built.elapsed() < REBUILD_EVERY
        {
            return;
        }
        let notes: Vec<NoteText> = self
            .notes
            .iter()
            .map(|(title, source)| NoteText { title, source })
            .collect();
        self.engine.index_notes(&notes);
        self.dirty = false;
        self.built_at = Some(Instant::now());
    }

    fn learn(&mut self, accepted: bool, prefix: &str, word: &str) {
        if accepted {
            self.engine.learning.accept(prefix, word);
        } else {
            self.engine.learning.reject(prefix, word);
        }
        self.learning_dirty = true;
        self.flush_learning(false);
    }

    fn flush_learning(&mut self, force: bool) {
        if !self.learning_dirty {
            return;
        }
        if !force
            && let Some(saved) = self.saved_at
            && saved.elapsed() < SAVE_EVERY
        {
            return;
        }
        if let Some(vault) = &self.vault {
            let path = crate::vault_config::vault_config_dir(vault).join("suggest.json");
            if self.engine.learning.save(&path).is_ok() {
                self.learning_dirty = false;
                self.saved_at = Some(Instant::now());
            }
        }
    }
}

/// The provider installed on every note editor. It captures the
/// shared state, so settings and vault changes reach open
/// editors without reinstalling anything.
fn provider(state: Rc<RefCell<SuggestState>>) -> GhostProvider {
    let suggest_state = state.clone();
    let accept_state = state.clone();
    GhostProvider {
        suggest: Rc::new(move |ctx| {
            let mut state = suggest_state.borrow_mut();
            let config = state.engine.config();
            if !config.enabled {
                return None;
            }
            state.maybe_rebuild();
            let kind = match ctx.kind {
                GhostBlockKind::Prose => BlockKind::Prose,
                GhostBlockKind::Code => BlockKind::Code,
                GhostBlockKind::Math => BlockKind::Math,
                GhostBlockKind::Html => BlockKind::Html,
                GhostBlockKind::Other => BlockKind::Other,
            };
            let suggestion = state.engine.suggest(&Context {
                before: &ctx.before,
                after: ctx.after,
                kind,
                source: ctx.source,
                marked: ctx.marked,
            })?;
            Some(GhostText {
                display: SharedString::from(suggestion.ghost),
                insert: SharedString::from(suggestion.insert),
                replace_len: suggestion.replace_len,
                prefix: SharedString::from(suggestion.prefix),
                word: SharedString::from(suggestion.word),
                opacity: config.opacity,
            })
        }),
        on_accept: Rc::new(move |prefix, word| {
            accept_state.borrow_mut().learn(true, prefix, word);
        }),
        on_reject: Rc::new(move |prefix, word| {
            state.borrow_mut().learn(false, prefix, word);
        }),
    }
}

impl NotesApp {
    /// Install the ghost provider on a freshly created editor.
    pub(crate) fn install_ghost_provider(
        &self,
        editor: &Entity<editor::Editor>,
        cx: &mut GpuiContext<Self>,
    ) {
        let provider = provider(self.suggest.clone());
        editor.update(cx, |editor, cx| {
            editor.set_ghost_provider(Some(provider), cx)
        });
    }

    /// Push Settings + the plugin switch into the engine. Called
    /// on toggle, on any suggest setting change and after
    /// restore. Turning the plugin off drops the index.
    pub(crate) fn suggest_sync_config(&mut self) {
        let settings = self.settings();
        let config = Config {
            enabled: self.core_plugin_enabled("suggestions"),
            min_chars: settings.suggest_min_chars.clamp(1, 8),
            opacity: f32::from(settings.suggest_opacity.clamp(10, 100)) / 100.0,
            sources: Sources {
                vault: settings.suggest_source_vault,
                dictionary: settings.suggest_source_dictionary,
                next_word: settings.suggest_source_next_word,
                spell: settings.suggest_source_spell,
            },
        };
        let mut state = self.suggest.borrow_mut();
        let was_enabled = state.engine.config().enabled;
        if was_enabled && !config.enabled {
            state.flush_learning(true);
            let learning = std::mem::take(&mut state.engine.learning);
            state.engine = Engine::new(config);
            state.engine.learning = learning;
            state.notes.clear();
            state.dirty = true;
            state.built_at = None;
        } else {
            state.engine.set_config(config);
        }
    }

    /// A vault opened (or the plugin was just turned on):
    /// snapshot its notes for indexing and load learned
    /// rejections from `.mindvault/suggest.json`.
    pub(crate) fn suggest_vault_loaded(&mut self) {
        if !self.core_plugin_enabled("suggestions") {
            // Off = no ghost, no snapshot, no index.
            let mut state = self.suggest.borrow_mut();
            state.flush_learning(true);
            state.vault = self.vault_path.clone();
            state.notes.clear();
            state.dirty = true;
            state.built_at = None;
            drop(state);
            self.suggest_sync_config();
            return;
        }
        let notes: Vec<(String, String)> = self
            .notes
            .iter()
            .map(|note| (note.title.clone(), note.source.clone()))
            .collect();
        let vault = self.vault_path.clone();
        {
            let mut state = self.suggest.borrow_mut();
            state.flush_learning(true);
            state.vault = vault.clone();
            state.engine.learning = vault
                .as_deref()
                .map(|vault| {
                    Learning::load(
                        &crate::vault_config::vault_config_dir(vault).join("suggest.json"),
                    )
                })
                .unwrap_or_default();
            state.learning_dirty = false;
            state.notes = notes;
            state.dirty = true;
            state.built_at = None;
        }
        self.suggest_sync_config();
    }

    /// A note's text changed: refresh its index snapshot. The
    /// rebuild itself is throttled in the provider. Skipped
    /// entirely while the plugin is off.
    pub(crate) fn suggest_note_edited(&mut self, note: usize) {
        if !self.core_plugin_enabled("suggestions") {
            return;
        }
        let Some(snapshot) = self
            .notes
            .get(note)
            .map(|note| (note.title.clone(), note.source.clone()))
        else {
            return;
        };
        let mut state = self.suggest.borrow_mut();
        if note < state.notes.len() {
            state.notes[note] = snapshot;
        } else {
            state.notes.resize(note + 1, (String::new(), String::new()));
            state.notes[note] = snapshot;
        }
        state.dirty = true;
    }

    pub(crate) fn set_suggest_min_chars(&mut self, min_chars: u8, cx: &mut GpuiContext<Self>) {
        self.settings_mut().suggest_min_chars = min_chars.clamp(1, 8);
        self.persist_state(cx);
        self.suggest_sync_config();
        cx.notify();
    }

    pub(crate) fn set_suggest_opacity(&mut self, opacity: u8, cx: &mut GpuiContext<Self>) {
        self.settings_mut().suggest_opacity = opacity.clamp(10, 100);
        self.persist_state(cx);
        self.suggest_sync_config();
        cx.notify();
    }

    /// Forget learned rejections/acceptances for this vault.
    pub(crate) fn suggest_reset_learning(&mut self, cx: &mut GpuiContext<Self>) {
        {
            let mut state = self.suggest.borrow_mut();
            state.engine.learning = Learning::default();
            state.learning_dirty = true;
            state.flush_learning(true);
        }
        self.show_notice("Suggestion learning reset for this vault", cx);
        cx.notify();
    }
}

/// The plugin page's own section: minimum length, ghost opacity,
/// and the learning reset. Source toggles are schema rows above
/// it (see `builtin_plugins.rs`).
pub(crate) fn settings_section(
    app: &NotesApp,
    theme: &theme::Theme,
    cx: &mut GpuiContext<NotesApp>,
) -> AnyElement {
    use crate::settings::{Scope, group_footnote, group_section, segment, segmented, setting_row};
    let min_chars = app.settings().suggest_min_chars;
    let opacity = app.settings().suggest_opacity;
    let min_segments = (1..=5u8)
        .map(|value| {
            segment(
                theme,
                SharedString::from(format!("suggest-min-chars-{value}")),
                value.to_string(),
                value == min_chars,
                cx.listener(move |this, _, _, cx| this.set_suggest_min_chars(value, cx)),
            )
        })
        .collect();
    let opacity_segments = [25u8, 45, 65, 85]
        .into_iter()
        .map(|value| {
            segment(
                theme,
                SharedString::from(format!("suggest-opacity-{value}")),
                format!("{value}%"),
                value == opacity,
                cx.listener(move |this, _, _, cx| this.set_suggest_opacity(value, cx)),
            )
        })
        .collect();
    let col = ui::stack::column().gap(gpui::px(0.0))
        .child(group_section(
            theme,
            "Ghost suggestions",
            Some(Scope::Global),
            Some(
                "A faint completion after the caret while you write prose. \
                 Tab accepts it; any other key ignores it — Enter is never taken. \
                 Nothing is suggested in code, links, math or frontmatter.",
            ),
            [
                setting_row(
                    theme,
                    "Minimum characters",
                    "Typed characters before a completion appears. Next-word prediction after a space is not gated by this.",
                    segmented(theme, min_segments),
                ),
                setting_row(
                    theme,
                    "Ghost opacity",
                    "How visible the suggestion is, as a share of the muted text colour.",
                    segmented(theme, opacity_segments),
                ),
                setting_row(
                    theme,
                    "Learned rejections",
                    "Suggestions you keep refusing are downranked for this vault (.mindvault/suggest.json). Reset forgets them.",
                    segment(
                        theme,
                        "suggest-reset-learning",
                        "Reset",
                        false,
                        cx.listener(|this, _, _, cx| this.suggest_reset_learning(cx)),
                    ),
                ),
            ],
        ))
        .child(group_footnote(
            theme,
            "Sources, best first: your vault's own words, the built-in English frequency dictionary, then note titles, headings and tags. Next-word prediction learns from the vault only; nothing leaves the device.",
        ));
    col.into_any_element()
}
