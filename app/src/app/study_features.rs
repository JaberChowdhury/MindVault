//! Optional study features wiring: flashcards + SM-2 review tab,
//! study-mode dashboard tab, task reminders background check.
//! Pure logic lives in `crates/feat-flashcards`, `crates/feat-study`
//! and `crates/feat-reminders`; this module is the thin app layer
//! (vault scan over the index, `.mindvault/*.json` persistence,
//! paint, timers, toasts + OS notification).
//!
//! Each feature is a built-in plugin (see `builtin_plugins.rs`):
//! off = ribbon gone, commands refuse, its tab closes, and the
//! reminder/pomodoro timers stop (they re-check the switch every
//! tick and do not re-arm). State files: `.mindvault/flashcards.json`,
//! `.mindvault/study.json`, `.mindvault/reminders.json`.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};

use feat_flashcards::{Card, DeckFilter, FlashcardState, Grade};
use feat_reminders::{Reminder, ReminderState};
use feat_study::{Exam, Phase, PomodoroEvent, StaleNote, StudySettings, Syllabus};

use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FeatTab {
    Flashcards,
    Study,
}

impl FeatTab {
    pub(super) fn title(self) -> &'static str {
        match self {
            FeatTab::Flashcards => "Flashcards",
            FeatTab::Study => "Study mode",
        }
    }
}

/// All session state for the three features, one field on
/// `NotesApp` so the merge surface in `app.rs` is a single line.
pub(super) struct FeatState {
    pub(super) flashcards_tab_id: NoteId,
    pub(super) study_tab_id: NoteId,
    /// Vault the JSON state files were loaded for.
    loaded_for: Option<PathBuf>,
    load_error: Option<String>,
    // Flashcards snapshot (rebuilt on tab open / Refresh).
    cards: Vec<Card>,
    fc_state: FlashcardState,
    filter: DeckFilter,
    queue: VecDeque<String>,
    revealed: bool,
    reviewed_session: usize,
    // Study snapshot.
    study: StudySettings,
    exams: Vec<Exam>,
    syllabi: Vec<Syllabus>,
    stale: Vec<StaleNote>,
    exam_subject_field: Entity<TextField>,
    exam_date_field: Entity<TextField>,
    // Reminders.
    reminders: Vec<Reminder>,
    reminder_state: ReminderState,
    reminder_timer_armed: bool,
    pomo_timer_armed: bool,
    /// Share-expiry sweep loop armed (hourly).
    share_timer_armed: bool,
    /// Global quick-capture hotkey (XDG portal on Wayland).
    global_hotkey: Option<feat_capture::GlobalHotkey>,
    hotkey_status_shown: bool,
}

impl FeatState {
    pub(super) fn new(cx: &mut Context<NotesApp>) -> Self {
        Self {
            flashcards_tab_id: NoteId::next(),
            study_tab_id: NoteId::next(),
            loaded_for: None,
            load_error: None,
            cards: Vec::new(),
            fc_state: FlashcardState::default(),
            filter: DeckFilter::All,
            queue: VecDeque::new(),
            revealed: false,
            reviewed_session: 0,
            study: StudySettings::default(),
            exams: Vec::new(),
            syllabi: Vec::new(),
            stale: Vec::new(),
            exam_subject_field: cx.new(|cx| TextField::new(cx).with_placeholder("Subject")),
            exam_date_field: cx.new(|cx| TextField::new(cx).with_placeholder("YYYY-MM-DD")),
            reminders: Vec::new(),
            reminder_state: ReminderState::default(),
            reminder_timer_armed: false,
            pomo_timer_armed: false,
            share_timer_armed: false,
            global_hotkey: None,
            hotkey_status_shown: false,
        }
    }
}

/// Local (day number, minute of day, unix seconds).
fn local_now() -> (i64, u32, u64) {
    let now = chrono::Local::now();
    let day = feat_flashcards::parse_day(&now.format("%Y-%m-%d").to_string()).unwrap_or(0);
    let minute = now.format("%H").to_string().parse::<u32>().unwrap_or(0) * 60
        + now.format("%M").to_string().parse::<u32>().unwrap_or(0);
    let secs = u64::try_from(now.timestamp()).unwrap_or(0);
    (day, minute, secs)
}

impl NotesApp {
    pub(super) fn feat_tab_kind(&self, id: NoteId) -> Option<FeatTab> {
        if id == self.feat.flashcards_tab_id {
            Some(FeatTab::Flashcards)
        } else if id == self.feat.study_tab_id {
            Some(FeatTab::Study)
        } else {
            None
        }
    }

    fn feat_tab_id(&self, kind: FeatTab) -> NoteId {
        match kind {
            FeatTab::Flashcards => self.feat.flashcards_tab_id,
            FeatTab::Study => self.feat.study_tab_id,
        }
    }

    pub(super) fn feat_tab_active(&self, kind: FeatTab) -> bool {
        self.tabs.active() == Some(&self.feat_tab_id(kind))
    }

    /// Open (or focus) a feature tab, the vault-statistics pattern:
    /// a synthetic id riding the ordinary strip, one per feature.
    /// Session-only tabs (like `.todo` boards): layout persistence
    /// does not restore them yet.
    pub(super) fn open_feat_tab(&mut self, kind: FeatTab, cx: &mut Context<Self>) {
        if self.vault_path.is_none() {
            self.show_notice(format!("Open a vault to use {}", kind.title()), cx);
            return;
        }
        let id = self.feat_tab_id(kind);
        if !self.tabs.contains(&id)
            && self
                .split
                .as_ref()
                .is_some_and(|split| split.other.contains(&id))
        {
            self.focus_other_pane(cx);
        }
        if !self.leave_panes(cx) {
            return;
        }
        self.base_pane = None;
        self.web_pane = None;
        self.history_tab_active = false;
        self.attachment_preview = None;
        self.graph = None;
        self.mindmap = None;
        self.slides = None;
        self.refresh_feat_snapshot();
        self.tabs.open(id);
        self.pending_focus = None;
        self.ensure_split_editor(cx);
        self.arm_feat_timers(cx);
        self.persist_state(cx);
        cx.notify();
    }

    pub(super) fn close_feat_tab(&mut self, kind: FeatTab, cx: &mut Context<Self>) {
        let id = self.feat_tab_id(kind);
        if !self.tabs.contains(&id)
            && self
                .split
                .as_ref()
                .is_some_and(|split| split.other.contains(&id))
        {
            self.focus_other_pane(cx);
        }
        if self.tab_state.is_pinned(id) {
            self.show_notice(
                format!(
                    "\u{201c}{}\u{201d} is pinned \u{2014} unpin the tab to close it",
                    kind.title()
                ),
                cx,
            );
            return;
        }
        self.tabs.close(&id);
        self.tab_state.forget(id);
        if self.tabs.is_empty()
            && let Some(split) = self.split.take()
        {
            self.tabs = split.other;
            self.tab_state = split.other_state;
            self.split_editor = None;
        }
        self.pending_focus = self.tabs.active().copied();
        self.ensure_split_editor(cx);
        self.persist_state(cx);
        cx.notify();
    }

