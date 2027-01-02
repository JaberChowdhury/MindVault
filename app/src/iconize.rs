//! Iconize: per-file/folder Lucide icons + colours in the explorer.
//!
//! The picker is Bezel's [`ui::icon_picker::IconPicker`] over
//! [`ui::icons::CATEGORIES`] — it answers a Lucide name (`"rocket"`),
//! which is what we store; the explorer draws it back with
//! [`ui::icons::Icon::named`]. Assignments live in the per-vault state
//! (`<vault>/.mindvault/state.json`, see `vault_config.rs`) keyed by
//! vault-relative path, so they travel with the vault folder and never
//! touch the notes themselves.
//!
//! A folder entry may be marked `inherit`: descendants without their
//! own icon/colour take the nearest inheriting ancestor's. An entry
//! with neither icon nor colour is dropped on save, so "remove icon"
//! and "no colour" need no tombstones.

use std::collections::BTreeMap;
use std::path::Path;

use gpui::{AnyElement, Context, Window, prelude::*, px};
use theme::Theme;
use ui::icons::glyph;
use ui::stack;
use ui::widgets::Icons as _;

use crate::app::NotesApp;

/// One path's assignment. Both halves are independent: a colour-only
/// entry tints the default glyph, an icon-only entry keeps the theme
/// tone.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct IconEntry {
    /// Lucide name as the picker answers it (`"rocket"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) icon: Option<String>,
    /// `#rrggbb`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) color: Option<String>,
    /// Folders only: descendants without their own assignment take
    /// this one.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) inherit: bool,
}

impl IconEntry {
    fn is_empty(&self) -> bool {
        self.icon.is_none() && self.color.is_none()
    }
}

/// Vault-relative path (`/`-separated) -> assignment.
pub(crate) type IconMap = BTreeMap<String, IconEntry>;

/// What the picker overlay is editing.
#[derive(Clone, Debug)]
pub(crate) struct IconTarget {
    /// Vault-relative path, the map key.
    pub(crate) rel: String,
    /// Display name for the overlay title.
    pub(crate) label: String,
    pub(crate) is_folder: bool,
}

/// The colour swatches offered beside the picker. Iconize lets users
/// type any hex; a fixed, legible-on-dark-and-light palette is the
/// honest MVP (the stored form is plain `#rrggbb`, so a future hex
/// field needs no migration).
pub(crate) const COLORS: &[(&str, &str)] = &[
    ("Red", "#e5484d"),
    ("Orange", "#f76b15"),
    ("Amber", "#ffb224"),
    ("Green", "#46a758"),
    ("Teal", "#12a594"),
    ("Blue", "#0090ff"),
    ("Violet", "#8e4ec6"),
    ("Pink", "#d6409f"),
    ("Grey", "#8b8d98"),
];

/// What a path paints with after inheritance is resolved.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Resolved {
    pub(crate) icon: Option<String>,
    pub(crate) color: Option<String>,
    /// True when either half came from an ancestor folder.
    pub(crate) inherited: bool,
}

/// Resolve `rel` against the map: its own entry wins per half; a
/// missing half falls to the nearest ancestor folder whose entry is
/// marked `inherit`.
pub(crate) fn resolve(map: &IconMap, rel: &str) -> Resolved {
    let own = map.get(rel);
    let mut resolved = Resolved {
        icon: own.and_then(|entry| entry.icon.clone()),
        color: own.and_then(|entry| entry.color.clone()),
        inherited: false,
    };
    if resolved.icon.is_some() && resolved.color.is_some() {
        return resolved;
    }
    let mut ancestor = rel;
    while let Some((parent, _)) = ancestor.rsplit_once('/') {
        ancestor = parent;
        let Some(entry) = map.get(ancestor) else {
            continue;
        };
        if !entry.inherit {
            continue;
        }
        if resolved.icon.is_none() && entry.icon.is_some() {
            resolved.icon = entry.icon.clone();
            resolved.inherited = true;
        }
        if resolved.color.is_none() && entry.color.is_some() {
            resolved.color = entry.color.clone();
            resolved.inherited = true;
        }
        if resolved.icon.is_some() && resolved.color.is_some() {
            break;
        }
    }
    resolved
}

/// Drop empty/invalid entries and normalize what remains, so a hand-
/// edited or older state file cannot paint nonsense. Icon names are
/// not validated against the set here (that links the whole set into
/// every load path); an unknown name simply falls back to the default
/// glyph at paint time.
pub(crate) fn sanitize(map: &mut IconMap) {
    map.retain(|rel, entry| {
        if rel.trim().is_empty() {
            return false;
        }
        if let Some(icon) = &entry.icon {
            let icon = icon.trim().to_ascii_lowercase();
            entry.icon = (!icon.is_empty()).then_some(icon);
        }
        if let Some(color) = &entry.color {
            entry.color =
                crate::themes::parse_hex(color).map(|_| color.trim().to_ascii_lowercase());
        }
        !entry.is_empty()
    });
}

