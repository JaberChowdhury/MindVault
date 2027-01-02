//! Integrated terminal panel: Bezel's terminal emulator + grid view,
//! with the host PTY the crate deliberately leaves to us.
//!
//! `crates/terminal` (bezel-terminal 0.3.2) owns the escape-sequence
//! state machine ([`terminal::emulator::Emulator`], alacritty-backed)
//! and the paint ([`terminal::view::TerminalElement`]); its docs are
//! explicit that "the PTY itself is the host's job". The host here is
//! `portable-pty`: a real PTY per tab, the user's `$SHELL` spawned in
//! the vault root, a reader thread per tab feeding bytes through a
//! channel, and keystrokes encoded by the crate's own
//! [`terminal::view::keystroke_bytes`] so kitty-protocol, app-cursor
//! and friends behave exactly as upstream intends.
//!
//! Panel state (open, height) persists per vault like the sidebars;
//! the shells themselves are session state and are never restored —
//! reopening the panel spawns a fresh shell in the vault.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

use gpui::{AnyElement, Context, FocusHandle, prelude::*, px};
use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};
use terminal::emulator::Emulator;
use terminal::view::{GridSnapshot, KeyEvent, TerminalElement, keystroke_bytes, paste_bytes};
use theme::Theme;
use ui::icons::glyph;
use ui::stack;
use ui::widgets::Icons as _;

use crate::app::NotesApp;

/// The panel's key context, so terminal keys mean the terminal only
/// while it holds the keyboard.
pub(crate) const TERMINAL_CONTEXT: &str = "MindVaultTerminal";

pub(crate) const DEFAULT_HEIGHT: f32 = 260.0;
const MIN_HEIGHT: f32 = 120.0;
const MAX_HEIGHT: f32 = 720.0;
/// How often the drain loop wakes while the panel is open and idle.
/// Output is drained on render too; this only guarantees a render
/// happens. While output is flowing the loop polls at one 120Hz
/// frame instead ([`POLL_BUSY`]) — the old flat 40ms capped
/// terminal output at 25 presented frames/sec however fast the
/// shell produced it.
const POLL: Duration = Duration::from_millis(40);
const POLL_BUSY: Duration = Duration::from_micros(8_333);

/// Marker for the height drag, like the sidebar dividers'.
pub(crate) struct TerminalDrag;

enum TermEvent {
    Data(Vec<u8>),
    Exit,
}

/// One shell in one PTY.
pub(crate) struct TermTab {
    id: u64,
    title: String,
    emulator: Emulator,
    writer: Box<dyn Write + Send>,
    master: Box<dyn MasterPty + Send>,
    child: Box<dyn Child + Send + Sync>,
    events: Receiver<TermEvent>,
    exited: bool,
    cols: u16,
    rows: u16,
}

