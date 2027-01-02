//! The canvas pane: an Obsidian `.canvas` file edited in the editor area.
//!
//! Bezel-first: the board itself is `bezel-canvas` (`canvas::CanvasView`
//! over `canvas::layout::FREE`, so cards stay where they are put, as in
//! Obsidian) — pan/zoom, drag, resize, connectors, groups, undo, copy/paste
//! and the minimap all come from the crate. This module is only the host
//! half: JSON Canvas load/save, the file-card kind (note snippet in the
//! card, double-click handed back to the app via `OpenRequested`), the
//! toolbar, and the pure helpers the app's open/save wiring is built on.
//!
//! Files on disk are JSON Canvas 1.0 (the open standard Obsidian writes):
//! loading goes through `canvas::json_canvas::import` and saving through
//! `canvas::json_canvas::export`, so no Bezel-only fields (`version`,
//! shapes, edge routes) ever reach the vault, while fields neither format
//! names survive the round trip in the model's `extra` maps.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;
use std::time::SystemTime;

use canvas::kind::{Content, Control, Field, Kind, Kinds};
use canvas::model::{self, Node};
use canvas::{Canvas, CanvasView};
use gpui::{AnyElement, Context, Entity, Window, div, img, prelude::*, px};
use theme::Theme;
use ui::icons::glyph;
use ui::stack;
use ui::tooltip::Tooltip;

use crate::app::NotesApp;
use crate::shell;

/// The extension (lowercase, no dot) of a canvas file.
pub(crate) const EXTENSION: &str = "canvas";

/// True when `path` names a canvas file (`.canvas`, any case).
pub(crate) fn is_canvas_path(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case(EXTENSION))
}

/// Parse a `.canvas` file's contents. An empty (or whitespace-only) file
/// is an empty canvas — Obsidian creates the file before the first card
/// lands, and a truncated-to-zero file should open as a blank board the
/// user can rebuild, not as an error. Anything else must be JSON Canvas;
/// the error names why it is not, so the app can refuse to open (and
/// therefore refuse to overwrite) a file it cannot read.
pub(crate) fn parse_canvas(text: &str) -> Result<Canvas, String> {
    if text.trim().is_empty() {
        return Ok(Canvas::default());
    }
    canvas::json_canvas::import(text)
        .map_err(|error| format!("not a valid JSON Canvas file: {error}"))
}

/// `canvas` as the file contents to write: JSON Canvas, pretty-printed
/// the way Obsidian writes it, with a trailing newline.
pub(crate) fn serialize_canvas(canvas: &Canvas) -> String {
    let mut text = canvas::json_canvas::export(canvas);
    text.push('\n');
    text
}

/// Whether two serialized boards differ in a way worth saving. Text
/// cards grow to their content, and the view writes the measured
/// height back into the document — so a board whose text-card heights
/// were rounded by another writer (Obsidian) would otherwise count as
/// edited the moment it opens, and autosave would rewrite the file
/// for the crime of being looked at. Text-card heights are therefore
/// ignored here; they still land in the file whenever a real edit
/// saves. (Resizing a text card taller is kept in `minHeight`, which
/// is compared, so that edit is not lost.)
pub(crate) fn boards_differ(a: &str, b: &str) -> bool {
    fn normalized(text: &str) -> Option<String> {
        let mut board = parse_canvas(text).ok()?;
        for node in &mut board.nodes {
            if node.kind == model::TEXT {
                node.height = 0;
            }
        }
        Some(serialize_canvas(&board))
    }
    match (normalized(a), normalized(b)) {
        (Some(a), Some(b)) => a != b,
        _ => a != b,
    }
}

/// The file name for a new canvas in a folder whose existing entry names
/// are `taken` (compared case-insensitively, as vaults travel to
/// case-insensitive filesystems): `Untitled.canvas`, then
/// `Untitled 1.canvas`, … — Obsidian's naming.
pub(crate) fn new_canvas_name<'a>(taken: impl IntoIterator<Item = &'a str>) -> String {
    let taken: Vec<String> = taken.into_iter().map(str::to_lowercase).collect();
    let mut n = 0usize;
    loop {
        let name = match n {
            0 => "Untitled.canvas".to_string(),
            n => format!("Untitled {n}.canvas"),
        };
        if !taken.contains(&name.to_lowercase()) {
            return name;
        }
        n += 1;
    }
}

