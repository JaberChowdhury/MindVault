//! Vim modal editing: an Obsidian-compatible subset, opt-in per editor.
//!
//! Obsidian's vim mode is CodeMirror's: a source-text editor where a
//! "line" is a source line and the caret sits *on* a character. This
//! editor is a block editor, so the subset is mapped onto its model:
//!
//! * a line is a block in [`Mode::Blocks`] (a soft-break segment inside
//!   a block counts as its own line, as does each line of a fence), and
//!   a source line in [`Mode::Source`];
//! * the caret is an insertion point in every mode, so `$` and `e`
//!   land just past the last character and `Esc` does not step left.
//!   The block caret in normal/visual mode marks the mode, not a
//!   character the caret is "on".
//!
//! Supported: normal/insert/visual modes; `h j k l`, `w b e`, `0 ^ $`,
//! `gg`, `G` (counts go to a line), counts before motions and
//! operators (`3j`, `2w`, `3dd`, `2d2d`); `i a A I o O`; `dd`, `yy`,
//! `p`, `P`; operators over motions (`dw`, `d$`, `y2w`, `dj`, `dgg`);
//! visual `v` with motions, `d`, `y`, `x`, `p`, `o`; `x`; `u` and
//! `ctrl-r`; `Esc` (and `ctrl-[`) back to normal.
//!
//! Not supported: ex commands (`:`), search (`/ ? n N`), marks,
//! macros, named registers, text objects (`iw`, `a(`), visual-line /
//! visual-block, `f`/`t` motions, `.` repeat, insert-mode `ctrl-w`
//! and friends, and display-line motion (`j`/`k` move by logical
//! line, so a wrapped paragraph is one line). Unknown normal-mode
//! keys are swallowed rather than typed, as in vim.
//!
//! Keys arrive through a keystroke interceptor, which runs before key
//! bindings and before the platform delivers typed text: consuming a
//! keystroke there is the one place that keeps a normal-mode `j` from
//! both firing a binding and landing in the document. Insert mode
//! consumes nothing but `Esc`, so every existing chord, menu and IME
//! path behaves exactly as it does with vim off. A host with modal UI
//! of its own (settings, a palette) calls [`set_vim_suspended`] while
//! it is up, so `Esc` reaches the modal instead of the mode machine.

use super::*;

/// Which vim mode an editor is in. Only meaningful while vim is
/// enabled ([`Editor::set_vim_enabled`]); a disabled editor reports
/// [`VimMode::Normal`] and never consumes a key.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum VimMode {
    #[default]
    Normal,
    Insert,
    Visual,
}

impl VimMode {
    /// The status-bar spelling, Obsidian's: `-- NORMAL --` and kin.
    pub fn label(self) -> &'static str {
        match self {
            Self::Normal => "-- NORMAL --",
            Self::Insert => "-- INSERT --",
            Self::Visual => "-- VISUAL --",
        }
    }
}

/// Host-modal suspension, shared by every editor: while set, no editor
/// consumes a keystroke for vim. The host sets it from its own
/// keystroke interceptor (which is registered before any editor's, so
/// it runs first) whenever a dialog that owns `Esc` is open.
struct VimSuspended(bool);
impl gpui::Global for VimSuspended {}

/// Suspend (or resume) vim key handling in every editor. See the
/// module docs: a host calls this while its own modal UI is open.
pub fn set_vim_suspended(suspended: bool, cx: &mut App) {
    cx.set_global(VimSuspended(suspended));
}

fn vim_suspended(cx: &App) -> bool {
    cx.try_global::<VimSuspended>().is_some_and(|held| held.0)
}

/// The unnamed register: what `yy`/`dd`/visual `y` last took, and
/// whether `p` should put it on its own line(s) or inline.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Register {
    pub(crate) text: String,
    pub(crate) linewise: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Operator {
    Delete,
    Yank,
}

/// A half-typed command: `d`, `y` or `g` waiting for its second key,
/// with the count that preceded it (`2d` then `3d` deletes six).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Pending {
    op: Option<Operator>,
    goto: bool,
    count: Option<usize>,
}

