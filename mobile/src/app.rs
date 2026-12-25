//! Phone-first GPUI shell: single column + bottom nav on phones, list/note
//! split at >=700pt, drawer for folders, long-press note menus, edge
//! swipe-back, pinch zoom in the reading view, IME-aware bottom inset.
//!
//! Scrolling (with platform momentum) is gpui's `overflow_y_scroll` fed by
//! gpui-mobile's touch translation; text arrives through gpui-mobile's
//! software-keyboard callback as committed fragments.

use crate::layout::{
    APP_BAR_HEIGHT, BOTTOM_NAV_HEIGHT, EdgeSwipe, Insets, LIST_PANE_WIDTH, LONG_PRESS_MS,
    LayoutMode, MIN_TARGET, body_font_size, bottom_obstruction, is_long_press, layout_mode,
    pinch_zoom,
};
use crate::markdown_view::{RenderBlock, Span, plain, render_blocks};
use crate::sync::{SyncController, SyncEffect};
use crate::text_buffer::TextBuffer;
use crate::vault::{NoteMeta, Vault};
use gpui::{
    Animation, AnimationExt, Context, Div, FocusHandle, FontWeight, KeyDownEvent, LongPressEvent,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PinchEvent, Svg, TouchPhase, Window,
    canvas, div, prelude::*, px, rgb, svg,
};
use gpui_kit_material_color::dynamic::SeedScheme;
use gpui_kit_material_color::{Color, ColorRole};
use std::cell::RefCell;
use std::path::PathBuf;
use std::time::{Duration, Instant};