/// Where a file card points: `file` is vault-relative in JSON Canvas, so
/// it resolves under `vault`. Absolute paths pass through (another app
/// may have written one). A relative path that climbs out of the vault
/// with `..` is refused (`None`) rather than followed — a canvas someone
/// shared must not be able to make a double-click open arbitrary files.
pub(crate) fn file_card_target(vault: &Path, file: &str) -> Option<PathBuf> {
    let path = Path::new(file.trim());
    if path.as_os_str().is_empty() {
        return None;
    }
    if path.is_absolute() {
        return Some(path.to_path_buf());
    }
    let mut resolved = vault.to_path_buf();
    for component in path.components() {
        match component {
            Component::Normal(part) => resolved.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return None;
            }
        }
    }
    Some(resolved)
}

/// `path` as a file card stores it: vault-relative with forward slashes
/// when it lives in the vault, absolute otherwise.
pub(crate) fn file_card_value(vault: &Path, path: &Path) -> String {
    match path.strip_prefix(vault) {
        Ok(relative) if !relative.as_os_str().is_empty() => relative
            .components()
            .map(|component| component.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/"),
        _ => path.display().to_string(),
    }
}

/// The cards the toolbar adds, centred on `at` (canvas units). Sizes are
/// Obsidian's defaults: a 250×60 text card grows as it is typed in, a
/// note card is 400×400, a web page 400×400, a group frames 400×300.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CardKind {
    Text,
    File,
    Link,
    Group,
}

pub(crate) fn make_card(kind: CardKind, id: String, at: (i64, i64), file: Option<String>) -> Node {
    let (width, height) = match kind {
        CardKind::Text => (250, 60),
        CardKind::File | CardKind::Link => (400, 400),
        CardKind::Group => (400, 300),
    };
    let mut node = Node {
        id,
        x: at.0 - width / 2,
        y: at.1 - height / 2,
        width,
        height,
        ..Node::default()
    };
    match kind {
        CardKind::Text => {
            node.kind = model::TEXT.into();
            node.text = Some(String::new());
        }
        CardKind::File => {
            node.kind = model::FILE.into();
            node.file = file;
        }
        CardKind::Link => {
            node.kind = model::LINK.into();
            node.url = Some("https://".into());
        }
        CardKind::Group => {
            node.kind = model::GROUP.into();
            node.label = Some("Group".into());
        }
    }
    node
}

/// What a file card shows of a note: its body without frontmatter,
/// capped so a huge note cannot make painting expensive. Pure, so the
/// cap and the frontmatter strip are testable without a window.
pub(crate) fn note_snippet(source: &str) -> String {
    const MAX_CHARS: usize = 1500;
    let body = crate::frontmatter::split(source).1;
    let body = body.trim_start_matches(['\n', '\r']);
    let mut snippet: String = body.chars().take(MAX_CHARS).collect();
    if body.chars().count() > MAX_CHARS {
        snippet.push('…');
    }
    snippet
}

/// The kinds a MindVault canvas paints with: the spec's four, rooted at
/// the vault so image cards and group backgrounds resolve, with the
/// `file` kind replaced by ours — a note card shows the note's text (as
/// Obsidian's does) instead of only its path, images preview, `f2`
/// edits the path, and a double-click is handed to the host
/// (`OpenRequested`) so the app can open the note.
pub(crate) fn kinds(vault: &Path, show_card_names: bool, zoom_threshold: u8) -> Kinds {
    Kinds::new().with_root(vault.to_path_buf()).with(
        model::FILE,
        file_kind(vault.to_path_buf(), show_card_names, zoom_threshold),
    )
}

/// Note snippets by path, keyed also on (length, modified) so an edit
/// saved elsewhere shows up without re-reading every card every frame.
type Snippets = Rc<RefCell<HashMap<PathBuf, (u64, Option<SystemTime>, String)>>>;

