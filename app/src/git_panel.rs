//! The Git (source control) panel: branch switcher, ahead/behind,
//! pull/push, staged/unstaged/untracked/conflicted lists with
//! stage/unstage/discard, a commit dialog, working-tree diffs, and
//! opt-in auto-commit. Backend is `git.rs` (git CLI — see its module
//! docs for why not libgit2).
//!
//! Bezel-first: the branch switcher is `ui::combobox::Combobox`
//! (rebuilt when the branch list changes, like the periodic template
//! pickers), text entry is `ui::input::TextField`, the change list is
//! `ui::list::virtual_list` so a vault with thousands of changed
//! files paints only the visible rows, diffs reuse
//! `diff_view::{parse_unified_diff, display_rows, render_rows}` (the
//! same renderer as version history, split/unified included), and
//! rows/buttons/icons are the theme/shell primitives every other
//! panel uses. What is built here is only the panel layout, the
//! commit/confirm dialogs (scrim + card, as Settings/delete do), and
//! the async operation plumbing.
//!
//! Safety rules, enforced here and in `git.rs`: discard and abort
//! and history-restore always confirm first; pull/push are never
//! forced and git's own error is surfaced verbatim; auto-commit is
//! off by default, per vault, refuses during conflicts/operations,
//! and only ever commits the vault subtree. Every git call runs on
//! a background thread so a slow push never freezes the editor.

use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use diff_view::{DiffDisplayRow, DiffNoticeTone, DiffRow, DiffViewMode};
use gpui::{AnyElement, Context, Entity, SharedString, prelude::*, px};
use theme::{TextStyle, Theme};
use ui::combobox::{Combobox, ComboboxEvent};
use ui::icons::glyph;
use ui::input::{FieldEvent, TextField};
use ui::scroll::{self, Axes};
use ui::stack;
use ui::tooltip::Tooltip;
use ui::widgets::{ButtonStyle, Buttons as _, Icons as _};

use crate::app::NotesApp;
use crate::git::{
    AutoCommitMode, ChangeEntry, ChangeSection, CommitScope, GitFileStatus, GitOperation,
    RepoSnapshot, StashEntry,
};
use crate::shell;

/// Debounce for on-save auto-commit: a burst of autosaves (typing
/// pauses) becomes one commit, not one per pause.
const ON_SAVE_DEBOUNCE: Duration = Duration::from_secs(30);
const ROW_HEIGHT: f32 = 30.0;

/// A destructive action awaiting its confirmation dialog.
pub(crate) enum PendingGitConfirm {
    Discard {
        section: ChangeSection,
        entry: ChangeEntry,
    },
    Abort(GitOperation),
    RestoreHistory {
        note: usize,
        path: PathBuf,
        hash: String,
        short: String,
        title: String,
    },
    /// Switching branches with uncommitted vault changes: git would
    /// either carry them across silently or refuse mid-switch. The
    /// guard asks first — stash & switch, switch anyway, or cancel.
    SwitchBranch {
        branch: String,
        dirty: usize,
    },
    /// Dropping a stash entry without applying it.
    StashDrop {
        entry: StashEntry,
    },
}

/// The working-tree diff pane (editor area, like version history).
pub(crate) struct GitDiffState {
    title: String,
    subtitle: String,
    rows: Vec<DiffRow>,
    display: Vec<DiffDisplayRow>,
    mode: DiffViewMode,
    additions: usize,
    deletions: usize,
    loading: bool,
    /// Absolute path, for the history entry point.
    path: PathBuf,
    /// Repo root + row identity, so expand-context can re-run
    /// the same diff with more unchanged lines (Wave 14).
    root: PathBuf,
    section: ChangeSection,
    entry: ChangeEntry,
    context: u32,
    /// Search-in-diff field + stepper position within matches.
    search: Entity<TextField>,
    search_current: usize,
}

pub(crate) struct GitPanelState {
    snapshot: Option<RepoSnapshot>,
    /// The vault is not inside a git repository (offer init).
    not_repo: bool,
    loading: bool,
    /// Label of the git operation currently running, if any.
    busy: Option<String>,
    /// Last operation outcome: `(text, is_error)`, shown in the panel.
    message: Option<(String, bool)>,
    commit_open: bool,
    commit_scope: CommitScope,
    commit_field: Entity<TextField>,
    stash_field: Entity<TextField>,
    branch_field: Entity<TextField>,
    branch_box: Entity<Combobox>,
    /// Branch names the combobox currently lists (index = selection).
    branches_shown: Vec<String>,
    pending: Option<PendingGitConfirm>,
    pub(crate) diff: Option<GitDiffState>,
    /// Bumped per refresh/op so a stale background result (vault
    /// switched mid-push) cannot paint over the new vault.
    generation: u64,
    list_scroll: gpui::UniformListScrollHandle,
    auto_task: Option<gpui::Task<()>>,
    auto_debounce_task: Option<gpui::Task<()>>,
    auto_generation: u64,
}

impl GitPanelState {
    pub(crate) fn new(cx: &mut Context<NotesApp>) -> Self {
        Self {
            snapshot: None,
            not_repo: false,
            loading: false,
            busy: None,
            message: None,
            commit_open: false,
            commit_scope: CommitScope::Staged,
            commit_field: cx.new(|cx| TextField::new(cx).with_placeholder("Commit message…")),
            branch_field: cx.new(|cx| TextField::new(cx).with_placeholder("New branch name…")),
            stash_field: cx
                .new(|cx| TextField::new(cx).with_placeholder("Stash message (optional)…")),
            branch_box: cx.new(|cx| Combobox::new(Vec::new(), "Branch", cx)),
            branches_shown: Vec::new(),
            pending: None,
            diff: None,
            generation: 0,
            list_scroll: gpui::UniformListScrollHandle::default(),
            auto_task: None,
            auto_debounce_task: None,
            auto_generation: 0,
        }
    }

    fn set_message(&mut self, text: String, is_error: bool) {
        self.message = Some((text, is_error));
    }
}

impl NotesApp {
    /// Ribbon/command toggle: show the panel (refreshing it), or hide
    /// the sidebar when it is already showing.
    pub(crate) fn toggle_git_panel(&mut self, cx: &mut Context<Self>) {
        if self.left_open && self.left_view == crate::app::LeftView::Git {
            self.left_open = false;
            self.persist_state(cx);
            cx.notify();
        } else {
            self.show_git_panel(cx);
        }
    }

    pub(crate) fn show_git_panel(&mut self, cx: &mut Context<Self>) {
        self.show_in_left(crate::app::LeftView::Git, cx);
        self.refresh_git_panel(cx);
    }