/// Move the assignment at `from` (and, for a folder, everything under
/// it) to `to`, following a rename/move on disk.
pub(crate) fn rename_prefix(map: &mut IconMap, from: &str, to: &str) {
    if from == to {
        return;
    }
    let moved: Vec<(String, IconEntry)> = map
        .keys()
        .filter(|rel| rel.as_str() == from || rel.starts_with(&format!("{from}/")))
        .cloned()
        .collect::<Vec<_>>()
        .into_iter()
        .filter_map(|rel| {
            let entry = map.remove(&rel)?;
            Some((format!("{to}{}", &rel[from.len()..]), entry))
        })
        .collect();
    for (rel, entry) in moved {
        map.insert(rel, entry);
    }
}

/// The map key for `path` inside `vault`: vault-relative, `/`-
/// separated on every platform. `None` outside the vault.
pub(crate) fn rel_key(vault: &Path, path: &Path) -> Option<String> {
    let relative = path.strip_prefix(vault).ok()?;
    if relative.as_os_str().is_empty() {
        return None;
    }
    Some(
        relative
            .components()
            .filter_map(|component| component.as_os_str().to_str())
            .collect::<Vec<_>>()
            .join("/"),
    )
}

impl NotesApp {
    /// The resolved icon/colour for an explorer path, if it is in the
    /// vault.
    pub(crate) fn resolved_icon(&self, path: Option<&Path>) -> Resolved {
        let (Some(vault), Some(path)) = (self.vault_path.as_deref(), path) else {
            return Resolved::default();
        };
        match rel_key(vault, path) {
            Some(rel) => resolve(&self.file_icons, &rel),
            None => Resolved::default(),
        }
    }

    /// Whether `path` has its own assignment (the menu's Remove row).
    pub(crate) fn has_own_icon(&self, path: Option<&Path>) -> bool {
        let (Some(vault), Some(path)) = (self.vault_path.as_deref(), path) else {
            return false;
        };
        rel_key(vault, path).is_some_and(|rel| self.file_icons.contains_key(&rel))
    }

    /// Open the picker overlay for one explorer entry. The picker is
    /// reset onto the current icon with its search field focused.
    pub(crate) fn open_icon_picker(
        &mut self,
        path: Option<&Path>,
        label: String,
        is_folder: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(rel) = self
            .vault_path
            .as_deref()
            .zip(path)
            .and_then(|(vault, path)| rel_key(vault, path))
        else {
            self.show_notice("Icons need a file inside the vault", cx);
            return;
        };
        let chosen = self
            .file_icons
            .get(&rel)
            .and_then(|entry| entry.icon.clone())
            .map(gpui::SharedString::from);
        self.icon_target = Some(IconTarget {
            rel,
            label,
            is_folder,
        });
        let picker = self.icon_picker.clone();
        picker.update(cx, |picker, cx| picker.reset(chosen, window, cx));
        cx.notify();
    }

    pub(crate) fn close_icon_picker(&mut self, cx: &mut Context<Self>) {
        if self.icon_target.take().is_some() {
            cx.notify();
        }
    }

    /// A glyph was picked. The overlay stays up so a colour can be
    /// chosen in the same visit; Done/Escape closes it. Every pick
    /// writes through to `.mindvault/state.json` immediately.
    pub(crate) fn apply_icon_pick(&mut self, name: &str, cx: &mut Context<Self>) {
        let Some(target) = self.icon_target.clone() else {
            return;
        };
        self.file_icons.entry(target.rel).or_default().icon = Some(name.to_string());
        sanitize(&mut self.file_icons);
        self.persist_state(cx);
        cx.notify();
    }

    pub(crate) fn set_icon_color(&mut self, color: Option<&str>, cx: &mut Context<Self>) {
        let Some(target) = self.icon_target.clone() else {
            return;
        };
        self.file_icons.entry(target.rel).or_default().color = color.map(str::to_string);
        sanitize(&mut self.file_icons);
        self.persist_state(cx);
        cx.notify();
    }

    pub(crate) fn toggle_icon_inherit(&mut self, cx: &mut Context<Self>) {
        let Some(target) = self.icon_target.clone() else {
            return;
        };
        let entry = self.file_icons.entry(target.rel).or_default();
        entry.inherit = !entry.inherit;
        sanitize(&mut self.file_icons);
        self.persist_state(cx);
        cx.notify();
    }