    // ---- state files -------------------------------------------------------

    fn feat_state_path(&self, name: &str) -> Option<PathBuf> {
        self.vault_path
            .as_ref()
            .map(|vault| crate::vault_config::vault_config_dir(vault).join(name))
    }

    fn save_feat_file(&mut self, name: &str, contents: &str) {
        let Some(path) = self.feat_state_path(name) else {
            return;
        };
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Err(error) = crate::save::atomic_write(&path, contents) {
            self.feat.load_error = Some(format!("Could not save {name}: {error}"));
        }
    }

    fn load_feat_state(&mut self) {
        let Some(vault) = self.vault_path.clone() else {
            return;
        };
        if self.feat.loaded_for.as_deref() == Some(vault.as_path()) {
            return;
        }
        self.feat.loaded_for = Some(vault);
        self.feat.load_error = None;
        self.feat.fc_state = FlashcardState::default();
        self.feat.study = StudySettings::default();
        self.feat.reminder_state = ReminderState::default();
        let read = |this: &Self, name: &str| -> Option<String> {
            this.feat_state_path(name)
                .and_then(|path| std::fs::read_to_string(path).ok())
        };
        if let Some(text) = read(self, "flashcards.json") {
            match FlashcardState::from_json(&text) {
                Ok(state) => self.feat.fc_state = state,
                Err(error) => {
                    self.feat.load_error = Some(format!(
                        "flashcards.json is unreadable ({error}); starting fresh"
                    ))
                }
            }
        }
        if let Some(text) = read(self, "study.json") {
            match StudySettings::from_json(&text) {
                Ok(state) => self.feat.study = state,
                Err(error) => {
                    self.feat.load_error = Some(format!(
                        "study.json is unreadable ({error}); starting fresh"
                    ))
                }
            }
        }
        if let Some(text) = read(self, "reminders.json") {
            match ReminderState::from_json(&text) {
                Ok(state) => self.feat.reminder_state = state,
                Err(error) => {
                    self.feat.load_error = Some(format!(
                        "reminders.json is unreadable ({error}); starting fresh"
                    ))
                }
            }
        }
        // A pomodoro left "running" across a restart has no live
        // deadline (skipped in serde); park it paused.
        if self.feat.study.pomodoro.running {
            self.feat.study.pomodoro.running = false;
        }
    }

    // ---- vault scan ----------------------------------------------------------

    /// Rebuild cards/exams/syllabi/stale/reminders from the vault
    /// index (saved notes) overlaid with dirty buffers, plus
    /// `.todo` boards from disk. Runs on tab open / Refresh /
    /// reminder tick — never per frame. Bounded by the index cap.
    pub(super) fn refresh_feat_snapshot(&mut self) {
        self.load_feat_state();
        let Some(vault) = self.vault_path.clone() else {
            return;
        };
        let (today, _, _) = local_now();
        // rel path -> (title, body, frontmatter, tags, abs path)
        let mut notes: Vec<(String, String, String, Option<String>, Vec<String>, PathBuf)> =
            Vec::new();
        let mut entries: Vec<_> = self.index.entries().collect();
        entries.sort_by(|a, b| a.path.cmp(&b.path));
        for entry in entries {
            notes.push((
                crate::vault_config::relativize(&vault, &entry.path),
                entry.title.clone(),
                entry.body.to_string(),
                entry.frontmatter.clone(),
                entry.tags.clone(),
                entry.path.clone(),
            ));
        }
        // Dirty / file-less notes override the index snapshot so
        // unsaved cards and checklists count immediately.
        for (index, note) in self.notes.iter().enumerate() {
            if !self.dirty.contains(&index) && note.path.is_some() {
                continue;
            }
            let rel = match &note.path {
                Some(path) => crate::vault_config::relativize(&vault, path),
                None => format!("{}.md", note.title),
            };
            let tags = notes
                .iter()
                .find(|held| held.0 == rel)
                .map(|held| held.4.clone())
                .unwrap_or_default();
            notes.retain(|held| held.0 != rel);
            notes.push((
                rel,
                note.title.clone(),
                note.source.clone(),
                note.frontmatter.clone(),
                tags,
                note.path.clone().unwrap_or_default(),
            ));
        }
        notes.sort_by(|a, b| a.0.cmp(&b.0));

        let mut cards = Vec::new();
        let mut exams = self.feat.study.exams.clone();
        let mut syllabi = Vec::new();
        let mut stale = Vec::new();
        let mut reminders = Vec::new();
        for (rel, title, body, frontmatter, tags, abs) in &notes {
            cards.extend(feat_flashcards::parse_note(rel, body, tags));
            if let Some(fm) = frontmatter
                && let Some(exam) = feat_study::exam_from_frontmatter(rel, title, fm)
            {
                exams.push(exam);
            }
            if let Some(syllabus) = feat_study::parse_checklist(rel, title, body) {
                syllabi.push(syllabus);
            }
            if body.contains('📅') || body.to_lowercase().contains("due::") {
                reminders.extend(feat_reminders::parse_tasks(rel, body));
            }
            if !abs.as_os_str().is_empty()
                && let Ok(meta) = std::fs::metadata(abs)
                && let Ok(modified) = meta.modified()
                && let Ok(elapsed) = modified.duration_since(std::time::UNIX_EPOCH)
            {
                let modified_day = (elapsed.as_secs() / 86_400) as i64;
                // Local day vs UTC day can differ by one; stale is
                // a 14-day heuristic, labelled last-modified.
                if today - modified_day >= 14 {
                    stale.push(StaleNote {
                        source: rel.clone(),
                        title: title.clone(),
                        modified_day,
                    });
                }
            }
        }
        reminders.extend(self.scan_todo_boards(&vault));
        self.feat.cards = cards;
        self.feat.exams = feat_study::merge_exams(exams, today);
        self.feat.syllabi = syllabi;
        self.feat.stale = stale;
        self.feat.reminders = reminders;
        self.rebuild_queue();
    }