impl TermTab {
    fn spawn(id: u64, cwd: &Path) -> Result<Self, String> {
        let shell = default_shell();
        let pair = native_pty_system()
            .openpty(PtySize {
                rows: 24,
                cols: 80,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|error| format!("Could not open a terminal: {error}"))?;
        let mut command = CommandBuilder::new(&shell);
        command.cwd(cwd);
        command.env("TERM", "xterm-256color");
        command.env("COLORTERM", "truecolor");
        let child = pair
            .slave
            .spawn_command(command)
            .map_err(|error| format!("Could not start {shell}: {error}"))?;
        // The slave side belongs to the child now; keeping our copy
        // would stop EOF ever reaching the reader.
        drop(pair.slave);
        let mut reader = pair
            .master
            .try_clone_reader()
            .map_err(|error| format!("Could not read the terminal: {error}"))?;
        let writer = pair
            .master
            .take_writer()
            .map_err(|error| format!("Could not write the terminal: {error}"))?;
        let (sender, events) = channel::<TermEvent>();
        std::thread::spawn(move || read_loop(&mut reader, &sender));
        let title = Path::new(&shell)
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("shell")
            .to_string();
        Ok(Self {
            id,
            title,
            emulator: Emulator::new(80, 24),
            writer,
            master: pair.master,
            child,
            events,
            exited: false,
            cols: 80,
            rows: 24,
        })
    }

    /// Feed everything the reader thread has delivered into the
    /// emulator. Returns whether anything changed (so the poll loop
    /// only repaints on output). Emulator replies (device-attribute
    /// answers and the like) go straight back to the PTY.
    fn drain(&mut self) -> bool {
        let mut changed = false;
        loop {
            match self.events.try_recv() {
                Ok(TermEvent::Data(bytes)) => {
                    let reply = self.emulator.feed(&bytes);
                    if !reply.is_empty() {
                        crate::diagnostics::warn_on_err(
                            "writing terminal reply to PTY",
                            self.writer.write_all(&reply),
                        );
                        crate::diagnostics::warn_on_err(
                            "flushing terminal PTY",
                            self.writer.flush(),
                        );
                    }
                    changed = true;
                }
                Ok(TermEvent::Exit) => {
                    if !self.exited {
                        self.exited = true;
                        self.title = format!("{} (exited)", self.title);
                        changed = true;
                    }
                }
                Err(_) => break,
            }
        }
        changed
    }

    fn write_input(&mut self, bytes: &[u8]) {
        if self.exited || bytes.is_empty() {
            return;
        }
        crate::diagnostics::warn_on_err(
            "writing input to terminal PTY",
            self.writer.write_all(bytes),
        );
        crate::diagnostics::warn_on_err("flushing terminal PTY", self.writer.flush());
    }

    /// The grid measured a new size: resize the emulator now and the
    /// PTY with it (the shell gets SIGWINCH from the kernel).
    fn resize(&mut self, cols: u16, rows: u16) {
        let cols = cols.max(2);
        let rows = rows.max(1);
        if (cols, rows) == (self.cols, self.rows) {
            return;
        }
        self.cols = cols;
        self.rows = rows;
        self.emulator.resize(cols, rows);
        crate::diagnostics::warn_on_err(
            "resizing terminal PTY",
            self.master
                .resize(PtySize {
                    rows,
                    cols,
                    pixel_width: 0,
                    pixel_height: 0,
                })
                .map_err(|error| error.to_string()),
        );
    }

    fn snapshot(&self) -> GridSnapshot {
        GridSnapshot {
            lines: self.emulator.lines(),
            cursor: self.emulator.cursor(),
            images: Vec::new(),
        }
    }
}

fn read_loop(reader: &mut (dyn std::io::Read + Send), sender: &Sender<TermEvent>) {
    let mut buffer = [0u8; 8192];
    loop {
        match reader.read(&mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(read) => {
                if sender
                    .send(TermEvent::Data(buffer[..read].to_vec()))
                    .is_err()
                {
                    return;
                }
            }
        }
    }
    // The tab may already be closed; nobody left to notify.
    drop(sender.send(TermEvent::Exit));
}

/// The shell to spawn: `$SHELL`, else bash/sh on Unix and
/// PowerShell on Windows (see `platform::shell_from`). Pure over
/// its inputs so it can be tested; this wrapper pins the host OS.
pub(crate) fn shell_from(env_shell: Option<&str>, exists: impl Fn(&str) -> bool) -> String {
    crate::platform::shell_from(crate::platform::current_os(), env_shell, exists)
}

fn default_shell() -> String {
    shell_from(std::env::var("SHELL").ok().as_deref(), |path| {
        Path::new(path).exists()
    })
}

/// The bottom panel: tabs of shells, which one is showing, and the
/// persisted open/height.
pub(crate) struct TerminalPanel {
    pub(crate) open: bool,
    pub(crate) height: f32,
    tabs: Vec<TermTab>,
    active: Option<u64>,
    next_id: u64,
    focus: FocusHandle,
    pub(crate) focus_next: bool,
    poll_task: Option<gpui::Task<()>>,
    /// A spawn failed once; do not retry (and re-report) every frame
    /// until the user toggles the panel again.
    spawn_failed: bool,
}

impl TerminalPanel {
    pub(crate) fn new(cx: &mut Context<NotesApp>) -> Self {
        Self {
            open: false,
            height: DEFAULT_HEIGHT,
            tabs: Vec::new(),
            active: None,
            next_id: 1,
            focus: cx.focus_handle(),
            focus_next: false,
            poll_task: None,
            spawn_failed: false,
        }
    }

    pub(crate) fn focus_handle(&self) -> FocusHandle {
        self.focus.clone()
    }