thread_local! {
    /// Committed IME fragments waiting for the next frame.
    static PENDING_TEXT: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

fn install_keyboard_callback() {
    gpui_mobile::set_text_input_callback(Some(Box::new(|text: &str| {
        PENDING_TEXT.with(|pending| pending.borrow_mut().push(text.to_string()));
    })));
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Notes,
    Search,
    Capture,
    Settings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Field {
    Search,
    Editor,
    CaptureTitle,
    CaptureBody,
    SyncAddr,
    SyncCode,
}

struct Press {
    rel: PathBuf,
    at: Instant,
    x: f32,
    y: f32,
    moved: f32,
    long_fired: bool,
}

/// Material 3 color roles, generated from a seed color with
/// gpui-kit-material's dynamic-color engine (HCT / tonal spot).
#[derive(Clone, Copy)]
#[allow(dead_code)] // full role set kept for components; some roles unused per screen
struct Palette {
    bg: u32,
    surface: u32,
    surface_low: u32,
    surface_container: u32,
    surface_high: u32,
    surface_highest: u32,
    text: u32,
    subtext: u32,
    accent: u32,
    on_accent: u32,
    accent_bg: u32,
    on_accent_bg: u32,
    secondary_bg: u32,
    on_secondary_bg: u32,
    tertiary_bg: u32,
    on_tertiary_bg: u32,
    inverse_surface: u32,
    inverse_on: u32,
    inverse_accent: u32,
    danger: u32,
    border: u32,
}

/// Default seed: clay orange sampled #da7757. The default palette is hand-tuned
/// (near-black neutral dark / neutral light; surfaces monochrome, no warm tint, grouped cards, muted
/// gray secondary text, orange used sparingly); other seeds still
/// generate a full Material You scheme in Settings.
const DEFAULT_SEED: u32 = 0xda7757;
const SEED_CHOICES: [(&str, u32); 7] = [
    ("Clay", 0xda7757),
    ("Violet", 0x6750a4),
    ("Blue", 0x1a56db),
    ("Teal", 0x0e7c86),
    ("Green", 0x2e7d32),
    ("Amber", 0xb26a00),
    ("Pink", 0xc2185b),
];

fn palette(seed: u32, dark: bool) -> Palette {
    if seed == DEFAULT_SEED {
        return if dark {
            Palette {
                bg: 0x0b0b0b,
                surface: 0x1f1f1f,
                surface_low: 0x111111,
                surface_container: 0x191919,
                surface_high: 0x2f2f2f,
                surface_highest: 0x303030,
                text: 0xf5f5f5,
                subtext: 0x9c9c9c,
                accent: 0xda7757,
                on_accent: 0xffffff,
                accent_bg: 0x3d2a22,
                on_accent_bg: 0xf0c4ae,
                secondary_bg: 0x2b2b2b,
                on_secondary_bg: 0xf5f5f5,
                tertiary_bg: 0x262626,
                on_tertiary_bg: 0xc9c9c9,
                inverse_surface: 0xf5f5f5,
                inverse_on: 0x1f1e1d,
                inverse_accent: 0xc15f3c,
                danger: 0xe5484d,
                border: 0x2a2a2a,
            }
        } else {
            Palette {
                bg: 0xfafafa,
                surface: 0xffffff,
                surface_low: 0xf5f5f5,
                surface_container: 0xf0f0f0,
                surface_high: 0xe8e8e8,
                surface_highest: 0xdedede,
                text: 0x1f1f1f,
                subtext: 0x6b6b6b,
                accent: 0xc15f3c,
                on_accent: 0xffffff,
                accent_bg: 0xf3ddd2,
                on_accent_bg: 0x7a3a22,
                secondary_bg: 0xe8e8e8,
                on_secondary_bg: 0x1f1f1f,
                tertiary_bg: 0xececec,
                on_tertiary_bg: 0x444444,
                inverse_surface: 0x1f1f1f,
                inverse_on: 0xfafafa,
                inverse_accent: 0xda7757,
                danger: 0xc62f3b,
                border: 0xe0e0e0,
            }
        };
    }
    let scheme = SeedScheme::new(seed).dark(dark).scheme();
    let role = |r: ColorRole| scheme.get(r).to_argb() & 0xff_ffff;
    Palette {
        bg: role(ColorRole::SURFACE),
        surface: role(ColorRole::SURFACE_CONTAINER_LOW),
        surface_low: role(ColorRole::SURFACE_CONTAINER_LOWEST),
        surface_container: role(ColorRole::SURFACE_CONTAINER),
        surface_high: role(ColorRole::SURFACE_CONTAINER_HIGH),
        surface_highest: role(ColorRole::SURFACE_CONTAINER_HIGHEST),
        text: role(ColorRole::ON_SURFACE),
        subtext: role(ColorRole::ON_SURFACE_VARIANT),
        accent: role(ColorRole::PRIMARY),
        on_accent: role(ColorRole::ON_PRIMARY),
        accent_bg: role(ColorRole::PRIMARY_CONTAINER),
        on_accent_bg: role(ColorRole::ON_PRIMARY_CONTAINER),
        secondary_bg: role(ColorRole::SECONDARY_CONTAINER),
        on_secondary_bg: role(ColorRole::ON_SECONDARY_CONTAINER),
        tertiary_bg: role(ColorRole::TERTIARY_CONTAINER),
        on_tertiary_bg: role(ColorRole::ON_TERTIARY_CONTAINER),
        inverse_surface: role(ColorRole::INVERSE_SURFACE),
        inverse_on: role(ColorRole::INVERSE_ON_SURFACE),
        inverse_accent: role(ColorRole::INVERSE_PRIMARY),
        danger: role(ColorRole::ERROR),
        border: role(ColorRole::OUTLINE_VARIANT),
    }
}

/// M3 state layer: `on` color blended over `base` at the state opacity
/// (hover 8%, focus/pressed 10-12%), via the kit's own blend.
fn state_layer(base: u32, on: u32, alpha: f32) -> u32 {
    Color::hex(base).blend(Color::hex(on), alpha).to_argb() & 0xff_ffff
}

pub struct MindVaultApp {
    vault: Vault,
    tab: Tab,
    folder: Option<String>,
    drawer_open: bool,
    selected: Option<PathBuf>,
    editing: bool,
    editor: TextBuffer,
    search: TextBuffer,
    capture_title: TextBuffer,
    capture_body: TextBuffer,
    focus: Option<Field>,
    menu_for: Option<PathBuf>,
    menu_guard_armed: bool,
    zoom: f32,
    status: String,
    dark: bool,
    seed: u32,
    press: Option<Press>,
    swipe: EdgeSwipe,
    history: Vec<PathBuf>,
    hist_idx: usize,
    right_drawer: bool,
    sheet: bool,
    palette_open: bool,
    pull_start: Option<(f32, f32)>,
    root_focus: Option<FocusHandle>,
    chrome: Option<(bool, u32)>,
    sync: SyncController,
    sync_addr: TextBuffer,
    sync_code: TextBuffer,
    sync_tick_started: bool,
}

impl MindVaultApp {
    pub fn new(vault: Vault) -> Self {
        install_keyboard_callback();
        let mut sync = SyncController::new(vault.root().to_path_buf());
        let sync_addr = TextBuffer::new(sync.config.peer_addr.clone());
        // Resume LAN sync in the background if it was left enabled+paired.
        sync.start();
        Self {
            vault,
            tab: Tab::Notes,
            folder: None,
            drawer_open: false,
            selected: None,
            editing: false,
            editor: TextBuffer::default(),
            search: TextBuffer::default(),
            capture_title: TextBuffer::default(),
            capture_body: TextBuffer::default(),
            focus: None,
            menu_for: None,
            menu_guard_armed: false,
            zoom: 1.0,
            status: String::new(),
            dark: true,
            seed: DEFAULT_SEED,
            press: None,
            swipe: EdgeSwipe::default(),
            history: Vec::new(),
            hist_idx: 0,
            right_drawer: false,
            sheet: false,
            palette_open: false,
            pull_start: None,
            root_focus: None,
            chrome: None,
            sync,
            sync_addr,
            sync_code: TextBuffer::default(),
            sync_tick_started: false,
        }
    }

    fn drain_pending_text(&mut self) {
        let fragments: Vec<String> =
            PENDING_TEXT.with(|pending| pending.borrow_mut().drain(..).collect());
        if fragments.is_empty() {
            return;
        }
        let Some(field) = self.focus else { return };
        let mut changed = false;
        for fragment in &fragments {
            // Single-line fields: Enter dismisses instead of inserting.
            if fragment == "\r"
                && matches!(
                    field,
                    Field::Search | Field::CaptureTitle | Field::SyncAddr | Field::SyncCode
                )
            {
                self.unfocus();
                continue;
            }
            changed |= match field {
                Field::Search => self.search.apply_fragment(fragment),
                Field::Editor => self.editor.apply_fragment(fragment),
                Field::CaptureTitle => self.capture_title.apply_fragment(fragment),
                Field::CaptureBody => self.capture_body.apply_fragment(fragment),
                Field::SyncAddr => self.sync_addr.apply_fragment(fragment),
                Field::SyncCode => self.sync_code.apply_fragment(fragment),
            };
        }
        if changed && field == Field::Editor {
            self.save_editor();
        }
    }

    fn save_editor(&mut self) {
        if let Some(rel) = self.selected.clone() {
            match self.vault.write_note(&rel, &self.editor.text) {
                Ok(()) => self.status = "Saved".into(),
                Err(err) => self.status = format!("Save failed: {err}"),
            }
        }
    }

    /// Apply LAN-sync worker events. The note list re-reads the vault on
    /// every render, so list refresh is just the re-render this triggers;
    /// the open note needs an explicit buffer reload.
    fn drain_sync(&mut self) {
        for effect in self.sync.drain() {
            match effect {
                SyncEffect::RemoteChanged(path) => {
                    if self.selected_rel_posix().as_deref() == Some(path.as_str()) {
                        self.reload_open_note();
                    }
                }
                SyncEffect::RemoteDeleted(path) => {
                    if self.selected_rel_posix().as_deref() == Some(path.as_str()) {
                        self.selected = None;
                        self.editing = false;
                        self.unfocus();
                        self.status = format!("Deleted on sync peer: {path}");
                    }
                }
                SyncEffect::Conflict { path, copy } => {
                    if self.selected_rel_posix().as_deref() == Some(path.as_str()) {
                        self.reload_open_note();
                    }
                    self.status = format!("Sync conflict in {path} — copy saved as {copy}");
                }
                SyncEffect::Snackbar(message) => self.status = message,
            }
        }
    }

    fn selected_rel_posix(&self) -> Option<String> {
        self.selected
            .as_ref()
            .map(|rel| rel.to_string_lossy().replace('\\', "/"))
    }

    /// Reload the open note from disk after a remote change, keeping the
    /// caret where it was (clamped to the new text, on a char boundary).
    /// Local edits save on every keystroke, so the buffer being replaced
    /// is not holding unsaved work.
    fn reload_open_note(&mut self) {
        let Some(rel) = self.selected.clone() else {
            return;
        };
        if let Ok(body) = self.vault.read(&rel) {
            if body != self.editor.text {
                let cursor = self.editor.cursor.min(body.len());
                self.editor.text = body;
                let mut cursor = cursor;
                while cursor > 0 && !self.editor.text.is_char_boundary(cursor) {
                    cursor -= 1;
                }
                self.editor.cursor = cursor;
            }
        }
    }

    fn focus_field(&mut self, field: Field) {
        self.focus = Some(field);
        install_keyboard_callback();
        gpui_mobile::show_keyboard();
    }

    fn unfocus(&mut self) {
        self.focus = None;
        gpui_mobile::hide_keyboard();
    }

    fn open_note(&mut self, rel: PathBuf) {
        self.open_note_hist(rel, true);
    }

    fn open_note_hist(&mut self, rel: PathBuf, push: bool) {
        match self.vault.read(&rel) {
            Ok(body) => {
                self.editor = TextBuffer::new(body);
                if push {
                    self.history
                        .truncate(self.hist_idx + usize::from(!self.history.is_empty()));
                    if self.history.last() != Some(&rel) {
                        self.history.push(rel.clone());
                    }
                    self.hist_idx = self.history.len() - 1;
                }
                self.selected = Some(rel);
                self.editing = false;
                self.menu_for = None;
                self.palette_open = false;
                self.sheet = false;
                self.status.clear();
            }
            Err(err) => self.status = format!("Could not open note: {err}"),
        }
    }

    fn can_back(&self) -> bool {
        self.editing || self.selected.is_some()
    }

    fn can_forward(&self) -> bool {
        !self.history.is_empty() && self.hist_idx + 1 < self.history.len()
    }

    fn forward(&mut self) {
        if self.can_forward() {
            self.hist_idx += 1;
            let rel = self.history[self.hist_idx].clone();
            self.open_note_hist(rel, false);
        }
    }

    fn back(&mut self) {
        if self.editing {
            self.save_editor();
            self.editing = false;
            self.unfocus();
        } else if self.hist_idx > 0 && self.selected.is_some() {
            self.hist_idx -= 1;
            let rel = self.history[self.hist_idx].clone();
            self.open_note_hist(rel, false);
        } else {
            self.selected = None;
            self.menu_for = None;
        }
    }

    fn visible_notes(&self) -> Vec<NoteMeta> {
        let notes = if self.tab == Tab::Search {
            self.vault.search(&self.search.text)
        } else {
            self.vault.notes()
        };
        match &self.folder {
            Some(folder) if self.tab == Tab::Notes => {
                notes.into_iter().filter(|n| &n.folder == folder).collect()
            }
            _ => notes,
        }
    }

    fn safe_area(&self) -> Insets {
        #[cfg(target_os = "android")]
        {
            if let Some(platform) = gpui_mobile::android::jni::platform() {
                if let Some(win) = platform.primary_window() {
                    let i = win.safe_area_insets_logical();
                    return Insets {
                        top: i.top,
                        bottom: i.bottom,
                        left: i.left,
                        right: i.right,
                    };
                }
            }
            Insets::default()
        }
        #[cfg(not(target_os = "android"))]
        {
            let (top, bottom, left, right) = gpui_mobile::safe_area_insets();
            Insets {
                top,
                bottom,
                left,
                right,
            }
        }
    }
}

// ── small building blocks ────────────────────────────────────────────────────

/// Real vector icons: Lucide-style 24x24 stroke paths drawn as SVG, tinted
/// per call site. No icon font, so nothing can render as tofu.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Icon {
    Menu,
    Search,
    Plus,
    Settings,
    ChevronLeft,
    ChevronRight,
    Notebook,
    SquarePen,
    Folder,
    File,
    Trash,
    Pencil,
    BookOpen,
    Dots,
    PanelRight,
    X,
    Check,
    Sun,
    Moon,
    Bold,
    Italic,
    Strike,
    Code,
    Heading,
    List,
    ListChecks,
    Quote,
    Link,
    Layers,
    Vault,
    Wifi,
}

fn icon_paths(icon: Icon) -> &'static str {
    match icon {
        Icon::Menu => "<path d='M4 6h16M4 12h16M4 18h16'/>",
        Icon::Search => "<circle cx='11' cy='11' r='7'/><path d='m21 21-4.3-4.3'/>",
        Icon::Plus => "<path d='M12 5v14M5 12h14'/>",
        Icon::Settings => {
            "<circle cx='12' cy='12' r='3'/><path d='M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 1 1-4 0v-.09A1.65 1.65 0 0 0 9 19.4a1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 1 1 0-4h.09A1.65 1.65 0 0 0 4.6 9a1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06a1.65 1.65 0 0 0 1.82.33H9a1.65 1.65 0 0 0 1-1.51V3a2 2 0 1 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82V9a1.65 1.65 0 0 0 1.51 1H21a2 2 0 1 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1z'/>"
        }
        Icon::ChevronLeft => "<path d='m15 18-6-6 6-6'/>",
        Icon::ChevronRight => "<path d='m9 18 6-6-6-6'/>",
        Icon::Notebook => {
            "<path d='M2 6a2 2 0 0 1 2-2h16a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2z'/><path d='M2 10h20'/><path d='M6 2v20'/>"
        }
        Icon::SquarePen => {
            "<path d='M12 20h9'/><path d='M16.5 3.5a2.1 2.1 0 0 1 3 3L7 19l-4 1 1-4Z'/>"
        }
        Icon::Folder => {
            "<path d='M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z'/>"
        }
        Icon::File => {
            "<path d='M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7Z'/><path d='M14 2v4a2 2 0 0 0 2 2h4'/><path d='M10 13H8M16 17H8M16 13h-2'/>"
        }
        Icon::Trash => {
            "<path d='M3 6h18'/><path d='M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6'/><path d='M8 6V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2'/>"
        }
        Icon::Pencil => "<path d='M17 3a2.85 2.83 0 1 1 4 4L7.5 20.5 2 22l1.5-5.5Z'/>",
        Icon::BookOpen => {
            "<path d='M2 3h6a4 4 0 0 1 4 4v14a3 3 0 0 0-3-3H2z'/><path d='M22 3h-6a4 4 0 0 0-4 4v14a3 3 0 0 1 3-3h7z'/>"
        }
        Icon::Dots => {
            "<circle cx='12' cy='5' r='1'/><circle cx='12' cy='12' r='1'/><circle cx='12' cy='19' r='1'/>"
        }
        Icon::PanelRight => "<rect x='3' y='3' width='18' height='18' rx='2'/><path d='M15 3v18'/>",
        Icon::X => "<path d='M18 6 6 18M6 6l12 12'/>",
        Icon::Check => "<path d='M20 6 9 17l-5-5'/>",
        Icon::Sun => {
            "<circle cx='12' cy='12' r='4'/><path d='M12 2v2M12 20v2M4.93 4.93l1.41 1.41M17.66 17.66l1.41 1.41M2 12h2M20 12h2M6.34 17.66l-1.41 1.41M19.07 4.93l-1.41 1.41'/>"
        }
        Icon::Moon => "<path d='M12 3a6 6 0 0 0 9 9 9 9 0 1 1-9-9Z'/>",
        Icon::Bold => {
            "<path d='M6 12h9a4 4 0 0 0 0-8H6v8z'/><path d='M6 12h10a4 4 0 0 1 0 8H6v-8z'/>"
        }
        Icon::Italic => "<path d='M19 4h-9M14 20H5M15 4 9 20'/>",
        Icon::Strike => {
            "<path d='M16 4H9a3 3 0 0 0-2.83 4'/><path d='M14 12a4 4 0 0 1 0 8H6'/><path d='M4 12h16'/>"
        }
        Icon::Code => "<path d='m16 18 6-6-6-6M8 6l-6 6 6 6'/>",
        Icon::Heading => "<path d='M4 12h8M4 18V6M12 18V6M17 12l3-3v9'/>",
        Icon::List => "<path d='M8 6h13M8 12h13M8 18h13M3.5 6h.01M3.5 12h.01M3.5 18h.01'/>",
        Icon::ListChecks => "<path d='m3 17 2 2 4-4M3 7l2 2 4-4M13 6h8M13 12h8M13 18h8'/>",
        Icon::Quote => {
            "<path d='M3 21c3 0 7-1 7-8V5c0-1.25-.76-2-2-2H4c-1.25 0-2 .75-2 2v6c0 1.25.75 2 2 2 1 0 1 0 1 1v1c0 1-1 2-2 2s-1 .008-1 1.031V20c0 1 0 1 1 1z'/><path d='M15 21c3 0 7-1 7-8V5c0-1.25-.76-2-2-2h-4c-1.25 0-2 .75-2 2v6c0 1.25.75 2 2 2h.75c0 2.25.25 4-2.75 4v3c0 1 0 1 1 1z'/>"
        }
        Icon::Link => {
            "<path d='M10 13a5 5 0 0 0 7.54.54l3-3a5 5 0 0 0-7.07-7.07l-1.72 1.71'/><path d='M14 11a5 5 0 0 0-7.54-.54l-3 3a5 5 0 0 0 7.07 7.07l1.71-1.71'/>"
        }
        Icon::Layers => {
            "<path d='m12.83 2.18a2 2 0 0 0-1.66 0L2.6 6.08a1 1 0 0 0 0 1.83l8.58 3.91a2 2 0 0 0 1.66 0l8.58-3.9a1 1 0 0 0 0-1.83Z'/><path d='m22 17.65-9.17 4.16a2 2 0 0 1-1.66 0L2 17.65'/><path d='m22 12.65-9.17 4.16a2 2 0 0 1-1.66 0L2 12.65'/>"
        }
        Icon::Vault => {
            "<rect x='3' y='3' width='18' height='18' rx='2'/><circle cx='12' cy='12' r='3'/><path d='M12 9V7M12 17v-2M9 12H7M17 12h-2'/>"
        }
        Icon::Wifi => {
            "<path d='M2 8.82a15 15 0 0 1 20 0'/><path d='M5 13a10 10 0 0 1 14 0'/><path d='M8.5 16.5a5 5 0 0 1 7 0'/><path d='M12 20h.01'/>"
        }
    }
}

