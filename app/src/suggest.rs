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

use editor::{GhostBlockKind, GhostContext, GhostProvider, GhostText};
use feat_suggest::{BlockKind, Config, Context, Engine, Learning, NoteText, Sources};
use gpui::{AnyElement, Context as GpuiContext, Entity, SharedString, prelude::*};

use crate::app::NotesApp;

/// Rebuild the vault index at most this often while typing; the
/// dictionary and the stale index carry suggestions meanwhile.
const REBUILD_EVERY: Duration = Duration::from_secs(8);
/// Learned rejections are written at most this often.
const SAVE_EVERY: Duration = Duration::from_secs(2);

/// Crash-hardening caps (v0.0.11 hotfix). The index rebuild runs
/// synchronously on the UI thread inside the ghost provider, so
/// an unbounded vault snapshot could freeze or OOM the app on
/// Windows before the first suggestion. The snapshot therefore
/// keeps at most this many notes / total bytes, each note
/// truncated, and a snapshot that somehow still exceeds the hard
/// limits skips its rebuild entirely (dictionary suggestions
/// keep working on the stale/no index).
const MAX_INDEXED_NOTES: usize = 5_000;
const MAX_INDEXED_BYTES: usize = 16 * 1024 * 1024;
const MAX_NOTE_BYTES: usize = 256 * 1024;
const HARD_MAX_REBUILD_NOTES: usize = 10_000;
const HARD_MAX_REBUILD_BYTES: usize = 32 * 1024 * 1024;
/// Only this much text before the caret is handed to the engine;
/// `before` can be a whole huge note's source.
const MAX_CONTEXT_BYTES: usize = 64 * 1024;

/// `MINDVAULT_SAFE_MODE` (any value except `0`/`false`/`no`/`off`)
/// disables ghost suggestions outright: no snapshot, no index, no
/// provider work. Read directly here so this gate does not depend
/// on the diagnostics module's own safe-mode helper.
pub(crate) fn safe_mode() -> bool {
    static SAFE_MODE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *SAFE_MODE.get_or_init(|| {
        std::env::var_os("MINDVAULT_SAFE_MODE").is_some_and(|value| {
            let value = value.to_string_lossy();
            let value = value.trim();
            !value.is_empty()
                && !matches!(
                    value.to_ascii_lowercase().as_str(),
                    "0" | "false" | "no" | "off"
                )
        })
    })
}

/// `text` truncated to at most `max` bytes on a char boundary.
fn truncate_bytes(text: &str, max: usize) -> &str {
    if text.len() <= max {
        return text;
    }
    let mut end = max;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

pub(crate) struct SuggestState {
    engine: Engine,
    /// (title, source) per note, snapshotted for indexing.
    notes: Vec<(String, String)>,
    dirty: bool,
    built_at: Option<Instant>,
    vault: Option<PathBuf>,
    learning_dirty: bool,
    saved_at: Option<Instant>,
    /// Latched after a provider panic: the engine state may be
    /// half-built, so suggestions stay off for the session
    /// instead of panicking again on every keystroke.
    failed: bool,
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
            failed: false,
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
        let snapshot_bytes: usize = self
            .notes
            .iter()
            .map(|(title, source)| title.len() + source.len())
            .sum();
        if self.notes.len() > HARD_MAX_REBUILD_NOTES || snapshot_bytes > HARD_MAX_REBUILD_BYTES {
            // Defensive: the snapshot paths cap well below this,
            // so reaching here means something grew unchecked.
            // Skip rather than stall/OOM the UI thread; stay
            // dirty but throttle the retry (and this log line)
            // through `built_at`.
            crate::diagnostics::warn(
                "suggest index rebuild skipped: snapshot too large",
                &format!(
                    "{} notes, {snapshot_bytes} bytes (hard caps {HARD_MAX_REBUILD_NOTES} notes, {HARD_MAX_REBUILD_BYTES} bytes)",
                    self.notes.len()
                ),
            );
            self.built_at = Some(Instant::now());
            return;
        }
        // Index only the capped prefix of the snapshot.
        let mut notes: Vec<NoteText> = Vec::new();
        let mut indexed_bytes = 0usize;
        for (title, source) in &self.notes {
            if notes.len() >= MAX_INDEXED_NOTES {
                break;
            }
            let source = truncate_bytes(source, MAX_NOTE_BYTES);
            if indexed_bytes + title.len() + source.len() > MAX_INDEXED_BYTES && !notes.is_empty() {
                break;
            }
            indexed_bytes += title.len() + source.len();
            notes.push(NoteText { title, source });
        }
        let started = Instant::now();
        self.engine.index_notes(&notes);
        crate::diagnostics::info(&format!(
            "suggest: indexed {} of {} notes ({indexed_bytes} of {snapshot_bytes} bytes) in {} ms",
            notes.len(),
            self.notes.len(),
            started.elapsed().as_millis()
        ));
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
            if safe_mode() {
                return None;
            }
            // A panic in the engine/index must not take the app
            // down with it (Windows crash suspect): catch, latch
            // suggestions off for the session, log, return none.
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                suggest_inner(&suggest_state, &ctx)
            }));
            match result {
                Ok(ghost) => ghost,
                Err(_) => {
                    latch_failed(&suggest_state, "suggest");
                    None
                }
            }
        }),
        on_accept: Rc::new(move |prefix, word| {
            learn_guarded(&accept_state, true, prefix, word);
        }),
        on_reject: Rc::new(move |prefix, word| {
            learn_guarded(&state, false, prefix, word);
        }),
    }
}