    fn active_tab(&mut self) -> Option<&mut TermTab> {
        let active = self.active?;
        self.tabs.iter_mut().find(|tab| tab.id == active)
    }
}

impl NotesApp {
    /// Ctrl+` / the command: show or hide the panel. Opening spawns
    /// the first shell (in the vault) and takes the keyboard; closing
    /// hands it back to the editor. Open/height write through to the
    /// per-vault state like every other panel.
    pub(crate) fn toggle_terminal(&mut self, cx: &mut Context<Self>) {
        self.terminal.open = !self.terminal.open;
        if self.terminal.open {
            self.terminal.spawn_failed = false;
            self.ensure_terminal_tab(cx);
            self.terminal.focus_next = true;
            self.start_terminal_poll(cx);
        } else {
            self.refocus_editor();
        }
        self.persist_state(cx);
        cx.notify();
    }

    /// A fresh shell tab in the vault, shown and focused.
    pub(crate) fn new_terminal_tab(&mut self, cx: &mut Context<Self>) {
        self.terminal.open = true;
        self.terminal.spawn_failed = false;
        self.spawn_terminal_tab(cx);
        self.terminal.focus_next = true;
        self.start_terminal_poll(cx);
        self.persist_state(cx);
        cx.notify();
    }

    pub(crate) fn ensure_terminal_tab(&mut self, cx: &mut Context<Self>) {
        if self.terminal.tabs.is_empty() && !self.terminal.spawn_failed {
            self.spawn_terminal_tab(cx);
        }
    }

    fn spawn_terminal_tab(&mut self, cx: &mut Context<Self>) {
        let cwd = self
            .vault_path
            .clone()
            .or_else(crate::platform::home_dir)
            .unwrap_or_else(|| PathBuf::from("."));
        let id = self.terminal.next_id;
        self.terminal.next_id += 1;
        match TermTab::spawn(id, &cwd) {
            Ok(tab) => {
                self.terminal.active = Some(tab.id);
                self.terminal.tabs.push(tab);
            }
            Err(error) => {
                self.terminal.spawn_failed = true;
                self.show_notice(error, cx);
            }
        }
    }

    fn close_terminal_tab(&mut self, id: u64, cx: &mut Context<Self>) {
        if let Some(index) = self.terminal.tabs.iter().position(|tab| tab.id == id) {
            let mut tab = self.terminal.tabs.remove(index);
            crate::diagnostics::warn_on_err("killing closed terminal shell", tab.child.kill());
            if self.terminal.active == Some(id) {
                self.terminal.active = self
                    .terminal
                    .tabs
                    .get(index.min(self.terminal.tabs.len().saturating_sub(1)))
                    .map(|tab| tab.id);
            }
        }
        if self.terminal.tabs.is_empty() {
            self.terminal.open = false;
            self.persist_state(cx);
        }
        cx.notify();
    }

    /// Drain every tab's PTY into its emulator. Called from render
    /// (so a frame never paints stale output) and from the poll loop
    /// (so output paints at all when nothing else is happening).
    pub(crate) fn drain_terminal(&mut self) -> bool {
        let mut changed = false;
        for tab in &mut self.terminal.tabs {
            changed |= tab.drain();
        }
        changed
    }

    fn start_terminal_poll(&mut self, cx: &mut Context<Self>) {
        if self.terminal.poll_task.is_some() {
            return;
        }
        self.terminal.poll_task = Some(cx.spawn(async move |this, cx| {
            // Adaptive: busy output polls per 120Hz frame, an idle
            // shell at the old 40ms — no extra idle wake-ups.
            let mut wait = POLL;
            loop {
                cx.background_executor().timer(wait).await;
                let outcome = this.update(cx, |this, cx| {
                    if !this.terminal.open {
                        this.terminal.poll_task = None;
                        return None;
                    }
                    let changed = this.drain_terminal();
                    if changed {
                        cx.notify();
                    }
                    Some(changed)
                });
                match outcome {
                    Ok(Some(changed)) => wait = if changed { POLL_BUSY } else { POLL },
                    _ => break,
                }
            }
        }));
    }

    /// Send text to the active shell as if typed (screenshot hook).
    pub(crate) fn terminal_type(&mut self, text: &str) {
        if let Some(tab) = self.terminal.active_tab() {
            tab.write_input(text.as_bytes());
        }
    }