fn icon(icon: Icon, color: u32, size: f32) -> Svg {
    let doc = format!(
        "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 24 24' fill='none' \
         stroke='#{color:06x}' stroke-width='2' stroke-linecap='round' \
         stroke-linejoin='round'>{}</svg>",
        icon_paths(icon)
    );
    svg()
        .data(doc.as_bytes())
        .size(px(size))
        .flex_none()
        .text_color(rgb(color))
}

/// Icon-only 44pt circular button on a charcoal disc (top-bar style).
fn icon_btn(
    ic: Icon,
    color: u32,
    p: Palette,
    listener: impl Fn(&MouseDownEvent, &mut Window, &mut gpui::App) + 'static,
) -> Div {
    div()
        .flex()
        .items_center()
        .justify_center()
        .size(px(MIN_TARGET))
        .flex_none()
        .rounded_full()
        .bg(rgb(p.surface_high))
        .child(icon(ic, color, 22.0))
        .on_mouse_down(MouseButton::Left, listener)
}

/// Icon-only 44pt button with no background (bottom bar / toolbar:
/// icons only, selection shown by a pill behind the selected item).
fn icon_btn_plain(
    ic: Icon,
    color: u32,
    listener: impl Fn(&MouseDownEvent, &mut Window, &mut gpui::App) + 'static,
) -> Div {
    div()
        .flex()
        .items_center()
        .justify_center()
        .size(px(MIN_TARGET))
        .flex_none()
        .rounded_full()
        .child(icon(ic, color, 22.0))
        .on_mouse_down(MouseButton::Left, listener)
}

/// Full-width row: icon + label (+ optional trailing), sheet/drawer style.
fn row_btn(
    ic: Icon,
    label: impl Into<String>,
    p: Palette,
    danger: bool,
    listener: impl Fn(&MouseDownEvent, &mut Window, &mut gpui::App) + 'static,
) -> Div {
    let color = if danger { p.danger } else { p.text };
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap_3()
        .w_full()
        .min_w_0()
        .min_h(px(48.0))
        .px_3()
        .rounded_lg()
        .text_color(rgb(color))
        .child(icon(ic, if danger { p.danger } else { p.subtext }, 20.0))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(15.0))
                .child(label.into()),
        )
        .on_mouse_down(MouseButton::Left, listener)
}

/// M3 switch: track + thumb (check when on). Tap handling is the caller's.
fn m3_switch(on: bool, p: Palette) -> Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .w(px(52.0))
        .h(px(32.0))
        .flex_none()
        .rounded_full()
        .px(px(2.0))
        .bg(rgb(if on { p.accent } else { p.surface_highest }))
        .border_2()
        .border_color(rgb(if on { p.accent } else { p.border }))
        .when(on, |d| d.justify_end())
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .size(px(if on { 24.0 } else { 16.0 }))
                .rounded_full()
                .bg(rgb(if on { p.on_accent } else { p.subtext }))
                .when(on, |d| d.child(icon(Icon::Check, p.accent, 16.0))),
        )
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BtnStyle {
    Filled,
    Tonal,
    Outlined,
}

/// M3 button (filled / tonal / outlined), 44pt min height.
fn sync_button(
    label: impl Into<String>,
    style: BtnStyle,
    p: Palette,
    listener: impl Fn(&MouseDownEvent, &mut Window, &mut gpui::App) + 'static,
) -> Div {
    let mut d = div()
        .flex()
        .flex_row()
        .items_center()
        .justify_center()
        .min_h(px(MIN_TARGET))
        .px_4()
        .rounded_full()
        .text_size(px(14.0))
        .font_weight(FontWeight::SEMIBOLD)
        .child(label.into());
    d = match style {
        BtnStyle::Filled => d.bg(rgb(p.accent)).text_color(rgb(p.on_accent)),
        BtnStyle::Tonal => d.bg(rgb(p.secondary_bg)).text_color(rgb(p.on_secondary_bg)),
        BtnStyle::Outlined => d
            .border_1()
            .border_color(rgb(p.border))
            .text_color(rgb(p.text)),
    };
    d.on_mouse_down(MouseButton::Left, listener)
}

/// M3 filled text field (capture-field style): surface fill, accent
/// underline while focused, placeholder in subtext.
fn sync_field(
    value: String,
    placeholder: &str,
    focused: bool,
    mono: bool,
    p: Palette,
    listener: impl Fn(&MouseDownEvent, &mut Window, &mut gpui::App) + 'static,
) -> Div {
    let empty = value.is_empty();
    div()
        .min_h(px(MIN_TARGET))
        .w_full()
        .min_w_0()
        .flex()
        .items_center()
        .rounded_t(px(12.0))
        .bg(rgb(p.surface_high))
        .border_b_2()
        .border_color(rgb(if focused { p.accent } else { p.border }))
        .px_4()
        .text_size(px(15.0))
        .when(mono, |d| d.font_family("monospace"))
        .when(empty && !focused, |d| d.text_color(rgb(p.subtext)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .child(if empty && !focused {
                    placeholder.to_string()
                } else {
                    value
                }),
        )
        .on_mouse_down(MouseButton::Left, listener)
}

fn span_div(span: &Span, p: Palette, size: f32) -> Div {
    let mut d = div().text_size(px(size)).child(span.text.clone());
    if span.bold {
        d = d.font_weight(FontWeight::BOLD);
    }
    if span.italic {
        d = d.italic();
    }
    if span.strike {
        d = d.line_through();
    }
    if span.code {
        d = d
            .font_family("monospace")
            .bg(rgb(p.surface_high))
            .rounded_sm()
            .px_1();
    }
    if span.link.is_some() {
        d = d.text_color(rgb(p.accent)).underline();
    }
    d
}

/// Inline spans as a wrapping row of words (a whole-span child cannot wrap
/// inside flex, which is what pushed paragraphs off the right edge).
fn inline(spans: &[Span], p: Palette, size: f32, cx: &mut Context<MindVaultApp>) -> Div {
    let mut row = div()
        .flex()
        .flex_row()
        .flex_wrap()
        .items_baseline()
        .w_full()
        .min_w_0();
    for span in spans {
        for (i, word) in span.text.split_inclusive(' ').enumerate() {
            let _ = i;
            let mut word_span = span.clone();
            word_span.text = word.to_string();
            let mut d = span_div(&word_span, p, size);
            if let Some(url) = span.link.clone() {
                d = d.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _ev, _window, cx| {
                        if url.starts_with("http://") || url.starts_with("https://") {
                            if let Err(err) = gpui_mobile::packages::url_launcher::launch_url(&url)
                            {
                                this.status = format!("Could not open link: {err}");
                            }
                        } else {
                            this.status = format!("Link not opened on mobile yet: {url}");
                        }
                        cx.notify();
                    }),
                );
            }
            row = row.child(d);
        }
    }
    row
}