    /// Reload the snapshot on a background thread. Cheap enough to
    /// call on panel open, after every operation, and on save.
    pub(crate) fn refresh_git_panel(&mut self, cx: &mut Context<Self>) {
        if !self.settings().git_integration_enabled {
            self.git_panel.snapshot = None;
            self.git_panel.not_repo = false;
            cx.notify();
            return;
        }
        let Some(vault) = self.vault_path.clone() else {
            self.git_panel.snapshot = None;
            self.git_panel.not_repo = false;
            cx.notify();
            return;
        };
        self.git_panel.generation = self.git_panel.generation.wrapping_add(1);
        let generation = self.git_panel.generation;
        self.git_panel.loading = true;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move { crate::git::snapshot(&vault) })
                .await;
            this.update(cx, |this, cx| {
                if this.git_panel.generation != generation {
                    return;
                }
                this.git_panel.loading = false;
                match result {
                    Ok(Some(snapshot)) => {
                        this.git_panel.not_repo = false;
                        this.git_panel.snapshot = Some(snapshot);
                        this.rebuild_branch_box(cx);
                    }
                    Ok(None) => {
                        this.git_panel.not_repo = true;
                        this.git_panel.snapshot = None;
                    }
                    Err(error) => {
                        this.git_panel.snapshot = None;
                        this.git_panel.set_message(error, true);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Rebuild the branch combobox from the snapshot (its item list
    /// is fixed at creation), preselecting the current branch.
    fn rebuild_branch_box(&mut self, cx: &mut Context<Self>) {
        let Some(snapshot) = &self.git_panel.snapshot else {
            return;
        };
        let branches = snapshot.branches.clone();
        if branches == self.git_panel.branches_shown {
            return;
        }
        let selected = snapshot
            .branch
            .as_ref()
            .and_then(|branch| branches.iter().position(|name| name == branch));
        let items: Vec<SharedString> = branches
            .iter()
            .map(|name| SharedString::from(name.clone()))
            .collect();
        let branch_box = cx.new(|cx| {
            let combobox = Combobox::new(items, "Branch", cx);
            match selected {
                Some(index) => combobox.with_selection(index),
                None => combobox,
            }
        });
        let shown = branches.clone();
        cx.subscribe(&branch_box, move |this, _, event, cx| {
            if let ComboboxEvent::Selected(index) = event
                && let Some(branch) = shown.get(*index).cloned()
            {
                this.git_switch_branch(branch, cx);
            }
        })
        .detach();
        self.git_panel.branch_box = branch_box;
        self.git_panel.branches_shown = branches;
    }

    /// Run one git operation off the UI thread, then refresh the
    /// panel and the explorer badges. The operation receives the
    /// snapshot it was launched against; git's own output/error is
    /// what the panel reports.
    fn run_git_op(
        &mut self,
        label: &str,
        op: impl FnOnce(&RepoSnapshot) -> Result<String, String> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.git_panel.busy.is_some() {
            return;
        }
        let Some(snapshot) = self.git_panel.snapshot.clone() else {
            self.git_panel
                .set_message("No git repository for this vault yet.".to_string(), true);
            cx.notify();
            return;
        };
        self.git_panel.busy = Some(label.to_string());
        self.git_panel.generation = self.git_panel.generation.wrapping_add(1);
        let generation = self.git_panel.generation;
        let label = label.to_string();
        cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async move { op(&snapshot) }).await;
            this.update(cx, |this, cx| {
                this.git_panel.busy = None;
                match result {
                    Ok(output) => {
                        let text = if output.trim().is_empty() {
                            format!("{label} done.")
                        } else {
                            output
                        };
                        this.git_panel.set_message(text, false);
                    }
                    Err(error) => this.git_panel.set_message(error, true),
                }
                if this.git_panel.generation == generation {
                    this.refresh_git_status(cx);
                    this.refresh_git_panel(cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn git_stage(&mut self, entry: ChangeEntry, cx: &mut Context<Self>) {
        let path = entry.path;
        self.run_git_op(
            "Stage",
            move |snap| crate::git::stage(&snap.root, &[path]),
            cx,
        );
    }

    fn git_unstage(&mut self, entry: ChangeEntry, cx: &mut Context<Self>) {
        let path = entry.path;
        self.run_git_op(
            "Unstage",
            move |snap| crate::git::unstage(&snap.root, &[path]),
            cx,
        );
    }

    fn git_stage_all(&mut self, cx: &mut Context<Self>) {
        self.run_git_op(
            "Stage all",
            |snap| crate::git::stage_all(&snap.root, &snap.vault_prefix),
            cx,
        );
    }

    fn git_unstage_all(&mut self, cx: &mut Context<Self>) {
        self.run_git_op(
            "Unstage all",
            |snap| crate::git::unstage_all(&snap.root, &snap.vault_prefix),
            cx,
        );
    }

    fn git_request_discard(
        &mut self,
        section: ChangeSection,
        entry: ChangeEntry,
        cx: &mut Context<Self>,
    ) {
        self.git_panel.pending = Some(PendingGitConfirm::Discard { section, entry });
        cx.notify();
    }

    pub(crate) fn git_pull(&mut self, cx: &mut Context<Self>) {
        self.run_git_op("Pull", |snap| crate::git::pull(&snap.root), cx);
    }

    pub(crate) fn git_push(&mut self, cx: &mut Context<Self>) {
        self.run_git_op("Push", |snap| crate::git::push(snap), cx);
    }

    fn git_switch_branch(&mut self, branch: String, cx: &mut Context<Self>) {
        let Some(snapshot) = self.git_panel.snapshot.clone() else {
            return;
        };
        if snapshot.branch.as_deref() == Some(branch.as_str()) {
            return;
        }
        // Dirty guard: never let a branch switch silently carry (or
        // be refused by) uncommitted vault changes. Ask first.
        let dirty = snapshot.change_count();
        if dirty > 0 {
            self.git_panel.pending = Some(PendingGitConfirm::SwitchBranch { branch, dirty });
            // The combobox already shows the target branch; rebuild
            // it so it snaps back to the branch we are still on
            // until the user actually confirms the switch.
            self.git_panel.branches_shown.clear();
            self.rebuild_branch_box(cx);
            cx.notify();
            return;
        }
        self.run_git_op(
            "Switch branch",
            move |snap| crate::git::switch_branch(&snap.root, &branch),
            cx,
        );
    }

    /// Guard choice: stash the vault's changes, then switch. One
    /// background op so a failed stash never switches, and a failed
    /// switch leaves the stash safely on the stack (named in the
    /// error the panel shows).
    fn git_stash_and_switch(&mut self, branch: String, cx: &mut Context<Self>) {
        self.git_panel.pending = None;
        self.run_git_op(
            "Stash & switch",
            move |snap| {
                crate::git::stash_push(snap, Some(&format!("Before switching to {branch}")))?;
                crate::git::switch_branch(&snap.root, &branch).map_err(|error| {
                    format!(
                        "{error}\nYour changes are safe in the stash list below \u{2014} pop them when ready."
                    )
                })?;
                Ok(format!(
                    "Stashed vault changes and switched to {branch}. Pop the stash to bring them back."
                ))
            },
            cx,
        );
    }

    pub(crate) fn git_stash_push(&mut self, cx: &mut Context<Self>) {
        let message = self.git_panel.stash_field.read(cx).content().to_string();
        self.git_panel
            .stash_field
            .update(cx, |field, cx| field.set_content("", cx));
        self.run_git_op(
            "Stash",
            move |snap| crate::git::stash_push(snap, Some(&message)),
            cx,
        );
    }

    fn git_stash_pop(&mut self, entry: StashEntry, cx: &mut Context<Self>) {
        let selector = entry.selector;
        self.run_git_op(
            "Pop stash",
            move |snap| crate::git::stash_pop(&snap.root, &selector),
            cx,
        );
    }

    fn git_stash_apply(&mut self, entry: StashEntry, cx: &mut Context<Self>) {
        let selector = entry.selector;
        self.run_git_op(
            "Apply stash",
            move |snap| crate::git::stash_apply(&snap.root, &selector),
            cx,
        );
    }

    fn git_create_branch(&mut self, cx: &mut Context<Self>) {
        let name = self.git_panel.branch_field.read(cx).content().to_string();
        if name.trim().is_empty() {
            self.git_panel
                .set_message("Name the new branch first.".to_string(), true);
            cx.notify();
            return;
        }
        self.git_panel
            .branch_field
            .update(cx, |field, cx| field.set_content("", cx));
        self.run_git_op(
            "Create branch",
            move |snap| crate::git::create_branch(&snap.root, &name),
            cx,
        );
    }

    pub(crate) fn git_init_repo(&mut self, cx: &mut Context<Self>) {
        let Some(vault) = self.vault_path.clone() else {
            return;
        };
        if self.git_panel.busy.is_some() {
            return;
        }
        self.git_panel.busy = Some("Initialise repository".to_string());
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move { crate::git::init_repo(&vault) })
                .await;
            this.update(cx, |this, cx| {
                this.git_panel.busy = None;
                match result {
                    Ok(output) => {
                        this.git_panel.set_message(
                            if output.is_empty() {
                                "Repository initialised.".to_string()
                            } else {
                                output
                            },
                            false,
                        );
                        // History opened on a non-git vault (its CTA
                        // lands here) re-scans instead of keeping the
                        // "not a git repository" state.
                        this.reopen_version_history(cx);
                    }
                    Err(error) => this.git_panel.set_message(error, true),
                }
                this.refresh_git_status(cx);
                this.refresh_git_panel(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn open_git_commit_dialog(&mut self, cx: &mut Context<Self>) {
        self.show_git_panel(cx);
        self.git_panel.commit_open = true;
        cx.notify();
    }

    fn close_git_commit_dialog(&mut self, cx: &mut Context<Self>) {
        self.git_panel.commit_open = false;
        cx.notify();
    }

    fn confirm_git_commit(&mut self, cx: &mut Context<Self>) {
        let message = self.git_panel.commit_field.read(cx).content().to_string();
        if message.trim().is_empty() {
            self.git_panel
                .set_message("Write a commit message first.".to_string(), true);
            cx.notify();
            return;
        }
        let scope = self.git_panel.commit_scope;
        let nothing = self
            .git_panel
            .snapshot
            .as_ref()
            .is_none_or(|snap| match scope {
                CommitScope::Staged => snap.staged.is_empty(),
                CommitScope::All => snap.is_clean(),
            });
        if nothing {
            self.git_panel.set_message(
                match scope {
                    CommitScope::Staged => {
                        "Nothing is staged. Stage files first, or choose \u{201c}All vault changes\u{201d}."
                    }
                    CommitScope::All => "Nothing to commit: the vault is clean.",
                }
                .to_string(),
                true,
            );
            cx.notify();
            return;
        }
        self.git_panel.commit_open = false;
        self.git_panel
            .commit_field
            .update(cx, |field, cx| field.set_content("", cx));
        self.run_git_op(
            "Commit",
            move |snap| crate::git::commit_scoped(snap, &message, scope),
            cx,
        );
    }

    /// Confirm/cancel for the pending destructive action.
    fn git_confirm_pending(&mut self, cx: &mut Context<Self>) {
        let Some(pending) = self.git_panel.pending.take() else {
            return;
        };
        match pending {
            PendingGitConfirm::Discard { section, entry } => {
                self.run_git_op(
                    "Discard",
                    move |snap| crate::git::discard(&snap.root, section, &entry),
                    cx,
                );
            }
            PendingGitConfirm::Abort(operation) => {
                self.run_git_op(
                    "Abort",
                    move |snap| crate::git::abort_operation(&snap.root, operation),
                    cx,
                );
            }
            PendingGitConfirm::SwitchBranch { branch, .. } => {
                self.run_git_op(
                    "Switch branch",
                    move |snap| crate::git::switch_branch(&snap.root, &branch),
                    cx,
                );
            }
            PendingGitConfirm::StashDrop { entry } => {
                let selector = entry.selector;
                self.run_git_op(
                    "Drop stash",
                    move |snap| crate::git::stash_drop(&snap.root, &selector),
                    cx,
                );
            }
            PendingGitConfirm::RestoreHistory {
                note,
                path,
                hash,
                short,
                ..
            } => match self.restore_history_version(note, &path, &hash, cx) {
                Ok(()) => {
                    self.git_panel.set_message(
                        format!(
                            "Restored {short}. The version it replaced was snapshotted first \
                             (File recovery)."
                        ),
                        false,
                    );
                    self.refresh_git_status(cx);
                    self.refresh_git_panel(cx);
                }
                Err(error) => self.git_panel.set_message(error, true),
            },
        }
        cx.notify();
    }

    fn git_cancel_pending(&mut self, cx: &mut Context<Self>) {
        self.git_panel.pending = None;
        cx.notify();
    }

    /// Escape closes the topmost git dialog; returns whether it did.
    pub(crate) fn git_escape(&mut self, cx: &mut Context<Self>) -> bool {
        if self.git_panel.pending.is_some() {
            self.git_cancel_pending(cx);
            true
        } else if self.git_panel.commit_open {
            self.close_git_commit_dialog(cx);
            true
        } else {
            false
        }
    }

    /// "Restore this version" from version history: confirm first,
    /// then `restore_history_version` snapshots the current text
    /// before replacing it (see app.rs).
    pub(crate) fn request_restore_history_version(&mut self, cx: &mut Context<Self>) {
        let Some((note, path, hash, short, title)) = self.version_history_selection() else {
            self.show_notice("Select a commit in version history first", cx);
            return;
        };
        self.git_panel.pending = Some(PendingGitConfirm::RestoreHistory {
            note,
            path,
            hash,
            short,
            title,
        });
        cx.notify();
    }

    // ---- working diff -----------------------------------------------------

    fn open_git_diff(
        &mut self,
        section: ChangeSection,
        entry: ChangeEntry,
        cx: &mut Context<Self>,
    ) {
        let Some(snapshot) = self.git_panel.snapshot.clone() else {
            return;
        };
        let subtitle = match section {
            ChangeSection::Staged => "Staged changes (index vs HEAD)",
            ChangeSection::Unstaged => "Working tree vs index",
            ChangeSection::Untracked => "Untracked file (all additions)",
            ChangeSection::Conflicted => "Conflicted file (working tree)",
        }
        .to_string();
        let path = snapshot.root.join(&entry.path);
        let search = cx.new(|cx| TextField::new(cx).with_placeholder("Search in diff…"));
        cx.subscribe(&search, |this, _field, event, cx| {
            if let FieldEvent::Changed(_) = event {
                if let Some(diff) = this.git_panel.diff.as_mut() {
                    diff.search_current = 0;
                }
                cx.notify();
            }
        })
        .detach();
        self.git_panel.diff = Some(GitDiffState {
            title: entry.display.clone(),
            subtitle,
            rows: Vec::new(),
            display: vec![DiffDisplayRow::Notice {
                text: "Loading diff…".to_string(),
                tone: DiffNoticeTone::Loading,
            }],
            mode: if self.settings().diff_view_mode == "unified" {
                DiffViewMode::Unified
            } else {
                DiffViewMode::Split
            },
            additions: 0,
            deletions: 0,
            loading: true,
            path,
            root: snapshot.root,
            section,
            entry,
            context: 3,
            search,
            search_current: 0,
        });
        cx.notify();
        self.load_git_diff(cx);
    }

    /// (Re)load the working diff at the state's context width.
    /// Stale results (pane closed/reopened, a newer expand) are
    /// dropped by path+context identity.
    fn load_git_diff(&mut self, cx: &mut Context<Self>) {
        let Some(diff) = self.git_panel.diff.as_mut() else {
            return;
        };
        diff.loading = true;
        let (root, section, entry, context, path) = (
            diff.root.clone(),
            diff.section,
            diff.entry.clone(),
            diff.context,
            diff.path.clone(),
        );
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    crate::git::working_diff_context(&root, section, &entry, context)
                })
                .await;
            this.update(cx, |this, cx| {
                let Some(diff) = this.git_panel.diff.as_mut() else {
                    return;
                };
                if diff.path != path || diff.context != context {
                    return;
                }
                diff.loading = false;
                match result {
                    Ok((text, notice)) => {
                        let (rows, additions, deletions) = diff_view::parse_unified_diff(&text);
                        diff.additions = additions;
                        diff.deletions = deletions;
                        let mut display = Vec::new();
                        if let Some(notice) = notice {
                            display.push(DiffDisplayRow::Notice {
                                text: notice,
                                tone: DiffNoticeTone::Loading,
                            });
                        }
                        if rows.is_empty() {
                            display.push(DiffDisplayRow::Notice {
                                text: if text.contains("Binary files") {
                                    "Binary file: git does not produce a text diff for it."
                                        .to_string()
                                } else {
                                    "No textual diff (the file may differ only in mode, \
                                     or the change was already staged)."
                                        .to_string()
                                },
                                tone: DiffNoticeTone::Loading,
                            });
                        }
                        display.extend(diff_view::display_rows(&rows, diff.mode));
                        diff.rows = rows;
                        diff.display = display;
                    }
                    Err(error) => {
                        diff.display = vec![DiffDisplayRow::Notice {
                            text: error,
                            tone: DiffNoticeTone::Loading,
                        }];
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Expand-context chip: more unchanged lines around hunks.
    pub(crate) fn expand_git_diff_context(&mut self, cx: &mut Context<Self>) {
        let Some(diff) = self.git_panel.diff.as_mut() else {
            return;
        };
        let next = diff_view::expanded_context(diff.context);
        if next == diff.context {
            return;
        }
        diff.context = next;
        cx.notify();
        self.load_git_diff(cx);
    }

    /// Search-in-diff stepper (prev/next match row).
    pub(crate) fn step_git_diff_search(&mut self, delta: i32, cx: &mut Context<Self>) {
        let Some(diff) = self.git_panel.diff.as_mut() else {
            return;
        };
        let query = diff.search.read(cx).content().to_string();
        let matches = diff_view::search_match_rows(&diff.display, &query);
        if matches.is_empty() {
            return;
        }
        let len = matches.len() as i32;
        diff.search_current =
            (diff.search_current.min(matches.len() - 1) as i32 + delta).rem_euclid(len) as usize;
        cx.notify();
    }

    pub(crate) fn close_git_diff(&mut self, cx: &mut Context<Self>) {
        self.git_panel.diff = None;
        self.refocus_editor();
        cx.notify();
    }

    fn toggle_git_diff_mode(&mut self, mode: DiffViewMode, cx: &mut Context<Self>) {
        if let Some(diff) = self.git_panel.diff.as_mut() {
            if diff.mode == mode {
                return;
            }
            diff.mode = mode;
            // Keep any leading notices (truncation/binary) in place.
            let notices: Vec<DiffDisplayRow> = diff
                .display
                .iter()
                .take_while(|row| matches!(row, DiffDisplayRow::Notice { .. }))
                .cloned()
                .collect();
            let mut display = notices;
            display.extend(diff_view::display_rows(&diff.rows, mode));
            diff.display = display;
        }
        self.settings_mut().diff_view_mode = match mode {
            DiffViewMode::Unified => "unified".into(),
            DiffViewMode::Split => "split".into(),
        };
        self.persist_state(cx);
        cx.notify();
    }

    /// History entry point from a panel row / the diff pane: the
    /// existing version-history view for notes in the vault.
    fn open_git_history_for_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        match self.note_index_for_path(&path) {
            Some(note) => {
                self.git_panel.diff = None;
                self.open_version_history_for_note(note, cx);
            }
            None => self.show_notice("Version history is available for notes in this vault", cx),
        }
    }

    fn open_git_entry_note(&mut self, entry: &ChangeEntry, cx: &mut Context<Self>) {
        let Some(snapshot) = &self.git_panel.snapshot else {
            return;
        };
        let path = snapshot.root.join(&entry.path);
        match self.note_index_for_path(&path) {
            Some(note) => self.show(note, cx),
            None => self.show_notice(format!("{} is not a note in this vault", entry.display), cx),
        }
    }

    // ---- auto-commit ------------------------------------------------------

    pub(crate) fn set_git_auto_commit_mode(
        &mut self,
        mode: AutoCommitMode,
        cx: &mut Context<Self>,
    ) {
        self.settings_mut().git_auto_commit.mode = mode;
        self.persist_state(cx);
        self.arm_git_auto_commit_timer(cx);
        cx.notify();
    }

    pub(crate) fn set_git_auto_commit_interval(&mut self, minutes: u32, cx: &mut Context<Self>) {
        self.settings_mut().git_auto_commit.interval_minutes = minutes.clamp(1, 1440);
        self.persist_state(cx);
        self.arm_git_auto_commit_timer(cx);
        cx.notify();
    }

    /// (Re)arm the interval timer from the current setting. Called
    /// on vault restore and whenever the setting changes; replacing
    /// the task cancels the previous loop.
    pub(crate) fn arm_git_auto_commit_timer(&mut self, cx: &mut Context<Self>) {
        self.git_panel.auto_task = None;
        let settings = self.settings().git_auto_commit.clone();
        if settings.mode != AutoCommitMode::Interval || !self.settings().git_integration_enabled {
            return;
        }
        let Some(vault) = self.vault_path.clone() else {
            return;
        };
        let interval = Duration::from_secs(u64::from(settings.interval_minutes) * 60);
        self.git_panel.auto_task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(interval).await;
                let keep_going = this
                    .update(cx, |this, cx| {
                        if this.vault_path.as_deref() != Some(vault.as_path())
                            || this.settings().git_auto_commit.mode != AutoCommitMode::Interval
                        {
                            return false;
                        }
                        this.run_git_auto_commit(cx);
                        true
                    })
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
            }
        }));
    }

    /// A note was saved: in on-save mode, debounce then auto-commit.
    pub(crate) fn maybe_git_auto_commit_on_save(&mut self, cx: &mut Context<Self>) {
        if self.settings().git_auto_commit.mode != AutoCommitMode::OnSave
            || !self.settings().git_integration_enabled
        {
            return;
        }
        self.git_panel.auto_generation = self.git_panel.auto_generation.wrapping_add(1);
        let generation = self.git_panel.auto_generation;
        self.git_panel.auto_debounce_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(ON_SAVE_DEBOUNCE).await;
            this.update(cx, |this, cx| {
                if this.git_panel.auto_generation == generation
                    && this.settings().git_auto_commit.mode == AutoCommitMode::OnSave
                {
                    this.run_git_auto_commit(cx);
                }
            })
            .ok();
        }));
    }

    fn run_git_auto_commit(&mut self, cx: &mut Context<Self>) {
        let Some(vault) = self.vault_path.clone() else {
            return;
        };
        if self.git_panel.busy.is_some() {
            return;
        }
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    crate::git::auto_commit(&vault, &crate::git::auto_commit_message())
                })
                .await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(Some(_)) => {
                        this.git_panel
                            .set_message("Auto-committed vault changes.".to_string(), false);
                        this.refresh_git_status(cx);
                        this.refresh_git_panel(cx);
                    }
                    Ok(None) => {}
                    Err(error) => {
                        this.git_panel.set_message(error.clone(), true);
                        this.show_notice(error, cx);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    // ---- rendering ----------------------------------------------------------

    pub(crate) fn render_git_panel(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        if self.vault_path.is_none() {
            return panel_hint(theme, "Open a vault to use the Git panel.");
        }
        if !self.settings().git_integration_enabled {
            return stack::column()
                .flex_1()
                .min_h_0()
                .p(px(theme::layout::space_12()))
                .gap(px(theme::layout::space_10()))
                .child(shell::text(
                    TextStyle::Callout,
                    theme.text_muted,
                    "Git integration is off for MindVault. Turn it on to stage, commit, \
                     pull and push this vault from here.",
                ))
                .child(
                    theme
                        .button("Enable Git integration", ButtonStyle::Prominent, None)
                        .id("git-enable")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.toggle_git_integration(cx);
                            this.refresh_git_panel(cx);
                        })),
                )
                .into_any_element();
        }
        if self.git_panel.not_repo {
            return stack::column()
                .flex_1()
                .min_h_0()
                .p(px(theme::layout::space_12()))
                .gap(px(theme::layout::space_10()))
                .child(shell::text(
                    TextStyle::Callout,
                    theme.text_muted,
                    "This vault is not inside a git repository. Initialise one here to \
                     track versions, or open a vault that already is a repository.",
                ))
                .child(
                    theme
                        .button("Initialise repository", ButtonStyle::Prominent, None)
                        .id("git-init")
                        .on_click(cx.listener(|this, _, _, cx| this.git_init_repo(cx))),
                )
                .into_any_element();
        }
        let Some(snapshot) = self.git_panel.snapshot.clone() else {
            return panel_hint(
                theme,
                if self.git_panel.loading {
                    "Loading git status…"
                } else {
                    "Git status unavailable."
                },
            );
        };

        let busy = self.git_panel.busy.clone();
        let mut column = stack::column()
            .flex_1()
            .min_h_0()
            .gap(px(theme::layout::space_0()));

        // Branch + sync header.
        column = column.child(self.git_panel_header(theme, &snapshot, busy.as_deref(), cx));

        if let Some(operation) = snapshot.operation {
            column = column.child(
                stack::column()
                    .flex_none()
                    .mx(px(theme::layout::space_10()))
                    .mb(px(theme::layout::space_8()))
                    .p(px(theme::layout::space_10()))
                    .gap(px(theme::layout::space_6()))
                    .rounded(px(theme::corner::radius(8.0)))
                    .bg(theme.danger_muted)
                    .child(shell::text(
                        TextStyle::Callout,
                        theme.text,
                        format!(
                            "A {} is in progress{}. Resolve the conflicted files, stage \
                             them to mark them resolved, then commit — or abort to return \
                             to the state before it started.",
                            operation.label(),
                            if snapshot.conflicted.is_empty() {
                                String::new()
                            } else {
                                format!(" with {} conflicted file(s)", snapshot.conflicted.len())
                            }
                        ),
                    ))
                    .child(
                        theme
                            .button(
                                format!("Abort {}", operation.label()),
                                ButtonStyle::Secondary,
                                None,
                            )
                            .id("git-abort-op")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.git_panel.pending = Some(PendingGitConfirm::Abort(operation));
                                cx.notify();
                            })),
                    ),
            );
        } else if !snapshot.conflicted.is_empty() {
            column = column.child(
                stack::column()
                    .flex_none()
                    .mx(px(theme::layout::space_10()))
                    .mb(px(theme::layout::space_8()))
                    .p(px(theme::layout::space_10()))
                    .rounded(px(theme::corner::radius(8.0)))
                    .bg(theme.danger_muted)
                    .child(shell::text(
                        TextStyle::Callout,
                        theme.text,
                        format!(
                            "{} conflicted file(s). Open each one, resolve the conflict \
                             markers, then stage it to mark it resolved.",
                            snapshot.conflicted.len()
                        ),
                    )),
            );
        }

        if let Some((message, is_error)) = &self.git_panel.message {
            column = column.child(
                stack::row()
                    .flex_none()
                    .mx(px(theme::layout::space_10()))
                    .mb(px(theme::layout::space_8()))
                    .p(px(theme::layout::space_10()))
                    .gap(px(theme::layout::space_8()))
                    .rounded(px(theme::corner::radius(8.0)))
                    .bg(if *is_error {
                        theme.danger_muted
                    } else {
                        theme.surface_raised
                    })
                    .child(
                        gpui::div()
                            .flex_1()
                            .min_w_0()
                            .text_size(crate::ui_tokens::TEXT_SMALL)
                            .text_color(if *is_error {
                                theme.danger
                            } else {
                                theme.text_muted
                            })
                            .child(message.clone()),
                    )
                    .child(
                        shell::icon(
                            theme,
                            self.painter(),
                            "git-message-dismiss",
                            glyph::X,
                            false,
                        )
                        .id("git-message-dismiss")
                        .tooltip(|window, cx| Tooltip::text("Dismiss", window, cx))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.git_panel.message = None;
                            cx.notify();
                        })),
                    ),
            );
        }

        // Change list (virtualised).
        let rows = Rc::new(panel_rows(&snapshot));
        let view = cx.entity().downgrade();
        let snapshot_rows = snapshot.clone();
        let list = ui::list::virtual_list(
            "git-change-list",
            rows.len(),
            px(ROW_HEIGHT),
            &self.git_panel.list_scroll,
            move |range, _window, cx| {
                let Some(view) = view.upgrade() else {
                    return Vec::new();
                };
                view.update(cx, |this, cx| {
                    let theme = Theme::of(cx).clone();
                    range
                        .filter_map(|index| rows.get(index).copied())
                        .map(|row| this.render_git_row(&theme, &snapshot_rows, row, cx))
                        .collect()
                })
            },
        );
        column = column.child(stack::column().flex_1().min_h_0().child(list));

        column = column.child(self.render_git_stash(theme, &snapshot, cx));

        // Footer: auto-commit state (settings live in Settings → General).
        let auto = &self.settings().git_auto_commit;
        let auto_text = match auto.mode {
            AutoCommitMode::Off => "Auto-commit off".to_string(),
            AutoCommitMode::OnSave => "Auto-commit on save".to_string(),
            AutoCommitMode::Interval => {
                format!("Auto-commit every {} min", auto.interval_minutes)
            }
        };
        column = column.child(
            stack::row()
                .flex_none()
                .items_center()
                .gap(px(theme::layout::space_6()))
                .px(px(theme::layout::space_12()))
                .py(px(theme::layout::space_8()))
                .border_t_1()
                .border_color(theme.border_faint)
                .child(
                    theme
                        .icon(glyph::Clock)
                        .size(crate::ui_tokens::icon_12())
                        .text_color(theme.text_faint),
                )
                .child(shell::text(TextStyle::Caption, theme.text_faint, auto_text))
                .child(shell::spacer())
                .child(shell::text(
                    TextStyle::Caption,
                    theme.text_faint,
                    match busy.as_deref() {
                        Some(label) => format!("{label}…"),
                        None if self.git_panel.loading => "Refreshing…".to_string(),
                        None => String::new(),
                    },
                )),
        );
        column.into_any_element()
    }

    /// Stash stack: push the vault's changes (recoverable, so no
    /// confirm), pop/apply/drop entries (drop confirms). This is
    /// also where the dirty-branch guard sends changes.
    fn render_git_stash(
        &self,
        theme: &Theme,
        snapshot: &RepoSnapshot,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut section = stack::column()
            .flex_none()
            .gap(px(theme::layout::space_6()))
            .px(px(theme::layout::space_12()))
            .py(px(theme::layout::space_8()))
            .border_t_1()
            .border_color(theme.border_faint)
            .child(
                stack::row()
                    .items_center()
                    .gap(px(theme::layout::space_6()))
                    .child(
                        gpui::div()
                            .flex_1()
                            .text_size(crate::ui_tokens::TEXT_LABEL)
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(theme.text_muted)
                            .child(format!("STASH ({})", snapshot.stashes.len())),
                    )
                    .child(shell::text(
                        TextStyle::Caption,
                        theme.text_faint,
                        if snapshot.is_clean() {
                            "Vault clean"
                        } else {
                            "Stash to park changes"
                        },
                    )),
            )
            .child(
                stack::row()
                    .items_center()
                    .gap(px(theme::layout::space_6()))
                    .child(
                        gpui::div()
                            .flex_1()
                            .min_w_0()
                            .child(self.git_panel.stash_field.clone()),
                    )
                    .child(
                        theme
                            .button("Stash changes", ButtonStyle::Secondary, None)
                            .id("git-stash-push")
                            .tooltip(|window, cx| {
                                Tooltip::text(
                                    "Stash tracked + untracked vault changes (pop them back any time)",
                                    window,
                                    cx,
                                )
                            })
                            .on_click(cx.listener(|this, _, _, cx| this.git_stash_push(cx))),
                    ),
            );
        if snapshot.stashes.is_empty() {
            section = section.child(shell::text(
                TextStyle::Caption,
                theme.text_faint,
                "No stashes. Stashing parks uncommitted changes without a commit \u{2014} handy before switching branches.",
            ));
        } else {
            let chip =
                |theme: &Theme,
                 id: String,
                 label: &'static str,
                 tip: &'static str,
                 entry: StashEntry,
                 cx: &mut Context<Self>,
                 action: fn(&mut NotesApp, StashEntry, &mut Context<NotesApp>)| {
                    gpui::div()
                        .id(SharedString::from(id))
                        .role(gpui::Role::Button)
                        .aria_label(format!("{label} {}", entry.selector))
                        .px(px(theme::layout::space_7()))
                        .py(px(theme::layout::space_3()))
                        .rounded(px(theme::corner::radius(6.0)))
                        .cursor_pointer()
                        .text_size(crate::ui_tokens::TEXT_LABEL)
                        .text_color(theme.accent)
                        .hover(|style| style.bg(theme.element_hover))
                        .tooltip(move |window, cx| Tooltip::text(tip, window, cx))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            action(this, entry.clone(), cx);
                        }))
                        .child(label)
                };
            let mut entries = stack::column().gap(px(theme::layout::space_2()));
            for entry in &snapshot.stashes {
                entries = entries.child(
                    stack::row()
                        .items_center()
                        .gap(px(theme::layout::space_4()))
                        .child(
                            stack::column()
                                .flex_1()
                                .min_w_0()
                                .child(
                                    gpui::div()
                                        .truncate()
                                        .text_size(crate::ui_tokens::TEXT_SMALL)
                                        .text_color(theme.text)
                                        .child(entry.message.clone()),
                                )
                                .child(shell::text(
                                    TextStyle::Caption,
                                    theme.text_faint,
                                    format!("{} \u{b7} {}", entry.selector, entry.date),
                                )),
                        )
                        .child(chip(
                            theme,
                            format!("git-stash-pop-{}", entry.selector),
                            "Pop",
                            "Apply this stash and remove it from the stack",
                            entry.clone(),
                            cx,
                            |this, entry, cx| this.git_stash_pop(entry, cx),
                        ))
                        .child(chip(
                            theme,
                            format!("git-stash-apply-{}", entry.selector),
                            "Apply",
                            "Apply this stash and keep it on the stack",
                            entry.clone(),
                            cx,
                            |this, entry, cx| this.git_stash_apply(entry, cx),
                        ))
                        .child(chip(
                            theme,
                            format!("git-stash-drop-{}", entry.selector),
                            "Drop",
                            "Delete this stash without applying it (asks first)",
                            entry.clone(),
                            cx,
                            |this, entry, cx| {
                                this.git_panel.pending =
                                    Some(PendingGitConfirm::StashDrop { entry });
                                cx.notify();
                            },
                        )),
                );
            }
            section = section.child(
                scroll::pane("git-stash-list", Axes::Vertical)
                    .max_h(px(theme::layout::HEIGHT_168))
                    .child(entries),
            );
        }
        section.into_any_element()
    }

    fn git_panel_header(
        &self,
        theme: &Theme,
        snapshot: &RepoSnapshot,
        busy: Option<&str>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let branch_label = if snapshot.detached {
            "Detached HEAD".to_string()
        } else {
            snapshot
                .branch
                .clone()
                .unwrap_or_else(|| "No branch".to_string())
        };
        let sync_label = match &snapshot.upstream {
            Some(upstream) => format!("{upstream} · ↑{} ↓{}", snapshot.ahead, snapshot.behind),
            None if snapshot.remotes.iter().any(|remote| remote == "origin") => {
                "No upstream — first push sets origin".to_string()
            }
            None => "No remote configured".to_string(),
        };
        let mut header = stack::column()
            .flex_none()
            .gap(px(theme::layout::space_8()))
            .p(px(theme::layout::space_10()))
            .child(
                stack::row()
                    .items_center()
                    .gap(px(theme::layout::space_6()))
                    .child(
                        theme
                            .icon(glyph::GitGraph)
                            .size(crate::ui_tokens::icon_15())
                            .text_color(theme.text_muted),
                    )
                    .child(
                        gpui::div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(crate::ui_tokens::TEXT_SUBHEAD)
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(theme.text)
                            .child(branch_label),
                    )
                    .child(
                        shell::icon(
                            theme,
                            self.painter(),
                            "git-refresh",
                            glyph::RotateCcw,
                            false,
                        )
                        .id("git-refresh")
                        .tooltip(|window, cx| Tooltip::text("Refresh git status", window, cx))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.refresh_git_status(cx);
                            this.refresh_git_panel(cx);
                        })),
                    ),
            )
            .child(shell::text(
                TextStyle::Caption,
                theme.text_muted,
                sync_label,
            ));
        if !snapshot.vault_prefix.is_empty() {
            header = header.child(shell::text(
                TextStyle::Caption,
                theme.text_faint,
                format!(
                    "Vault is {}/ inside the repository; only vault files are listed, \
                     staged and auto-committed.",
                    snapshot.vault_prefix
                ),
            ));
        }
        if let Some(head) = &snapshot.head_summary {
            header = header.child(
                gpui::div()
                    .truncate()
                    .text_size(crate::ui_tokens::TEXT_LABEL)
                    .text_color(theme.text_faint)
                    .child(format!("HEAD {head}")),
            );
        }
        // Branch switcher (Bezel combobox) + create branch.
        header = header
            .child(
                stack::column()
                    .gap(px(theme::layout::space_4()))
                    .child(shell::text(
                        TextStyle::Caption,
                        theme.text_faint,
                        "Switch branch",
                    ))
                    .child(self.git_panel.branch_box.clone()),
            )
            .child(
                stack::row()
                    .items_center()
                    .gap(px(theme::layout::space_6()))
                    .child(
                        gpui::div()
                            .flex_1()
                            .min_w_0()
                            .child(self.git_panel.branch_field.clone()),
                    )
                    .child(
                        theme
                            .button("Create", ButtonStyle::Secondary, None)
                            .id("git-create-branch")
                            .on_click(cx.listener(|this, _, _, cx| this.git_create_branch(cx))),
                    ),
            )
            .child(
                stack::row()
                    .gap(px(theme::layout::space_6()))
                    .child(
                        theme
                            .button(
                                if snapshot.behind > 0 {
                                    format!("Pull ({})", snapshot.behind)
                                } else {
                                    "Pull".to_string()
                                },
                                ButtonStyle::Secondary,
                                None,
                            )
                            .id("git-pull")
                            .flex_1()
                            .on_click(cx.listener(|this, _, _, cx| this.git_pull(cx))),
                    )
                    .child(
                        theme
                            .button(
                                if snapshot.ahead > 0 {
                                    format!("Push ({})", snapshot.ahead)
                                } else {
                                    "Push".to_string()
                                },
                                ButtonStyle::Secondary,
                                None,
                            )
                            .id("git-push")
                            .flex_1()
                            .on_click(cx.listener(|this, _, _, cx| this.git_push(cx))),
                    )
                    .child(
                        theme
                            .button(
                                format!("Commit\u{2026} ({})", snapshot.change_count()),
                                ButtonStyle::Prominent,
                                None,
                            )
                            .id("git-commit-open")
                            .flex_1()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.git_panel.commit_open = true;
                                cx.notify();
                            })),
                    ),
            );
        if let Some(label) = busy {
            header = header.child(shell::text(
                TextStyle::Caption,
                theme.accent,
                format!("{label}…"),
            ));
        }
        header.into_any_element()
    }

    fn render_git_row(
        &self,
        theme: &Theme,
        snapshot: &RepoSnapshot,
        row: PanelRow,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match row {
            PanelRow::Section { section, count } => {
                let (label, bulk): (&str, Option<(&str, &'static str)>) = match section {
                    ChangeSection::Conflicted => ("Conflicted", None),
                    ChangeSection::Staged => ("Staged", Some(("Unstage all", "git-unstage-all"))),
                    ChangeSection::Unstaged => ("Changes", Some(("Stage all", "git-stage-all"))),
                    ChangeSection::Untracked => {
                        ("Untracked", Some(("Stage all", "git-stage-untracked")))
                    }
                };
                let mut header = stack::row()
                    .items_center()
                    .gap(px(theme::layout::space_6()))
                    .px(px(theme::layout::space_12()))
                    .h(px(ROW_HEIGHT))
                    .child(
                        gpui::div()
                            .flex_1()
                            .text_size(crate::ui_tokens::TEXT_LABEL)
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(if section == ChangeSection::Conflicted {
                                theme.danger
                            } else {
                                theme.text_muted
                            })
                            .child(format!("{} ({count})", label.to_uppercase())),
                    );
                if let Some((bulk_label, bulk_id)) = bulk {
                    header = header.child(
                        gpui::div()
                            .id(bulk_id)
                            .px(px(theme::layout::space_8()))
                            .py(px(theme::layout::space_3()))
                            .rounded(px(theme::corner::radius(6.0)))
                            .cursor_pointer()
                            .hover(|style| style.bg(theme.element_hover))
                            .text_size(crate::ui_tokens::TEXT_LABEL)
                            .text_color(theme.accent)
                            .child(bulk_label)
                            .on_click(cx.listener(move |this, _, _, cx| match section {
                                ChangeSection::Staged => this.git_unstage_all(cx),
                                ChangeSection::Conflicted
                                | ChangeSection::Unstaged
                                | ChangeSection::Untracked => this.git_stage_all(cx),
                            })),
                    );
                }
                header.into_any_element()
            }
            PanelRow::Empty(text) => stack::row()
                .items_center()
                .px(px(theme::layout::space_12()))
                .h(px(ROW_HEIGHT))
                .child(shell::text(TextStyle::Callout, theme.text_faint, text))
                .into_any_element(),
            PanelRow::Entry { section, index } => {
                let entries = section_entries(snapshot, section);
                let Some(entry) = entries.get(index).cloned() else {
                    return gpui::div().into_any_element();
                };
                self.render_git_entry(theme, section, entry, cx)
            }
        }
    }

    fn render_git_entry(
        &self,
        theme: &Theme,
        section: ChangeSection,
        entry: ChangeEntry,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let color = status_color(theme, entry.status);
        let hover = theme.element_hover;
        let icon_button = |id: String,
                           icon: &'static [u8],
                           tip: &'static str,
                           cx: &mut Context<Self>,
                           action: fn(
            &mut NotesApp,
            ChangeSection,
            ChangeEntry,
            &mut Context<NotesApp>,
        )| {
            let entry = entry.clone();
            shell::icon(
                theme,
                self.painter(),
                SharedString::from(id.clone()),
                icon,
                false,
            )
            .id(SharedString::from(id))
            .w(px(theme::layout::WIDTH_26))
            .h(px(theme::layout::HEIGHT_26))
            .tooltip(move |window, cx| Tooltip::text(tip, window, cx))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                action(this, section, entry.clone(), cx);
            }))
        };
        let mut row = stack::row()
            .id(SharedString::from(format!(
                "git-row-{:?}-{}",
                section, entry.path
            )))
            .items_center()
            .gap(px(theme::layout::space_6()))
            .px(px(theme::layout::space_12()))
            .h(px(ROW_HEIGHT))
            .cursor_pointer()
            .hover(move |style| style.bg(hover))
            .child(
                gpui::div()
                    .flex_none()
                    .w(px(theme::layout::WIDTH_16))
                    .text_size(crate::ui_tokens::TEXT_LABEL)
                    .font_weight(gpui::FontWeight::BOLD)
                    .text_color(color)
                    .child(entry.code.to_string()),
            )
            .child(
                gpui::div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(crate::ui_tokens::TEXT_SMALL_PLUS)
                    .text_color(theme.text)
                    .child(match &entry.original {
                        Some(original) => format!("{} ← {}", entry.display, original),
                        None => entry.display.clone(),
                    }),
            );
        // Diff + history entry points on every row.
        row = row.child(icon_button(
            format!("git-diff-{:?}-{}", section, entry.path),
            glyph::Code,
            "View diff",
            cx,
            |this, section, entry, cx| this.open_git_diff(section, entry, cx),
        ));
        row = row.child(icon_button(
            format!("git-history-{:?}-{}", section, entry.path),
            glyph::Clock,
            "Version history",
            cx,
            |this, _section, entry, cx| {
                if let Some(snap) = this.git_panel.snapshot.clone() {
                    this.open_git_history_for_path(snap.root.join(&entry.path), cx);
                }
            },
        ));
        match section {
            ChangeSection::Staged => {
                row = row.child(icon_button(
                    format!("git-unstage-{}", entry.path),
                    glyph::Minus,
                    "Unstage",
                    cx,
                    |this, _section, entry, cx| this.git_unstage(entry, cx),
                ));
            }
            ChangeSection::Unstaged | ChangeSection::Untracked | ChangeSection::Conflicted => {
                row = row.child(icon_button(
                    format!("git-stage-{:?}-{}", section, entry.path),
                    glyph::Plus,
                    if section == ChangeSection::Conflicted {
                        "Stage (mark resolved)"
                    } else {
                        "Stage"
                    },
                    cx,
                    |this, _section, entry, cx| this.git_stage(entry, cx),
                ));
            }
        }
        if section != ChangeSection::Conflicted {
            row = row.child(icon_button(
                format!("git-discard-{:?}-{}", section, entry.path),
                if section == ChangeSection::Untracked {
                    glyph::Trash
                } else {
                    glyph::RotateCcw
                },
                if section == ChangeSection::Untracked {
                    "Delete untracked file"
                } else {
                    "Discard changes"
                },
                cx,
                |this, section, entry, cx| this.git_request_discard(section, entry, cx),
            ));
        }
        let entry_click = entry.clone();
        row.on_click(cx.listener(move |this, _, _, cx| {
            // Conflicted rows open the note to resolve; others open
            // the note when there is one, else the diff.
            let is_note = this.git_panel.snapshot.as_ref().is_some_and(|snap| {
                this.note_index_for_path(&snap.root.join(&entry_click.path))
                    .is_some()
            });
            if is_note {
                this.open_git_entry_note(&entry_click, cx);
            } else {
                this.open_git_diff(section, entry_click.clone(), cx);
            }
        }))
        .into_any_element()
    }

    /// Commit dialog + destructive-action confirm, as overlays.
    pub(crate) fn render_git_overlays(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        if let Some(pending) = &self.git_panel.pending {
            let (title, body, confirm) = match pending {
                PendingGitConfirm::Discard { section, entry } => {
                    let body = match section {
                        ChangeSection::Untracked => format!(
                            "Delete untracked file “{}” permanently? It was never \
                             committed, so git cannot bring it back.",
                            entry.display
                        ),
                        ChangeSection::Staged => format!(
                            "Discard the staged changes to “{}” and restore the \
                             committed version? This cannot be undone.",
                            entry.display
                        ),
                        ChangeSection::Conflicted | ChangeSection::Unstaged => format!(
                            "Discard the unstaged changes to “{}” and restore the \
                             index version? This cannot be undone.",
                            entry.display
                        ),
                    };
                    ("Discard changes?", body, "Discard")
                }
                PendingGitConfirm::Abort(operation) => (
                    "Abort operation?",
                    format!(
                        "Abort the in-progress {} and return to the state before it \
                         started? Resolutions made so far are discarded.",
                        operation.label()
                    ),
                    "Abort",
                ),
                PendingGitConfirm::SwitchBranch { branch, dirty } => (
                    "Switch branch with uncommitted changes?",
                    format!(
                        "{dirty} vault change(s) are uncommitted. Switching to \u{201c}{branch}\u{201d}                          would carry them across \u{2014} or git may refuse if that branch                          touches the same files. Stash them first to switch cleanly,                          or switch anyway and keep editing them there."
                    ),
                    "Switch anyway",
                ),
                PendingGitConfirm::StashDrop { entry } => (
                    "Drop this stash?",
                    format!(
                        "Delete {} (\u{201c}{}\u{201d}) without applying it?                          The stashed changes are then only in git's reflog,                          not in this list.",
                        entry.selector, entry.message
                    ),
                    "Drop stash",
                ),
                PendingGitConfirm::RestoreHistory { short, title, .. } => (
                    "Restore this version?",
                    format!(
                        "Replace “{title}” with its version from {short}? The current \
                         text is snapshotted first (File recovery), and the restored \
                         text lands as unsaved changes you can review before saving."
                    ),
                    "Restore",
                ),
            };
            let stash_switch_branch = match pending {
                PendingGitConfirm::SwitchBranch { branch, .. } => Some(branch.clone()),
                PendingGitConfirm::Discard { .. }
                | PendingGitConfirm::Abort(_)
                | PendingGitConfirm::RestoreHistory { .. }
                | PendingGitConfirm::StashDrop { .. } => None,
            };
            return dialog_overlay(
                theme,
                "git-confirm",
                title,
                stack::column()
                    .gap(px(theme::layout::space_12()))
                    .child(shell::text(TextStyle::Callout, theme.text_muted, body))
                    .child(
                        stack::row()
                            .justify_end()
                            .gap(px(theme::layout::space_8()))
                            .when_some(stash_switch_branch, |row, branch| {
                                row.child(
                                    theme
                                        .button("Stash & switch", ButtonStyle::Secondary, None)
                                        .id("git-confirm-stash-switch")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.git_stash_and_switch(branch.clone(), cx)
                                        })),
                                )
                            })
                            .child(
                                theme
                                    .button("Cancel", ButtonStyle::Secondary, None)
                                    .id("git-confirm-cancel")
                                    .on_click(
                                        cx.listener(|this, _, _, cx| this.git_cancel_pending(cx)),
                                    ),
                            )
                            .child(
                                theme
                                    .button(confirm, ButtonStyle::Prominent, None)
                                    .id("git-confirm-yes")
                                    .on_click(
                                        cx.listener(|this, _, _, cx| this.git_confirm_pending(cx)),
                                    ),
                            ),
                    )
                    .into_any_element(),
                cx,
                |this, cx| this.git_cancel_pending(cx),
            );
        }
        if self.git_panel.commit_open {
            let snapshot = self.git_panel.snapshot.clone();
            let scope = self.git_panel.commit_scope;
            let staged = snapshot
                .as_ref()
                .map(|snap| snap.staged.clone())
                .unwrap_or_default();
            // What "All vault changes" would sweep in: every section,
            // deduped by path (a file can be staged + unstaged).
            let all_entries: Vec<ChangeEntry> = snapshot
                .as_ref()
                .map(|snap| {
                    let mut seen = std::collections::HashSet::new();
                    snap.staged
                        .iter()
                        .chain(&snap.unstaged)
                        .chain(&snap.untracked)
                        .filter(|entry| seen.insert(entry.path.clone()))
                        .cloned()
                        .collect()
                })
                .unwrap_or_default();
            let shown = match scope {
                CommitScope::Staged => &staged,
                CommitScope::All => &all_entries,
            };
            let branch = snapshot
                .as_ref()
                .and_then(|snap| snap.branch.clone())
                .unwrap_or_else(|| "detached HEAD".to_string());
            let mut body = stack::column().gap(px(theme::layout::space_10()));
            // Scope toggle: staged-only (the index, as git commit
            // does) vs every vault change staged for you.
            let scope_chip = |target: CommitScope, count: usize| {
                let active = scope == target;
                gpui::div()
                    .id(SharedString::from(format!(
                        "git-commit-scope-{}",
                        target.label()
                    )))
                    .role(gpui::Role::RadioButton)
                    .aria_label(target.label())
                    .aria_selected(active)
                    .px(px(theme::layout::space_10()))
                    .py(px(theme::layout::space_5()))
                    .rounded(px(theme::corner::radius(6.0)))
                    .text_size(crate::ui_tokens::TEXT_LABEL)
                    .cursor_pointer()
                    .bg(if active {
                        theme.accent
                    } else {
                        theme.surface_raised
                    })
                    .text_color(if active {
                        theme.on_accent
                    } else {
                        theme.text_muted
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.git_panel.commit_scope = target;
                        cx.notify();
                    }))
                    .child(format!("{} ({count})", target.label()))
            };
            body = body.child(
                stack::row()
                    .gap(px(theme::layout::space_6()))
                    .child(scope_chip(CommitScope::Staged, staged.len()))
                    .child(scope_chip(CommitScope::All, all_entries.len())),
            );
            body = body.child(shell::text(
                TextStyle::Callout,
                theme.text_muted,
                match scope {
                    CommitScope::Staged => format!(
                        "Commit {} staged file(s) on {branch}. Unstaged and untracked \
                         files are not included.",
                        staged.len()
                    ),
                    CommitScope::All => format!(
                        "Stage and commit all {} changed vault file(s) on {branch}, \
                         including untracked notes. Files outside the vault and \
                         .mindvault state are never included.",
                        all_entries.len()
                    ),
                },
            ));
            if shown.is_empty() {
                body = body.child(shell::text(
                    TextStyle::Callout,
                    theme.warning,
                    match scope {
                        CommitScope::Staged => {
                            "Nothing is staged yet \u{2014} stage files in the Git panel, \
                             or choose \u{201c}All vault changes\u{201d}."
                        }
                        CommitScope::All => "The vault is clean \u{2014} nothing to commit.",
                    },
                ));
            } else {
                let mut list = stack::column().gap(px(theme::layout::space_2()));
                for entry in shown.iter().take(12) {
                    list = list.child(
                        gpui::div()
                            .truncate()
                            .text_size(crate::ui_tokens::TEXT_SMALL)
                            .text_color(theme.text_muted)
                            .child(format!("{}  {}", entry.code, entry.display)),
                    );
                }
                if shown.len() > 12 {
                    list = list.child(shell::text(
                        TextStyle::Caption,
                        theme.text_faint,
                        format!("\u{2026}and {} more", shown.len() - 12),
                    ));
                }
                body = body.child(list);
            }
            body = body.child(self.git_panel.commit_field.clone()).child(
                stack::row()
                    .justify_end()
                    .gap(px(theme::layout::space_8()))
                    .child(
                        theme
                            .button("Cancel", ButtonStyle::Secondary, None)
                            .id("git-commit-cancel")
                            .on_click(
                                cx.listener(|this, _, _, cx| this.close_git_commit_dialog(cx)),
                            ),
                    )
                    .child(
                        theme
                            .button("Commit", ButtonStyle::Prominent, None)
                            .id("git-commit-confirm")
                            .on_click(cx.listener(|this, _, _, cx| this.confirm_git_commit(cx))),
                    ),
            );
            return dialog_overlay(
                theme,
                "git-commit",
                "Commit changes",
                body.into_any_element(),
                cx,
                |this, cx| this.close_git_commit_dialog(cx),
            );
        }
        gpui::div().into_any_element()
    }

    /// The working-diff pane in the editor area (like version
    /// history): split/unified toggle, +/- counts, history entry.
    pub(crate) fn render_git_diff(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(diff) = &self.git_panel.diff else {
            return gpui::div().into_any_element();
        };
        let mode = diff.mode;
        let wrap_chip = self.tab_press(
            theme,
            "diff-wrap",
            crate::shell::diff_wrap_chip(theme, self.settings().diff_wrap),
            cx,
            |this, _window, cx| this.toggle_diff_wrap(cx),
        );
        let mode_btn = |label: &'static str, target: DiffViewMode, cx: &mut Context<Self>| {
            let active = mode == target;
            self.tab_press(
                theme,
                &format!("git-diff-mode-{label}"),
                shell::diff_chip(
                    theme,
                    format!("git-diff-mode-{label}"),
                    label,
                    if target == DiffViewMode::Split {
                        "Split diff"
                    } else {
                        "Unified diff"
                    },
                    active,
                )
                .role(gpui::Role::RadioButton)
                .aria_label(format!("{label} diff"))
                .aria_selected(active),
                cx,
                move |this, _window, cx| this.toggle_git_diff_mode(target, cx),
            )
        };
        let history_path = diff.path.clone();
        let header = stack::row()
            .flex_none()
            .items_center()
            .gap(px(theme::layout::space_10()))
            .px(px(theme::layout::space_14()))
            .py(px(theme::layout::space_10()))
            .border_b_1()
            .border_color(theme.border_faint)
            .bg(theme.content_bg())
            .child(
                self.tab_press(
                    theme,
                    "git-diff-back",
                    shell::icon(
                        theme,
                        self.painter(),
                        "git-diff-back",
                        glyph::ChevronLeft,
                        false,
                    )
                    .id("git-diff-back")
                    .tooltip(|window, cx| Tooltip::text("Back to note", window, cx)),
                    cx,
                    |this, _window, cx| this.close_git_diff(cx),
                ),
            )
            .child(
                stack::column()
                    .flex_1()
                    .min_w_0()
                    .gap(px(theme::layout::space_2()))
                    .child(
                        stack::row()
                            .items_center()
                            .gap(px(theme::layout::space_10()))
                            .child(
                                gpui::div()
                                    .truncate()
                                    .text_size(crate::ui_tokens::TEXT_SUBHEAD)
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(theme.text)
                                    .child(diff.title.clone()),
                            )
                            .child(
                                gpui::div()
                                    .text_size(crate::ui_tokens::TEXT_SMALL)
                                    .text_color(theme.success)
                                    .child(format!("+{}", diff.additions)),
                            )
                            .child(
                                gpui::div()
                                    .text_size(crate::ui_tokens::TEXT_SMALL)
                                    .text_color(theme.danger)
                                    .child(format!("-{}", diff.deletions)),
                            ),
                    )
                    .child(shell::text(
                        TextStyle::Caption,
                        theme.text_muted,
                        diff.subtitle.clone(),
                    )),
            )
            .child(
                self.tab_press(
                    theme,
                    "git-diff-history",
                    theme
                        .button("Version history", ButtonStyle::Secondary, None)
                        .id("git-diff-history"),
                    cx,
                    move |this, _window, cx| {
                        this.open_git_history_for_path(history_path.clone(), cx)
                    },
                ),
            )
            .child(wrap_chip)
            .child(
                stack::row()
                    .gap(px(theme::layout::space_6()))
                    .child(mode_btn("Split", DiffViewMode::Split, cx))
                    .child(mode_btn("Unified", DiffViewMode::Unified, cx)),
            );
        let query = diff.search.read(cx).content().to_string();
        let matches = diff_view::search_match_rows(&diff.display, &query);
        let current = matches
            .get(diff.search_current.min(matches.len().saturating_sub(1)))
            .copied();
        let toolbar = shell::diff_toolbar(
            theme,
            self,
            shell::DiffTools {
                prefix: "git-diff",
                match_label: shell::diff_match_label(&query, matches.len(), diff.search_current),
                context: diff.context,
                copy_label: None,
            },
            diff.search.clone(),
            cx,
            Self::step_git_diff_search,
            Self::expand_git_diff_context,
            |_, _| {},
        );
        stack::column()
            .flex_1()
            .min_w_0()
            .h_full()
            .min_h_0()
            .bg(theme.content_bg())
            .child(header)
            .child(toolbar)
            .child(
                scroll::pane("git-diff-scroll", Axes::Both)
                    .flex_1()
                    .min_h_0()
                    .child(
                        gpui::div()
                            .min_w_full()
                            .child(diff_view::render_rows_search(
                                theme,
                                &diff.display,
                                self.settings().diff_wrap,
                                Some(&query),
                                current,
                            )),
                    ),
            )
            .into_any_element()
    }
}

