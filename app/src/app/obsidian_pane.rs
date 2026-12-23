//! `NotesApp` methods + Settings UI: Obsidian configuration import
//! and named hotkey profiles (Wave 12). The translation itself is
//! pure and lives in `crate::obsidian_import`; this module is the
//! dry-run report surface, the apply step (live settings, chord
//! rebinding, write-through persistence), and profile switching /
//! export. Applying never copies or enables community plugins and
//! never touches the source `.obsidian/` — it reads it, once, at
//! plan time.

use super::*;

use crate::obsidian_import::{
    HotkeyProfile, ImportPlan, ReportStatus, SettingsPatch, export_obsidian_hotkeys,
    export_profile_json, locate_config_dir, parse_profile_export, plan_import, upsert_profile,
};

/// Settings → Migration session state. The plan is a dry run:
/// building it reads the source folder and writes nothing.
pub(super) struct ObsidianImportState {
    plan: Option<ImportPlan>,
    /// Feedback line (errors, confirmations) under the actions.
    message: Option<String>,
    /// True once the current plan has been applied, so the report
    /// header can say so and Apply does not run twice.
    applied: bool,
    profile_name_field: Entity<TextField>,
}

impl ObsidianImportState {
    pub(super) fn new(cx: &mut Context<NotesApp>) -> Self {
        Self {
            plan: None,
            message: None,
            applied: false,
            profile_name_field: cx
                .new(|cx| TextField::new(cx).with_placeholder("Profile name (e.g. Writing)…")),
        }
    }
}

impl NotesApp {
    // ---- planning ---------------------------------------------------------

    /// SHOT_OBSIDIAN seed: plan from a path, preview only.
    pub(super) fn seed_obsidian_import(&mut self, path: &str, cx: &mut Context<Self>) {
        self.obsidian_plan_from(Path::new(path), cx);
    }

    fn obsidian_plan_from(&mut self, picked: &Path, cx: &mut Context<Self>) {
        match locate_config_dir(picked) {
            Some(config_dir) => {
                let plan = plan_import(&config_dir);
                self.obsidian_import.message = Some(format!(
                    "Dry run from {} — nothing changed yet. Review the report, then Apply.",
                    config_dir.display()
                ));
                self.obsidian_import.plan = Some(plan);
                self.obsidian_import.applied = false;
            }
            None => {
                self.obsidian_import.plan = None;
                self.obsidian_import.message = Some(format!(
                    "No .obsidian folder found at {} — pick an Obsidian vault folder \
                     (or its .obsidian folder).",
                    picked.display()
                ));
            }
        }
        cx.notify();
    }