/// The modal state one editor carries. Pure: [`Vim::feed`] turns a key
/// into an action without touching a document, which is what the unit
/// tests drive.
#[derive(Clone, Debug, Default)]
pub(crate) struct Vim {
    pub(crate) enabled: bool,
    pub(crate) mode: VimMode,
    count: Option<usize>,
    pending: Option<Pending>,
    pub(crate) register: Option<Register>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum VimKey {
    Char(char),
    Escape,
    CtrlR,
    Backspace,
    Delete,
    Enter,
    Tab,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Motion {
    Left,
    Right,
    Up,
    Down,
    WordNext,
    WordPrev,
    WordEnd,
    LineStart,
    FirstNonBlank,
    LineEnd,
    /// `gg`, or `3gg`/`3G` for line 3.
    DocStart,
    /// `G` with no count: the last line.
    DocEnd,
    /// Enter in normal mode: first non-blank of the next line.
    NextLineStart,
}

impl Motion {
    /// Whether an operator over this motion takes whole lines
    /// (`dj`, `dgg`) rather than a character range (`dw`, `d$`).
    fn linewise(self) -> bool {
        matches!(
            self,
            Self::Up | Self::Down | Self::DocStart | Self::DocEnd | Self::NextLineStart
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum InsertAt {
    /// `i`
    Caret,
    /// `a`
    AfterChar,
    /// `A`
    LineEnd,
    /// `I`
    FirstNonBlank,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum VimAction {
    Motion(Motion, usize),
    EnterInsert(InsertAt),
    /// `o` below, `O` above; lands in insert mode.
    OpenLine {
        below: bool,
    },
    ExitInsert,
    EnterVisual,
    ExitVisual,
    /// Visual `o`: swap the selection's ends.
    SwapVisualEnds,
    DeleteLines(usize),
    YankLines(usize),
    OperatorMotion {
        op: Operator,
        motion: Motion,
        count: usize,
        /// `3G`/`3gg` under an operator names a line, not a repeat.
        line: Option<usize>,
    },
    DeleteSelection,
    YankSelection,
    DeleteChars(usize),
    Paste {
        before: bool,
        count: usize,
    },
    Undo(usize),
    Redo(usize),
}

/// What feeding a key decided: leave it to the editor/host, swallow
/// it, or act.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum VimFeed {
    Pass,
    Consumed,
    Act(VimAction),
}

impl Vim {
    /// The half-typed command as the status bar shows it (`2d`, `g`),
    /// empty when nothing is pending.
    pub(crate) fn pending_label(&self) -> String {
        let mut label = String::new();
        if let Some(pending) = self.pending {
            if let Some(count) = pending.count {
                label.push_str(&count.to_string());
            }
            label.push(match (pending.op, pending.goto) {
                (Some(Operator::Delete), _) => 'd',
                (Some(Operator::Yank), _) => 'y',
                (None, true) => 'g',
                (None, false) => return label,
            });
        }
        if let Some(count) = self.count {
            label.push_str(&count.to_string());
        }
        label
    }

    fn take_count(&mut self) -> usize {
        self.count.take().unwrap_or(1)
    }

    fn clear(&mut self) {
        self.count = None;
        self.pending = None;
    }

    /// Feed one key. Mode changes happen here; document changes are
    /// the returned action's, for the editor to perform.
    pub(crate) fn feed(&mut self, key: VimKey) -> VimFeed {
        if !self.enabled {
            return VimFeed::Pass;
        }
        if self.mode == VimMode::Insert {
            return match key {
                VimKey::Escape => {
                    self.mode = VimMode::Normal;
                    self.clear();
                    VimFeed::Act(VimAction::ExitInsert)
                }
                _ => VimFeed::Pass,
            };
        }
        // Normal and visual share the grammar; visual differs in what
        // operators and `v`/`Esc` do, checked at each arm.
        let visual = self.mode == VimMode::Visual;
        match key {
            VimKey::Escape => {
                if self.pending.is_some() || self.count.is_some() {
                    self.clear();
                    VimFeed::Consumed
                } else if visual {
                    self.mode = VimMode::Normal;
                    VimFeed::Act(VimAction::ExitVisual)
                } else {
                    // A clean normal mode has nothing to back out of:
                    // leave Esc to menus, dialogs and the host.
                    VimFeed::Pass
                }
            }
            VimKey::CtrlR => {
                let count = self.take_count();
                self.pending = None;
                VimFeed::Act(VimAction::Redo(count))
            }
            VimKey::Backspace => self.motion(Motion::Left),
            VimKey::Left => self.motion(Motion::Left),
            VimKey::Right => self.motion(Motion::Right),
            VimKey::Up => self.motion(Motion::Up),
            VimKey::Down => self.motion(Motion::Down),
            VimKey::Home => self.motion(Motion::LineStart),
            VimKey::End => self.motion(Motion::LineEnd),
            VimKey::Enter => self.motion(Motion::NextLineStart),
            VimKey::Tab => {
                self.clear();
                VimFeed::Consumed
            }
            VimKey::Delete => {
                if visual {
                    self.mode = VimMode::Normal;
                    self.clear();
                    VimFeed::Act(VimAction::DeleteSelection)
                } else {
                    let count = self.take_count();
                    self.pending = None;
                    VimFeed::Act(VimAction::DeleteChars(count))
                }
            }
            VimKey::Char(c) => self.feed_char(c, visual),
        }
    }

    fn motion(&mut self, motion: Motion) -> VimFeed {
        if let Some(pending) = self.pending.take() {
            if pending.goto {
                // `g` then an arrow is not a command; drop both.
                self.clear();
                return VimFeed::Consumed;
            }
            if let Some(op) = pending.op {
                let count = pending.count.unwrap_or(1) * self.take_count();
                return VimFeed::Act(VimAction::OperatorMotion {
                    op,
                    motion,
                    count,
                    line: None,
                });
            }
        }
        let count = self.take_count();
        VimFeed::Act(VimAction::Motion(motion, count))
    }

    fn feed_char(&mut self, c: char, visual: bool) -> VimFeed {
        // Counts: a leading 0 is the line-start motion, later digits
        // extend the count (capped, so a held key cannot ask for a
        // billion-line delete).
        if c.is_ascii_digit() && !(c == '0' && self.count.is_none()) {
            let digit = c as usize - '0' as usize;
            self.count = Some((self.count.unwrap_or(0) * 10 + digit).min(100_000));
            return VimFeed::Consumed;
        }
        // The second key of a pending operator or `g`.
        if let Some(pending) = self.pending {
            let doubled = matches!(
                (pending.op, c),
                (Some(Operator::Delete), 'd') | (Some(Operator::Yank), 'y')
            );
            if doubled {
                self.pending = None;
                let count = pending.count.unwrap_or(1) * self.take_count();
                return VimFeed::Act(match pending.op {
                    Some(Operator::Delete) => VimAction::DeleteLines(count),
                    _ => VimAction::YankLines(count),
                });
            }
            if pending.goto && c == 'g' {
                self.pending = None;
                let line = self.count.take().or(pending.count);
                return VimFeed::Act(VimAction::Motion(Motion::DocStart, line.unwrap_or(1)));
            }
            if let Some(op) = pending.op {
                if let Some(motion) = motion_char(c) {
                    self.pending = None;
                    // `d3G` / `3dG` name a line; every other motion
                    // multiplies its counts.
                    let line = matches!(motion, Motion::DocStart | Motion::DocEnd)
                        .then(|| self.count.take().or(pending.count))
                        .flatten();
                    let count = pending.count.unwrap_or(1) * self.take_count();
                    return VimFeed::Act(VimAction::OperatorMotion {
                        op,
                        motion,
                        count,
                        line,
                    });
                }
                if c == 'g' {
                    // `dg` waits for the second g, keeping the operator.
                    self.pending = Some(Pending {
                        goto: true,
                        ..pending
                    });
                    return VimFeed::Consumed;
                }
            }
            // Anything else cancels the pending command and is itself
            // swallowed: `dz` does not fall through to `z`.
            self.clear();
            return VimFeed::Consumed;
        }
        if c == 'G' {
            // `G` alone is the last line; `3G` is line 3. Count 0
            // carries "no count was typed" to the executor.
            let line = self.count.take().unwrap_or(0);
            return VimFeed::Act(VimAction::Motion(Motion::DocEnd, line));
        }
        if let Some(motion) = motion_char(c) {
            return self.motion(motion);
        }
        match c {
            'g' => {
                self.pending = Some(Pending {
                    op: None,
                    goto: true,
                    count: self.count.take(),
                });
                VimFeed::Consumed
            }
            'd' | 'y' if visual => {
                self.mode = VimMode::Normal;
                self.clear();
                VimFeed::Act(if c == 'd' {
                    VimAction::DeleteSelection
                } else {
                    VimAction::YankSelection
                })
            }
            'd' | 'y' => {
                self.pending = Some(Pending {
                    op: Some(if c == 'd' {
                        Operator::Delete
                    } else {
                        Operator::Yank
                    }),
                    goto: false,
                    count: self.count.take(),
                });
                VimFeed::Consumed
            }
            'v' => {
                self.clear();
                if visual {
                    self.mode = VimMode::Normal;
                    VimFeed::Act(VimAction::ExitVisual)
                } else {
                    self.mode = VimMode::Visual;
                    VimFeed::Act(VimAction::EnterVisual)
                }
            }
            'i' | 'a' | 'A' | 'I' if !visual => {
                self.clear();
                self.mode = VimMode::Insert;
                VimFeed::Act(VimAction::EnterInsert(match c {
                    'a' => InsertAt::AfterChar,
                    'A' => InsertAt::LineEnd,
                    'I' => InsertAt::FirstNonBlank,
                    _ => InsertAt::Caret,
                }))
            }
            'o' if visual => {
                self.clear();
                VimFeed::Act(VimAction::SwapVisualEnds)
            }
            'o' | 'O' if !visual => {
                self.clear();
                self.mode = VimMode::Insert;
                VimFeed::Act(VimAction::OpenLine { below: c == 'o' })
            }
            'p' | 'P' => {
                let count = self.take_count();
                if visual {
                    self.mode = VimMode::Normal;
                }
                VimFeed::Act(VimAction::Paste {
                    before: c == 'P',
                    count,
                })
            }
            'x' if visual => {
                self.mode = VimMode::Normal;
                self.clear();
                VimFeed::Act(VimAction::DeleteSelection)
            }
            'x' => {
                let count = self.take_count();
                VimFeed::Act(VimAction::DeleteChars(count))
            }
            'u' => {
                let count = self.take_count();
                if visual {
                    self.mode = VimMode::Normal;
                }
                VimFeed::Act(VimAction::Undo(count))
            }
            // Space is `l` in vim.
            ' ' => self.motion(Motion::Right),
            _ => {
                self.clear();
                VimFeed::Consumed
            }
        }
    }
}

fn motion_char(c: char) -> Option<Motion> {
    Some(match c {
        'h' => Motion::Left,
        'l' => Motion::Right,
        'j' => Motion::Down,
        'k' => Motion::Up,
        'w' => Motion::WordNext,
        'b' => Motion::WordPrev,
        'e' => Motion::WordEnd,
        '0' => Motion::LineStart,
        '^' => Motion::FirstNonBlank,
        '$' => Motion::LineEnd,
        'G' => Motion::DocEnd,
        _ => return None,
    })
}

// ---- the document side -----------------------------------------------------
//
// Everything below performs the machine's actions on the block model.
// A "segment" is one editable text (a block's body, a fence's code, a
// table cell, a caption); a "line" is a segment or one `\n`-separated
// piece of it. Motions walk lines and segments, never painted rows.

type Seg<'a> = (usize, Part, &'a str);

fn segments(doc: &Doc) -> Vec<Seg<'_>> {
    let mut segs = Vec::new();
    for (ix, block) in doc.blocks.iter().enumerate() {
        for part in block.parts() {
            if let Some(text) = block.text_at(part) {
                segs.push((ix, part, text.text.as_str()));
            }
        }
    }
    segs
}

#[derive(Clone, Copy)]
struct Line {
    seg: usize,
    start: usize,
    end: usize,
}

fn lines(segs: &[Seg<'_>]) -> Vec<Line> {
    let mut out = Vec::new();
    for (seg, (_, _, text)) in segs.iter().enumerate() {
        let mut start = 0;
        for (ix, ch) in text.char_indices() {
            if ch == '\n' {
                out.push(Line {
                    seg,
                    start,
                    end: ix,
                });
                start = ix + 1;
            }
        }
        out.push(Line {
            seg,
            start,
            end: text.len(),
        });
    }
    out
}

fn line_cursor(segs: &[Seg<'_>], line: Line, offset: usize) -> Cursor {
    let (block, part, _) = segs[line.seg];
    Cursor::new(block, part, offset)
}

/// The line holding `at`, as an index into `lines`.
fn line_of(segs: &[Seg<'_>], lines: &[Line], at: Cursor) -> usize {
    let seg = segs
        .iter()
        .position(|(block, part, _)| *block == at.block && *part == at.part)
        .unwrap_or_else(|| {
            // A caret on a block with no editable part (a rule, an
            // image without a caption): the nearest segment at or
            // after it, else the last.
            segs.iter()
                .position(|(block, _, _)| *block >= at.block)
                .unwrap_or_else(|| segs.len().saturating_sub(1))
        });
    lines
        .iter()
        .rposition(|line| line.seg == seg && line.start <= at.offset)
        .or_else(|| lines.iter().position(|line| line.seg == seg))
        .unwrap_or(0)
}

fn first_non_blank(segs: &[Seg<'_>], line: Line) -> usize {
    let text = &segs[line.seg].2[line.start..line.end];
    let indent = text.len() - text.trim_start_matches([' ', '\t']).len();
    line.start + indent.min(text.len())
}

/// Byte offset of the `column`-th character of a line, clamped to its
/// end: how `j`/`k` keep a column across lines of different lengths.
fn column_offset(segs: &[Seg<'_>], line: Line, column: usize) -> usize {
    let text = &segs[line.seg].2[line.start..line.end];
    match text.char_indices().nth(column) {
        Some((ix, _)) => line.start + ix,
        None => line.end,
    }
}

fn char_column(segs: &[Seg<'_>], line: Line, offset: usize) -> usize {
    let end = offset.clamp(line.start, line.end);
    segs[line.seg].2[line.start..end].chars().count()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CharClass {
    Word,
    Punct,
    Space,
}

fn char_class(c: char) -> CharClass {
    if c.is_alphanumeric() || c == '_' {
        CharClass::Word
    } else if c.is_whitespace() {
        CharClass::Space
    } else {
        CharClass::Punct
    }
}

/// A char-by-char walk over the segments, with segment boundaries
/// reading as whitespace: what `w`/`b`/`e` scan with, so a word motion
/// never has to flatten the document to find the next word.
struct Scanner<'a> {
    segs: &'a [Seg<'a>],
    seg: usize,
    offset: usize,
}

impl Scanner<'_> {
    fn cursor(&self) -> Cursor {
        match self.segs.get(self.seg) {
            Some((block, part, text)) => Cursor::new(*block, *part, self.offset.min(text.len())),
            None => match self.segs.last() {
                Some((block, part, text)) => Cursor::new(*block, *part, text.len()),
                None => Cursor::default(),
            },
        }
    }

    /// The character at the scanner and where it sits, or `None` past
    /// the document's end. A segment boundary is a synthetic space
    /// sitting at the segment's end.
    fn peek(&self) -> Option<(Cursor, char)> {
        let (block, part, text) = self.segs.get(self.seg)?;
        match text[self.offset.min(text.len())..].chars().next() {
            Some(c) => Some((Cursor::new(*block, *part, self.offset), c)),
            None if self.seg + 1 < self.segs.len() => {
                Some((Cursor::new(*block, *part, text.len()), ' '))
            }
            None => None,
        }
    }

    fn advance(&mut self) -> Option<(Cursor, char)> {
        let (at, c) = self.peek()?;
        let text = self.segs[self.seg].2;
        if self.offset >= text.len() {
            self.seg += 1;
            self.offset = 0;
        } else {
            self.offset += c.len_utf8();
        }
        Some((at, c))
    }

    /// The character before the scanner, without moving it.
    fn peek_back(&self) -> Option<(Cursor, char)> {
        if self.offset > 0 {
            let (block, part, text) = self.segs.get(self.seg)?;
            let c = text[..self.offset.min(text.len())].chars().next_back()?;
            return Some((Cursor::new(*block, *part, self.offset - c.len_utf8()), c));
        }
        if self.seg == 0 {
            return None;
        }
        let (block, part, text) = self.segs.get(self.seg - 1)?;
        // The boundary itself, then that segment's last character.
        Some((Cursor::new(*block, *part, text.len()), ' '))
    }

    fn retreat(&mut self) -> Option<(Cursor, char)> {
        let (at, c) = self.peek_back()?;
        if self.offset > 0 {
            self.offset -= c.len_utf8();
        } else {
            self.seg -= 1;
            self.offset = self.segs[self.seg].2.len();
        }
        Some((at, c))
    }
}

fn scanner_at<'a>(segs: &'a [Seg<'a>], at: Cursor) -> Scanner<'a> {
    let seg = segs
        .iter()
        .position(|(block, part, _)| *block == at.block && *part == at.part)
        .unwrap_or_else(|| {
            segs.iter()
                .position(|(block, _, _)| *block >= at.block)
                .unwrap_or_else(|| segs.len().saturating_sub(1))
        });
    let offset = segs
        .get(seg)
        .map_or(0, |(_, _, text)| at.offset.min(text.len()));
    Scanner { segs, seg, offset }
}

fn word_next(segs: &[Seg<'_>], at: Cursor, count: usize) -> Cursor {
    let mut scan = scanner_at(segs, at);
    for _ in 0..count.max(1) {
        // Off the current run, over the whitespace, onto the next.
        if let Some((_, c)) = scan.peek()
            && char_class(c) != CharClass::Space
        {
            let class = char_class(c);
            while scan.peek().is_some_and(|(_, c)| char_class(c) == class) {
                scan.advance();
            }
        }
        while scan
            .peek()
            .is_some_and(|(_, c)| char_class(c) == CharClass::Space)
        {
            scan.advance();
        }
        if scan.peek().is_none() {
            break;
        }
    }
    scan.cursor()
}

fn word_end(segs: &[Seg<'_>], at: Cursor, count: usize) -> Cursor {
    let mut scan = scanner_at(segs, at);
    for _ in 0..count.max(1) {
        // At least one character, then whitespace, then the run: the
        // caret lands just past its last character.
        scan.advance();
        while scan
            .peek()
            .is_some_and(|(_, c)| char_class(c) == CharClass::Space)
        {
            scan.advance();
        }
        if let Some((_, c)) = scan.peek() {
            let class = char_class(c);
            while scan.peek().is_some_and(|(_, c)| char_class(c) == class) {
                scan.advance();
            }
        }
        if scan.peek().is_none() {
            break;
        }
    }
    scan.cursor()
}

fn word_prev(segs: &[Seg<'_>], at: Cursor, count: usize) -> Cursor {
    let mut scan = scanner_at(segs, at);
    for _ in 0..count.max(1) {
        while scan
            .peek_back()
            .is_some_and(|(_, c)| char_class(c) == CharClass::Space)
        {
            scan.retreat();
        }
        if let Some((_, c)) = scan.peek_back() {
            let class = char_class(c);
            while scan
                .peek_back()
                .is_some_and(|(_, c)| char_class(c) == class)
            {
                scan.retreat();
            }
        }
        if scan.peek_back().is_none() {
            break;
        }
    }
    scan.cursor()
}

/// Where a motion lands from `from`. `count` is a repeat, except for
/// `DocStart`/`DocEnd`, where it names a line (0 = the last, `G`).
fn motion_target(doc: &Doc, motion: Motion, count: usize, from: Cursor) -> Cursor {
    let segs = segments(doc);
    if segs.is_empty() {
        return from.clamp(doc);
    }
    let all = lines(&segs);
    let here = line_of(&segs, &all, from);
    let line = all[here];
    let target = match motion {
        Motion::Left | Motion::Right => {
            let column = char_column(&segs, line, from.offset);
            let column = if motion == Motion::Left {
                column.saturating_sub(count)
            } else {
                column + count
            };
            line_cursor(&segs, line, column_offset(&segs, line, column))
        }
        Motion::Up | Motion::Down | Motion::NextLineStart => {
            let index = if motion == Motion::Up {
                here.saturating_sub(count)
            } else {
                (here + count).min(all.len() - 1)
            };
            let target = all[index];
            let offset = if motion == Motion::NextLineStart {
                first_non_blank(&segs, target)
            } else {
                column_offset(&segs, target, char_column(&segs, line, from.offset))
            };
            line_cursor(&segs, target, offset)
        }
        Motion::LineStart => line_cursor(&segs, line, line.start),
        Motion::FirstNonBlank => line_cursor(&segs, line, first_non_blank(&segs, line)),
        Motion::LineEnd => {
            // `2$` is the end of the next line, as in vim.
            let index = (here + count.saturating_sub(1)).min(all.len() - 1);
            let target = all[index];
            line_cursor(&segs, target, target.end)
        }
        Motion::DocStart => {
            let index = count.saturating_sub(1).min(all.len() - 1);
            let target = all[index];
            line_cursor(&segs, target, first_non_blank(&segs, target))
        }
        Motion::DocEnd => {
            let index = if count == 0 {
                all.len() - 1
            } else {
                (count - 1).min(all.len() - 1)
            };
            let target = all[index];
            line_cursor(&segs, target, first_non_blank(&segs, target))
        }
        Motion::WordNext => word_next(&segs, from, count),
        Motion::WordPrev => word_prev(&segs, from, count),
        Motion::WordEnd => word_end(&segs, from, count),
    };
    target.clamp(doc)
}

impl Editor {
    /// Turn vim modal editing on or off for this editor. Enabling
    /// starts in normal mode, as Obsidian does; disabling leaves the
    /// caret and selection exactly where they are.
    pub fn set_vim_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.vim.enabled == enabled {
            return;
        }
        self.vim.enabled = enabled;
        self.vim.mode = VimMode::Normal;
        self.vim.clear();
        cx.emit(EditorEvent::VimStateChanged);
        cx.notify();
    }

    /// Put the editor in a vim mode directly — a host restoring a
    /// session, or driving the editor from its own UI. No-op while
    /// vim is disabled.
    pub fn set_vim_mode(&mut self, mode: VimMode, cx: &mut Context<Self>) {
        if !self.vim.enabled || self.vim.mode == mode {
            return;
        }
        self.vim.mode = mode;
        self.vim.clear();
        cx.emit(EditorEvent::VimStateChanged);
        cx.notify();
    }

    pub fn vim_enabled(&self) -> bool {
        self.vim.enabled
    }

    /// The current vim mode, for a status bar. [`VimMode::Normal`]
    /// while vim is disabled.
    pub fn vim_mode(&self) -> VimMode {
        self.vim.mode
    }

    /// The half-typed command (`2d`, `g`), for a status bar; empty
    /// when nothing is pending.
    pub fn vim_pending(&self) -> String {
        self.vim.pending_label()
    }

    /// Whether any of the editor's own menus is up: `Esc` belongs to
    /// it first, and insert mode is left alone entirely.
    fn vim_menu_open(&self) -> bool {
        self.slash.is_some()
            || self.mention.is_some()
            || self.wikilink.is_some()
            || self.tag.is_some()
            || self.pasted.is_some()
            || self.url_prompt.is_some()
            || self.block_menu.is_open()
            || self.language_menu.is_open()
            || self.table_menu.is_open()
            || self.text_menu.is_open()
            || self.image_menu.is_open()
    }

    /// One keystroke, through the mode machine. `true` when vim
    /// consumed it: the interceptor then stops it reaching bindings
    /// and the platform's text delivery.
    pub(crate) fn vim_keystroke(
        &mut self,
        keystroke: &gpui::Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.vim.enabled || vim_suspended(cx) {
            return false;
        }
        // An IME composition owns its keys, Esc included.
        if self.marked.is_some() {
            return false;
        }
        let Some(key) = vim_key(keystroke) else {
            return false;
        };
        if self.vim_menu_open() {
            if self.vim.mode == VimMode::Insert || key == VimKey::Escape {
                return false;
            }
            // A menu opened by mouse in normal/visual mode: the next
            // command dismisses it rather than typing under it.
            self.dismiss_menus();
            self.block_menu.close();
            self.language_menu.close();
            self.table_menu.close();
            self.text_menu.close();
            self.image_menu.close();
        }
        match self.vim.feed(key) {
            VimFeed::Pass => false,
            VimFeed::Consumed => {
                cx.emit(EditorEvent::VimStateChanged);
                cx.notify();
                true
            }
            VimFeed::Act(action) => {
                self.vim_act(action, window, cx);
                cx.emit(EditorEvent::VimStateChanged);
                cx.notify();
                true
            }
        }
    }

    fn vim_act(&mut self, action: VimAction, window: &mut Window, cx: &mut Context<Self>) {
        match action {
            VimAction::Motion(motion, count) => {
                let target = motion_target(&self.doc, motion, count, self.selection.head);
                self.head_to(target, self.vim.mode == VimMode::Visual);
            }
            VimAction::EnterInsert(at) => {
                let head = self.selection.head;
                let target = match at {
                    InsertAt::Caret => head,
                    InsertAt::AfterChar => motion_target(&self.doc, Motion::Right, 1, head),
                    InsertAt::LineEnd => motion_target(&self.doc, Motion::LineEnd, 1, head),
                    InsertAt::FirstNonBlank => {
                        motion_target(&self.doc, Motion::FirstNonBlank, 1, head)
                    }
                };
                self.head_to(target, false);
            }
            VimAction::ExitInsert | VimAction::ExitVisual => {
                let head = self.selection.head;
                self.head_to(head, false);
            }
            VimAction::EnterVisual => {
                if self.selection.is_collapsed() {
                    let head = self.selection.head;
                    self.selection = Selection::at(head);
                }
            }
            VimAction::SwapVisualEnds => {
                self.selection = Selection::new(self.selection.head, self.selection.anchor);
            }
            VimAction::OpenLine { below } => self.vim_open_line(below, cx),
            VimAction::DeleteLines(count) => self.vim_lines(Operator::Delete, count, cx),
            VimAction::YankLines(count) => self.vim_lines(Operator::Yank, count, cx),
            VimAction::OperatorMotion {
                op,
                motion,
                count,
                line,
            } => self.vim_operator_motion(op, motion, count, line, cx),
            VimAction::DeleteSelection => self.vim_selection(Operator::Delete, cx),
            VimAction::YankSelection => self.vim_selection(Operator::Yank, cx),
            VimAction::DeleteChars(count) => {
                let from = self.selection.head;
                let to = motion_target(&self.doc, Motion::Right, count, from);
                self.vim_delete_range(Selection::new(from, to), cx);
            }
            VimAction::Paste { before, count } => self.vim_paste(before, count, cx),
            VimAction::Undo(count) => {
                for _ in 0..count.max(1) {
                    self.undo(&Undo, window, cx);
                }
            }
            VimAction::Redo(count) => {
                for _ in 0..count.max(1) {
                    self.redo(&Redo, window, cx);
                }
            }
        }
    }

    /// Take `text` into the unnamed register and the clipboard, as
    /// Obsidian's vim does: a yank here pastes anywhere, and a copy
    /// made elsewhere pastes here (see [`Self::vim_paste`]).
    fn vim_register(&mut self, text: String, linewise: bool, cx: &mut Context<Self>) {
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(text.clone()));
        self.vim.register = Some(Register { text, linewise });
    }

    /// The markdown of a selection, for the register: the same
    /// spelling a copy would put on the clipboard.
    fn vim_range_text(&self, selection: Selection) -> String {
        let (start, end) = selection.clamp(&self.doc).ordered();
        if start.block == end.block && start.part == end.part {
            if let Some(text) = self
                .doc
                .blocks
                .get(start.block)
                .and_then(|block| block.text_at(start.part))
            {
                return text.text
                    [start.offset.min(text.text.len())..end.offset.min(text.text.len())]
                    .to_string();
            }
            return String::new();
        }
        let mut slice = self.doc.slice(selection);
        slice.normalize_with_options(&self.marks, self.indent_settings.parse_options());
        markdown::serialize_with_options(&slice, &self.marks, self.indent_settings.parse_options())
    }

    fn vim_delete_range(&mut self, selection: Selection, cx: &mut Context<Self>) {
        let (start, end) = selection.clamp(&self.doc).ordered();
        if start == end {
            return;
        }
        let text = self.vim_range_text(Selection::new(start, end));
        self.vim_register(text, false, cx);
        self.edit(EditKind::Delete, cx, |this| {
            let splice = this
                .doc
                .edit()
                .replace(Selection::new(start, end), Text::default());
            this.selection = Selection::at(splice.caret.clamp(&this.doc));
            vec![Delta::Spliced(splice)]
        });
    }

    fn vim_selection(&mut self, op: Operator, cx: &mut Context<Self>) {
        let selection = self.selection;
        if selection.is_collapsed() {
            // `v` then `d`/`y` with nothing swept out yet takes the
            // character at the caret, as in vim.
            let from = selection.head;
            let to = motion_target(&self.doc, Motion::Right, 1, from);
            let range = Selection::new(from, to);
            match op {
                Operator::Delete => self.vim_delete_range(range, cx),
                Operator::Yank => {
                    let text = self.vim_range_text(range);
                    self.vim_register(text, false, cx);
                }
            }
            return;
        }
        let (start, _) = selection.ordered();
        match op {
            Operator::Delete => self.vim_delete_range(selection, cx),
            Operator::Yank => {
                let text = self
                    .selected_source()
                    .unwrap_or_else(|| self.vim_range_text(selection));
                self.vim_register(text, false, cx);
                // A visual yank leaves the caret at the selection's
                // start, as in vim.
                self.head_to(start.clamp(&self.doc), false);
            }
        }
    }

    /// `dd`/`yy` and linewise operator motions: whole lines from the
    /// caret's, `count` of them. In a fence or the source that is
    /// text lines; in the blocks it is whole blocks; in a table cell
    /// or a caption it is that text alone, so `dd` in a table does
    /// not take the table with it.
    fn vim_lines(&mut self, op: Operator, count: usize, cx: &mut Context<Self>) {
        let at = self.selection.head.clamp(&self.doc);
        self.vim_line_range(op, at, count, true, cx);
    }

    fn vim_line_range(
        &mut self,
        op: Operator,
        at: Cursor,
        count: usize,
        forward: bool,
        cx: &mut Context<Self>,
    ) {
        let segs = segments(&self.doc);
        if segs.is_empty() {
            return;
        }
        let all = lines(&segs);
        let here = line_of(&segs, &all, at);
        let (first, last) = if forward {
            (here, (here + count.max(1) - 1).min(all.len() - 1))
        } else {
            (here.saturating_sub(count.max(1) - 1), here)
        };
        let (first_line, last_line) = (all[first], all[last]);
        let (first_block, first_part, _) = segs[first_line.seg];
        let (last_block, _, _) = segs[last_line.seg];
        let text_lines =
            first_line.seg == last_line.seg && (first_part == Part::Code || !self.blocks());
        if text_lines {
            let seg_len = segs[first_line.seg].2.len();
            let yanked = segs[first_line.seg].2[first_line.start..last_line.end].to_string();
            self.vim_register(format!("{yanked}\n"), true, cx);
            if op == Operator::Yank {
                return;
            }
            // Take the trailing newline with the lines, or the
            // preceding one at the segment's end, so no blank line
            // is left where they were.
            let (from, to) = if last_line.end < seg_len {
                (first_line.start, last_line.end + 1)
            } else if first_line.start > 0 {
                (first_line.start - 1, last_line.end)
            } else {
                (first_line.start, last_line.end)
            };
            let range = Selection::new(
                Cursor::new(first_block, first_part, from),
                Cursor::new(first_block, first_part, to),
            );
            self.edit(EditKind::Delete, cx, |this| {
                let splice = this.doc.edit().replace(range, Text::default());
                this.selection = Selection::at(splice.caret.clamp(&this.doc));
                vec![Delta::Spliced(splice)]
            });
            let caret = motion_target(&self.doc, Motion::FirstNonBlank, 1, self.selection.head);
            self.head_to(caret, false);
            return;
        }
        if matches!(first_part, Part::Cell { .. } | Part::Caption) && first_block == last_block {
            let text = segs[first_line.seg].2.to_string();
            let text_len = text.len();
            self.vim_register(text, false, cx);
            if op == Operator::Delete {
                let range = Selection::new(
                    Cursor::new(first_block, first_part, 0),
                    Cursor::new(first_block, first_part, text_len),
                );
                self.edit(EditKind::Delete, cx, |this| {
                    let splice = this.doc.edit().replace(range, Text::default());
                    this.selection = Selection::at(splice.caret.clamp(&this.doc));
                    vec![Delta::Spliced(splice)]
                });
            }
            return;
        }
        // Whole blocks, exactly the ones the lines sit in: children
        // of a deleted list item stay, as they would if its source
        // line were deleted in Obsidian.
        let range = first_block..(last_block + 1).min(self.doc.blocks.len());
        let yanked = {
            let slice = Doc {
                blocks: self.doc.blocks[range.clone()].to_vec(),
            };
            let mut text = markdown::serialize_with_options(
                &slice,
                &self.marks,
                self.indent_settings.parse_options(),
            );
            if !text.ends_with('\n') {
                text.push('\n');
            }
            text
        };
        self.vim_register(yanked, true, cx);
        if op == Operator::Yank {
            return;
        }
        let landed = range.start;
        self.edit(EditKind::Structure, cx, |this| {
            let span = range.clone();
            this.doc.edit().blocks.drain(span.clone());
            this.doc.edit().repair();
            let block = landed.min(this.doc.blocks.len().saturating_sub(1));
            this.selection = Selection::at(Cursor::new(block, Part::Body, 0).clamp(&this.doc));
            vec![Delta::Moved { at: span, to: None }]
        });
        let caret = motion_target(&self.doc, Motion::FirstNonBlank, 1, self.selection.head);
        self.head_to(caret, false);
    }

    fn vim_operator_motion(
        &mut self,
        op: Operator,
        motion: Motion,
        count: usize,
        line: Option<usize>,
        cx: &mut Context<Self>,
    ) {
        let from = self.selection.head.clamp(&self.doc);
        if motion.linewise() {
            // Whole lines between the caret's and the motion's,
            // inclusive, in whichever direction it reaches.
            let target = match motion {
                Motion::DocStart => motion_target(&self.doc, motion, line.unwrap_or(1), from),
                Motion::DocEnd => motion_target(&self.doc, motion, line.unwrap_or(0), from),
                _ => motion_target(&self.doc, motion, count, from),
            };
            let segs = segments(&self.doc);
            let all = lines(&segs);
            let here = line_of(&segs, &all, from);
            let there = line_of(&segs, &all, target);
            let (start, span) = if there >= here {
                (from, there - here + 1)
            } else {
                (target, here - there + 1)
            };
            self.vim_line_range(op, start, span, true, cx);
            return;
        }
        let target = motion_target(&self.doc, motion, count, from);
        let range = Selection::new(from, target);
        match op {
            Operator::Delete => self.vim_delete_range(range, cx),
            Operator::Yank => {
                let (start, end) = range.ordered();
                let text = self.vim_range_text(Selection::new(start, end));
                self.vim_register(text, false, cx);
            }
        }
    }

    fn vim_paste(&mut self, before: bool, count: usize, cx: &mut Context<Self>) {
        // Visual `p` puts the register over the selection. The
        // register is kept (vim swaps them; this subset does not).
        if !self.selection.is_collapsed() {
            let register = self.vim.register.clone();
            let selection = self.selection;
            self.edit(EditKind::Delete, cx, |this| {
                let splice = this.doc.edit().replace(selection, Text::default());
                this.selection = Selection::at(splice.caret.clamp(&this.doc));
                vec![Delta::Spliced(splice)]
            });
            self.vim.register = register;
        }
        let register = match self.vim.register.clone() {
            Some(register) => register,
            None => {
                // Nothing yanked yet: paste the clipboard, linewise
                // when it ends in a newline, as Obsidian decides it.
                let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) else {
                    return;
                };
                if text.is_empty() {
                    return;
                }
                Register {
                    linewise: text.ends_with('\n'),
                    text,
                }
            }
        };
        let at = self.selection.head.clamp(&self.doc);
        if register.linewise {
            self.vim_paste_lines(&register.text, before, count, at, cx);
            return;
        }
        let text = register.text.repeat(count.max(1));
        if at.part == Part::Code || !self.blocks() {
            self.paste_literal(&text, cx);
            return;
        }
        // Markdown in, marks restored, but without the paste menu or
        // URL handling a clipboard paste gets: `p` puts back what
        // was yanked, nothing more.
        self.edit(EditKind::Structure, cx, |this| {
            let removed = this.selection;
            let before_blocks = this.doc.blocks.len();
            let head = this.doc.edit().splice(
                removed,
                markdown::parse_with_options(
                    &text,
                    &this.marks,
                    this.indent_settings.parse_options(),
                ),
            );
            this.selection = Selection::at(head.clamp(&this.doc));
            vec![Delta::Spliced(Splice {
                removed,
                caret: head,
                blocks: this.doc.blocks.len() as isize - before_blocks as isize,
            })]
        });
    }

    fn vim_paste_lines(
        &mut self,
        text: &str,
        before: bool,
        count: usize,
        at: Cursor,
        cx: &mut Context<Self>,
    ) {
        let body = text.trim_end_matches('\n');
        if at.part == Part::Code || !self.blocks() {
            // Text lines below (or above) the caret's, keeping its
            // column's line intact; the caret lands on the first
            // pasted line.
            let segs = segments(&self.doc);
            let all = lines(&segs);
            let line = all[line_of(&segs, &all, at)];
            let repeated = vec![body; count.max(1)].join("\n");
            let (offset, inserted, caret) = if before {
                (line.start, format!("{repeated}\n"), line.start)
            } else {
                (line.end, format!("\n{repeated}"), line.end + 1)
            };
            let range = Selection::at(Cursor::new(at.block, at.part, offset));
            self.edit(EditKind::Structure, cx, |this| {
                let splice = this.doc.edit().replace(range, Text::plain(inserted));
                this.selection =
                    Selection::at(Cursor::new(at.block, at.part, caret).clamp(&this.doc));
                vec![Delta::Spliced(splice)]
            });
            let caret = motion_target(&self.doc, Motion::FirstNonBlank, 1, self.selection.head);
            self.head_to(caret, false);
            return;
        }
        // Blocks below (or above) the caret's block — after the block
        // itself, not its subtree, matching source-line paste.
        let parsed = markdown::parse_with_options(
            &vec![body; count.max(1)].join("\n\n"),
            &self.marks,
            self.indent_settings.parse_options(),
        );
        if parsed.blocks.is_empty() {
            return;
        }
        let insert_at = if before {
            at.block
        } else {
            (at.block + 1).min(self.doc.blocks.len())
        };
        let pasted = parsed.blocks.len();
        self.edit(EditKind::Structure, cx, |this| {
            this.doc
                .edit()
                .blocks
                .splice(insert_at..insert_at, parsed.blocks);
            this.doc.edit().repair();
            this.selection = Selection::at(Cursor::new(insert_at, Part::Body, 0).clamp(&this.doc));
            vec![Delta::Opened {
                at: insert_at,
                count: pasted,
            }]
        });
        let caret = motion_target(&self.doc, Motion::FirstNonBlank, 1, self.selection.head);
        self.head_to(caret, false);
    }

    /// `o`/`O`: a fresh line below/above, in insert mode. A list item
    /// opens another item, a heading a paragraph, a fence a line of
    /// code with the current line's indent.
    fn vim_open_line(&mut self, below: bool, cx: &mut Context<Self>) {
        let at = self.selection.head.clamp(&self.doc);
        if at.part == Part::Code || !self.blocks() {
            let segs = segments(&self.doc);
            let all = lines(&segs);
            let line = all[line_of(&segs, &all, at)];
            let seg_text = segs[line.seg].2;
            let indent = &seg_text[line.start..first_non_blank(&segs, line)];
            let (offset, inserted, caret) = if below {
                (line.end, format!("\n{indent}"), line.end + 1 + indent.len())
            } else {
                (line.start, format!("{indent}\n"), line.start + indent.len())
            };
            let range = Selection::at(Cursor::new(at.block, at.part, offset));
            self.edit(EditKind::Structure, cx, |this| {
                let splice = this.doc.edit().replace(range, Text::plain(inserted));
                this.selection =
                    Selection::at(Cursor::new(at.block, at.part, caret).clamp(&this.doc));
                vec![Delta::Spliced(splice)]
            });
            return;
        }
        if let Part::Cell { row, column } = at.part {
            let target_row = if below { row + 1 } else { row.max(1) };
            self.edit(EditKind::Structure, cx, |this| {
                this.doc.edit().insert_row(at.block, target_row);
                this.selection = Selection::at(
                    Cursor::new(
                        at.block,
                        Part::Cell {
                            row: target_row.max(1),
                            column,
                        },
                        0,
                    )
                    .clamp(&this.doc),
                );
                vec![Delta::Cells {
                    block: at.block,
                    row: Some(target_row.max(1)),
                    column: None,
                }]
            });
            return;
        }
        if at.part == Part::Caption {
            let insert_at = if below {
                (at.block + 1).min(self.doc.blocks.len())
            } else {
                at.block
            };
            self.edit(EditKind::Structure, cx, |this| {
                let indent = this
                    .doc
                    .blocks
                    .get(at.block)
                    .map_or(0, |block| block.indent);
                this.doc.edit().blocks.insert(
                    insert_at,
                    Block::at(BlockKind::Paragraph(Text::default()), indent).into(),
                );
                this.doc.edit().repair();
                this.selection =
                    Selection::at(Cursor::new(insert_at, Part::Body, 0).clamp(&this.doc));
                vec![Delta::Opened {
                    at: insert_at,
                    count: 1,
                }]
            });
            return;
        }
        // Split at the block's end (or start): the tail kind is the
        // editor's own "another of these" rule, shared with Enter.
        let len = self
            .doc
            .blocks
            .get(at.block)
            .and_then(|block| block.text_at(Part::Body))
            .map_or(0, |text| text.text.len());
        self.edit(EditKind::Structure, cx, |this| {
            let new = if below {
                this.doc.edit().split(at.block, len)
            } else {
                this.doc.edit().split(at.block, 0);
                at.block
            };
            this.selection = Selection::at(Cursor::new(new, Part::Body, 0).clamp(&this.doc));
            vec![Delta::Opened { at: new, count: 1 }]
        });
    }
}

/// A keystroke as the machine reads it, or `None` for keys vim does
/// not claim: modified chords (the host's and editor's own), function
/// keys, and shift-modified specials (shift-arrow selection stays
/// the editor's).
fn vim_key(keystroke: &gpui::Keystroke) -> Option<VimKey> {
    let modifiers = keystroke.modifiers;
    if modifiers.alt || modifiers.platform || modifiers.function {
        return None;
    }
    if modifiers.control {
        return match keystroke.key.as_str() {
            "r" if !modifiers.shift => Some(VimKey::CtrlR),
            "[" => Some(VimKey::Escape),
            _ => None,
        };
    }
    match keystroke.key.as_str() {
        "escape" => Some(VimKey::Escape),
        "backspace" if !modifiers.shift => Some(VimKey::Backspace),
        "delete" if !modifiers.shift => Some(VimKey::Delete),
        "enter" if !modifiers.shift => Some(VimKey::Enter),
        "tab" if !modifiers.shift => Some(VimKey::Tab),
        "left" if !modifiers.shift => Some(VimKey::Left),
        "right" if !modifiers.shift => Some(VimKey::Right),
        "up" if !modifiers.shift => Some(VimKey::Up),
        "down" if !modifiers.shift => Some(VimKey::Down),
        "home" if !modifiers.shift => Some(VimKey::Home),
        "end" if !modifiers.shift => Some(VimKey::End),
        "space" => Some(VimKey::Char(' ')),
        _ => keystroke
            .key_char
            .as_deref()
            .and_then(|chars| chars.chars().next())
            .filter(|c| !c.is_control())
            .map(VimKey::Char),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn enabled() -> Vim {
        Vim {
            enabled: true,
            ..Vim::default()
        }
    }

    fn feed(vim: &mut Vim, keys: &str) -> VimFeed {
        let mut last = VimFeed::Pass;
        for c in keys.chars() {
            last = vim.feed(VimKey::Char(c));
        }
        last
    }

    #[test]
    fn disabled_passes_everything() {
        let mut vim = Vim::default();
        assert_eq!(vim.feed(VimKey::Char('j')), VimFeed::Pass);
        assert_eq!(vim.feed(VimKey::Escape), VimFeed::Pass);
    }

    #[test]
    fn insert_consumes_only_escape() {
        let mut vim = enabled();
        assert_eq!(
            feed(&mut vim, "i"),
            VimFeed::Act(VimAction::EnterInsert(InsertAt::Caret))
        );
        assert_eq!(vim.mode, VimMode::Insert);
        assert_eq!(feed(&mut vim, "j"), VimFeed::Pass);
        assert_eq!(vim.feed(VimKey::CtrlR), VimFeed::Pass);
        assert_eq!(
            vim.feed(VimKey::Escape),
            VimFeed::Act(VimAction::ExitInsert)
        );
        assert_eq!(vim.mode, VimMode::Normal);
    }

    #[test]
    fn clean_normal_escape_passes_through() {
        // Menus and host dialogs keep their Esc.
        let mut vim = enabled();
        assert_eq!(vim.feed(VimKey::Escape), VimFeed::Pass);
        // But a half-typed command is vim's to cancel.
        feed(&mut vim, "2d");
        assert_eq!(vim.pending_label(), "2d");
        assert_eq!(vim.feed(VimKey::Escape), VimFeed::Consumed);
        assert_eq!(vim.pending_label(), "");
        assert_eq!(vim.feed(VimKey::Escape), VimFeed::Pass);
    }

    #[test]
    fn counts_multiply_across_operators() {
        let mut vim = enabled();
        assert_eq!(
            feed(&mut vim, "3j"),
            VimFeed::Act(VimAction::Motion(Motion::Down, 3))
        );
        assert_eq!(
            feed(&mut vim, "2d3d"),
            VimFeed::Act(VimAction::DeleteLines(6))
        );
        assert_eq!(feed(&mut vim, "yy"), VimFeed::Act(VimAction::YankLines(1)));
        assert_eq!(
            feed(&mut vim, "d2w"),
            VimFeed::Act(VimAction::OperatorMotion {
                op: Operator::Delete,
                motion: Motion::WordNext,
                count: 2,
                line: None,
            })
        );
        assert_eq!(
            feed(&mut vim, "10l"),
            VimFeed::Act(VimAction::Motion(Motion::Right, 10))
        );
        // A leading zero is the motion, not a count.
        assert_eq!(
            feed(&mut vim, "0"),
            VimFeed::Act(VimAction::Motion(Motion::LineStart, 1))
        );
    }

    #[test]
    fn goto_lines() {
        let mut vim = enabled();
        assert_eq!(
            feed(&mut vim, "gg"),
            VimFeed::Act(VimAction::Motion(Motion::DocStart, 1))
        );
        assert_eq!(
            feed(&mut vim, "3gg"),
            VimFeed::Act(VimAction::Motion(Motion::DocStart, 3))
        );
        assert_eq!(
            feed(&mut vim, "G"),
            VimFeed::Act(VimAction::Motion(Motion::DocEnd, 0))
        );
        assert_eq!(
            feed(&mut vim, "2G"),
            VimFeed::Act(VimAction::Motion(Motion::DocEnd, 2))
        );
        assert_eq!(
            feed(&mut vim, "dG"),
            VimFeed::Act(VimAction::OperatorMotion {
                op: Operator::Delete,
                motion: Motion::DocEnd,
                count: 1,
                line: None,
            })
        );
    }

    #[test]
    fn visual_operators_and_exit() {
        let mut vim = enabled();
        assert_eq!(feed(&mut vim, "v"), VimFeed::Act(VimAction::EnterVisual));
        assert_eq!(
            feed(&mut vim, "2w"),
            VimFeed::Act(VimAction::Motion(Motion::WordNext, 2))
        );
        assert_eq!(vim.mode, VimMode::Visual);
        assert_eq!(feed(&mut vim, "y"), VimFeed::Act(VimAction::YankSelection));
        assert_eq!(vim.mode, VimMode::Normal);
        feed(&mut vim, "v");
        assert_eq!(
            vim.feed(VimKey::Escape),
            VimFeed::Act(VimAction::ExitVisual)
        );
        feed(&mut vim, "v");
        assert_eq!(feed(&mut vim, "v"), VimFeed::Act(VimAction::ExitVisual));
    }

    #[test]
    fn unknown_keys_are_swallowed_not_typed() {
        let mut vim = enabled();
        assert_eq!(feed(&mut vim, "z"), VimFeed::Consumed);
        assert_eq!(feed(&mut vim, ":"), VimFeed::Consumed);
        // A cancelled operator swallows its second key too.
        assert_eq!(feed(&mut vim, "dz"), VimFeed::Consumed);
        assert_eq!(vim.pending_label(), "");
    }

    #[test]
    fn undo_redo_and_insert_entries() {
        let mut vim = enabled();
        assert_eq!(feed(&mut vim, "u"), VimFeed::Act(VimAction::Undo(1)));
        assert_eq!(vim.feed(VimKey::CtrlR), VimFeed::Act(VimAction::Redo(1)));
        for (key, at) in [
            ('a', InsertAt::AfterChar),
            ('A', InsertAt::LineEnd),
            ('I', InsertAt::FirstNonBlank),
        ] {
            let mut vim = enabled();
            assert_eq!(
                vim.feed(VimKey::Char(key)),
                VimFeed::Act(VimAction::EnterInsert(at))
            );
            assert_eq!(vim.mode, VimMode::Insert);
        }
        let mut vim = enabled();
        assert_eq!(
            feed(&mut vim, "o"),
            VimFeed::Act(VimAction::OpenLine { below: true })
        );
        assert_eq!(vim.mode, VimMode::Insert);
    }

    fn at(block: usize, offset: usize) -> Cursor {
        Cursor::new(block, Part::Body, offset)
    }

    #[test]
    fn motions_walk_blocks_as_lines() {
        let doc = markdown::parse("one two\n\nthree four five\n\nsix");
        // j/k keep the character column, clamped to the line.
        assert_eq!(motion_target(&doc, Motion::Down, 1, at(0, 4)), at(1, 4));
        assert_eq!(motion_target(&doc, Motion::Down, 2, at(0, 6)), at(2, 3));
        assert_eq!(motion_target(&doc, Motion::Up, 5, at(2, 2)), at(0, 2));
        // h/l stop at the line's edges.
        assert_eq!(motion_target(&doc, Motion::Left, 9, at(1, 3)), at(1, 0));
        assert_eq!(motion_target(&doc, Motion::Right, 99, at(1, 3)), at(1, 15));
        assert_eq!(motion_target(&doc, Motion::LineEnd, 2, at(0, 0)), at(1, 15));
        assert_eq!(motion_target(&doc, Motion::DocEnd, 0, at(0, 0)), at(2, 0));
        assert_eq!(motion_target(&doc, Motion::DocStart, 2, at(2, 0)), at(1, 0));
    }

    #[test]
    fn word_motions_cross_blocks_and_punctuation() {
        let doc = markdown::parse("foo, bar-baz\n\nqux");
        // w: punctuation is its own word, blocks are whitespace.
        assert_eq!(motion_target(&doc, Motion::WordNext, 1, at(0, 0)), at(0, 3));
        assert_eq!(motion_target(&doc, Motion::WordNext, 2, at(0, 0)), at(0, 5));
        assert_eq!(motion_target(&doc, Motion::WordNext, 4, at(0, 0)), at(0, 9));
        assert_eq!(motion_target(&doc, Motion::WordNext, 5, at(0, 0)), at(1, 0));
        // e lands just past the word's last character.
        assert_eq!(motion_target(&doc, Motion::WordEnd, 1, at(0, 0)), at(0, 3));
        assert_eq!(motion_target(&doc, Motion::WordEnd, 2, at(0, 0)), at(0, 8));
        // b back to word starts.
        assert_eq!(motion_target(&doc, Motion::WordPrev, 1, at(1, 0)), at(0, 9));
        assert_eq!(motion_target(&doc, Motion::WordPrev, 2, at(0, 9)), at(0, 5));
    }

    #[test]
    fn fence_lines_are_lines() {
        let doc = markdown::parse("```\nalpha\nbeta\ngamma\n```");
        let code = |offset| Cursor::new(0, Part::Code, offset);
        assert_eq!(motion_target(&doc, Motion::Down, 1, code(2)), code(8));
        assert_eq!(motion_target(&doc, Motion::LineEnd, 1, code(7)), code(10));
        assert_eq!(motion_target(&doc, Motion::DocEnd, 0, code(0)), code(11));
    }
}