fn file_kind(vault: PathBuf, show_card_names: bool, zoom_threshold: u8) -> Kind {
    let snippets: Snippets = Rc::default();
    Kind::new(move |node, look, window, cx| {
        let file = node.file.clone().unwrap_or_default();
        let target = file_card_target(&vault, &file);
        let zoom = look.card.zoom;
        let theme = Theme::of(cx);
        if look.editor.is_none()
            && let Some(image) = target
                .clone()
                .filter(|path| canvas::kind::is_image(&file) && path.is_file())
        {
            return canvas::kind::chrome(canvas::kind::Chrome::Bare, node, zoom, cx)
                .overflow_hidden()
                .child(img(image).size_full().object_fit(gpui::ObjectFit::Contain))
                .into_any_element();
        }
        let title = Path::new(&file)
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or(&file)
            .to_string();
        let content = match look.editor {
            Some(editor) => editor,
            None => {
                let body = target
                    .as_deref()
                    .and_then(|path| snippet(&snippets, path))
                    .unwrap_or_else(|| {
                        if file.is_empty() {
                            "No file chosen — press F2 to set a path".to_string()
                        } else {
                            format!("{file}\n\n(not found in this vault)")
                        }
                    });
                // Show card names + zoom threshold (Settings ->
                // Canvas): name only, or nothing but the card.
                let hide_content = zoom_threshold > 0 && zoom * 100.0 < f32::from(zoom_threshold);
                let mut card = div()
                    .w_full()
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .gap(px(6.0 * zoom));
                if show_card_names || hide_content {
                    card = card.child(
                        div()
                            .text_size(px(12.0 * zoom))
                            .text_color(theme.text_muted)
                            .child(title),
                    );
                }
                if !hide_content {
                    card = card.child(
                        div()
                            .text_size(px(13.0 * zoom))
                            .line_height(px(18.0 * zoom))
                            .text_color(theme.text)
                            .child(body),
                    );
                }
                card.into_any_element()
            }
        };
        look.card
            .render(node, None, Content::Flow(content), window, cx)
    })
    .exportable()
    .edit(
        Field::new(
            |node| node.file.clone().unwrap_or_default(),
            |node, file| node.file = Some(file),
        )
        .with_control(|_| Control::Text),
    )
    .open_in_host()
}

/// The snippet for `path`, from the cache when the file is unchanged.
/// `None` when the file cannot be read as text (missing, binary, …).
fn snippet(cache: &Snippets, path: &Path) -> Option<String> {
    let metadata = std::fs::metadata(path).ok()?;
    let stamp = (metadata.len(), metadata.modified().ok());
    if let Some((len, modified, text)) = cache.borrow().get(path)
        && (*len, *modified) == stamp
    {
        return Some(text.clone());
    }
    let source = std::fs::read_to_string(path).ok()?;
    let text = note_snippet(&source);
    cache
        .borrow_mut()
        .insert(path.to_path_buf(), (stamp.0, stamp.1, text.clone()));
    Some(text)
}

/// One open canvas: the file it edits, the Bezel view painting it, and
/// the save bookkeeping the app's dirty guard and autosave read.
/// `saved_text` is the serialized canvas as last loaded or written —
/// dirtiness is "the board no longer serializes to this", which makes
/// undo-back-to-saved clean again for free and keeps the view's own
/// measured-height adjustments from dirtying a just-opened file.
pub(crate) struct CanvasPane {
    pub(crate) path: PathBuf,
    pub(crate) name: String,
    pub(crate) view: Entity<CanvasView>,
    pub(crate) dirty: bool,
    pub(crate) saved_text: String,
    /// Hash of the file as last loaded or saved by the app; a save
    /// refuses when the disk no longer matches it (external edit).
    pub(crate) disk_hash: Option<u64>,
    /// The two-step discard, as for note tabs: a blocked close arms
    /// this, closing again discards. Any edit disarms it.
    pub(crate) close_guard_armed: bool,
    /// Bumped on every edit so a stale autosave timer can tell it was
    /// superseded (the note autosave's generation, for one board).
    pub(crate) generation: u64,
}

impl CanvasPane {
    /// The board as it would be written now.
    pub(crate) fn current_text(&self, cx: &gpui::App) -> String {
        serialize_canvas(self.view.read(cx).editor().canvas())
    }
}