    /// Remove the target's whole assignment (icon, colour, inherit).
    pub(crate) fn remove_icon_target(&mut self, cx: &mut Context<Self>) {
        let Some(target) = self.icon_target.clone() else {
            return;
        };
        self.file_icons.remove(&target.rel);
        self.persist_state(cx);
        cx.notify();
    }

    /// Remove one path's assignment straight from the context menu.
    pub(crate) fn remove_icon_for_path(&mut self, path: Option<&Path>, cx: &mut Context<Self>) {
        let Some(rel) = self
            .vault_path
            .as_deref()
            .zip(path)
            .and_then(|(vault, path)| rel_key(vault, path))
        else {
            return;
        };
        if self.file_icons.remove(&rel).is_some() {
            self.persist_state(cx);
            cx.notify();
        }
    }

    /// Follow a note/folder rename so its icon moves with it.
    pub(crate) fn icon_renamed(&mut self, from: &Path, to: &Path) {
        let Some(vault) = self.vault_path.clone() else {
            return;
        };
        if let (Some(from), Some(to)) = (rel_key(&vault, from), rel_key(&vault, to)) {
            rename_prefix(&mut self.file_icons, &from, &to);
        }
    }
}

/// The picker overlay: title, colour swatches, Bezel's icon grid, and
/// the inherit/remove/done footer, on the palette's scrim.
pub(crate) fn render_overlay(
    app: &NotesApp,
    theme: &Theme,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    let Some(target) = app.icon_target.clone() else {
        return gpui::div().into_any_element();
    };
    let entry = app.file_icons.get(&target.rel).cloned().unwrap_or_default();

    let mut swatches = stack::row()
        .gap(px(theme::layout::space_6()))
        .items_center();
    // "No colour" first: a hollow swatch with a slash of an X.
    let no_color = entry.color.is_none();
    swatches = swatches.child(
        gpui::div()
            .id("icon-color-none")
            .size(px(theme::layout::SIZE_22))
            .rounded(px(theme::corner::radius(999.0)))
            .border_1()
            .border_color(if no_color { theme.accent } else { theme.border })
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .tooltip(|window, cx| ui::tooltip::Tooltip::text("No colour", window, cx))
            .on_click(cx.listener(|this, _, _, cx| this.set_icon_color(None, cx)))
            .child(
                theme
                    .icon(glyph::X)
                    .size(crate::ui_tokens::icon_12())
                    .text_color(theme.text_muted),
            ),
    );
    for (name, hex) in COLORS {
        let selected = entry.color.as_deref() == Some(*hex);
        let Some(color) = crate::themes::parse_hex(hex) else {
            continue;
        };
        swatches = swatches.child(
            gpui::div()
                .id(gpui::SharedString::from(format!("icon-color-{name}")))
                .size(px(theme::layout::SIZE_22))
                .rounded(px(theme::corner::radius(999.0)))
                .bg(color)
                .border_2()
                .border_color(if selected {
                    theme.text
                } else {
                    gpui::transparent_black()
                })
                .cursor_pointer()
                .tooltip(move |window, cx| ui::tooltip::Tooltip::text(*name, window, cx))
                .on_click(cx.listener(move |this, _, _, cx| this.set_icon_color(Some(hex), cx))),
        );
    }

    let footer_button = |id: &'static str, label: &'static str| {
        gpui::div()
            .id(id)
            .px(px(theme::layout::space_10()))
            .py(px(theme::layout::space_5()))
            .rounded(px(theme::corner::radius(7.0)))
            .border_1()
            .border_color(theme.border)
            .text_size(crate::ui_tokens::TEXT_SMALL)
            .text_color(theme.text)
            .cursor_pointer()
            .hover(|button| button.bg(theme.element_hover))
            .child(label)
    };

    let mut footer = stack::row()
        .gap(px(theme::layout::space_8()))
        .items_center();
    if target.is_folder {
        let inherit = entry.inherit;
        footer = footer.child(
            footer_button(
                "icon-inherit",
                if inherit {
                    "Inherited by contents: on"
                } else {
                    "Inherited by contents: off"
                },
            )
            .when(inherit, |button| button.bg(theme.element_hover))
            .on_click(cx.listener(|this, _, _, cx| this.toggle_icon_inherit(cx))),
        );
    }
    footer = footer
        .child(gpui::div().flex_1())
        .child(
            footer_button("icon-remove", "Remove")
                .text_color(theme.danger)
                .on_click(cx.listener(|this, _, _, cx| this.remove_icon_target(cx))),
        )
        .child(
            footer_button("icon-done", "Done")
                .on_click(cx.listener(|this, _, _, cx| this.close_icon_picker(cx))),
        );

    let card = stack::column()
        .id("icon-picker-card")
        .gap(px(theme::layout::space_10()))
        .p(px(theme::layout::space_14()))
        .rounded(px(theme::corner::radius(12.0)))
        .border_1()
        .border_color(theme.border)
        .bg(theme.modal_bg())
        .shadow(theme::hig::Elevation::Dialog.shadows())
        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            gpui::div()
                .text_size(crate::ui_tokens::TEXT_BODY)
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme.text)
                .child(format!("Icon for {}", target.label)),
        )
        .child(swatches)
        .child(app.icon_picker.clone())
        .child(footer);

    gpui::div()
        .id("icon-picker-overlay")
        .absolute()
        .inset_0()
        .occlude()
        .flex()
        .items_center()
        .justify_center()
        .bg(gpui::black().opacity(0.35))
        .on_mouse_down(
            gpui::MouseButton::Left,
            cx.listener(|this, _, _, cx| this.close_icon_picker(cx)),
        )
        .child(card)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(icon: Option<&str>, color: Option<&str>, inherit: bool) -> IconEntry {
        IconEntry {
            icon: icon.map(str::to_string),
            color: color.map(str::to_string),
            inherit,
        }
    }

    #[test]
    fn own_entry_wins_and_missing_halves_inherit() {
        let mut map = IconMap::new();
        map.insert(
            "Projects".into(),
            entry(Some("rocket"), Some("#e5484d"), true),
        );
        map.insert(
            "Projects/Alpha.md".into(),
            entry(None, Some("#0090ff"), false),
        );
        let resolved = resolve(&map, "Projects/Alpha.md");
        assert_eq!(resolved.icon.as_deref(), Some("rocket"));
        assert_eq!(resolved.color.as_deref(), Some("#0090ff"));
        assert!(resolved.inherited);
        // No own entry at all: both halves inherit.
        let resolved = resolve(&map, "Projects/Sub/Beta.md");
        assert_eq!(resolved.icon.as_deref(), Some("rocket"));
        assert_eq!(resolved.color.as_deref(), Some("#e5484d"));
    }

    #[test]
    fn non_inheriting_folder_does_not_leak_and_nearest_ancestor_wins() {
        let mut map = IconMap::new();
        map.insert("A".into(), entry(Some("star"), None, true));
        map.insert("A/B".into(), entry(Some("heart"), None, false));
        map.insert("A/B/C".into(), entry(Some("leaf"), None, true));
        assert_eq!(resolve(&map, "A/B/note.md").icon.as_deref(), Some("star"));
        assert_eq!(resolve(&map, "A/B/C/note.md").icon.as_deref(), Some("leaf"));
        assert_eq!(resolve(&map, "elsewhere.md"), Resolved::default());
    }

    #[test]
    fn sanitize_drops_empty_and_invalid() {
        let mut map = IconMap::new();
        map.insert(
            "a.md".into(),
            entry(Some(" Rocket "), Some("#E5484D"), false),
        );
        map.insert("b.md".into(), entry(None, Some("not-a-color"), false));
        map.insert("c.md".into(), entry(None, None, true));
        sanitize(&mut map);
        assert_eq!(map.len(), 1);
        assert_eq!(map["a.md"].icon.as_deref(), Some("rocket"));
        assert_eq!(map["a.md"].color.as_deref(), Some("#e5484d"));
    }

    #[test]
    fn rename_moves_folder_subtree() {
        let mut map = IconMap::new();
        map.insert("Old".into(), entry(Some("star"), None, true));
        map.insert("Old/note.md".into(), entry(Some("heart"), None, false));
        map.insert("Oldish/note.md".into(), entry(Some("leaf"), None, false));
        rename_prefix(&mut map, "Old", "New");
        assert!(map.contains_key("New"));
        assert!(map.contains_key("New/note.md"));
        assert!(map.contains_key("Oldish/note.md"));
        assert!(!map.contains_key("Old"));
    }

    #[test]
    fn rel_key_is_vault_relative_or_none() {
        let vault = Path::new("/vault");
        assert_eq!(
            rel_key(vault, Path::new("/vault/A/b.md")).as_deref(),
            Some("A/b.md")
        );
        assert_eq!(rel_key(vault, vault), None);
        assert_eq!(rel_key(vault, Path::new("/elsewhere/b.md")), None);
    }

    #[test]
    fn entries_round_trip_through_json() {
        let mut map = IconMap::new();
        map.insert(
            "Projects".into(),
            entry(Some("rocket"), Some("#e5484d"), true),
        );
        let json = serde_json::to_string(&map).expect("serialize");
        let back: IconMap = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back, map);
        // Minimal entries stay minimal on disk.
        assert!(!json.contains("null"));
    }
}