impl MindVaultApp {
    fn render_note_list(&mut self, p: Palette, cx: &mut Context<Self>) -> gpui::AnyElement {
        let notes = self.visible_notes();
        let searching = self.tab == Tab::Search;
        let mut list = div()
            .id("note-list")
            .flex()
            .flex_col()
            .flex_1()
            .w_full()
            .min_w_0()
            .overflow_y_scroll()
            .py_1();
        if notes.is_empty() {
            list = list.child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_2()
                    .py_10()
                    .px_6()
                    .child(icon(Icon::Notebook, p.subtext, 36.0))
                    .child(
                        div()
                            .text_size(px(15.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(if searching {
                                "No matches"
                            } else {
                                "No notes here yet"
                            }),
                    )
                    .child(div().text_size(px(13.0)).text_color(rgb(p.subtext)).child(
                        if searching {
                            "Try a different search."
                        } else {
                            "Tap + below to capture the first one."
                        },
                    )),
            );
        }
        for note in notes {
            let rel_down = note.rel_path.clone();
            let rel_move = note.rel_path.clone();
            let rel_up = note.rel_path.clone();
            let rel_lp = note.rel_path.clone();
            let weak_lp = cx.weak_entity();
            let selected = self.selected.as_ref() == Some(&note.rel_path);
            list = list.child(
                div()
                    .relative()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_3()
                    .w_full()
                    .min_w_0()
                    .overflow_hidden()
                    .min_h(px(64.0))
                    .mx_2()
                    .px_3()
                    .py_2()
                    .rounded(px(16.0))
                    .when(selected, |d| d.bg(rgb(p.secondary_bg)))
                    .hover(move |st| {
                        st.bg(rgb(state_layer(
                            if selected { p.secondary_bg } else { p.bg },
                            p.text,
                            0.08,
                        )))
                    })
                    .child(icon(
                        Icon::File,
                        if selected { p.accent } else { p.subtext },
                        20.0,
                    ))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .gap(px(1.0))
                            .child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .text_size(px(15.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .truncate()
                                    .child(note.title.clone()),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .text_size(px(12.5))
                                    .text_color(rgb(p.subtext))
                                    .truncate()
                                    .child(format!("{} · {}", note.display_folder(), note.excerpt)),
                            ),
                    )
                    .child(
                        // gpui-mobile synthesizes mouse down+up together at
                        // touch release, so press timing is always ~0 and a
                        // mouse-based long-press can never fire. GPUI's own
                        // gesture recognizer emits LongPressEvent from the
                        // raw touch stream; register for it during paint.
                        canvas(
                            |_, _, _| {},
                            move |bounds, _, window, _| {
                                let weak = weak_lp.clone();
                                let rel = rel_lp.clone();
                                window.on_mouse_event(
                                    move |ev: &LongPressEvent, phase, _window, cx| {
                                        if phase.bubble()
                                            && bounds.contains(&ev.start_position)
                                            && matches!(
                                                ev.phase,
                                                TouchPhase::Started | TouchPhase::Ended
                                            )
                                        {
                                            // Started opens the menu; Ended
                                            // refreshes the guard so the
                                            // synthesized release click does
                                            // not dismiss it, however long
                                            // the press was held.
                                            let rel = rel.clone();
                                            let _ = weak.update(cx, |this, cx| {
                                                this.menu_for = Some(rel);
                                                this.menu_guard_armed = true;
                                                cx.notify();
                                            });
                                        }
                                    },
                                );
                            },
                        )
                        .absolute()
                        .inset_0(),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, ev: &MouseDownEvent, _window, cx| {
                            this.press = Some(Press {
                                rel: rel_down.clone(),
                                at: Instant::now(),
                                x: ev.position.x.as_f32(),
                                y: ev.position.y.as_f32(),
                                moved: 0.0,
                                long_fired: false,
                            });
                            let rel = rel_down.clone();
                            cx.spawn(async move |this, cx| {
                                cx.background_executor()
                                    .timer(Duration::from_millis(LONG_PRESS_MS))
                                    .await;
                                let _ = this.update(cx, |this, cx| {
                                    if let Some(press) = &mut this.press {
                                        if press.rel == rel
                                            && is_long_press(
                                                press.at.elapsed().as_millis() as u64,
                                                press.moved,
                                            )
                                        {
                                            press.long_fired = true;
                                            this.menu_for = Some(rel.clone());
                                            cx.notify();
                                        }
                                    }
                                });
                            })
                            .detach();
                        }),
                    )
                    .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _window, _cx| {
                        if let Some(press) = &mut this.press {
                            if press.rel == rel_move {
                                let dx = ev.position.x.as_f32() - press.x;
                                let dy = ev.position.y.as_f32() - press.y;
                                press.moved = press.moved.max((dx * dx + dy * dy).sqrt());
                            }
                        }
                    }))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(move |this, _ev: &MouseUpEvent, _window, cx| {
                            if let Some(press) = this.press.take() {
                                let held = press.at.elapsed().as_millis() as u64;
                                if press.rel == rel_up
                                    && !press.long_fired
                                    && is_long_press(held, press.moved)
                                {
                                    // Timer didn't fire while held (executor
                                    // may not tick mid-touch): still show
                                    // the menu on release.
                                    this.menu_for = Some(rel_up.clone());
                                } else if press.rel == rel_up
                                    && this.menu_for.as_ref() != Some(&rel_up)
                                    && !press.long_fired
                                    && !is_long_press(held, press.moved)
                                    && press.moved <= 10.0
                                {
                                    this.open_note(rel_up.clone());
                                }
                            }
                            cx.notify();
                        }),
                    ),
            );
            list = list.child(div().ml(px(52.0)).mr_4().h(px(1.0)).bg(rgb(p.border)));
        }
        list.into_any_element()
    }

    /// Left drawer: file-explorer tree (folders with their notes), vault
    /// name + settings gear pinned at the bottom, Obsidian-style.
    fn render_drawer(&mut self, p: Palette, cx: &mut Context<Self>) -> Div {
        // Absolute overlays start at y=0, under the status bar: pad by the
        // safe-area top so headers don't collide with the clock/icons.
        let safe = self.safe_area();
        let notes = self.vault.notes();
        let mut tree = div()
            .id("drawer-tree")
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .overflow_y_scroll()
            .px_2()
            .py_2();
        tree = tree.child(row_btn(
            Icon::Layers,
            "All notes",
            p,
            false,
            cx.listener(|this, _ev, _window, cx| {
                this.folder = None;
                this.drawer_open = false;
                this.tab = Tab::Notes;
                this.selected = None;
                cx.notify();
            }),
        ));
        for folder in self.vault.folders() {
            let picked = folder.clone();
            let active = self.folder.as_deref() == Some(folder.as_str());
            tree = tree.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .w_full()
                    .min_w_0()
                    .min_h(px(48.0))
                    .px_3()
                    .rounded_full()
                    .when(active, |d| d.bg(rgb(p.secondary_bg)))
                    .child(icon(
                        Icon::Folder,
                        if active { p.on_secondary_bg } else { p.accent },
                        18.0,
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(14.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(folder.clone()),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _ev, _window, cx| {
                            this.folder = Some(picked.clone());
                            this.drawer_open = false;
                            this.tab = Tab::Notes;
                            this.selected = None;
                            cx.notify();
                        }),
                    ),
            );
            for note in notes.iter().filter(|n| n.folder == folder) {
                let rel = note.rel_path.clone();
                tree = tree.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .w_full()
                        .min_w_0()
                        .min_h(px(38.0))
                        .pl(px(36.0))
                        .pr_3()
                        .rounded_lg()
                        .child(icon(Icon::File, p.subtext, 16.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(px(14.0))
                                .text_color(rgb(p.subtext))
                                .child(note.title.clone()),
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _ev, _window, cx| {
                                this.drawer_open = false;
                                this.tab = Tab::Notes;
                                this.open_note(rel.clone());
                                cx.notify();
                            }),
                        ),
                );
            }
        }
        for note in notes.iter().filter(|n| n.folder.is_empty()) {
            let rel = note.rel_path.clone();
            tree = tree.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .w_full()
                    .min_w_0()
                    .min_h(px(38.0))
                    .px_3()
                    .rounded_lg()
                    .child(icon(Icon::File, p.subtext, 16.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(14.0))
                            .text_color(rgb(p.subtext))
                            .child(note.title.clone()),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _ev, _window, cx| {
                            this.drawer_open = false;
                            this.tab = Tab::Notes;
                            this.open_note(rel.clone());
                            cx.notify();
                        }),
                    ),
            );
        }
        div()
            .absolute()
            .inset_0()
            .flex()
            .flex_row()
            .bg(gpui::rgba(0x00000066))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _ev, _window, cx| {
                    this.drawer_open = false;
                    cx.notify();
                }),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .w(px(288.0))
                    .max_w(px(320.0))
                    .h_full()
                    .pt(px(safe.top))
                    .pb(px(safe.bottom))
                    .bg(rgb(p.surface_low))
                    .rounded_r(px(16.0))
                    .on_mouse_down(MouseButton::Left, |_ev, _window, cx| cx.stop_propagation())
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .px_4()
                            .min_h(px(APP_BAR_HEIGHT))
                            .child(icon(Icon::Vault, p.accent, 20.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(16.0))
                                    .font_weight(FontWeight::BOLD)
                                    .child("MindVault"),
                            )
                            .child(icon_btn(
                                Icon::SquarePen,
                                p.text,
                                p,
                                cx.listener(|this, _ev, _window, cx| {
                                    this.drawer_open = false;
                                    this.tab = Tab::Capture;
                                    this.focus_field(Field::CaptureTitle);
                                    cx.notify();
                                }),
                            )),
                    )
                    .child(tree)
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .px_4()
                            .py_2()
                            .border_t_1()
                            .border_color(rgb(p.border))
                            .child(icon(Icon::Vault, p.subtext, 18.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(13.0))
                                    .text_color(rgb(p.subtext))
                                    .child(format!("{} notes · app-private vault", notes.len())),
                            )
                            .child(icon_btn(
                                Icon::Settings,
                                p.text,
                                p,
                                cx.listener(|this, _ev, _window, cx| {
                                    this.drawer_open = false;
                                    this.tab = Tab::Settings;
                                    this.unfocus();
                                    cx.notify();
                                }),
                            )),
                    ),
            )
    }

    /// Right drawer: outline of the open note + backlinks.
    fn render_right_drawer(&mut self, p: Palette, cx: &mut Context<Self>) -> Div {
        let safe = self.safe_area();
        let headings: Vec<(usize, String)> = self
            .editor
            .text
            .lines()
            .filter_map(|line| {
                let t = line.trim_start();
                let level = t.chars().take_while(|c| *c == '#').count();
                if (1..=6).contains(&level) && t[level..].starts_with(' ') {
                    Some((level, t[level..].trim().to_string()))
                } else {
                    None
                }
            })
            .collect();
        let title = self
            .selected
            .as_ref()
            .and_then(|r| r.file_stem())
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();
        let backlinks: Vec<_> = self
            .vault
            .notes()
            .into_iter()
            .filter(|n| {
                Some(&n.rel_path) != self.selected.as_ref()
                    && self
                        .vault
                        .read(&n.rel_path)
                        .map(|b| b.contains(&title) && !title.is_empty())
                        .unwrap_or(false)
            })
            .collect();
        let mut panel = div()
            .id("right-drawer")
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .overflow_y_scroll()
            .px_3()
            .py_2()
            .gap_1()
            .child(
                div()
                    .text_size(px(12.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(p.subtext))
                    .py_1()
                    .child("OUTLINE"),
            );
        if headings.is_empty() {
            panel = panel.child(
                div()
                    .text_size(px(13.0))
                    .text_color(rgb(p.subtext))
                    .px_2()
                    .py_1()
                    .child("No headings in this note."),
            );
        }
        for (level, text) in headings {
            panel = panel.child(
                div()
                    .w_full()
                    .min_w_0()
                    .truncate()
                    .text_size(px(14.0))
                    .pl(px(8.0 + 14.0 * (level - 1) as f32))
                    .pr_2()
                    .py_1()
                    .child(text),
            );
        }
        panel = panel.child(
            div()
                .text_size(px(12.0))
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(p.subtext))
                .pt_3()
                .pb_1()
                .child("BACKLINKS"),
        );
        if backlinks.is_empty() {
            panel = panel.child(
                div()
                    .text_size(px(13.0))
                    .text_color(rgb(p.subtext))
                    .px_2()
                    .py_1()
                    .child("No notes link here yet."),
            );
        }
        for note in backlinks {
            let rel = note.rel_path.clone();
            panel = panel.child(row_btn(
                Icon::Link,
                note.title.clone(),
                p,
                false,
                cx.listener(move |this, _ev, _window, cx| {
                    this.right_drawer = false;
                    this.open_note(rel.clone());
                    cx.notify();
                }),
            ));
        }
        div()
            .absolute()
            .inset_0()
            .flex()
            .flex_row()
            .justify_end()
            .bg(gpui::rgba(0x00000066))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _ev, _window, cx| {
                    this.right_drawer = false;
                    cx.notify();
                }),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .w(px(288.0))
                    .max_w(px(320.0))
                    .h_full()
                    .pt(px(safe.top))
                    .pb(px(safe.bottom))
                    .bg(rgb(p.surface))
                    .border_l_1()
                    .border_color(rgb(p.border))
                    .on_mouse_down(MouseButton::Left, |_ev, _window, cx| cx.stop_propagation())
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .px_4()
                            .min_h(px(APP_BAR_HEIGHT))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(16.0))
                                    .font_weight(FontWeight::BOLD)
                                    .child(if title.is_empty() {
                                        "Note".into()
                                    } else {
                                        title
                                    }),
                            )
                            .child(icon_btn(
                                Icon::X,
                                p.text,
                                p,
                                cx.listener(|this, _ev, _window, cx| {
                                    this.right_drawer = false;
                                    cx.notify();
                                }),
                            )),
                    )
                    .child(panel),
            )
    }

    /// Pull-down / + quick switcher + command palette.
    fn render_palette(&mut self, p: Palette, cx: &mut Context<Self>) -> Div {
        let safe = self.safe_area();
        let results = self.vault.search(&self.search.text);
        let query = if self.search.text.is_empty() && self.focus != Some(Field::Search) {
            "Search notes or commands…".to_string()
        } else {
            self.search.with_caret()
        };
        let mut sheet = div()
            .flex()
            .flex_col()
            .w_full()
            .max_h(px(560.0))
            .bg(rgb(p.surface))
            .rounded_b(px(20.0))
            .px_3()
            .pt(px(12.0 + safe.top))
            .pb_2()
            .gap_1()
            .on_mouse_down(MouseButton::Left, |_ev, _window, cx| cx.stop_propagation())
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .min_h(px(48.0))
                    .rounded_lg()
                    .bg(rgb(p.surface_high))
                    .px_3()
                    .child(icon(Icon::Search, p.subtext, 20.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(15.0))
                            .child(query),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _ev, _window, cx| {
                            this.focus_field(Field::Search);
                            cx.notify();
                        }),
                    ),
            )
            .child(row_btn(
                Icon::Plus,
                "New note",
                p,
                false,
                cx.listener(|this, _ev, _window, cx| {
                    this.palette_open = false;
                    this.tab = Tab::Capture;
                    this.focus_field(Field::CaptureTitle);
                    cx.notify();
                }),
            ))
            .child(row_btn(
                Icon::Settings,
                "Settings",
                p,
                false,
                cx.listener(|this, _ev, _window, cx| {
                    this.palette_open = false;
                    this.tab = Tab::Settings;
                    this.unfocus();
                    cx.notify();
                }),
            ));
        let mut results_div = div()
            .id("palette-results")
            .flex()
            .flex_col()
            .overflow_y_scroll()
            .min_h_0();
        for note in results.into_iter().take(20) {
            let rel = note.rel_path.clone();
            results_div = results_div.child(row_btn(
                Icon::File,
                format!("{} · {}", note.title, note.display_folder()),
                p,
                false,
                cx.listener(move |this, _ev, _window, cx| {
                    this.tab = Tab::Notes;
                    this.open_note(rel.clone());
                    cx.notify();
                }),
            ));
        }
        sheet = sheet.child(results_div);
        div()
            .absolute()
            .inset_0()
            .flex()
            .flex_col()
            .bg(gpui::rgba(0x00000066))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _ev, _window, cx| {
                    this.palette_open = false;
                    this.unfocus();
                    cx.notify();
                }),
            )
            .child(sheet)
    }

    /// Bottom action sheet behind the menu (dots) button.
    fn render_sheet(&mut self, p: Palette, cx: &mut Context<Self>) -> Div {
        let dark = self.dark;
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_end()
            .bg(gpui::rgba(0x00000066))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _ev, _window, cx| {
                    this.sheet = false;
                    cx.notify();
                }),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .w_full()
                    .bg(rgb(p.surface))
                    .rounded_t(px(28.0))
                    .px_3()
                    .pt_2()
                    .pb_3()
                    .gap_1()
                    .on_mouse_down(MouseButton::Left, |_ev, _window, cx| cx.stop_propagation())
                    .child(
                        div()
                            .mx_auto()
                            .w(px(36.0))
                            .h(px(4.0))
                            .rounded_full()
                            .bg(rgb(p.border)),
                    )
                    .child(row_btn(
                        Icon::Notebook,
                        "Notes",
                        p,
                        false,
                        cx.listener(|this, _ev, _window, cx| {
                            this.sheet = false;
                            this.tab = Tab::Notes;
                            this.selected = None;
                            this.unfocus();
                            cx.notify();
                        }),
                    ))
                    .child(row_btn(
                        Icon::Search,
                        "Search",
                        p,
                        false,
                        cx.listener(|this, _ev, _window, cx| {
                            this.sheet = false;
                            this.tab = Tab::Search;
                            this.selected = None;
                            this.focus_field(Field::Search);
                            cx.notify();
                        }),
                    ))
                    .child(row_btn(
                        Icon::SquarePen,
                        "Capture",
                        p,
                        false,
                        cx.listener(|this, _ev, _window, cx| {
                            this.sheet = false;
                            this.tab = Tab::Capture;
                            this.focus_field(Field::CaptureTitle);
                            cx.notify();
                        }),
                    ))
                    .child(row_btn(
                        Icon::PanelRight,
                        "Outline & backlinks",
                        p,
                        false,
                        cx.listener(|this, _ev, _window, cx| {
                            this.sheet = false;
                            this.right_drawer = true;
                            cx.notify();
                        }),
                    ))
                    .child(row_btn(
                        if dark { Icon::Sun } else { Icon::Moon },
                        if dark { "Light theme" } else { "Dark theme" },
                        p,
                        false,
                        cx.listener(|this, _ev, _window, cx| {
                            this.dark = !this.dark;
                            this.sheet = false;
                            cx.notify();
                        }),
                    ))
                    .child(row_btn(
                        Icon::Settings,
                        "Settings",
                        p,
                        false,
                        cx.listener(|this, _ev, _window, cx| {
                            this.sheet = false;
                            this.tab = Tab::Settings;
                            this.unfocus();
                            cx.notify();
                        }),
                    )),
            )
    }

    fn render_note(&mut self, p: Palette, cx: &mut Context<Self>) -> Div {
        let Some(rel) = self.selected.clone() else {
            return div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_color(rgb(p.subtext))
                .child("Select a note");
        };
        let title = rel
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();
        let mut pane = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, _window, _cx| {
                    this.swipe
                        .down(ev.position.x.as_f32(), ev.position.y.as_f32());
                }),
            )
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _window, cx| {
                if this
                    .swipe
                    .moved(ev.position.x.as_f32(), ev.position.y.as_f32())
                {
                    this.back();
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _ev: &MouseUpEvent, _window, _cx| this.swipe.up()),
            )
            .on_pinch(cx.listener(|this, ev: &PinchEvent, _window, cx| {
                this.zoom = pinch_zoom(this.zoom, ev.delta);
                cx.notify();
            }));

        // Header: back / title / edit-read / outline / menu (icon buttons).
        let editing = self.editing;
        let menu_rel = rel.clone();
        pane = pane.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_1()
                .px_2()
                .min_h(px(APP_BAR_HEIGHT))
                .border_b_1()
                .border_color(rgb(p.border))
                .child(icon_btn(
                    Icon::ChevronLeft,
                    p.text,
                    p,
                    cx.listener(|this, _ev, _window, cx| {
                        this.back();
                        cx.notify();
                    }),
                ))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(16.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title),
                )
                .child(icon_btn(
                    if editing {
                        Icon::BookOpen
                    } else {
                        Icon::Pencil
                    },
                    if editing { p.accent } else { p.text },
                    p,
                    cx.listener(|this, _ev, _window, cx| {
                        if this.editing {
                            this.save_editor();
                            this.editing = false;
                            this.unfocus();
                        } else {
                            this.editing = true;
                            this.focus_field(Field::Editor);
                        }
                        cx.notify();
                    }),
                ))
                .child(icon_btn(
                    Icon::PanelRight,
                    p.text,
                    p,
                    cx.listener(|this, _ev, _window, cx| {
                        this.right_drawer = true;
                        cx.notify();
                    }),
                ))
                .child(icon_btn(
                    Icon::Dots,
                    p.text,
                    p,
                    cx.listener(move |this, _ev, _window, cx| {
                        this.menu_for = Some(menu_rel.clone());
                        cx.notify();
                    }),
                )),
        );

        if editing {
            pane = pane.child(
                div()
                    .id("editor-scroll")
                    .flex_1()
                    .overflow_y_scroll()
                    .px_4()
                    .py_3()
                    .child(
                        div()
                            .font_family("monospace")
                            .text_size(px(15.0))
                            .child(self.editor.with_caret()),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _ev, _window, cx| {
                            this.focus_field(Field::Editor);
                            cx.notify();
                        }),
                    ),
            );
        } else {
            let body = self.editor.text.clone();
            let size = body_font_size(self.zoom);
            let mut scroll = div()
                .id("note-scroll")
                .flex_1()
                .overflow_y_scroll()
                .px_4()
                .py_3()
                .flex()
                .flex_col()
                .gap_2();
            for block in render_blocks(&body) {
                scroll = scroll.child(self.render_block(block, p, size, cx));
            }
            pane = pane.child(scroll);
        }
        pane
    }

    fn render_block(
        &mut self,
        block: RenderBlock,
        p: Palette,
        size: f32,
        cx: &mut Context<Self>,
    ) -> Div {
        match block {
            RenderBlock::Heading { level, spans } => {
                let scale = [1.65, 1.4, 1.22, 1.1, 1.02, 1.0][(level.clamp(1, 6) - 1) as usize];
                div().font_weight(FontWeight::BOLD).pt_2().child(inline(
                    &spans,
                    p,
                    size * scale,
                    cx,
                ))
            }
            RenderBlock::Paragraph { spans, quote } => {
                let mut d = div().child(inline(&spans, p, size, cx));
                if quote {
                    d = d
                        .border_l_2()
                        .border_color(rgb(p.accent))
                        .pl_3()
                        .text_color(rgb(p.subtext));
                }
                d
            }
            RenderBlock::Bullet { indent, spans } => div()
                .flex()
                .flex_row()
                .gap_2()
                .pl(px(16.0 * indent as f32))
                .child(
                    div()
                        .mt(px(9.0))
                        .size(px(5.0))
                        .rounded_full()
                        .bg(rgb(p.subtext))
                        .flex_none(),
                )
                .child(div().flex_1().child(inline(&spans, p, size, cx))),
            RenderBlock::Ordered {
                indent,
                number,
                spans,
            } => div()
                .flex()
                .flex_row()
                .gap_2()
                .pl(px(16.0 * indent as f32))
                .child(div().child(format!("{number}.")))
                .child(div().flex_1().child(inline(&spans, p, size, cx))),
            RenderBlock::Task {
                indent,
                checked,
                spans,
            } => {
                let label = plain(&spans);
                let mut d = div()
                    .flex()
                    .flex_row()
                    .gap_2()
                    .items_center()
                    .min_h(px(MIN_TARGET))
                    .pl(px(16.0 * indent as f32))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(20.0))
                            .flex_none()
                            .rounded(px(5.0))
                            .border_1()
                            .border_color(rgb(if checked { p.accent } else { p.subtext }))
                            .when(checked, |d| d.bg(rgb(p.accent)))
                            .when(checked, |d| d.child(icon(Icon::Check, 0xffffff, 14.0))),
                    )
                    .child(div().flex_1().child(inline(&spans, p, size, cx)));
                if checked {
                    d = d.text_color(rgb(p.subtext));
                }
                // Tapping a task toggles it in the source and saves.
                d.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _ev, _window, cx| {
                        this.toggle_task(&label);
                        cx.notify();
                    }),
                )
            }
            RenderBlock::Code { language, code } => div()
                .flex()
                .flex_col()
                .w_full()
                .min_w_0()
                .overflow_hidden()
                .rounded_lg()
                .bg(rgb(p.surface))
                .px_3()
                .py_2()
                .when_some(language, |d, lang| {
                    d.child(
                        div()
                            .text_size(px(11.0))
                            .text_color(rgb(p.subtext))
                            .child(lang),
                    )
                })
                .child(
                    div()
                        .font_family("monospace")
                        .text_size(px(size * 0.85))
                        .child(code),
                ),
            RenderBlock::Stub { label, source } => div()
                .flex()
                .flex_col()
                .w_full()
                .min_w_0()
                .overflow_hidden()
                .rounded_lg()
                .border_1()
                .border_color(rgb(p.border))
                .px_3()
                .py_2()
                .gap_1()
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(rgb(p.subtext))
                        .child(label),
                )
                .child(
                    div()
                        .font_family("monospace")
                        .text_size(px(size * 0.85))
                        .child(source),
                ),
            RenderBlock::LinkRow { label, url } => {
                let shown = url.clone();
                div()
                    .flex()
                    .flex_col()
                    .w_full()
                    .min_w_0()
                    .overflow_hidden()
                    .justify_center()
                    .min_h(px(MIN_TARGET))
                    .rounded_lg()
                    .bg(rgb(p.surface))
                    .px_3()
                    .child(div().child(label))
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(rgb(p.accent))
                            .truncate()
                            .child(shown),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _ev, _window, cx| {
                            if url.starts_with("http") {
                                if let Err(err) =
                                    gpui_mobile::packages::url_launcher::launch_url(&url)
                                {
                                    this.status = format!("Could not open link: {err}");
                                }
                            } else {
                                this.status = "Local attachments are not on mobile yet".into();
                            }
                            cx.notify();
                        }),
                    )
            }
            RenderBlock::Rule => div().h(px(1.0)).w_full().bg(rgb(p.border)),
        }
    }

    fn toggle_task(&mut self, label: &str) {
        // Flip the first task line whose text matches; source stays canonical.
        let mut lines: Vec<String> = self.editor.text.lines().map(str::to_string).collect();
        for line in &mut lines {
            let trimmed = line.trim_start();
            for (from, to) in [
                ("- [ ] ", "- [x] "),
                ("- [x] ", "- [ ] "),
                ("- [X] ", "- [ ] "),
            ] {
                if let Some(rest) = trimmed.strip_prefix(from) {
                    if rest.trim() == label.trim() {
                        let indent = &line[..line.len() - trimmed.len()];
                        *line = format!("{indent}{to}{rest}");
                        self.editor.text = lines.join("\n");
                        if self.editor.cursor > self.editor.text.len() {
                            self.editor.cursor = self.editor.text.len();
                        }
                        self.save_editor();
                        return;
                    }
                }
            }
        }
    }

    fn render_capture(&mut self, p: Palette, cx: &mut Context<Self>) -> Div {
        let title = if self.capture_title.text.is_empty() && self.focus != Some(Field::CaptureTitle)
        {
            "Title".to_string()
        } else {
            self.capture_title.with_caret()
        };
        let body = if self.capture_body.text.is_empty() && self.focus != Some(Field::CaptureBody) {
            "Write it down…".to_string()
        } else {
            self.capture_body.with_caret()
        };
        div()
            .flex()
            .flex_col()
            .flex_1()
            .px_4()
            .py_3()
            .gap_3()
            .child(
                div()
                    .min_h(px(MIN_TARGET))
                    .flex()
                    .items_center()
                    .rounded_t(px(12.0))
                    .bg(rgb(p.surface_high))
                    .border_b_2()
                    .border_color(rgb(p.accent))
                    .px_4()
                    .text_size(px(16.0))
                    .child(title)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _ev, _window, cx| {
                            this.focus_field(Field::CaptureTitle);
                            cx.notify();
                        }),
                    ),
            )
            .child(
                div()
                    .id("capture-scroll")
                    .flex_1()
                    .overflow_y_scroll()
                    .rounded_t(px(12.0))
                    .bg(rgb(p.surface_high))
                    .border_b_2()
                    .border_color(rgb(p.accent))
                    .px_4()
                    .py_3()
                    .child(div().text_size(px(15.0)).child(body))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _ev, _window, cx| {
                            this.focus_field(Field::CaptureBody);
                            cx.notify();
                        }),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .gap_2()
                    .min_h(px(48.0))
                    .rounded_full()
                    .bg(rgb(p.accent))
                    .text_color(rgb(p.on_accent))
                    .text_size(px(15.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(icon(Icon::Check, p.on_accent, 18.0))
                    .child("Save note")
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _ev, _window, cx| {
                            let title = this.capture_title.text.clone();
                            let body = this.capture_body.text.clone();
                            match this.vault.create(&title, &body) {
                                Ok(rel) => {
                                    this.capture_title.clear();
                                    this.capture_body.clear();
                                    this.unfocus();
                                    this.tab = Tab::Notes;
                                    this.open_note(rel);
                                    this.status = "Captured".into();
                                }
                                Err(err) => this.status = format!("Capture failed: {err}"),
                            }
                            cx.notify();
                        }),
                    ),
            )
    }

    fn render_settings(&mut self, p: Palette, cx: &mut Context<Self>) -> gpui::AnyElement {
        let root = self.vault.root().display().to_string();
        let count = self.vault.notes().len();
        let dark = self.dark;
        div()
            .id("settings-scroll")
            .flex_1()
            .w_full()
            .min_w_0()
            .overflow_y_scroll()
            .px_4()
            .py_3()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .rounded(px(24.0))
                    .flex_shrink_0()
                    .bg(rgb(p.surface))
                    .px_4()
                    .py_3()
                    .flex()
                    .flex_col()
                    .w_full()
                    .min_w_0()
                    .overflow_hidden()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .child(icon(Icon::Vault, p.accent, 18.0))
                            .child(
                                div()
                                    .text_size(px(15.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Vault"),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(13.0))
                            .text_color(rgb(p.subtext))
                            .child(format!("{count} notes · app-private folder")),
                    )
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.0))
                            .font_family("monospace")
                            .text_color(rgb(p.subtext))
                            .child(root),
                    ),
            )
            .child(self.render_sync_card(p, cx))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_3()
                    .w_full()
                    .min_w_0()
                    .min_h(px(52.0))
                    .rounded(px(24.0))
                    .flex_shrink_0()
                    .bg(rgb(p.surface))
                    .px_4()
                    .child(icon(
                        if dark { Icon::Moon } else { Icon::Sun },
                        p.accent,
                        20.0,
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(15.0))
                            .child(if dark {
                                "Theme · Dark"
                            } else {
                                "Theme · Light"
                            }),
                    )
                    .child(m3_switch(dark, p))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _ev, _window, cx| {
                            this.dark = !this.dark;
                            cx.notify();
                        }),
                    ),
            )
            .child(self.render_seed_picker(p, cx))
            .child(
                div()
                    .rounded(px(24.0))
                    .flex_shrink_0()
                    .border_1()
                    .border_color(rgb(p.border))
                    .px_4()
                    .py_3()
                    .flex()
                    .flex_col()
                    .w_full()
                    .min_w_0()
                    .overflow_hidden()
                    .gap_1()
                    .child(
                        div()
                            .text_size(px(15.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Not yet on mobile"),
                    )
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .text_size(px(13.0))
                            .text_color(rgb(p.subtext))
                            .child(
                                "External vault folders (Android SAF / iCloud), \
                                 mermaid/table rendering, and attachments. The file \
                                 picker in gpui-mobile imports copies, so external \
                                 vaults wait for a real folder API rather than \
                                 pretending a copy is your vault.",
                            ),
                    ),
            )
            .child(
                div()
                    .text_size(px(12.0))
                    .text_color(rgb(p.subtext))
                    .child("MindVault mobile · gpui 0.3 + gpui-mobile · Material 3 dynamic color (gpui-kit-material)"),
            )
            .into_any_element()
    }

    /// LAN sync card: enable switch, presence, discovery, manual address
    /// (emulator `10.0.2.2` etc.), pairing code, sync/pause/cancel.
    fn render_sync_card(&mut self, p: Palette, cx: &mut Context<Self>) -> Div {
        let enabled = self.sync.config.enabled;
        let paired = self.sync.config.paired();
        let pairing = self.sync.pairing;
        let connected = self.sync.is_connected();
        let addr_value = if self.focus == Some(Field::SyncAddr) {
            self.sync_addr.with_caret()
        } else {
            self.sync_addr.text.clone()
        };
        let code_value = if self.focus == Some(Field::SyncCode) {
            self.sync_code.with_caret()
        } else {
            self.sync_code.text.clone()
        };

        let mut card =
            div()
                .rounded(px(24.0))
                .flex_shrink_0()
                .bg(rgb(p.surface))
                .px_4()
                .py_3()
                .flex()
                .flex_col()
                .w_full()
                .min_w_0()
                .overflow_hidden()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .child(icon(Icon::Wifi, p.accent, 18.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(px(15.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child("LAN sync"),
                        )
                        .child(m3_switch(enabled, p))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _ev, _window, cx| {
                                this.sync.set_enabled(!enabled);
                                cx.notify();
                            }),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .child(div().size(px(10.0)).flex_none().rounded_full().bg(rgb(
                            if connected {
                                p.accent
                            } else if enabled {
                                p.subtext
                            } else {
                                p.border
                            },
                        )))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(px(13.0))
                                .text_color(rgb(p.subtext))
                                .child(self.sync.status_line()),
                        ),
                );

        if let Some(line) = self.sync.server_line() {
            card = card.child(
                div()
                    .text_size(px(12.0))
                    .text_color(rgb(p.subtext))
                    .child(line),
            );
        }
        if let Some(line) = &self.sync.last_summary {
            card = card.child(
                div()
                    .text_size(px(12.0))
                    .text_color(rgb(p.subtext))
                    .child(line.clone()),
            );
        }
        if let Some(line) = self.sync.progress_line() {
            let frac = match &self.sync.progress {
                Some((_, done, total)) if *total > 0 => {
                    (*done as f32 / *total as f32).clamp(0.0, 1.0)
                }
                _ => 0.0,
            };
            card = card
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .truncate()
                        .text_size(px(12.0))
                        .text_color(rgb(p.subtext))
                        .child(line),
                )
                .child(
                    div()
                        .w_full()
                        .h(px(6.0))
                        .rounded_full()
                        .overflow_hidden()
                        .bg(rgb(p.surface_highest))
                        .child(
                            div()
                                .h_full()
                                .w(gpui::relative(frac))
                                .rounded_full()
                                .bg(rgb(p.accent)),
                        ),
                );
        }

        // Actions: discover / sync now / pause-resume / cancel pairing.
        let mut actions = div().flex().flex_row().flex_wrap().gap_2();
        actions = actions.child(sync_button(
            if self.sync.discovering {
                "Discovering…"
            } else {
                "Discover"
            },
            BtnStyle::Tonal,
            p,
            cx.listener(|this, _ev, _window, cx| {
                this.sync.discover();
                cx.notify();
            }),
        ));
        actions = actions.child(sync_button(
            "Sync now",
            BtnStyle::Filled,
            p,
            cx.listener(|this, _ev, _window, cx| {
                let addr = this.sync_addr.text.clone();
                this.sync.sync_now(&addr);
                cx.notify();
            }),
        ));
        if pairing {
            actions = actions.child(sync_button(
                "Cancel pairing",
                BtnStyle::Outlined,
                p,
                cx.listener(|this, _ev, _window, cx| {
                    this.sync.cancel_pairing();
                    cx.notify();
                }),
            ));
        } else if enabled && paired {
            let paused = self.sync.paused;
            actions = actions.child(sync_button(
                if paused { "Resume" } else { "Pause" },
                BtnStyle::Outlined,
                p,
                cx.listener(move |this, _ev, _window, cx| {
                    this.sync.set_paused(!paused);
                    cx.notify();
                }),
            ));
        }
        card = card.child(actions);

        // Bulk-transfer controls, only while a big transfer is in flight
        // (or paused): pause holds chunks, cancel keeps the partial.
        if self.sync.progress.is_some() || self.sync.transfers_paused {
            let transfers_paused = self.sync.transfers_paused;
            card = card.child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .gap_2()
                    .child(sync_button(
                        if transfers_paused {
                            "Resume transfers"
                        } else {
                            "Pause transfers"
                        },
                        BtnStyle::Tonal,
                        p,
                        cx.listener(move |this, _ev, _window, cx| {
                            this.sync.set_transfers_paused(!transfers_paused);
                            cx.notify();
                        }),
                    ))
                    .child(sync_button(
                        "Cancel transfer",
                        BtnStyle::Outlined,
                        p,
                        cx.listener(|this, _ev, _window, cx| {
                            this.sync.cancel_transfers();
                            cx.notify();
                        }),
                    )),
            );
        }

        // Discovered peers: tap to fill the address field.
        if self.sync.discovering && self.sync.peers.is_empty() {
            card = card.child(
                div()
                    .text_size(px(13.0))
                    .text_color(rgb(p.subtext))
                    .child("Searching for devices on your Wi-Fi…"),
            );
        } else if self.sync.discover_done && self.sync.peers.is_empty() {
            card = card.child(
                div()
                    .text_size(px(13.0))
                    .text_color(rgb(p.subtext))
                    .child("No devices found — is LAN sync on in the desktop app?"),
            );
        }
        for peer in self.sync.peers.clone() {
            let selected = self.sync_addr.text == peer.addr;
            let tap_peer = peer.clone();
            card = card.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_3()
                    .w_full()
                    .min_w_0()
                    .min_h(px(52.0))
                    .rounded(px(16.0))
                    .bg(rgb(if selected {
                        p.secondary_bg
                    } else {
                        p.surface_high
                    }))
                    .px_3()
                    .py_2()
                    .child(icon(Icon::Wifi, p.subtext, 20.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(14.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(peer.device_name.clone()),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(12.0))
                                    .font_family("monospace")
                                    .text_color(rgb(p.subtext))
                                    .child(peer.addr.clone()),
                            ),
                    )
                    .when(selected, |d| d.child(icon(Icon::Check, p.accent, 20.0)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _ev, _window, cx| {
                            this.sync.select_peer(&tap_peer);
                            this.sync_addr = TextBuffer::new(tap_peer.addr.clone());
                            this.status = if this.sync.config.paired() {
                                format!("Selected {}", tap_peer.device_name)
                            } else {
                                format!(
                                    "Selected {} — enter its pairing code",
                                    tap_peer.device_name
                                )
                            };
                            cx.notify();
                        }),
                    ),
            );
        }

        card = card
            .child(sync_field(
                addr_value,
                &format!(
                    "Desktop address · e.g. 192.168.1.10:{}",
                    crate::sync::default_port()
                ),
                self.focus == Some(Field::SyncAddr),
                true,
                p,
                cx.listener(|this, _ev, _window, cx| {
                    this.focus_field(Field::SyncAddr);
                    cx.notify();
                }),
            ))
            .child(sync_field(
                code_value,
                "Pairing code from desktop",
                self.focus == Some(Field::SyncCode),
                true,
                p,
                cx.listener(|this, _ev, _window, cx| {
                    this.focus_field(Field::SyncCode);
                    cx.notify();
                }),
            ))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .min_h(px(48.0))
                    .w_full()
                    .rounded_full()
                    .bg(rgb(p.accent))
                    .text_color(rgb(p.on_accent))
                    .text_size(px(15.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(if pairing { "Pairing…" } else { "Pair & sync" })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _ev, _window, cx| {
                            let addr = this.sync_addr.text.clone();
                            let code = this.sync_code.text.clone();
                            this.sync.pair(&addr, &code);
                            if this.sync.pairing {
                                this.unfocus();
                            }
                            cx.notify();
                        }),
                    ),
            )
            .child(div().text_size(px(12.0)).text_color(rgb(p.subtext)).child(
                "Phone and desktop must be on the same Wi-Fi. The desktop \
                         shows a pairing code in its sync settings; after pairing, \
                         edits sync live while LAN sync is on.",
            ));

        if paired {
            let peer = if self.sync.config.peer_name.is_empty() {
                "desktop".to_string()
            } else {
                self.sync.config.peer_name.clone()
            };
            card = card.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.0))
                            .text_color(rgb(p.subtext))
                            .child(format!("Paired with {peer}")),
                    )
                    .child(
                        div()
                            .flex_none()
                            .px_2()
                            .py_1()
                            .rounded_full()
                            .text_size(px(13.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(p.danger))
                            .child("Forget pairing")
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _ev, _window, cx| {
                                    this.sync.forget_pairing();
                                    this.sync_code.clear();
                                    cx.notify();
                                }),
                            ),
                    ),
            );
        }
        card
    }

    /// Material You seed-color picker: the whole scheme regenerates from
    /// the chosen seed (gpui-kit-material dynamic color).
    fn render_seed_picker(&mut self, p: Palette, cx: &mut Context<Self>) -> Div {
        let mut row = div().flex().flex_row().flex_wrap().gap_3().pt_2();
        for (name, seed) in SEED_CHOICES {
            let selected = self.seed == seed;
            row = row.child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(48.0))
                            .rounded_full()
                            .bg(rgb(seed))
                            .when(selected, |d| {
                                d.border_2().border_color(rgb(p.text)).child(icon(
                                    Icon::Check,
                                    0xffffff,
                                    22.0,
                                ))
                            }),
                    )
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(rgb(if selected { p.text } else { p.subtext }))
                            .child(name),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _ev, _window, cx| {
                            this.seed = seed;
                            this.status = format!("Theme seed: {name}");
                            cx.notify();
                        }),
                    ),
            );
        }
        div()
            .rounded(px(24.0))
            .flex_shrink_0()
            .bg(rgb(p.surface))
            .px_4()
            .py_3()
            .flex()
            .flex_col()
            .w_full()
            .min_w_0()
            .child(
                div()
                    .text_size(px(15.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Material You seed color"),
            )
            .child(
                div()
                    .text_size(px(13.0))
                    .text_color(rgb(p.subtext))
                    .child("Dynamic color scheme generated from the seed."),
            )
            .child(row)
    }

    fn render_menu(&mut self, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        let rel = self.menu_for.clone()?;
        let name = rel
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();
        let open_rel = rel.clone();
        let edit_rel = rel.clone();
        let trash_rel = rel.clone();
        Some(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_end()
                .bg(gpui::rgba(0x00000066))
                .occlude()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _ev, _window, cx| {
                        // The release that ends a long-press synthesizes a
                        // mouse down on this backdrop; don't let it dismiss
                        // the menu it just opened.
                        if this.menu_guard_armed {
                            this.menu_guard_armed = false;
                            return;
                        }
                        this.menu_for = None;
                        cx.notify();
                    }),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .w_full()
                        .bg(rgb(p.surface))
                        .rounded_t(px(28.0))
                        .px_4()
                        .py_3()
                        .gap_1()
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .py_1()
                                .truncate()
                                .child(name),
                        )
                        .child(row_btn(
                            Icon::BookOpen,
                            "Open",
                            p,
                            false,
                            cx.listener(move |this, _ev, _window, cx| {
                                this.open_note(open_rel.clone());
                                cx.notify();
                            }),
                        ))
                        .child(row_btn(
                            Icon::Pencil,
                            "Edit",
                            p,
                            false,
                            cx.listener(move |this, _ev, _window, cx| {
                                this.open_note(edit_rel.clone());
                                this.editing = true;
                                this.focus_field(Field::Editor);
                                cx.notify();
                            }),
                        ))
                        .child(row_btn(
                            Icon::Trash,
                            "Move to trash",
                            p,
                            true,
                            cx.listener(move |this, _ev, _window, cx| {
                                match this.vault.trash(&trash_rel) {
                                    Ok(()) => {
                                        if this.selected.as_ref() == Some(&trash_rel) {
                                            this.selected = None;
                                        }
                                        this.status = "Moved to trash".into();
                                    }
                                    Err(err) => this.status = format!("Trash failed: {err}"),
                                }
                                this.menu_for = None;
                                cx.notify();
                            }),
                        )),
                ),
        )
    }
}