    fn scan_todo_boards(&self, vault: &Path) -> Vec<Reminder> {
        let mut out = Vec::new();
        let mut stack = vec![vault.to_path_buf()];
        let mut visited = 0usize;
        while let Some(dir) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                visited += 1;
                if visited > 5000 {
                    return out;
                }
                let path = entry.path();
                let name = entry.file_name().to_string_lossy().to_string();
                if name.starts_with('.') {
                    continue;
                }
                if path.is_dir() {
                    stack.push(path);
                } else if crate::todo_format::is_todo_path(&path)
                    && let Ok(meta) = entry.metadata()
                    && meta.len() <= 2 * 1024 * 1024
                    && let Ok(text) = std::fs::read_to_string(&path)
                {
                    let rel = crate::vault_config::relativize(vault, &path);
                    out.extend(feat_reminders::parse_todo_board(&rel, &text));
                }
            }
        }
        out
    }

    fn rebuild_queue(&mut self) {
        let (today, _, _) = local_now();
        self.feat.queue = feat_flashcards::due_cards(
            &self.feat.cards,
            &self.feat.fc_state,
            today,
            &self.feat.filter,
        )
        .into_iter()
        .map(|card| card.id.clone())
        .collect();
        self.feat.revealed = false;
    }

    fn current_card(&self) -> Option<&Card> {
        let id = self.feat.queue.front()?;
        self.feat.cards.iter().find(|card| &card.id == id)
    }

    fn grade_current(&mut self, grade: Grade, cx: &mut Context<Self>) {
        let Some(card) = self.current_card().cloned() else {
            return;
        };
        let (today, _, _) = local_now();
        let schedule = self.feat.fc_state.grade(&card, grade, today);
        let json = self.feat.fc_state.to_json();
        self.save_feat_file("flashcards.json", &json);
        self.feat.queue.pop_front();
        if grade == Grade::Again {
            // Lapsed cards re-enter this session's queue.
            self.feat.queue.push_back(card.id.clone());
        }
        self.feat.reviewed_session += 1;
        self.feat.revealed = false;
        if self.feat.queue.is_empty() {
            self.show_notice(
                format!(
                    "Review complete — {} card(s) reviewed this session",
                    self.feat.reviewed_session
                ),
                cx,
            );
        } else if grade != Grade::Again {
            self.show_notice(
                format!(
                    "{} — next due {} ({}d)",
                    grade.label(),
                    feat_flashcards::format_day(schedule.due_day),
                    schedule.interval_days
                ),
                cx,
            );
        }
        cx.notify();
    }

    pub(crate) fn export_flashcards_anki(&mut self, cx: &mut Context<Self>) {
        self.refresh_feat_snapshot();
        if self.feat.cards.is_empty() {
            self.show_notice("No flashcards found to export", cx);
            return;
        }
        let Some(vault) = self.vault_path.clone() else {
            self.show_notice("Open a vault first", cx);
            return;
        };
        let (today, _, _) = local_now();
        let stem = format!("flashcards-anki-{}", feat_flashcards::format_day(today));
        let mut base = stem.clone();
        let mut n = 2;
        while vault.join(format!("{base}.apkg")).exists() {
            base = format!("{stem}-{n}");
            n += 1;
        }
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        let deck = vault
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| "MindVault".to_string());
        let apkg = feat_flashcards::export_apkg(
            &self.feat.cards,
            &deck,
            now_ms,
            today,
            Some(&self.feat.fc_state),
        );
        let apkg_path = vault.join(format!("{base}.apkg"));
        let csv_path = vault.join(format!("{base}.csv"));
        let csv = feat_flashcards::anki_csv(&self.feat.cards);
        match crate::save::atomic_write_bytes(&apkg_path, &apkg)
            .and_then(|()| crate::save::atomic_write(&csv_path, &csv))
        {
            Ok(()) => self.show_notice(
                format!(
                    "Exported {} card(s) to {} (Anki deck, schedule included) and {} (CSV)",
                    self.feat.cards.len(),
                    apkg_path.display(),
                    csv_path.display()
                ),
                cx,
            ),
            Err(error) => self.show_notice(format!("Export failed: {error}"), cx),
        }
        cx.notify();
    }

    /// Import an Anki `.apkg`: cards land in `Anki Import/<deck>.md`
    /// as Q/A lines; review scheduling (interval/ease/reps/lapses)
    /// is carried into the SM-2 state, due reset to today.
    pub(crate) fn import_flashcards_apkg(&mut self, cx: &mut Context<Self>) {
        if self.vault_path.is_none() {
            self.show_notice("Open a vault first", cx);
            return;
        }
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose an Anki .apkg deck".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = receiver.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            this.update(cx, |this, cx| this.finish_import_apkg(&path, cx))
                .ok();
        })
        .detach();
    }

    fn finish_import_apkg(&mut self, path: &Path, cx: &mut Context<Self>) {
        let Some(vault) = self.vault_path.clone() else {
            return;
        };
        let bytes = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) => {
                self.show_notice(format!("Could not read {}: {error}", path.display()), cx);
                return;
            }
        };
        let imported = match feat_flashcards::import_apkg(&bytes) {
            Ok(imported) => imported,
            Err(message) => {
                self.show_notice(message, cx);
                return;
            }
        };
        if imported.cards.is_empty() {
            self.show_notice("That deck has no cards", cx);
            return;
        }
        self.load_feat_state();
        let (today, _, _) = local_now();
        // One note per deck name.
        let mut by_deck: std::collections::BTreeMap<String, Vec<&feat_flashcards::ImportedCard>> =
            std::collections::BTreeMap::new();
        for card in &imported.cards {
            let deck = if card.deck.trim().is_empty() {
                "Imported deck".to_string()
            } else {
                card.deck.replace("::", " - ")
            };
            by_deck.entry(deck).or_default().push(card);
        }
        let dir = vault.join("Anki Import");
        if let Err(error) = std::fs::create_dir_all(&dir) {
            self.show_notice(format!("Import failed: {error}"), cx);
            return;
        }
        let mut written = Vec::new();
        for (deck, cards) in &by_deck {
            let safe: String = deck
                .chars()
                .map(|c| match c {
                    '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '-',
                    c => c,
                })
                .collect();
            let mut note_path = dir.join(format!("{safe}.md"));
            let mut n = 2;
            while note_path.exists() {
                note_path = dir.join(format!("{safe} {n}.md"));
                n += 1;
            }
            let mut body = format!("# {deck}\n\nImported from Anki.\n\n");
            for card in cards {
                let front = card.front.replace('\n', " ");
                let back = card.back.replace('\n', " ");
                body.push_str(&format!("Q:: {front}\nA:: {back}\n\n"));
            }
            if let Err(error) = crate::save::atomic_write(&note_path, &body) {
                self.show_notice(format!("Import failed: {error}"), cx);
                return;
            }
            written.push((note_path, deck.clone(), cards.clone()));
        }
        // Carry scheduling: re-parse the written notes so card ids
        // match what review will compute.
        let mut scheduled = 0usize;
        for (note_path, _deck, cards) in &written {
            let rel = crate::vault_config::relativize(&vault, note_path);
            let body = std::fs::read_to_string(note_path).unwrap_or_default();
            let parsed = feat_flashcards::parse_note(&rel, &body, &[]);
            for (parsed_card, imported_card) in parsed.iter().zip(cards.iter()) {
                if imported_card.reps > 0 {
                    self.feat.fc_state.schedules.insert(
                        parsed_card.id.clone(),
                        feat_flashcards::Schedule {
                            easiness: (imported_card.factor as f64 / 1000.0).max(1.3),
                            repetitions: imported_card.reps.max(0) as u32,
                            interval_days: imported_card.interval_days.max(1) as u32,
                            due_day: today,
                            lapses: imported_card.lapses.max(0) as u32,
                            reviews: imported_card.reps.max(0) as u32,
                        },
                    );
                    scheduled += 1;
                }
            }
        }
        let json = self.feat.fc_state.to_json();
        self.save_feat_file("flashcards.json", &json);
        self.refresh_feat_snapshot();
        let media_note = if imported.media.is_empty() {
            String::new()
        } else {
            format!(
                " {} media file(s) were not extracted (references kept as text).",
                imported.media.len()
            )
        };
        self.show_notice(
            format!(
                "Imported {} card(s) into Anki Import/ ({scheduled} with schedule, due today).{media_note}",
                imported.cards.len()
            ),
            cx,
        );
        cx.notify();
    }

    // ---- pomodoro ------------------------------------------------------------

    pub(crate) fn toggle_pomodoro(&mut self, cx: &mut Context<Self>) {
        if !self.core_plugin_enabled("study-mode") {
            self.show_notice("Study mode is off in Settings → Core plugins", cx);
            return;
        }
        self.load_feat_state();
        let (_, _, now) = local_now();
        let active_title = self
            .active_note()
            .map(|note| self.notes[note].title.clone());
        let pomo = &mut self.feat.study.pomodoro;
        if pomo.running {
            pomo.pause(now);
            self.show_notice("Pomodoro paused", cx);
        } else if pomo.phase == Phase::Idle {
            pomo.start_focus(now, active_title);
            self.show_notice("Focus started — 25 minutes", cx);
        } else {
            pomo.resume(now);
            self.show_notice("Pomodoro resumed", cx);
        }
        let json = self.feat.study.to_json();
        self.save_feat_file("study.json", &json);
        self.arm_feat_timers(cx);
        cx.notify();
    }

    fn reset_pomodoro(&mut self, cx: &mut Context<Self>) {
        if !self.core_plugin_enabled("study-mode") {
            self.show_notice("Study mode is off in Settings → Core plugins", cx);
            return;
        }
        self.feat.study.pomodoro.reset();
        let json = self.feat.study.to_json();
        self.save_feat_file("study.json", &json);
        self.show_notice("Pomodoro reset", cx);
        cx.notify();
    }

    // ---- reminders -------------------------------------------------------------

    pub(crate) fn check_reminders_now(&mut self, manual: bool, cx: &mut Context<Self>) {
        if crate::diagnostics::safe_mode() {
            if manual {
                self.show_notice("Task reminders are disabled in safe mode", cx);
            }
            return;
        }
        if !self.core_plugin_enabled("task-reminders") {
            if manual {
                self.show_notice("Task reminders are off in Settings → Core plugins", cx);
            }
            return;
        }
        self.refresh_feat_snapshot();
        let (today, minute, _) = local_now();
        // Take instead of cloning the whole reminder list just
        // to satisfy the borrow checker.
        let reminders = std::mem::take(&mut self.feat.reminders);
        let firing =
            feat_reminders::evaluate(&reminders, today, minute, &mut self.feat.reminder_state);
        self.feat.reminders = reminders;
        let json = self.feat.reminder_state.to_json();
        self.save_feat_file("reminders.json", &json);
        for reminder in firing.iter().take(5) {
            self.show_notice(
                format!(
                    "Reminder: {} (due {}, {})",
                    reminder.title,
                    reminder.due_label(),
                    reminder.source
                ),
                cx,
            );
        }
        if self.feat.reminder_state.settings.system_notifications && !firing.is_empty() {
            // v0.0.11 hotfix: OS notification show() runs on a
            // background thread, never the UI thread — on
            // Windows it talks to the shell/COM and is a crash
            // suspect ~seconds after vault open. Panics/errors
            // are logged, never propagated; the in-app toast
            // above already showed. No OS scheduler registered.
            let bodies: Vec<String> = firing
                .iter()
                .take(5)
                .map(|reminder| format!("{} — due {}", reminder.title, reminder.due_label()))
                .collect();
            let spawned = std::thread::Builder::new()
                .name("reminder-notify".to_string())
                .spawn(move || {
                    for body in &bodies {
                        let shown = std::panic::catch_unwind(|| {
                            notify_rust::Notification::new()
                                .summary("MindVault reminder")
                                .body(body)
                                .show()
                        });
                        match shown {
                            Ok(Ok(_)) => {}
                            Ok(Err(error)) => {
                                crate::diagnostics::warn("os reminder notification failed", &error)
                            }
                            Err(_) => crate::diagnostics::error(
                                "os reminder notification panicked",
                                &"catch_unwind",
                            ),
                        }
                    }
                });
            if let Err(error) = spawned {
                crate::diagnostics::warn("spawning reminder-notify thread", &error);
            }
        }
        if firing.len() > 5 {
            self.show_notice(
                format!("…and {} more reminder(s) due", firing.len() - 5),
                cx,
            );
        }
        if manual && firing.is_empty() {
            let upcoming = feat_reminders::upcoming(
                &self.feat.reminders,
                today,
                minute,
                &self.feat.reminder_state,
                7 * 24 * 60,
            );
            let quiet = feat_reminders::in_quiet_hours(&self.feat.reminder_state.settings, minute);
            self.show_notice(
                if quiet {
                    format!(
                        "Quiet hours — reminders held; {} due in the next 7 days",
                        upcoming.len()
                    )
                } else {
                    format!(
                        "No reminders due now; {} due in the next 7 days",
                        upcoming.len()
                    )
                },
                cx,
            );
        }
        cx.notify();
    }

    fn snooze_reminder(&mut self, id: &str, cx: &mut Context<Self>) {
        if !self.core_plugin_enabled("task-reminders") {
            self.show_notice("Task reminders are off in Settings → Core plugins", cx);
            return;
        }
        let (today, minute, _) = local_now();
        self.feat
            .reminder_state
            .snooze(id, feat_reminders::stamp(today, minute));
        let json = self.feat.reminder_state.to_json();
        self.save_feat_file("reminders.json", &json);
        self.show_notice(
            format!(
                "Snoozed for {} minutes",
                self.feat.reminder_state.settings.snooze_minutes
            ),
            cx,
        );
        cx.notify();
    }

    /// Background timers, only while their plugin is on: reminder
    /// check every minute, pomodoro tick every second while
    /// running. Each loop re-checks the switch and stops (without
    /// re-arming) when the plugin is turned off.
    pub(super) fn arm_feat_timers(&mut self, cx: &mut Context<Self>) {
        if self.vault_path.is_none() {
            return;
        }
        if !crate::diagnostics::safe_mode()
            && self.core_plugin_enabled("task-reminders")
            && !self.feat.reminder_timer_armed
        {
            self.feat.reminder_timer_armed = true;
            cx.spawn(async move |this, cx| {
                let mut first = true;
                loop {
                    // v0.0.11 hotfix: first reminder tick waits
                    // 60s on Windows (was 10s, inside the
                    // crash window after vault open).
                    let wait = if first && cfg!(windows) {
                        60
                    } else if first {
                        10
                    } else {
                        60
                    };
                    first = false;
                    cx.background_executor()
                        .timer(std::time::Duration::from_secs(wait))
                        .await;
                    let keep = this
                        .update(cx, |this, cx| {
                            if crate::diagnostics::safe_mode()
                                || !this.core_plugin_enabled("task-reminders")
                                || this.vault_path.is_none()
                            {
                                this.feat.reminder_timer_armed = false;
                                return false;
                            }
                            this.check_reminders_now(false, cx);
                            true
                        })
                        .unwrap_or(false);
                    if !keep {
                        break;
                    }
                }
            })
            .detach();
        }
        // Share expiry: sweep on arm (vault open) + hourly.
        if self.core_plugin_enabled("share-note") && !self.feat.share_timer_armed {
            self.feat.share_timer_armed = true;
            self.sweep_expired_shares(cx);
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor()
                        .timer(std::time::Duration::from_secs(3600))
                        .await;
                    let keep = this
                        .update(cx, |this, cx| {
                            if !this.core_plugin_enabled("share-note") || this.vault_path.is_none()
                            {
                                this.feat.share_timer_armed = false;
                                return false;
                            }
                            this.sweep_expired_shares(cx);
                            true
                        })
                        .unwrap_or(false);
                    if !keep {
                        break;
                    }
                }
            })
            .detach();
        }
        // Global quick-capture hotkey via the XDG portal (Wayland).
        // Poll activations 4x/s; report the honest status once.
        if self.core_plugin_enabled("quick-capture") && self.feat.global_hotkey.is_none() {
            self.feat.global_hotkey = Some(feat_capture::GlobalHotkey::start());
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(250))
                        .await;
                    let keep = this
                        .update(cx, |this, cx| {
                            if !this.core_plugin_enabled("quick-capture") {
                                this.feat.global_hotkey = None;
                                this.feat.hotkey_status_shown = false;
                                return false;
                            }
                            let (status, activated) = {
                                let Some(hotkey) = &mut this.feat.global_hotkey else {
                                    return false;
                                };
                                let status = if this.feat.hotkey_status_shown {
                                    None
                                } else {
                                    hotkey.status().cloned()
                                };
                                (status, hotkey.try_activated())
                            };
                            if let Some(status) = status {
                                this.feat.hotkey_status_shown = true;
                                crate::diagnostics::info(&status.message());
                                if status.is_registered() {
                                    this.show_notice(status.message(), cx);
                                }
                            }
                            if activated {
                                this.open_system_modal(
                                    crate::system_features::SysModal::Capture,
                                    cx,
                                );
                            }
                            true
                        })
                        .unwrap_or(false);
                    if !keep {
                        break;
                    }
                }
            })
            .detach();
        }
        if self.core_plugin_enabled("study-mode")
            && self.feat.study.pomodoro.running
            && !self.feat.pomo_timer_armed
        {
            self.feat.pomo_timer_armed = true;
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor()
                        .timer(std::time::Duration::from_secs(1))
                        .await;
                    let keep = this
                        .update(cx, |this, cx| {
                            if !this.core_plugin_enabled("study-mode")
                                || !this.feat.study.pomodoro.running
                            {
                                this.feat.pomo_timer_armed = false;
                                return false;
                            }
                            let (_, _, now) = local_now();
                            if let Some(event) = this.feat.study.pomodoro.tick(now) {
                                match event {
                                    PomodoroEvent::FocusComplete { completed } => {
                                        this.show_notice(
                                            format!(
                                                "Focus complete ({completed} session(s)) — break time"
                                            ),
                                            cx,
                                        );
                                    }
                                    PomodoroEvent::BreakComplete => {
                                        this.show_notice("Break over — ready for the next focus?", cx);
                                    }
                                }
                                let json = this.feat.study.to_json();
                                this.save_feat_file("study.json", &json);
                            }
                            cx.notify();
                            this.feat.study.pomodoro.running
                        })
                        .unwrap_or(false);
                    if !keep {
                        break;
                    }
                }
            })
            .detach();
        }
    }

    // ---- plugin settings rows --------------------------------------------------

    pub(super) fn feat_plugin_setting(&self, key: &str) -> Option<bool> {
        match key {
            "flashcards_include_cloze" => Some(self.feat.fc_state.include_cloze),
            "study_auto_break" => Some(self.feat.study.pomodoro.auto_break),
            "reminders_system_notifications" => {
                Some(self.feat.reminder_state.settings.system_notifications)
            }
            "reminders_quiet_hours" => Some(self.feat.reminder_state.settings.quiet_hours_enabled),
            _ => None,
        }
    }

    pub(super) fn toggle_feat_plugin_setting(
        &mut self,
        key: &'static str,
        cx: &mut Context<Self>,
    ) -> bool {
        self.load_feat_state();
        match key {
            "flashcards_include_cloze" => {
                self.feat.fc_state.include_cloze = !self.feat.fc_state.include_cloze;
                let json = self.feat.fc_state.to_json();
                self.save_feat_file("flashcards.json", &json);
                self.rebuild_queue();
            }
            "study_auto_break" => {
                self.feat.study.pomodoro.auto_break = !self.feat.study.pomodoro.auto_break;
                let json = self.feat.study.to_json();
                self.save_feat_file("study.json", &json);
            }
            "reminders_system_notifications" => {
                let settings = &mut self.feat.reminder_state.settings;
                settings.system_notifications = !settings.system_notifications;
                let json = self.feat.reminder_state.to_json();
                self.save_feat_file("reminders.json", &json);
            }
            "reminders_quiet_hours" => {
                let settings = &mut self.feat.reminder_state.settings;
                settings.quiet_hours_enabled = !settings.quiet_hours_enabled;
                let json = self.feat.reminder_state.to_json();
                self.save_feat_file("reminders.json", &json);
            }
            _ => return false,
        }
        cx.notify();
        true
    }

    // ---- paint helpers -----------------------------------------------------------

    fn feat_button(
        &self,
        theme: &Theme,
        id: SharedString,
        label: String,
        prominent: bool,
        cx: &mut Context<Self>,
        action: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> AnyElement {
        theme
            .button(
                label,
                if prominent {
                    ButtonStyle::Prominent
                } else {
                    ButtonStyle::Secondary
                },
                None,
            )
            .id(id)
            .on_click(cx.listener(move |this, _, _, cx| action(this, cx)))
            .into_any_element()
    }

    fn feat_card(&self, theme: &Theme) -> gpui::Div {
        stack::column()
            .gap(px(theme::layout::space_8()))
            .w_full()
            .px(px(theme::layout::space_16()))
            .py(px(theme::layout::space_14()))
            .rounded(px(theme::corner::radius(12.0)))
            .bg(theme.surface_card)
            .border_1()
            .border_color(theme.border_faint)
    }

    fn feat_section(&self, theme: &Theme, title: &'static str) -> gpui::Div {
        shell::text(TextStyle::Caption, theme.text_faint, title)
    }

    fn feat_page(&self, _theme: &Theme, id: &'static str, body: gpui::Div) -> AnyElement {
        stack::column()
            .flex_1()
            .min_h_0()
            .child(
                scroll::pane(id, Axes::Vertical)
                    .flex_1()
                    .min_h_0()
                    .child(gpui::div().flex().justify_center().w_full().child(body)),
            )
            .into_any_element()
    }

    fn open_feat_source(&mut self, source: &str, cx: &mut Context<Self>) {
        let Some(vault) = self.vault_path.clone() else {
            return;
        };
        let path = vault.join(source);
        match self.note_index_for_path(&path) {
            Some(note) => self.show(note, cx),
            None => self.show_notice(format!("{source} is not loaded in the explorer"), cx),
        }
    }

    // ---- flashcards panel ---------------------------------------------------------

    pub(super) fn flashcards_panel(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let (today, _, _) = local_now();
        let due_total = feat_flashcards::due_count(
            &self.feat.cards,
            &self.feat.fc_state,
            today,
            &DeckFilter::All,
        );
        let mut body = stack::column()
            .gap(px(theme::layout::space_14()))
            .p(px(theme::layout::space_28()))
            .w_full()
            .max_w(px(theme::layout::WIDTH_860));
        body = body.child(shell::text(
            TextStyle::Title,
            theme.text,
            format!("Flashcards — {due_total} due"),
        ));
        body = body.child(shell::text(
            TextStyle::Caption,
            theme.text_muted,
            format!(
                "{} card(s) in the vault · {} in this deck's queue · {} reviewed this session. \
                 Write cards as Q:: / A:: lines, a line ending in #flashcard, or cloze {{{{c1::…}}}}. \
                 SM-2 scheduling in .mindvault/flashcards.json; editing a question starts a fresh card.",
                self.feat.cards.len(),
                self.feat.queue.len(),
                self.feat.reviewed_session,
            ),
        ));
        if let Some(error) = &self.feat.load_error {
            body = body.child(shell::text(
                TextStyle::Caption,
                theme.warning,
                error.clone(),
            ));
        }

        // Deck filter chips: all, folders, tags (capped).
        let (tags, folders) = feat_flashcards::decks(&self.feat.cards);
        let mut chips = stack::row().flex_wrap().gap(px(theme::layout::space_6()));
        let mut chip =
            |chips: gpui::Div, filter: DeckFilter, label: String, index: usize| -> gpui::Div {
                let active = self.feat.filter == filter;
                chips.child(self.feat_button(
                    theme,
                    SharedString::from(format!("feat-deck-{index}")),
                    label,
                    active,
                    cx,
                    move |this, cx| {
                        this.feat.filter = filter.clone();
                        this.rebuild_queue();
                        cx.notify();
                    },
                ))
            };
        chips = chip(chips, DeckFilter::All, "All decks".into(), 0);
        let mut index = 1;
        for folder in folders.iter().take(10) {
            let label = if folder.is_empty() {
                "Vault root".to_string()
            } else {
                folder.clone()
            };
            chips = chip(chips, DeckFilter::Folder(folder.clone()), label, index);
            index += 1;
        }
        for tag in tags.iter().take(10) {
            chips = chip(
                chips,
                DeckFilter::Tag(tag.clone()),
                format!("#{tag}"),
                index,
            );
            index += 1;
        }
        body = body.child(chips);

        // Current card.
        match self.current_card().cloned() {
            None => {
                body = body.child(self.feat_card(theme).child(shell::text(
                    TextStyle::Title2,
                    theme.text,
                    if self.feat.cards.is_empty() {
                        "No flashcards yet"
                    } else {
                        "Nothing due — all caught up 🎉"
                    },
                )).child(shell::text(
                    TextStyle::Callout,
                    theme.text_muted,
                    if self.feat.cards.is_empty() {
                        "Add Q:: question / A:: answer lines (or #flashcard, or {{c1::cloze}}) to any note, then Refresh."
                    } else {
                        "Come back when the next cards fall due, or pick another deck above."
                    },
                )));
            }
            Some(card) => {
                let schedule = self.feat.fc_state.schedule(&card, today);
                let state_label = if self.feat.fc_state.is_new(&card) {
                    "new card".to_string()
                } else {
                    format!(
                        "interval {}d · {} review(s) · {} lapse(s)",
                        schedule.interval_days, schedule.reviews, schedule.lapses
                    )
                };
                let mut card_el = self
                    .feat_card(theme)
                    .child(shell::text(
                        TextStyle::Caption,
                        theme.text_faint,
                        format!("{} · {}", card.source, state_label),
                    ))
                    .child(shell::text(
                        TextStyle::Title2,
                        theme.text,
                        card.front.clone(),
                    ));
                if self.feat.revealed {
                    card_el = card_el.child(shell::text(TextStyle::Callout, theme.text, card.back));
                    let mut grades = stack::row().flex_wrap().gap(px(theme::layout::space_8()));
                    for (n, grade) in Grade::ALL.into_iter().enumerate() {
                        let hint = match grade {
                            Grade::Again => "Again (<1d)",
                            Grade::Hard => "Hard",
                            Grade::Good => "Good",
                            Grade::Easy => "Easy",
                        };
                        grades = grades.child(self.feat_button(
                            theme,
                            SharedString::from(format!("feat-grade-{n}")),
                            hint.to_string(),
                            grade == Grade::Good,
                            cx,
                            move |this, cx| this.grade_current(grade, cx),
                        ));
                    }
                    card_el = card_el.child(grades);
                } else {
                    card_el = card_el.child(stack::row().gap(px(theme::layout::space_8())).child(
                        self.feat_button(
                            theme,
                            SharedString::from("feat-reveal"),
                            "Reveal answer".into(),
                            true,
                            cx,
                            |this, cx| {
                                this.feat.revealed = true;
                                cx.notify();
                            },
                        ),
                    ));
                }
                body = body.child(card_el);
            }
        }

        body = body.child(
            stack::row()
                .flex_wrap()
                .gap(px(theme::layout::space_8()))
                .child(self.feat_button(
                    theme,
                    SharedString::from("feat-refresh"),
                    "Refresh from notes".into(),
                    false,
                    cx,
                    |this, cx| {
                        this.refresh_feat_snapshot();
                        this.show_notice("Flashcards refreshed from your notes", cx);
                        cx.notify();
                    },
                ))
                .child(self.feat_button(
                    theme,
                    SharedString::from("feat-export"),
                    "Export Anki deck (.apkg)".into(),
                    false,
                    cx,
                    |this, cx| this.export_flashcards_anki(cx),
                ))
                .child(self.feat_button(
                    theme,
                    SharedString::from("feat-import-apkg"),
                    "Import Anki deck (.apkg)".into(),
                    false,
                    cx,
                    |this, cx| this.import_flashcards_apkg(cx),
                )),
        );
        self.feat_page(theme, "bezel-flashcards", body)
    }

    // ---- study panel ----------------------------------------------------------------

    pub(super) fn study_panel(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let (today, minute, now) = local_now();
        let mut body = stack::column()
            .gap(px(theme::layout::space_14()))
            .p(px(theme::layout::space_28()))
            .w_full()
            .max_w(px(theme::layout::WIDTH_860));
        body = body.child(shell::text(TextStyle::Title, theme.text, "Study mode"));
        if let Some(error) = &self.feat.load_error {
            body = body.child(shell::text(
                TextStyle::Caption,
                theme.warning,
                error.clone(),
            ));
        }

        // Pomodoro.
        let pomo = &self.feat.study.pomodoro;
        let pomo_label = match pomo.phase {
            Phase::Idle => "Pomodoro — ready".to_string(),
            phase @ (Phase::Focus | Phase::Break | Phase::LongBreak) => format!(
                "{} — {} left{}",
                phase.label(),
                feat_study::format_mm_ss(pomo.remaining(now)),
                pomo.note
                    .as_ref()
                    .map(|note| format!(" · {note}"))
                    .unwrap_or_default()
            ),
        };
        body = body.child(self.feat_section(theme, "POMODORO"));
        body = body.child(
            self.feat_card(theme)
                .child(shell::text(TextStyle::Title2, theme.text, pomo_label))
                .child(shell::text(
                    TextStyle::Caption,
                    theme.text_muted,
                    format!(
                        "{} focus session(s) completed · 25m focus / 5m break / 15m long break every 4",
                        pomo.completed_focus
                    ),
                ))
                .child(
                    stack::row()
                        .gap(px(theme::layout::space_8()))
                        .child(self.feat_button(
                            theme,
                            SharedString::from("feat-pomo-toggle"),
                            if pomo.running {
                                "Pause".into()
                            } else if pomo.phase == Phase::Idle {
                                "Start focus".into()
                            } else {
                                "Resume".into()
                            },
                            true,
                            cx,
                            |this, cx| this.toggle_pomodoro(cx),
                        ))
                        .child(self.feat_button(
                            theme,
                            SharedString::from("feat-pomo-reset"),
                            "Reset".into(),
                            false,
                            cx,
                            |this, cx| this.reset_pomodoro(cx),
                        )),
                ),
        );

        // Exams.
        body = body.child(self.feat_section(theme, "EXAM COUNTDOWNS"));
        if self.feat.exams.is_empty() {
            body = body.child(shell::hint(
                theme,
                "No exams yet. Add exam: YYYY-MM-DD (and optional subject:) to a note's frontmatter, or add one below.",
            ));
        }
        for (n, exam) in self.feat.exams.iter().enumerate() {
            let past = exam.days_left(today) < 0;
            let mut row = stack::row()
                .items_center()
                .gap(px(theme::layout::space_8()))
                .child(
                    shell::text(
                        TextStyle::Callout,
                        if past { theme.text_faint } else { theme.text },
                        format!(
                            "{} — {} ({})",
                            exam.subject,
                            exam.countdown_label(today),
                            feat_study::format_day(exam.day)
                        ),
                    )
                    .flex_1()
                    .min_w_0(),
                )
                .child(shell::text(
                    TextStyle::Caption,
                    theme.text_faint,
                    exam.source.clone(),
                ));
            if exam.source == "settings" {
                let subject = exam.subject.clone();
                let day = exam.day;
                row = row.child(self.feat_button(
                    theme,
                    SharedString::from(format!("feat-exam-del-{n}")),
                    "Remove".into(),
                    false,
                    cx,
                    move |this, cx| {
                        this.feat
                            .study
                            .exams
                            .retain(|held| !(held.subject == subject && held.day == day));
                        let json = this.feat.study.to_json();
                        this.save_feat_file("study.json", &json);
                        this.refresh_feat_snapshot();
                        cx.notify();
                    },
                ));
            }
            body = body.child(self.feat_card(theme).child(row));
        }
        body = body.child(
            stack::row()
                .gap(px(theme::layout::space_8()))
                .items_center()
                .child(
                    gpui::div()
                        .w(px(theme::layout::WIDTH_220))
                        .child(self.feat.exam_subject_field.clone()),
                )
                .child(
                    gpui::div()
                        .w(px(theme::layout::WIDTH_160))
                        .child(self.feat.exam_date_field.clone()),
                )
                .child(self.feat_button(
                    theme,
                    SharedString::from("feat-exam-add"),
                    "Add exam".into(),
                    false,
                    cx,
                    |this, cx| this.add_settings_exam(cx),
                )),
        );

        // Revision due.
        let flashcards_due = feat_flashcards::due_count(
            &self.feat.cards,
            &self.feat.fc_state,
            today,
            &DeckFilter::All,
        );
        let revision = feat_study::revision_due(
            flashcards_due,
            &self.feat.exams,
            &self.feat.syllabi,
            &self.feat.stale,
            today,
            14,
            14,
        );
        body = body.child(self.feat_section(theme, "REVISION DUE"));
        if revision.is_empty() {
            body = body.child(shell::hint(theme, "Nothing needs revision right now 🎉"));
        }
        for (n, item) in revision.iter().take(15).enumerate() {
            let mut row = stack::row()
                .items_center()
                .gap(px(theme::layout::space_8()))
                .child(
                    stack::column()
                        .flex_1()
                        .min_w_0()
                        .child(shell::text(
                            TextStyle::Callout,
                            theme.text,
                            item.title.clone(),
                        ))
                        .child(shell::text(
                            TextStyle::Caption,
                            theme.text_muted,
                            item.detail.clone(),
                        )),
                );
            if let Some(source) = item.source.clone() {
                row = row.child(self.feat_button(
                    theme,
                    SharedString::from(format!("feat-rev-open-{n}")),
                    "Open".into(),
                    false,
                    cx,
                    move |this, cx| this.open_feat_source(&source, cx),
                ));
            }
            body = body.child(self.feat_card(theme).child(row));
        }

        // Syllabi.
        body = body.child(self.feat_section(theme, "SYLLABUS CHECKLISTS"));
        if self.feat.syllabi.is_empty() {
            body = body.child(shell::hint(
                theme,
                "No checklists found. A syllabus is any note with - [ ] / - [x] lines.",
            ));
        }
        for syllabus in self.feat.syllabi.iter().take(20) {
            let percent = syllabus.percent();
            let bar = gpui::div()
                .w_full()
                .h(px(theme::layout::HEIGHT_8))
                .rounded(px(theme::corner::radius(4.0)))
                .bg(theme.element_hover)
                .child(
                    gpui::div()
                        .h_full()
                        .w(gpui::relative(percent as f32 / 100.0))
                        .rounded(px(theme::corner::radius(4.0)))
                        .bg(theme.accent),
                );
            body = body.child(
                self.feat_card(theme)
                    .child(shell::text(
                        TextStyle::Callout,
                        theme.text,
                        format!(
                            "{} — {}/{} done ({percent}%)",
                            syllabus.title,
                            syllabus.done(),
                            syllabus.total()
                        ),
                    ))
                    .child(bar)
                    .child(shell::text(
                        TextStyle::Caption,
                        theme.text_muted,
                        match syllabus.next_open() {
                            Some(next) => format!("Next: {next} · {}", syllabus.source),
                            None => format!("Complete 🎉 · {}", syllabus.source),
                        },
                    )),
            );
        }

        // Reminders.
        if !self.core_plugin_enabled("task-reminders") {
            body = body.child(self.feat_section(theme, "TASK REMINDERS"));
            body = body.child(shell::hint(
                theme,
                "Task reminders are off. Enable them in Settings → Core plugins.",
            ));
        } else {
            let settings = &self.feat.reminder_state.settings;
            let upcoming = feat_reminders::upcoming(
                &self.feat.reminders,
                today,
                minute,
                &self.feat.reminder_state,
                7 * 24 * 60,
            );
            let overdue: Vec<&Reminder> = self
                .feat
                .reminders
                .iter()
                .filter(|reminder| reminder.due_stamp() <= feat_reminders::stamp(today, minute))
                .collect();
            body = body.child(self.feat_section(theme, "TASK REMINDERS"));
            body = body.child(shell::text(
                TextStyle::Caption,
                theme.text_muted,
                format!(
                    "From 📅 / due:: task dates and .todo card dues. Lead {}m · quiet {} {:02}:{:02}–{:02}:{:02} · snooze {}m. \
                     Reminders fire only while MindVault is running (no OS scheduler).",
                    settings.lead_minutes,
                    if settings.quiet_hours_enabled { "on" } else { "off" },
                    settings.quiet_start_minute / 60,
                    settings.quiet_start_minute % 60,
                    settings.quiet_end_minute / 60,
                    settings.quiet_end_minute % 60,
                    settings.snooze_minutes,
                ),
            ));
            if overdue.is_empty() && upcoming.is_empty() {
                body = body.child(shell::hint(theme, "No dated tasks in the next 7 days."));
            }
            for (n, reminder) in overdue
                .into_iter()
                .chain(upcoming.iter())
                .take(15)
                .enumerate()
            {
                let id = reminder.id.clone();
                body = body.child(
                    self.feat_card(theme).child(
                        stack::row()
                            .items_center()
                            .gap(px(theme::layout::space_8()))
                            .child(
                                stack::column()
                                    .flex_1()
                                    .min_w_0()
                                    .child(shell::text(
                                        TextStyle::Callout,
                                        theme.text,
                                        reminder.title.clone(),
                                    ))
                                    .child(shell::text(
                                        TextStyle::Caption,
                                        theme.text_muted,
                                        format!(
                                            "Due {} · {}",
                                            reminder.due_label(),
                                            reminder.source
                                        ),
                                    )),
                            )
                            .child(self.feat_button(
                                theme,
                                SharedString::from(format!("feat-snooze-{n}")),
                                format!("Snooze {}m", settings.snooze_minutes),
                                false,
                                cx,
                                move |this, cx| this.snooze_reminder(&id, cx),
                            )),
                    ),
                );
            }
            body = body.child(
                stack::row()
                    .flex_wrap()
                    .gap(px(theme::layout::space_8()))
                    .child(self.feat_button(
                        theme,
                        SharedString::from("feat-rem-check"),
                        "Check reminders now".into(),
                        false,
                        cx,
                        |this, cx| this.check_reminders_now(true, cx),
                    ))
                    .child(self.feat_button(
                        theme,
                        SharedString::from("feat-rem-lead"),
                        format!("Lead time: {}m (tap to change)", settings.lead_minutes),
                        false,
                        cx,
                        |this, cx| {
                            let lead = &mut this.feat.reminder_state.settings.lead_minutes;
                            *lead = match *lead {
                                0 => 15,
                                15 => 60,
                                60 => 24 * 60,
                                _ => 0,
                            };
                            let json = this.feat.reminder_state.to_json();
                            this.save_feat_file("reminders.json", &json);
                            cx.notify();
                        },
                    ))
                    .child(self.feat_button(
                        theme,
                        SharedString::from("feat-study-refresh"),
                        "Refresh".into(),
                        false,
                        cx,
                        |this, cx| {
                            this.refresh_feat_snapshot();
                            cx.notify();
                        },
                    )),
            );
        }
        self.feat_page(theme, "bezel-study", body)
    }

    fn add_settings_exam(&mut self, cx: &mut Context<Self>) {
        let subject = self
            .feat
            .exam_subject_field
            .read(cx)
            .content()
            .trim()
            .to_string();
        let date = self
            .feat
            .exam_date_field
            .read(cx)
            .content()
            .trim()
            .to_string();
        let Some(day) = feat_study::parse_day(&date) else {
            self.show_notice("Exam date must be YYYY-MM-DD", cx);
            return;
        };
        if subject.is_empty() {
            self.show_notice("Give the exam a subject", cx);
            return;
        }
        self.load_feat_state();
        self.feat.study.exams.push(Exam {
            subject: subject.clone(),
            day,
            source: "settings".to_string(),
        });
        let json = self.feat.study.to_json();
        self.save_feat_file("study.json", &json);
        self.refresh_feat_snapshot();
        self.show_notice(format!("Exam added: {subject} on {date}"), cx);
        cx.notify();
    }

    /// SHOT_FEAT=flashcards|study seed: realistic in-memory data
    /// for the headless screenshot (never persisted; grading is
    /// not clicked in a shot).
    pub(super) fn seed_feat_shot(&mut self, kind: FeatTab, cx: &mut Context<Self>) {
        let (today, _, _) = local_now();
        let note = "---\nsubject: DBMS\nexam: ".to_string()
            + &feat_study::format_day(today + 12)
            + "\n---\n# DBMS syllabus\n- [x] ER model\n- [x] Relational algebra\n- [ ] Normalisation\n- [ ] Indexing and B-trees\n- [ ] Transactions\n\nQ:: What does BCNF require?\nA:: Every determinant is a candidate key.\n\nQ:: ACID: what does the I stand for?\nA:: Isolation\n\nThe {{c1::B-tree}} keeps keys {{c2::sorted}} for range scans. #flashcard\n";
        self.feat.cards = feat_flashcards::parse_note(
            "DBMS/Normalisation.md",
            &note,
            &["dbms".to_string(), "exam".to_string()],
        );
        self.feat.cards.extend(feat_flashcards::parse_note(
            "OS/Scheduling.md",
            "Round-robin quantum trade-off #flashcard\nSmall quantum: responsive but more context-switch overhead.\n",
            &["os".to_string()],
        ));
        self.feat.exams = feat_study::merge_exams(
            vec![
                Exam {
                    subject: "DBMS".into(),
                    day: today + 12,
                    source: "DBMS/Normalisation.md".into(),
                },
                Exam {
                    subject: "Operating Systems".into(),
                    day: today + 19,
                    source: "settings".into(),
                },
            ],
            today,
        );
        self.feat.syllabi =
            feat_study::parse_checklist("DBMS/Normalisation.md", "DBMS syllabus", &note)
                .into_iter()
                .collect();
        self.feat.reminders = feat_reminders::parse_tasks(
            "Tasks.md",
            &format!(
                "- [ ] Submit DBMS assignment 📅 {}\n- [ ] Revise normalisation due:: {} 09:30\n",
                feat_reminders::format_day(today + 2),
                feat_reminders::format_day(today + 1),
            ),
        );
        self.feat.loaded_for = self.vault_path.clone();
        self.rebuild_queue();
        // Open the tab without the snapshot refresh wiping the seed.
        let id = self.feat_tab_id(kind);
        self.tabs.open(id);
        cx.notify();
    }
}