#[derive(Clone, Copy)]
enum PanelRow {
    Section {
        section: ChangeSection,
        count: usize,
    },
    Entry {
        section: ChangeSection,
        index: usize,
    },
    Empty(&'static str),
}

fn section_entries(snapshot: &RepoSnapshot, section: ChangeSection) -> &[ChangeEntry] {
    match section {
        ChangeSection::Conflicted => &snapshot.conflicted,
        ChangeSection::Staged => &snapshot.staged,
        ChangeSection::Unstaged => &snapshot.unstaged,
        ChangeSection::Untracked => &snapshot.untracked,
    }
}

/// Flatten the snapshot into virtual-list rows. Sections with no
/// entries still show their header (so "Staged (0)" is honest), and
/// a clean tree says so instead of showing four empty lists.
fn panel_rows(snapshot: &RepoSnapshot) -> Vec<PanelRow> {
    if snapshot.is_clean() {
        return vec![PanelRow::Empty(
            "Working tree clean — nothing to stage or commit.",
        )];
    }
    let mut rows = Vec::with_capacity(snapshot.change_count() + 4);
    for section in [
        ChangeSection::Conflicted,
        ChangeSection::Staged,
        ChangeSection::Unstaged,
        ChangeSection::Untracked,
    ] {
        let entries = section_entries(snapshot, section);
        if section == ChangeSection::Conflicted && entries.is_empty() {
            continue;
        }
        rows.push(PanelRow::Section {
            section,
            count: entries.len(),
        });
        rows.extend((0..entries.len()).map(|index| PanelRow::Entry { section, index }));
    }
    rows
}

fn status_color(theme: &Theme, status: GitFileStatus) -> gpui::Hsla {
    match status {
        GitFileStatus::Modified => theme.warning,
        GitFileStatus::Added | GitFileStatus::Untracked => theme.success,
        GitFileStatus::Deleted | GitFileStatus::Conflict => theme.danger,
        GitFileStatus::Renamed => theme.accent,
        GitFileStatus::Ignored => theme.text_faint,
    }
}

fn panel_hint(theme: &Theme, text: &'static str) -> AnyElement {
    stack::column()
        .flex_1()
        .min_h_0()
        .child(shell::hint(theme, text))
        .into_any_element()
}

/// Scrim + card dialog, matching Settings/delete-confirm.
fn dialog_overlay(
    theme: &Theme,
    id: &'static str,
    title: &'static str,
    body: AnyElement,
    cx: &mut Context<NotesApp>,
    dismiss: fn(&mut NotesApp, &mut Context<NotesApp>),
) -> AnyElement {
    let card = gpui::div()
        .id(SharedString::from(format!("{id}-card")))
        .w(px(theme::layout::WIDTH_460))
        .rounded(px(theme::corner::radius(12.0)))
        .border_1()
        .border_color(theme.border)
        .bg(theme.modal_bg())
        .shadow(theme::hig::Elevation::Dialog.shadows())
        .p(px(theme::layout::space_20()))
        .flex()
        .flex_col()
        .gap(px(theme::layout::space_12()))
        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_scroll(cx.listener(|_, _, _, cx| cx.stop_propagation()))
        .child(
            gpui::div()
                .text_size(crate::ui_tokens::TEXT_HEADLINE)
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme.text)
                .child(title),
        )
        .child(body);
    gpui::div()
        .id(SharedString::from(format!("{id}-overlay")))
        .absolute()
        .inset_0()
        .occlude()
        .flex()
        .items_center()
        .justify_center()
        .bg(theme.scrim())
        .on_mouse_down(
            gpui::MouseButton::Left,
            cx.listener(move |this, _, _, cx| dismiss(this, cx)),
        )
        .on_scroll(cx.listener(|_, _, _, cx| cx.stop_propagation()))
        .child(card)
        .into_any_element()
}