fn suggest_inner(state: &Rc<RefCell<SuggestState>>, ctx: &GhostContext) -> Option<GhostText> {
    let mut state = state.borrow_mut();
    let config = state.engine.config();
    if !config.enabled || state.failed {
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
    // Hand the engine only the tail before the caret; the whole
    // source of a huge note is neither needed nor safe to scan
    // per keystroke.
    let before = if ctx.before.len() > MAX_CONTEXT_BYTES {
        let mut start = ctx.before.len() - MAX_CONTEXT_BYTES;
        while start < ctx.before.len() && !ctx.before.is_char_boundary(start) {
            start += 1;
        }
        &ctx.before[start..]
    } else {
        &ctx.before
    };
    let suggestion = state.engine.suggest(&Context {
        before,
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
}

fn learn_guarded(state: &Rc<RefCell<SuggestState>>, accepted: bool, prefix: &str, word: &str) {
    if safe_mode() {
        return;
    }
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        state.borrow_mut().learn(accepted, prefix, word);
    }));
    if result.is_err() {
        latch_failed(state, "learn");
    }
}

/// Latch suggestions off after a caught panic and log it once.
/// `try_borrow_mut`: never panic again while handling a panic.
fn latch_failed(state: &Rc<RefCell<SuggestState>>, site: &str) {
    if let Ok(mut state) = state.try_borrow_mut()
        && !state.failed
    {
        state.failed = true;
        state.notes.clear();
        crate::diagnostics::warn(
            "suggest provider panicked; ghost suggestions disabled for this session",
            &site,
        );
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
            enabled: self.core_plugin_enabled("suggestions") && !safe_mode(),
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
        if !self.core_plugin_enabled("suggestions") || safe_mode() {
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
        // Capped snapshot: cloning every note's full source into
        // the suggest state duplicates the whole vault in memory
        // and feeds the UI-thread index rebuild. Keep a bounded
        // prefix (per-note and total caps); the rest of a huge
        // vault simply does not teach the model.
        let mut notes: Vec<(String, String)> = Vec::new();
        let mut snapshot_bytes = 0usize;
        for note in &self.notes {
            if notes.len() >= MAX_INDEXED_NOTES {
                break;
            }
            let source = truncate_bytes(&note.source, MAX_NOTE_BYTES);
            if snapshot_bytes + note.title.len() + source.len() > MAX_INDEXED_BYTES
                && !notes.is_empty()
            {
                break;
            }
            snapshot_bytes += note.title.len() + source.len();
            notes.push((note.title.clone(), source.to_string()));
        }
        if notes.len() < self.notes.len() {
            crate::diagnostics::info(&format!(
                "suggest: snapshot capped at {} of {} notes ({snapshot_bytes} bytes)",
                notes.len(),
                self.notes.len()
            ));
        }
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
        if !self.core_plugin_enabled("suggestions") || safe_mode() {
            return;
        }
        // Notes past the indexed cap never enter the snapshot;
        // this also bounds the `resize` below.
        if note >= MAX_INDEXED_NOTES {
            return;
        }
        let Some(snapshot) = self.notes.get(note).map(|note| {
            (
                note.title.clone(),
                truncate_bytes(&note.source, MAX_NOTE_BYTES).to_string(),
            )
        }) else {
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
    let col = ui::stack::column().gap(gpui::px(theme::layout::LENGTH_0))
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