    fn obsidian_pick_source(&mut self, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose the Obsidian vault to import configuration from".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = receiver.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            this.update(cx, |this, cx| this.obsidian_plan_from(&path, cx))
                .ok();
        })
        .detach();
    }

    fn obsidian_use_current_vault(&mut self, cx: &mut Context<Self>) {
        match self.vault_path.clone() {
            Some(vault) => self.obsidian_plan_from(&vault, cx),
            None => {
                self.obsidian_import.message =
                    Some("Open a vault first, or pick an Obsidian vault folder.".to_string());
                cx.notify();
            }
        }
    }

    // ---- applying ---------------------------------------------------------

    /// Apply the dry-run plan: settings patch, bookmarks merge, and
    /// hotkeys as a named profile (current bindings saved first).
    /// Everything writes through immediately, like every other
    /// settings surface.
    fn obsidian_apply(&mut self, cx: &mut Context<Self>) {
        let Some(plan) = self.obsidian_import.plan.clone() else {
            return;
        };
        if self.obsidian_import.applied {
            return;
        }
        self.apply_settings_patch(&plan.patch, cx);
        let added = self.merge_imported_bookmarks(&plan);
        let mut profile_note = String::new();
        if !plan.hotkeys.is_empty() {
            // Save the outgoing bindings before switching, under the
            // active profile's name or a dated fallback, so the
            // import is reversible from this same screen.
            let outgoing = self
                .active_hotkey_profile
                .clone()
                .unwrap_or_else(|| "Before Obsidian import".to_string());
            if outgoing != plan.profile_name
                && let Err(error) = upsert_profile(
                    &mut self.hotkey_profiles,
                    &outgoing,
                    self.hotkey_overrides.clone(),
                )
            {
                // The outgoing bindings were not saved: say so, the
                // import is no longer fully reversible.
                crate::diagnostics::error("saving outgoing hotkey profile", &error);
                profile_note = format!(
                    " Your previous bindings could not be saved as \u{201c}{outgoing}\u{201d}: {error}"
                );
            }
            match upsert_profile(
                &mut self.hotkey_profiles,
                &plan.profile_name,
                plan.hotkeys.clone(),
            ) {
                Ok(()) => {
                    self.switch_hotkey_profile(&plan.profile_name, cx);
                    profile_note.push_str(&format!(
                        " Hotkeys now use the “{}” profile; “{outgoing}” holds your previous bindings.",
                        plan.profile_name
                    ));
                }
                Err(error) => {
                    profile_note.push_str(&format!(" Hotkeys were not imported: {error}"));
                }
            }
        }
        self.obsidian_import.applied = true;
        self.obsidian_import.message = Some(format!(
            "Imported: {} ({added} new bookmark(s)).{profile_note}",
            plan.summary()
        ));
        self.persist_state(cx);
        self.show_notice("Obsidian configuration imported", cx);
        cx.notify();
    }

    fn apply_settings_patch(&mut self, patch: &SettingsPatch, cx: &mut Context<Self>) {
        if let Some(value) = patch.readable_line_length {
            self.readable_line_length = value;
        }
        let settings = &mut self.settings;
        macro_rules! set {
            ($field:ident) => {
                if let Some(value) = patch.$field {
                    settings.$field = value;
                }
            };
        }
        set!(line_numbers);
        set!(fold_heading);
        set!(fold_indent);
        set!(show_indent_guides);
        set!(vim_enabled);
        set!(spellcheck_enabled);
        set!(indent_use_tabs);
        set!(auto_pair);
        set!(strict_line_breaks);
        set!(inline_title);
        set!(show_editing_mode_status);
        set!(use_wikilinks);
        set!(auto_update_links);
        set!(always_focus_new_tabs);
        set!(confirm_before_delete);
        set!(show_ribbon);
        set!(show_tab_title_bar);
        if let Some(width) = patch.indent_tab_width {
            settings.indent_tab_width = width.clamp(1, 8);
        }
        if let Some(id) = &patch.default_view {
            settings.default_view = crate::settings::Choice::from_id(id);
        }
        if let Some(id) = &patch.default_editing_mode {
            settings.default_editing_mode = crate::settings::Choice::from_id(id);
        }
        if let Some(id) = &patch.properties_in_document {
            settings.properties_in_document = crate::settings::Choice::from_id(id);
        }
        if let Some(id) = &patch.link_path_style {
            settings.link_path_style = crate::settings::Choice::from_id(id);
        }
        if let Some(id) = &patch.new_notes_location {
            settings.new_notes_location = crate::settings::Choice::from_id(id);
        }
        if let Some(folder) = &patch.new_notes_folder {
            settings.new_notes_folder = folder.clone();
            let folder = folder.clone();
            self.new_notes_folder_field
                .update(cx, |field, cx| field.set_content(folder, cx));
        }
        if let Some(folder) = &patch.attachments_folder {
            settings.attachments_folder = folder.clone();
            self.attachments_folder = Some(folder.clone());
            let folder = folder.clone();
            self.attachments_field
                .update(cx, |field, cx| field.set_content(folder, cx));
        }
        if let Some(format) = &patch.date_format {
            settings.date_format = format.clone();
            let format = format.clone();
            self.date_format_field
                .update(cx, |field, cx| field.set_content(format, cx));
        }
        if let Some(format) = &patch.time_format {
            settings.time_format = format.clone();
            let format = format.clone();
            self.time_format_field
                .update(cx, |field, cx| field.set_content(format, cx));
        }
        if let Some(disabled) = &patch.core_disabled {
            settings.core_disabled = disabled.clone();
        }
        if let Some(value) = patch.show_unsupported_files {
            self.show_unsupported_files = value;
        }
        if let Some(folder) = &patch.templates_folder {
            self.templates_folder = folder.clone();
            let folder = folder.clone();
            self.templates_field
                .update(cx, |field, cx| field.set_content(folder, cx));
        }
        for (period, config) in &patch.periodic {
            *self.periodic.get_mut(*period) = config.clone();
        }
        if !patch.periodic.is_empty() {
            self.sync_periodic_fields(cx);
            self.rebuild_period_template_comboboxes(cx);
        }
        // Fonts + accent + light/dark go through the same live
        // install paths the Appearance tab uses.
        let (size, text_font, mono_font) = (
            patch.base_font_size,
            patch.text_font_family.clone(),
            patch.mono_font_family.clone(),
        );
        if size.is_some() || text_font.is_some() || mono_font.is_some() {
            self.update_fonts(cx, |fonts| {
                if let Some(size) = size {
                    fonts.editor_size = size;
                    fonts.reading_size = size;
                }
                if let Some(family) = text_font {
                    fonts.reading_family = Some(family);
                }
                if let Some(family) = mono_font {
                    fonts.mono_family = Some(family);
                }
            });
        }
        if let Some(accent) = &patch.accent_color {
            self.set_custom_color(crate::themes::ColorSlot::Accent, Some(accent.clone()), cx);
        }
        if let Some(dark) = patch.appearance_dark {
            let appearance = if dark {
                Appearance::Dark
            } else {
                Appearance::Light
            };
            if let Some(name) = crate::themes::counterpart(self.theme_name, appearance) {
                self.install_theme_inner(name, cx, false);
            }
        }
        // Push the editor-facing settings into open editors and the
        // installed markdown dialect, exactly as their toggles do.
        self.apply_editor_view_settings(cx);
        self.apply_fold_settings(cx);
        self.apply_indent_settings(cx);
        self.apply_vim_to_editors(cx);
        <App as markdown::AppExt>::set_parse_options(
            cx,
            markdown::ParseOptions {
                strict_line_breaks: self.settings.strict_line_breaks,
            },
        );
        self.spellcheck = None;
        if let Some(patterns) = &patch.excluded_files {
            let patterns = patterns.clone();
            let text = patterns.join(", ");
            self.excluded_field
                .update(cx, |field, cx| field.set_content(text, cx));
            self.set_excluded_files(patterns, cx);
        }
        self.persist_state(cx);
    }

    /// Merge imported bookmarks, skipping targets already present
    /// and reassigning ids that collide. Returns how many landed.
    fn merge_imported_bookmarks(&mut self, plan: &ImportPlan) -> usize {
        let existing: Vec<crate::bookmarks::BookmarkTarget> = self
            .bookmarks
            .iter()
            .map(|bookmark| bookmark.target)
            .collect();
        let mut taken_ids: Vec<String> = self
            .bookmarks
            .nodes
            .iter()
            .map(|node| node.id.clone())
            .chain(
                self.bookmarks
                    .nodes
                    .iter()
                    .flat_map(|node| node.items.iter().map(|item| item.id.clone())),
            )
            .collect();
        let fresh_id = |taken: &mut Vec<String>| {
            let mut n = taken.len() + 1;
            loop {
                let candidate = format!("bm-{n}");
                if !taken.contains(&candidate) {
                    taken.push(candidate.clone());
                    return candidate;
                }
                n += 1;
            }
        };
        let mut added = 0usize;
        for node in &plan.bookmarks {
            match &node.target {
                Some(target) => {
                    if existing.contains(target) {
                        continue;
                    }
                    let mut node = node.clone();
                    node.id = fresh_id(&mut taken_ids);
                    self.bookmarks.nodes.push(node);
                    added += 1;
                }
                None => {
                    let items: Vec<crate::bookmarks::Bookmark> = node
                        .items
                        .iter()
                        .filter(|item| !existing.contains(&item.target))
                        .cloned()
                        .collect();
                    if items.is_empty() {
                        continue;
                    }
                    added += items.len();
                    let mut node = node.clone();
                    node.id = fresh_id(&mut taken_ids);
                    node.items = items
                        .into_iter()
                        .map(|mut item| {
                            item.id = fresh_id(&mut taken_ids);
                            item
                        })
                        .collect();
                    self.bookmarks.nodes.push(node);
                }
            }
        }
        added
    }

    // ---- hotkey profiles ----------------------------------------------------

    /// Rebind every command whose effective chord changes between
    /// the live overrides and `next`, then adopt `next`.
    fn adopt_hotkey_overrides(&mut self, next: crate::commands::Overrides, cx: &mut Context<Self>) {
        let next = crate::commands::clean_overrides(&next);
        for command in crate::commands::COMMANDS {
            let old = crate::commands::effective_chord(command, &self.hotkey_overrides);
            let new = crate::commands::effective_chord(command, &next);
            if old != new {
                crate::commands::rebind(cx, command, old.as_ref(), new.as_ref());
            }
        }
        self.hotkey_overrides = next;
        self.capturing_command = None;
    }

    /// Switch the active profile: live edits are saved back into
    /// the outgoing profile first, so a profile always holds what
    /// you last used it as.
    fn switch_hotkey_profile(&mut self, name: &str, cx: &mut Context<Self>) {
        if let Some(outgoing) = self.active_hotkey_profile.clone()
            && outgoing != name
        {
            if let Err(error) = upsert_profile(
                &mut self.hotkey_profiles,
                &outgoing,
                self.hotkey_overrides.clone(),
            ) {
                self.show_error("Saving outgoing hotkey profile", &error, cx);
            }
        }
        let Some(profile) = self
            .hotkey_profiles
            .iter()
            .find(|profile| profile.name == name)
            .cloned()
        else {
            self.obsidian_import.message = Some(format!("No hotkey profile named “{name}”."));
            cx.notify();
            return;
        };
        self.adopt_hotkey_overrides(profile.overrides, cx);
        self.active_hotkey_profile = Some(profile.name.clone());
        self.obsidian_import.message = Some(format!(
            "Hotkey profile “{}” is active ({} override(s)).",
            profile.name,
            self.hotkey_overrides.len()
        ));
        self.persist_state(cx);
        cx.notify();
    }

    fn save_current_hotkey_profile(&mut self, cx: &mut Context<Self>) {
        let name = self
            .obsidian_import
            .profile_name_field
            .read(cx)
            .content()
            .trim()
            .to_string();
        match upsert_profile(
            &mut self.hotkey_profiles,
            &name,
            self.hotkey_overrides.clone(),
        ) {
            Ok(()) => {
                self.active_hotkey_profile = Some(name.clone());
                self.obsidian_import.message =
                    Some(format!("Saved the current bindings as profile “{name}”."));
                self.obsidian_import
                    .profile_name_field
                    .update(cx, |field, cx| field.set_content("", cx));
                self.persist_state(cx);
            }
            Err(error) => self.obsidian_import.message = Some(error),
        }
        cx.notify();
    }

    fn delete_hotkey_profile(&mut self, name: &str, cx: &mut Context<Self>) {
        self.hotkey_profiles.retain(|profile| profile.name != name);
        if self.active_hotkey_profile.as_deref() == Some(name) {
            // The live bindings stay as they are; they just stop
            // belonging to a named profile.
            self.active_hotkey_profile = None;
        }
        self.obsidian_import.message = Some(format!("Deleted hotkey profile “{name}”."));
        self.persist_state(cx);
        cx.notify();
    }

    /// Export one profile (or the live bindings when `name` is
    /// `None`) as MindVault profile JSON or Obsidian hotkeys.json.
    fn export_hotkey_profile(
        &mut self,
        name: Option<String>,
        obsidian_format: bool,
        cx: &mut Context<Self>,
    ) {
        let profile: HotkeyProfile = match &name {
            Some(name) => match self
                .hotkey_profiles
                .iter()
                .find(|profile| &profile.name == name)
            {
                Some(profile) => profile.clone(),
                None => return,
            },
            None => HotkeyProfile {
                name: self
                    .active_hotkey_profile
                    .clone()
                    .unwrap_or_else(|| "Current bindings".to_string()),
                overrides: self.hotkey_overrides.clone(),
            },
        };
        let (text, skipped) = if obsidian_format {
            export_obsidian_hotkeys(&profile.overrides)
        } else {
            (export_profile_json(&profile), Vec::new())
        };
        let dir = self
            .vault_path
            .clone()
            .unwrap_or_else(|| PathBuf::from("."));
        let suggested = if obsidian_format {
            "hotkeys.json".to_string()
        } else {
            format!(
                "{}-hotkeys.json",
                profile
                    .name
                    .to_lowercase()
                    .replace(|ch: char| !ch.is_ascii_alphanumeric(), "-")
            )
        };
        let receiver = cx.prompt_for_new_path(&dir, Some(&suggested));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(out_path))) = receiver.await else {
                return;
            };
            let result = crate::save::atomic_write(&out_path, &text)
                .map_err(|error| format!("could not write {}: {error}", out_path.display()));
            this.update(cx, |this, cx| {
                this.obsidian_import.message = Some(match result {
                    Ok(()) if skipped.is_empty() => {
                        format!("Exported “{}” to {}.", profile.name, out_path.display())
                    }
                    Ok(()) => format!(
                        "Exported “{}” to {}. {} binding(s) have no Obsidian counterpart \
                         and were left out: {}.",
                        profile.name,
                        out_path.display(),
                        skipped.len(),
                        skipped.join(", ")
                    ),
                    Err(error) => error,
                });
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn import_hotkey_profile_file(&mut self, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(
                "Choose a hotkey profile (MindVault profile or Obsidian hotkeys.json)".into(),
            ),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = receiver.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let outcome = std::fs::read_to_string(&path)
                .map_err(|error| format!("{}: {error}", path.display()))
                .and_then(|text| parse_profile_export(&text));
            this.update(cx, |this, cx| {
                match outcome {
                    Ok((profile, notes)) => {
                        let name = profile.name.clone();
                        match upsert_profile(&mut this.hotkey_profiles, &name, profile.overrides) {
                            Ok(()) => {
                                this.obsidian_import.message = Some(format!(
                                    "Imported profile “{name}”{} — Switch to use it.",
                                    if notes.is_empty() {
                                        String::new()
                                    } else {
                                        format!(" ({} note(s): {})", notes.len(), notes.join("; "))
                                    }
                                ));
                                this.persist_state(cx);
                            }
                            Err(error) => this.obsidian_import.message = Some(error),
                        }
                    }
                    Err(error) => this.obsidian_import.message = Some(error),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn save_migration_report(&mut self, cx: &mut Context<Self>) {
        let Some(plan) = self.obsidian_import.plan.clone() else {
            return;
        };
        let dir = self
            .vault_path
            .clone()
            .unwrap_or_else(|| PathBuf::from("."));
        let receiver = cx.prompt_for_new_path(&dir, Some("obsidian-migration-report.md"));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(out_path))) = receiver.await else {
                return;
            };
            let result = crate::save::atomic_write(&out_path, &plan.report_markdown())
                .map_err(|error| format!("could not write {}: {error}", out_path.display()));
            this.update(cx, |this, cx| {
                this.obsidian_import.message = Some(match result {
                    Ok(()) => format!("Report saved to {}.", out_path.display()),
                    Err(error) => error,
                });
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

// ---- Settings → Migration rendering -----------------------------------------

fn section_title(theme: &Theme, title: &str) -> AnyElement {
    gpui::div()
        .pt(px(14.0))
        .pb(px(2.0))
        .text_size(crate::ui_tokens::TEXT_LABEL)
        .text_color(theme.text_faint)
        .child(title.to_uppercase())
        .into_any_element()
}

fn body_text(theme: &Theme, text: impl Into<SharedString>) -> AnyElement {
    gpui::div()
        .text_size(crate::ui_tokens::TEXT_SMALL)
        .text_color(theme.text_muted)
        .child(text.into())
        .into_any_element()
}

fn pane_button(
    theme: &Theme,
    id: impl Into<gpui::ElementId>,
    label: impl Into<SharedString>,
    primary: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let hover = theme.element_hover;
    gpui::div()
        .id(id.into())
        .flex_none()
        .px(px(10.0))
        .py(px(5.0))
        .rounded(px(theme::corner::radius(8.0)))
        .bg(if primary {
            theme.element_active
        } else {
            theme.surface_raised
        })
        .border_1()
        .border_color(if primary {
            theme.accent
        } else {
            theme.border_faint
        })
        .text_size(crate::ui_tokens::TEXT_SMALL)
        .text_color(theme.text)
        .hover(move |style| style.bg(hover))
        .cursor_pointer()
        .on_click(on_click)
        .child(label.into())
        .into_any_element()
}

fn status_color(theme: &Theme, status: ReportStatus) -> gpui::Hsla {
    match status {
        ReportStatus::Mapped => theme.success,
        ReportStatus::Partial => theme.warning,
        ReportStatus::NotMapped => theme.text_faint,
        ReportStatus::Error => theme.danger,
    }
}

/// Settings → Migration: Obsidian config import (dry-run report +
/// apply) and named hotkey profiles (switch / save / export /
/// import). Every control writes through immediately on apply;
/// planning alone changes nothing.
pub(crate) fn render_migration(
    app: &NotesApp,
    theme: &Theme,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    let state = &app.obsidian_import;
    let mut col = stack::column().gap(px(6.0));
    col = col.child(section_title(theme, "Import Obsidian configuration"));
    col = col.child(body_text(
        theme,
        "Read an Obsidian vault's .obsidian folder — settings, hotkeys, core-plugin \
         toggles, daily/template config and bookmarks — and translate what maps onto \
         MindVault. Planning is a dry run: the report below says what would change, \
         what only partly carries over, and what does not import at all. Community \
         plugins are inventoried, never copied or enabled.",
    ));
    let mut actions = stack::row().flex_wrap().gap(px(6.0)).pt(px(4.0));
    actions = actions.child(pane_button(
        theme,
        "obsidian-pick-source",
        "Choose Obsidian vault…",
        true,
        cx.listener(|this, _, _, cx| this.obsidian_pick_source(cx)),
    ));
    if app.vault_path.is_some() {
        actions = actions.child(pane_button(
            theme,
            "obsidian-use-current",
            "Use this vault's .obsidian",
            false,
            cx.listener(|this, _, _, cx| this.obsidian_use_current_vault(cx)),
        ));
    }
    if state.plan.is_some() && !state.applied {
        actions = actions.child(pane_button(
            theme,
            "obsidian-apply",
            "Apply import",
            true,
            cx.listener(|this, _, _, cx| this.obsidian_apply(cx)),
        ));
    }
    if state.plan.is_some() {
        actions = actions.child(pane_button(
            theme,
            "obsidian-save-report",
            "Save report…",
            false,
            cx.listener(|this, _, _, cx| this.save_migration_report(cx)),
        ));
    }
    col = col.child(actions);
    if let Some(message) = &state.message {
        col = col.child(
            gpui::div()
                .px(px(10.0))
                .py(px(8.0))
                .rounded(px(theme::corner::radius(8.0)))
                .bg(theme.surface_raised)
                .border_1()
                .border_color(theme.border_faint)
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(theme.text)
                .child(message.clone()),
        );
    }
    if let Some(plan) = &state.plan {
        col = col.child(section_title(
            theme,
            &format!(
                "Migration report — {}{}",
                plan.summary(),
                if state.applied { " (applied)" } else { "" }
            ),
        ));
        for status in [
            ReportStatus::Mapped,
            ReportStatus::Partial,
            ReportStatus::NotMapped,
            ReportStatus::Error,
        ] {
            let entries: Vec<_> = plan
                .report
                .iter()
                .filter(|entry| entry.status == status)
                .collect();
            if entries.is_empty() {
                continue;
            }
            col = col.child(
                gpui::div()
                    .pt(px(8.0))
                    .text_size(crate::ui_tokens::TEXT_BODY)
                    .text_color(status_color(theme, status))
                    .child(format!("{} ({})", status.label(), entries.len())),
            );
            for entry in entries {
                col = col.child(
                    stack::row()
                        .w_full()
                        .gap(px(8.0))
                        .py(px(3.0))
                        .child(
                            gpui::div()
                                .flex_none()
                                .w(px(150.0))
                                .text_size(crate::ui_tokens::TEXT_LABEL)
                                .text_color(theme.text_faint)
                                .child(entry.source.clone()),
                        )
                        .child(
                            stack::column()
                                .flex_1()
                                .min_w_0()
                                .gap(px(1.0))
                                .child(
                                    gpui::div()
                                        .text_size(crate::ui_tokens::TEXT_SMALL)
                                        .text_color(theme.text)
                                        .child(entry.title.clone()),
                                )
                                .child(
                                    gpui::div()
                                        .text_size(crate::ui_tokens::TEXT_LABEL)
                                        .text_color(theme.text_muted)
                                        .child(entry.detail.clone()),
                                ),
                        ),
                );
            }
        }
    }

    // ---- hotkey profiles ----
    col = col.child(section_title(theme, "Hotkey profiles"));
    col = col.child(body_text(
        theme,
        "Named sets of key bindings. Switching saves your current bindings back into \
         the profile you leave, so edits belong to the profile you made them in. \
         Profiles export as MindVault JSON or as Obsidian's hotkeys.json.",
    ));
    if app.hotkey_profiles.is_empty() {
        col = col.child(body_text(
            theme,
            "No profiles yet — save the current bindings below, or import an Obsidian \
             vault above.",
        ));
    }
    for profile in &app.hotkey_profiles {
        let name = profile.name.clone();
        let active = app.active_hotkey_profile.as_deref() == Some(name.as_str());
        let switch_name = name.clone();
        let export_name = name.clone();
        let obsidian_name = name.clone();
        let delete_name = name.clone();
        col = col.child(
            stack::row()
                .w_full()
                .items_center()
                .gap(px(8.0))
                .py(px(4.0))
                .child(
                    ui::icons::icon(glyph::Keyboard)
                        .size(crate::ui_tokens::icon_14())
                        .flex_none()
                        .text_color(if active {
                            theme.accent
                        } else {
                            theme.text_muted
                        }),
                )
                .child(
                    stack::column()
                        .flex_1()
                        .min_w_0()
                        .gap(px(1.0))
                        .child(
                            gpui::div()
                                .truncate()
                                .text_size(crate::ui_tokens::TEXT_BODY)
                                .text_color(theme.text)
                                .child(if active {
                                    format!("{name} (active)")
                                } else {
                                    name.clone()
                                }),
                        )
                        .child(
                            gpui::div()
                                .text_size(crate::ui_tokens::TEXT_LABEL)
                                .text_color(theme.text_faint)
                                .child(format!("{} override(s)", profile.overrides.len())),
                        ),
                )
                .when(!active, |row| {
                    row.child(pane_button(
                        theme,
                        SharedString::from(format!("profile-switch-{name}")),
                        "Switch",
                        false,
                        cx.listener(move |this, _, _, cx| {
                            this.switch_hotkey_profile(&switch_name, cx)
                        }),
                    ))
                })
                .child(pane_button(
                    theme,
                    SharedString::from(format!("profile-export-{name}")),
                    "Export…",
                    false,
                    cx.listener(move |this, _, _, cx| {
                        this.export_hotkey_profile(Some(export_name.clone()), false, cx)
                    }),
                ))
                .child(pane_button(
                    theme,
                    SharedString::from(format!("profile-export-obsidian-{name}")),
                    "Export for Obsidian…",
                    false,
                    cx.listener(move |this, _, _, cx| {
                        this.export_hotkey_profile(Some(obsidian_name.clone()), true, cx)
                    }),
                ))
                .child(pane_button(
                    theme,
                    SharedString::from(format!("profile-delete-{name}")),
                    "Delete",
                    false,
                    cx.listener(move |this, _, _, cx| this.delete_hotkey_profile(&delete_name, cx)),
                )),
        );
    }
    col = col.child(
        stack::row()
            .w_full()
            .items_center()
            .gap(px(6.0))
            .pt(px(6.0))
            .child(
                gpui::div()
                    .flex_1()
                    .min_w_0()
                    .child(state.profile_name_field.clone()),
            )
            .child(pane_button(
                theme,
                "profile-save-current",
                "Save current bindings",
                false,
                cx.listener(|this, _, _, cx| this.save_current_hotkey_profile(cx)),
            ))
            .child(pane_button(
                theme,
                "profile-import-file",
                "Import profile file…",
                false,
                cx.listener(|this, _, _, cx| this.import_hotkey_profile_file(cx)),
            )),
    );
    col.into_any_element()
}