/// Paint the pane: header (name, dirty dot, add-card toolbar, save,
/// close), the board, and the minimap over its bottom-right corner.
pub(crate) fn render(
    app: &NotesApp,
    theme: &Theme,
    window: &mut Window,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    let Some(pane) = app.canvas_pane() else {
        return div().into_any_element();
    };
    let painter = app.painter();
    let title = if pane.dirty {
        format!("{} •", pane.name)
    } else {
        pane.name.clone()
    };
    let chip = |id: &'static str, label: &'static str| {
        let bg = theme.surface_raised;
        let hover_bg = theme.element_hover;
        let fg = theme.text_muted;
        div()
            .id(id)
            .px(px(theme::layout::space_10()))
            .py(px(theme::layout::space_5()))
            .rounded(px(theme::corner::radius(6.0)))
            .text_size(crate::ui_tokens::TEXT_LABEL)
            .cursor_pointer()
            .bg(bg)
            .text_color(fg)
            .hover(move |s| s.bg(hover_bg))
            .child(label)
    };
    let header = stack::row()
        .flex_none()
        .items_center()
        .gap(px(theme::layout::space_6()))
        .px(px(theme::layout::space_12()))
        .py(px(theme::layout::space_8()))
        .border_b_1()
        .border_color(theme.border_faint)
        .child(
            div()
                .text_size(crate::ui_tokens::TEXT_BODY)
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(theme.text)
                .child(title),
        )
        .child(chip("canvas-add-text", "Text card").on_click(
            cx.listener(|this, _, window, cx| this.canvas_add_card(CardKind::Text, window, cx)),
        ))
        .child(chip("canvas-add-file", "Note card").on_click(
            cx.listener(|this, _, window, cx| this.canvas_add_card(CardKind::File, window, cx)),
        ))
        .child(chip("canvas-add-link", "Link card").on_click(
            cx.listener(|this, _, window, cx| this.canvas_add_card(CardKind::Link, window, cx)),
        ))
        .child(chip("canvas-add-group", "Group").on_click(
            cx.listener(|this, _, window, cx| this.canvas_add_card(CardKind::Group, window, cx)),
        ))
        .child(
            chip("canvas-delete", "Delete")
                .on_click(cx.listener(|this, _, _, cx| this.canvas_delete_selected(cx))),
        )
        .child(shell::spacer())
        .child(
            chip("canvas-fit", "Fit").on_click(cx.listener(|this, _, _, cx| this.canvas_fit(cx))),
        )
        .child(
            chip("canvas-save", "Save").on_click(cx.listener(|this, _, _, cx| {
                this.canvas_save_now(cx);
            })),
        )
        .child(
            shell::icon(theme, painter, "canvas-close", glyph::X, false)
                .id("canvas-close")
                .tooltip(|window: &mut Window, cx| Tooltip::text("Close canvas", window, cx))
                .on_click(cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.canvas_close(cx);
                })),
        );
    let view = pane.view.clone();
    let minimap = canvas::minimap(&view, cx);
    let body = div()
        .relative()
        .flex_1()
        .min_h_0()
        .child(view)
        .child(
            div()
                .absolute()
                .right(px(theme::layout::space_12()))
                .bottom(px(theme::layout::space_12()))
                .w(px(theme::layout::WIDTH_180))
                .h(px(theme::layout::HEIGHT_120))
                .rounded(px(theme::corner::radius(8.0)))
                .border_1()
                .border_color(theme.border_faint)
                .bg(theme.sidebar_bg())
                .child(minimap),
        )
        .children(app.canvas_menu_element(window, cx));
    let footer = div()
        .flex_none()
        .px(px(theme::layout::space_12()))
        .py(px(theme::layout::space_6()))
        .border_t_1()
        .border_color(theme.border_faint)
        .child(shell::text(
            theme::TextStyle::Callout,
            theme.text_muted,
            "Drag to pan · scroll to zoom · double-click empty space for a card · drag a card's edge to connect · double-click a note card to open it",
        ));
    shell::page(theme)
        .child(header)
        .child(body)
        .child(footer)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    const OBSIDIAN: &str = r##"{
	"nodes":[
		{"id":"a1","type":"text","text":"# Hello\n\nA **card**.","x":-100,"y":-50,"width":250,"height":60,"color":"4"},
		{"id":"b2","type":"file","file":"Notes/Welcome.md","x":300,"y":-200,"width":400,"height":400},
		{"id":"c3","type":"link","url":"https://obsidian.md","x":300,"y":300,"width":400,"height":400},
		{"id":"d4","type":"group","label":"Ideas","x":-400,"y":-400,"width":900,"height":900,"color":"#ff0000"}
	],
	"edges":[
		{"id":"e5","fromNode":"a1","fromSide":"right","toNode":"b2","toSide":"left","label":"see","color":"2"}
	]
}"##;

    #[test]
    fn obsidian_canvas_round_trips() -> Result<(), String> {
        let canvas = parse_canvas(OBSIDIAN)?;
        assert_eq!(canvas.nodes.len(), 4);
        assert_eq!(canvas.edges.len(), 1);
        let written = serialize_canvas(&canvas);
        // No Bezel-only version stamp reaches the vault.
        assert!(!written.contains("\"version\""), "{written}");
        let reread = parse_canvas(&written)?;
        assert_eq!(serialize_canvas(&reread), written);
        // Fields survive: colour, label, file path, edge label.
        let text = reread.node("a1").ok_or("text node lost")?;
        assert_eq!(text.color.as_deref(), Some("4"));
        assert_eq!(
            reread.node("b2").and_then(|n| n.file.as_deref()),
            Some("Notes/Welcome.md")
        );
        assert_eq!(
            reread.node("d4").and_then(|n| n.label.as_deref()),
            Some("Ideas")
        );
        assert_eq!(
            reread.edge("e5").and_then(|e| e.label.as_deref()),
            Some("see")
        );
        Ok(())
    }

    #[test]
    fn unknown_fields_survive_a_save() -> Result<(), String> {
        let canvas = parse_canvas(
            r#"{"nodes":[{"id":"x","type":"text","text":"hi","x":0,"y":0,"width":10,"height":10,"futureField":{"a":1}}],"edges":[],"futureTop":true}"#,
        )?;
        let written = serialize_canvas(&canvas);
        assert!(written.contains("futureField"), "{written}");
        assert!(written.contains("futureTop"), "{written}");
        Ok(())
    }

    #[test]
    fn empty_file_is_an_empty_canvas_and_garbage_is_refused() -> Result<(), String> {
        assert!(parse_canvas("")?.nodes.is_empty());
        assert!(parse_canvas("  \n")?.nodes.is_empty());
        assert!(parse_canvas("{}")?.nodes.is_empty());
        assert!(parse_canvas("not json").is_err());
        assert!(parse_canvas(r#"{"nodes":42}"#).is_err());
        Ok(())
    }

    #[test]
    fn measured_text_heights_do_not_dirty_a_board() -> Result<(), String> {
        let opened = serialize_canvas(&parse_canvas(OBSIDIAN)?);
        let mut board = parse_canvas(OBSIDIAN)?;
        for node in &mut board.nodes {
            if node.kind == "text" {
                node.height = 164;
            }
        }
        assert!(!boards_differ(&serialize_canvas(&board), &opened));
        board.nodes[0].x += 10;
        assert!(boards_differ(&serialize_canvas(&board), &opened));
        Ok(())
    }

    #[test]
    fn new_canvas_names_skip_taken_ones() {
        assert_eq!(new_canvas_name([] as [&str; 0]), "Untitled.canvas");
        assert_eq!(
            new_canvas_name(["Untitled.canvas", "note.md"]),
            "Untitled 1.canvas"
        );
        // Case-insensitive, and gaps are filled in order.
        assert_eq!(
            new_canvas_name(["untitled.canvas", "Untitled 2.canvas"]),
            "Untitled 1.canvas"
        );
    }

    #[test]
    fn file_cards_resolve_inside_the_vault_only() {
        let vault = Path::new("/vault");
        assert_eq!(
            file_card_target(vault, "Notes/Welcome.md"),
            Some(PathBuf::from("/vault/Notes/Welcome.md"))
        );
        assert_eq!(file_card_target(vault, "../secret.md"), None);
        assert_eq!(file_card_target(vault, "Notes/../../secret.md"), None);
        assert_eq!(file_card_target(vault, ""), None);
        assert_eq!(
            file_card_target(vault, "/elsewhere/note.md"),
            Some(PathBuf::from("/elsewhere/note.md"))
        );
        assert_eq!(
            file_card_value(vault, Path::new("/vault/Notes/Welcome.md")),
            "Notes/Welcome.md"
        );
        assert_eq!(
            file_card_value(vault, Path::new("/elsewhere/note.md")),
            "/elsewhere/note.md"
        );
    }

    #[test]
    fn cards_are_centred_and_typed() {
        let text = make_card(CardKind::Text, "t".into(), (100, 100), None);
        assert_eq!(text.kind, "text");
        assert_eq!(
            (text.x, text.y, text.width, text.height),
            (-25, 70, 250, 60)
        );
        let file = make_card(
            CardKind::File,
            "f".into(),
            (0, 0),
            Some("Welcome.md".into()),
        );
        assert_eq!(file.kind, "file");
        assert_eq!(file.file.as_deref(), Some("Welcome.md"));
        let group = make_card(CardKind::Group, "g".into(), (0, 0), None);
        assert_eq!(group.kind, "group");
        assert_eq!(group.label.as_deref(), Some("Group"));
    }

    #[test]
    fn snippet_strips_frontmatter_and_caps() {
        assert_eq!(
            note_snippet("---\ntitle: Hi\n---\n\nBody text\n"),
            "Body text\n"
        );
        let long = "x".repeat(5000);
        let snippet = note_snippet(&long);
        assert_eq!(snippet.chars().count(), 1501);
        assert!(snippet.ends_with('…'));
    }

    #[test]
    fn canvas_extension_is_case_insensitive() {
        assert!(is_canvas_path(Path::new("Board.canvas")));
        assert!(is_canvas_path(Path::new("Board.CANVAS")));
        assert!(!is_canvas_path(Path::new("Board.md")));
        assert!(!is_canvas_path(Path::new("canvas")));
    }
}