impl Render for MindVaultApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.drain_pending_text();
        self.drain_sync();
        if !self.sync_tick_started {
            // Live sync events arrive off-thread; poll-drain twice a second
            // so presence/progress/remote edits show without waiting for a
            // touch. Re-renders only when sync state actually changed.
            self.sync_tick_started = true;
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(500))
                        .await;
                    let alive = this.update(cx, |this, cx| {
                        this.drain_sync();
                        if this.sync.take_dirty() {
                            cx.notify();
                        }
                    });
                    if alive.is_err() {
                        break;
                    }
                }
            })
            .detach();
        }
        let p = palette(self.seed, self.dark);
        if self.chrome != Some((self.dark, p.bg)) {
            self.chrome = Some((self.dark, p.bg));
            gpui_mobile::set_system_chrome(&gpui_mobile::SystemChromeStyle {
                status_bar_color: Some(p.bg),
                status_bar_style: if self.dark {
                    gpui_mobile::StatusBarContentStyle::Light
                } else {
                    gpui_mobile::StatusBarContentStyle::Dark
                },
                navigation_bar_color: Some(p.bg),
            });
        }
        let safe = self.safe_area();
        let keyboard = gpui_mobile::keyboard_height();
        let width = window.viewport_size().width.as_f32();
        let mode = layout_mode(width);
        let show_note = self.selected.is_some() && matches!(self.tab, Tab::Notes | Tab::Search);
        let phone_note = show_note && mode == LayoutMode::Phone;

        let root_focus = self
            .root_focus
            .get_or_insert_with(|| cx.focus_handle())
            .clone();
        if !root_focus.is_focused(window) {
            window.focus(&root_focus, cx);
        }
        let mut root = div()
            .track_focus(&root_focus)
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _window, cx| {
                if ev.keystroke.key == "escape" {
                    if this.palette_open {
                        this.palette_open = false;
                        this.unfocus();
                    } else if this.sheet {
                        this.sheet = false;
                    } else if this.drawer_open {
                        this.drawer_open = false;
                    } else if this.right_drawer {
                        this.right_drawer = false;
                    } else if this.menu_for.is_some() {
                        this.menu_for = None;
                    } else if this.focus.is_some() {
                        this.unfocus();
                    } else if this.selected.is_some() {
                        this.back();
                    } else if this.tab != Tab::Notes {
                        // Search/Capture/Settings: system back returns to
                        // the note list instead of dead-ending (emulator
                        // verify 2026-12-25: back on Search did nothing).
                        this.tab = Tab::Notes;
                    }
                    cx.notify();
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, _window, _cx| {
                    this.pull_start = Some((ev.position.x.as_f32(), ev.position.y.as_f32()));
                }),
            )
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _window, cx| {
                // Pull-down from near the top opens the quick switcher.
                if let Some((sx, sy)) = this.pull_start {
                    let dx = (ev.position.x.as_f32() - sx).abs();
                    let dy = ev.position.y.as_f32() - sy;
                    if sy < 240.0 && dy > 90.0 && dx < dy * 0.6 && !this.palette_open {
                        this.pull_start = None;
                        this.palette_open = true;
                        this.focus_field(Field::Search);
                        cx.notify();
                    }
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _ev: &MouseUpEvent, _window, _cx| this.pull_start = None),
            )
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .overflow_hidden()
            .bg(rgb(p.bg))
            .text_color(rgb(p.text));

        if safe.top > 0.0 {
            root = root.child(div().w_full().h(px(safe.top)));
        }

        // Top bar: drawer / title / search / new (note has its own header).
        if !phone_note {
            let title = match self.tab {
                Tab::Notes => self
                    .folder
                    .clone()
                    .unwrap_or_else(|| "MindVault".to_string()),
                Tab::Search => "Search".to_string(),
                Tab::Capture => "Capture".to_string(),
                Tab::Settings => "Settings".to_string(),
            };
            root = root.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .px_2()
                    .min_h(px(APP_BAR_HEIGHT))
                    .child(icon_btn(
                        Icon::Menu,
                        p.text,
                        p,
                        cx.listener(|this, _ev, _window, cx| {
                            this.drawer_open = true;
                            cx.notify();
                        }),
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(22.0))
                            .font_weight(FontWeight::MEDIUM)
                            .child(title),
                    )
                    .child(icon_btn(
                        Icon::Search,
                        if self.tab == Tab::Search {
                            p.accent
                        } else {
                            p.text
                        },
                        p,
                        cx.listener(|this, _ev, _window, cx| {
                            this.tab = Tab::Search;
                            this.selected = None;
                            this.focus_field(Field::Search);
                            cx.notify();
                        }),
                    ))
                    .child(icon_btn(
                        Icon::SquarePen,
                        p.text,
                        p,
                        cx.listener(|this, _ev, _window, cx| {
                            this.tab = Tab::Capture;
                            this.focus_field(Field::CaptureTitle);
                            cx.notify();
                        }),
                    )),
            );
        }

        if self.tab == Tab::Search && !phone_note {
            let empty = self.search.text.is_empty();
            let query = if empty && self.focus != Some(Field::Search) {
                "Search titles and notes…".to_string()
            } else {
                self.search.with_caret()
            };
            root = root.child(
                div()
                    .mx_4()
                    .mb_2()
                    .min_h(px(56.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .rounded_full()
                    .bg(rgb(p.surface_high))
                    .px_4()
                    .child(icon(Icon::Search, p.subtext, 20.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(15.0))
                            .when(empty, |d| d.text_color(rgb(p.subtext)))
                            .child(query),
                    )
                    .when(!empty, |d| {
                        d.child(icon_btn_plain(
                            Icon::X,
                            p.subtext,
                            cx.listener(|this, _ev, _window, cx| {
                                this.search.clear();
                                cx.notify();
                            }),
                        ))
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _ev, _window, cx| {
                            this.focus_field(Field::Search);
                            cx.notify();
                        }),
                    ),
            );
        }

        let mut body = div()
            .flex()
            .flex_row()
            .flex_1()
            .min_h(px(0.0))
            .min_w_0()
            .w_full()
            .overflow_hidden();
        match self.tab {
            Tab::Notes | Tab::Search => {
                if mode == LayoutMode::TwoPane {
                    body = body.child(
                        div()
                            .flex()
                            .flex_col()
                            .w(px(LIST_PANE_WIDTH))
                            .border_r_1()
                            .border_color(rgb(p.border))
                            .child(self.render_note_list(p, cx)),
                    );
                    body = body.child(self.render_note(p, cx));
                } else if show_note {
                    body = body.child(self.render_note(p, cx));
                } else {
                    body = body.child(self.render_note_list(p, cx));
                }
            }
            Tab::Capture => body = body.child(self.render_capture(p, cx)),
            Tab::Settings => body = body.child(self.render_settings(p, cx)),
        }
        root = root.child(body);

        if !self.status.is_empty() {
            root = root.child(
                div()
                    .mx_4()
                    .mb_2()
                    .px_4()
                    .py_3()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_3()
                    .rounded(px(12.0))
                    .bg(rgb(p.inverse_surface))
                    .text_size(px(14.0))
                    .text_color(rgb(p.inverse_on))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(self.status.clone()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .px_2()
                            .py_1()
                            .rounded_full()
                            .text_color(rgb(p.inverse_accent))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("OK")
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _ev, _window, cx| {
                                    this.status.clear();
                                    cx.notify();
                                }),
                            ),
                    )
                    .with_animation(
                        "snackbar-in",
                        Animation::new(Duration::from_millis(220))
                            .with_easing(gpui::ease_out_quint()),
                        |d, t| d.opacity(0.2 + 0.8 * t),
                    ),
            );
        }

        // Editor toolbar above the keyboard while editing; otherwise the
        // Obsidian-style icon bottom bar: back, forward, + circle, tabs, menu.
        if self.editing && show_note {
            let tools: [(Icon, &str); 9] = [
                (Icon::Bold, "**"),
                (Icon::Italic, "*"),
                (Icon::Strike, "~~"),
                (Icon::Code, "`"),
                (Icon::Heading, "\n## "),
                (Icon::List, "\n- "),
                (Icon::ListChecks, "\n- [ ] "),
                (Icon::Quote, "\n> "),
                (Icon::Link, "[]()"),
            ];
            let mut bar = div()
                .id("editor-toolbar")
                .flex()
                .flex_row()
                .items_center()
                .gap_1()
                .px_2()
                .h(px(48.0))
                .overflow_x_scroll();
            for (ic, snippet) in tools {
                bar = bar.child(icon_btn_plain(
                    ic,
                    p.text,
                    cx.listener(move |this, _ev, _window, cx| {
                        this.editor.insert(snippet);
                        this.save_editor();
                        cx.notify();
                    }),
                ));
            }
            bar = bar.child(icon_btn_plain(
                Icon::Check,
                p.accent,
                cx.listener(|this, _ev, _window, cx| {
                    this.save_editor();
                    this.editing = false;
                    this.unfocus();
                    cx.notify();
                }),
            ));
            root = root.child(bar);
        } else if keyboard <= 0.0 {
            let can_back = self.can_back();
            let can_fwd = self.can_forward();
            let tabs = self.history.len().max(1);
            root = root.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .h(px(BOTTOM_NAV_HEIGHT))
                    .px_4()
                    .child(icon_btn_plain(
                        Icon::ChevronLeft,
                        if can_back { p.text } else { p.border },
                        cx.listener(|this, _ev, _window, cx| {
                            this.back();
                            cx.notify();
                        }),
                    ))
                    .child(icon_btn_plain(
                        Icon::ChevronRight,
                        if can_fwd { p.text } else { p.border },
                        cx.listener(|this, _ev, _window, cx| {
                            this.forward();
                            cx.notify();
                        }),
                    ))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .w(px(64.0))
                            .h(px(MIN_TARGET))
                            .rounded_full()
                            .when(self.palette_open, |d| d.bg(rgb(p.secondary_bg)))
                            .child(icon(Icon::Plus, p.accent, 28.0))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _ev, _window, cx| {
                                    this.palette_open = true;
                                    this.focus_field(Field::Search);
                                    cx.notify();
                                }),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .w(px(64.0))
                            .h(px(MIN_TARGET))
                            .rounded_full()
                            .when(self.tab == Tab::Notes && !show_note, |d| {
                                d.bg(rgb(p.secondary_bg))
                            })
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .size(px(26.0))
                                    .rounded(px(7.0))
                                    .border_2()
                                    .border_color(rgb(p.text))
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::BOLD)
                                    .child(tabs.to_string()),
                            )
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _ev, _window, cx| {
                                    this.tab = Tab::Notes;
                                    this.selected = None;
                                    this.editing = false;
                                    this.unfocus();
                                    cx.notify();
                                }),
                            ),
                    )
                    .child(icon_btn_plain(
                        Icon::Dots,
                        p.text,
                        cx.listener(|this, _ev, _window, cx| {
                            this.sheet = true;
                            cx.notify();
                        }),
                    )),
            );
        }

        let obstruction = bottom_obstruction(safe.bottom, keyboard);
        if obstruction > 0.0 {
            root = root.child(div().w_full().h(px(obstruction)));
        }

        if self.drawer_open {
            root = root.child(self.render_drawer(p, cx));
        }
        if self.right_drawer {
            root = root.child(self.render_right_drawer(p, cx));
        }
        if self.palette_open {
            root = root.child(self.render_palette(p, cx));
        }
        if self.sheet {
            root = root.child(self.render_sheet(p, cx));
        }
        if let Some(menu) = self.render_menu(p, cx) {
            root = root.child(menu);
        }
        root
    }
}