    pub(crate) fn render_terminal(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let active = self.terminal.active;
        let mut header = stack::row()
            .flex_none()
            .h(px(theme::layout::HEIGHT_34))
            .gap(px(theme::layout::space_4()))
            .px(px(theme::layout::space_8()))
            .items_center()
            .border_b_1()
            .border_color(theme.border)
            .child(
                theme
                    .icon(glyph::SquareTerminal)
                    .size(crate::ui_tokens::icon_14())
                    .text_color(theme.text_muted),
            );
        for tab in &self.terminal.tabs {
            let id = tab.id;
            let is_active = Some(id) == active;
            header = header.child(
                gpui::div()
                    .id(gpui::SharedString::from(format!("terminal-tab-{id}")))
                    .flex()
                    .items_center()
                    .gap(px(theme::layout::space_6()))
                    .px(px(theme::layout::space_8()))
                    .py(px(theme::layout::space_3()))
                    .rounded(px(theme::corner::radius(6.0)))
                    .when(is_active, |chip| chip.bg(theme.element_hover))
                    .cursor_pointer()
                    .text_size(crate::ui_tokens::TEXT_SMALL)
                    .text_color(if is_active {
                        theme.text
                    } else {
                        theme.text_muted
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.terminal.active = Some(id);
                        this.terminal.focus_next = true;
                        cx.notify();
                    }))
                    .child(tab.title.clone())
                    .child(
                        gpui::div()
                            .id(gpui::SharedString::from(format!("terminal-tab-close-{id}")))
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(crate::ui_tokens::icon_box(16.0))
                            .rounded(px(theme::corner::radius(4.0)))
                            .hover(|button| button.bg(theme.element_active))
                            .tooltip(|window, cx| {
                                ui::tooltip::Tooltip::text("Close terminal tab", window, cx)
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.close_terminal_tab(id, cx);
                            }))
                            .child(
                                theme
                                    .icon(glyph::X)
                                    .size(crate::ui_tokens::icon_11())
                                    .text_color(theme.text_muted),
                            ),
                    ),
            );
        }
        header = header
            .child(
                gpui::div()
                    .id("terminal-new-tab")
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(crate::ui_tokens::icon_box(24.0))
                    .rounded(px(theme::corner::radius(6.0)))
                    .cursor_pointer()
                    .hover(|button| button.bg(theme.element_hover))
                    .tooltip(|window, cx| ui::tooltip::Tooltip::text("New terminal", window, cx))
                    .on_click(cx.listener(|this, _, _, cx| this.new_terminal_tab(cx)))
                    .child(
                        theme
                            .icon(glyph::Plus)
                            .size(crate::ui_tokens::icon_14())
                            .text_color(theme.text_muted),
                    ),
            )
            .child(gpui::div().flex_1())
            .child(
                gpui::div()
                    .id("terminal-close-panel")
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(crate::ui_tokens::icon_box(24.0))
                    .rounded(px(theme::corner::radius(6.0)))
                    .cursor_pointer()
                    .hover(|button| button.bg(theme.element_hover))
                    .tooltip(|window, cx| {
                        ui::tooltip::Tooltip::text("Hide terminal (Ctrl+`)", window, cx)
                    })
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_terminal(cx)))
                    .child(
                        theme
                            .icon(glyph::ChevronDown)
                            .size(crate::ui_tokens::icon_14())
                            .text_color(theme.text_muted),
                    ),
            );

        // The grid element measures itself and asks the host for the
        // snapshot to paint; the host resizes emulator + PTY to the
        // measured geometry in the same callback (upstream's design).
        let weak = cx.entity().downgrade();
        let grid = TerminalElement::new(
            move |geometry, cx| {
                let app = weak.upgrade()?;
                app.update(cx, |this, _| {
                    let tab = this.terminal.active_tab()?;
                    tab.resize(geometry.cols, geometry.rows);
                    Some(tab.snapshot())
                })
            },
            true,
        )
        // Monospace font size (zoom included); family rides
        // `Theme::font_mono` like every other code surface.
        .with_text_size(self.fonts().effective_size(crate::fonts::FontSlot::Mono))
        .with_content_inset(gpui::Edges {
            top: px(theme::layout::LENGTH_4),
            right: px(theme::layout::LENGTH_8),
            bottom: px(theme::layout::LENGTH_4),
            left: px(theme::layout::LENGTH_8),
        });

        let body = gpui::div()
            .id("terminal-body")
            .flex_1()
            .min_h_0()
            .key_context(TERMINAL_CONTEXT)
            .track_focus(&self.terminal.focus)
            .cursor(gpui::CursorStyle::IBeam)
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    window.focus(&this.terminal.focus, cx);
                }),
            )
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                this.terminal_key_down(event, cx);
            }))
            .on_scroll(cx.listener(|this, event: &gpui::ScrollEvent, _, cx| {
                // pixel_delta's y is positive scrolling up, which is
                // into the emulator's history.
                let lines =
                    f32::from(event.delta.pixel_delta(px(theme::layout::LENGTH_18)).y) / 18.0;
                if lines != 0.0
                    && let Some(tab) = this.terminal.active_tab()
                {
                    // Scroll up (positive delta) goes into history.
                    tab.emulator.scroll(lines.round() as i32);
                    cx.notify();
                }
            }))
            .child(grid);

        stack::column()
            .id("terminal-panel")
            .flex_none()
            .h(px(self.terminal.height))
            .border_t_1()
            .border_color(theme.border)
            .bg(theme.content_bg())
            .on_drag_move::<TerminalDrag>(cx.listener(
                |this, event: &gpui::DragMoveEvent<TerminalDrag>, _, cx| {
                    let bottom = event.bounds.origin.y + event.bounds.size.height;
                    let height =
                        f32::from(bottom - event.event.position.y).clamp(MIN_HEIGHT, MAX_HEIGHT);
                    if (height - this.terminal.height).abs() > 0.5 {
                        this.terminal.height = height;
                        this.persist_state(cx);
                        cx.notify();
                    }
                },
            ))
            .child(
                gpui::div()
                    .id("terminal-resize")
                    .flex_none()
                    .h(px(theme::layout::HEIGHT_5))
                    .cursor(gpui::CursorStyle::ResizeUpDown)
                    .on_drag(TerminalDrag, |_, _, _, cx| cx.new(|_| gpui::Empty)),
            )
            .child(header)
            .child(body)
            .into_any_element()
    }

    fn terminal_key_down(&mut self, event: &gpui::KeyDownEvent, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        // The panel toggle and tab cycling are app chords; never feed
        // them to the shell.
        if keystroke.modifiers.control && matches!(keystroke.key.as_str(), "`" | "tab") {
            return;
        }
        // Ctrl+Shift+V pastes (keystroke_bytes deliberately leaves it
        // to the host); Ctrl+Shift+C is left for a future selection
        // copy and likewise not sent to the shell.
        if keystroke.modifiers.control && keystroke.modifiers.shift && keystroke.key == "v" {
            if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text())
                && let Some(tab) = self.terminal.active_tab()
            {
                let bytes = paste_bytes(&text, tab.emulator.bracketed_paste_mode());
                tab.write_input(&bytes);
            }
            cx.stop_propagation();
            return;
        }
        let Some(tab) = self.terminal.active_tab() else {
            return;
        };
        let mode = tab.emulator.keyboard_mode();
        if let Some(bytes) = keystroke_bytes(
            &keystroke.key,
            keystroke.key_char.as_deref(),
            None,
            &keystroke.modifiers,
            mode,
            KeyEvent::Press,
        ) {
            tab.emulator.scroll_to_bottom();
            tab.write_input(&bytes);
            cx.stop_propagation();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn shell_selection_prefers_env_then_bash_then_sh() {
        assert_eq!(
            shell_from(Some("/usr/bin/fish"), |_| false),
            "/usr/bin/fish"
        );
        assert_eq!(shell_from(Some("  "), |_| true), "/bin/bash");
        assert_eq!(shell_from(None, |path| path == "/bin/sh"), "/bin/sh");
        assert_eq!(shell_from(None, |_| false), "/bin/sh");
    }

    /// End to end over a real PTY: spawn a shell in a temp dir, type
    /// a command, and watch the emulator grid fill with its output.
    #[cfg(unix)]
    #[test]
    fn pty_shell_runs_a_command_in_the_cwd() {
        let dir =
            std::env::temp_dir().join(format!("mindvault-terminal-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let mut tab = TermTab::spawn(1, &dir).expect("spawn shell");
        tab.write_input(b"echo mindvault-terminal-ok; pwd\r");
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let mut screen = String::new();
        while std::time::Instant::now() < deadline {
            tab.drain();
            screen = (0..tab.emulator.rows())
                .map(|row| tab.emulator.row_text(row))
                .collect::<Vec<_>>()
                .join("\n");
            if screen.contains("mindvault-terminal-ok")
                && screen.contains(&dir.display().to_string())
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        let _ = tab.child.kill();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            screen.contains("mindvault-terminal-ok"),
            "echo output on grid:\n{screen}"
        );
        assert!(
            screen.contains(&dir.display().to_string()),
            "pwd is the spawn cwd:\n{screen}"
        );
    }
}