#[cfg(test)]
mod material_tests {
    use super::*;

    #[test]
    fn seed_scheme_differs_dark_light_and_by_seed() {
        let dark = palette(DEFAULT_SEED, true);
        let light = palette(DEFAULT_SEED, false);
        assert_ne!(dark.bg, light.bg);
        assert_ne!(dark.accent, palette(0x2e7d32, true).accent);
        // M3 on-primary must contrast with primary.
        assert_ne!(dark.accent, dark.on_accent);
        assert_ne!(light.accent, light.on_accent);
    }

    #[test]
    fn default_palette_is_near_black_charcoal_with_clay_accent() {
        let dark = palette(DEFAULT_SEED, true);
        assert_eq!(dark.bg, 0x0b0b0b);
        assert_eq!(dark.surface, 0x1f1f1f);
        assert_eq!(dark.accent, 0xda7757);
        assert_eq!(SEED_CHOICES[0].1, DEFAULT_SEED);
        let light = palette(DEFAULT_SEED, false);
        assert_eq!(light.bg, 0xfafafa);
        assert_eq!(light.surface, 0xffffff);
    }

    #[test]
    fn state_layer_blends_toward_on_color() {
        assert_eq!(state_layer(0x000000, 0xffffff, 0.0), 0x000000);
        assert_eq!(state_layer(0x000000, 0xffffff, 1.0), 0xffffff);
        let mid = state_layer(0x000000, 0xffffff, 0.08);
        assert!(mid > 0 && mid < 0xffffff);
    }
}
