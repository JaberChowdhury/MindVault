//! Built-in Linter (Obsidian Linter parity): format-on-save plus
//! explicit "lint current file" / "lint whole vault" commands.
//!
//! Data safety is the design constraint, ahead of coverage:
//!
//! * **Opt-in.** Format-on-save ships off; nothing rewrites a note
//!   until the user turns it on or runs a lint command. Opinionated
//!   rules (YAML keys, heading capitalization, emphasis style,
//!   file-name/heading sync) also ship off; only spacing rules that
//!   cannot change meaning ship on.
//! * **Frontmatter byte-exact except intended edits.** The block is
//!   split off with [`crate::frontmatter::split`] and rejoined
//!   verbatim. YAML rules only replace the single-line `title:` value
//!   or insert missing `title:`/`date:`/`tags:` lines just before the
//!   closing fence; existing lines, comments, key order, quoting and
//!   line endings are never touched. `date:` and `tags:` are only
//!   ever added when absent, never overwritten.
//! * **Code is untouched.** Fenced code (``` / ~~~), indented code,
//!   `$$` math blocks and inline code spans pass through verbatim —
//!   no trailing-space stripping, no emphasis conversion, no
//!   capitalization inside them.
//! * **Idempotent.** `lint(lint(x)) == lint(x)` for every rule
//!   combination; the tests pin this over a corpus of messy notes,
//!   including CRLF and frontmatter-only files. Line terminators are
//!   preserved per line, so a CRLF note stays CRLF.
//! * **Kanban boards are skipped** by the app layer (their
//!   `## Lane` / card layout is machine-managed; see `kanban.rs`).
//!
//! The engine is pure: [`lint`] takes the whole file text, the
//! per-vault [`LinterConfig`] and a [`LintContext`] (file stem +
//! today's date, injected so tests are deterministic) and returns
//! the new text plus, for the rename-to-heading mode, the file stem
//! the app should rename to. Applying the result (editor buffer,
//! disk, rename + link rewrite) is `NotesApp`'s job in `app.rs`.
//!
//! Settings UI: [`settings_section`] renders Settings → Linter with
//! a toggle per rule and a segmented control per enum setting; every
//! control writes through immediately via
//! `NotesApp::update_linter` (per-vault `.mindvault/state.json`).

use std::collections::BTreeMap;

use gpui::{AnyElement, Context, SharedString, prelude::*, px};
use theme::Theme;
use ui::stack;
use ui::widgets::Controls as _;

use crate::app::NotesApp;
use crate::frontmatter;

// ---- configuration ---------------------------------------------------------

/// How heading text is capitalized when the rule is on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum HeadingCapitalization {
    /// Every Word Capitalized (small words stay lowercase mid-title).
    #[default]
    Title,
    /// First word capitalized, the rest lowercase.
    Sentence,
}

impl HeadingCapitalization {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Title => "Title Case",
            Self::Sentence => "Sentence case",
        }
    }
}

/// Which delimiter emphasis/strong use when the rule is on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum EmphasisStyle {
    /// `*italic*` and `**bold**`.
    #[default]
    Asterisk,
    /// `_italic_` and `__bold__`.
    Underscore,
}

impl EmphasisStyle {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Asterisk => "*asterisk*",
            Self::Underscore => "_underscore_",
        }
    }

    fn delimiter(self) -> char {
        match self {
            Self::Asterisk => '*',
            Self::Underscore => '_',
        }
    }
}

/// File name ⇄ first heading synchronization.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum FileNameHeading {
    /// No synchronization.
    #[default]
    Off,
    /// The first `#` heading is made to match the file name
    /// (inserted at the top when the note has no H1).
    HeadingFromFileName,
    /// The file is renamed to match the first `#` heading
    /// (the app performs the rename + link rewrite).
    FileNameFromHeading,
}

impl FileNameHeading {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::HeadingFromFileName => "Heading = file name",
            Self::FileNameFromHeading => "File name = heading",
        }
    }
}

fn default_true() -> bool {
    true
}

fn default_max_blank_lines() -> u8 {
    1
}

/// Per-vault linter configuration, persisted in
/// `.mindvault/state.json` (see `vault_config.rs`). Every field has
/// a serde default so state files from before the linter — or with
/// individual rules missing — load with the shipped defaults.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct LinterConfig {
    /// Run the enabled rules on every save (manual, autosave, close,
    /// quit flush). Off by default: formatting is opt-in.
    #[serde(default)]
    pub(crate) format_on_save: bool,
    /// Ensure YAML `title:` matches the file name (creates
    /// frontmatter when the note has none).
    #[serde(default)]
    pub(crate) yaml_title: bool,
    /// Ensure YAML `date:` exists (`YYYY-MM-DD` of first lint;
    /// an existing value is never overwritten).
    #[serde(default)]
    pub(crate) yaml_date: bool,
    /// Ensure YAML `tags:` exists (inserted as `tags: []`;
    /// an existing value is never touched).
    #[serde(default)]
    pub(crate) yaml_tags: bool,
    /// Exactly one space after the `#`s of a heading.
    #[serde(default = "default_true")]
    pub(crate) heading_spacing: bool,
    /// Blank line before and after every heading.
    #[serde(default = "default_true")]
    pub(crate) blank_lines_around_headings: bool,
    /// Blank line before and after every list.
    #[serde(default = "default_true")]
    pub(crate) blank_lines_around_lists: bool,
    /// Blank line before and after every fenced code block.
    #[serde(default = "default_true")]
    pub(crate) blank_lines_around_code: bool,
    /// Strip trailing spaces/tabs (never inside code).
    #[serde(default = "default_true")]
    pub(crate) trailing_spaces: bool,
    /// Collapse runs of blank lines, drop blank lines at the very
    /// end of the body, end the file with one newline.
    #[serde(default = "default_true")]
    pub(crate) multiple_blank_lines: bool,
    /// How many consecutive blank lines the rule above allows.
    #[serde(default = "default_max_blank_lines")]
    pub(crate) max_blank_lines: u8,
    /// Capitalize heading text per `heading_capitalization_style`.
    #[serde(default)]
    pub(crate) heading_capitalization: bool,
    #[serde(default)]
    pub(crate) heading_capitalization_style: HeadingCapitalization,
    /// File name ⇄ first heading synchronization mode.
    #[serde(default)]
    pub(crate) file_name_heading: FileNameHeading,
    /// Renumber ordered lists (`1. 1. 1.` → `1. 2. 3.`; the first
    /// item keeps its number, so a list starting at 3 stays at 3).
    #[serde(default = "default_true")]
    pub(crate) ordered_list_renumber: bool,
    /// Normalize emphasis delimiters per `emphasis_style`.
    #[serde(default)]
    pub(crate) emphasis_style_enabled: bool,
    #[serde(default)]
    pub(crate) emphasis_style: EmphasisStyle,
}

impl Default for LinterConfig {
    fn default() -> Self {
        Self {
            format_on_save: false,
            yaml_title: false,
            yaml_date: false,
            yaml_tags: false,
            heading_spacing: true,
            blank_lines_around_headings: true,
            blank_lines_around_lists: true,
            blank_lines_around_code: true,
            trailing_spaces: true,
            multiple_blank_lines: true,
            max_blank_lines: default_max_blank_lines(),
            heading_capitalization: false,
            heading_capitalization_style: HeadingCapitalization::default(),
            file_name_heading: FileNameHeading::default(),
            ordered_list_renumber: true,
            emphasis_style_enabled: false,
            emphasis_style: EmphasisStyle::default(),
        }
    }
}

impl LinterConfig {
    /// Clamp values a hand-edited state file could break.
    pub(crate) fn sanitize(&mut self) {
        self.max_blank_lines = self.max_blank_lines.clamp(1, 3);
    }

    fn any_yaml(&self) -> bool {
        self.yaml_title || self.yaml_date || self.yaml_tags
    }
}

/// Everything outside the file text the rules need. Injected so the
/// engine stays pure and tests are deterministic.
pub(crate) struct LintContext<'a> {
    /// File name without extension (`None` for an untitled note, in
    /// which case the title/heading-from-name rules do nothing).
    pub(crate) file_stem: Option<&'a str>,
    /// Today as `YYYY-MM-DD`, for the YAML date rule.
    pub(crate) today: &'a str,
}

/// The result of one lint pass.
pub(crate) struct LintOutcome {
    /// The full file text (frontmatter + body) after linting.
    pub(crate) text: String,
    /// In `FileNameFromHeading` mode: the stem the file should be
    /// renamed to, when it differs from the current one.
    pub(crate) rename_to_stem: Option<String>,
}

// ---- engine ----------------------------------------------------------------

/// Lint one note's full text. Pure and idempotent: linting the
/// output again (with the renamed stem, in rename mode) is a no-op.
pub(crate) fn lint(source: &str, config: &LinterConfig, context: &LintContext) -> LintOutcome {
    let mut config = config.clone();
    config.sanitize();
    let config = &config;

    let (frontmatter_block, body) = frontmatter::split(source);
    // Body first: in rename-to-heading mode the file is about to be
    // renamed, so the YAML title must use the *new* stem — using the
    // old one made the next pass rewrite the title (not idempotent).
    let (body, rename_to_stem) = lint_body(&body, config, context);
    let effective = LintContext {
        file_stem: rename_to_stem.as_deref().or(context.file_stem),
        today: context.today,
    };
    let (frontmatter_block, body) = lint_yaml(frontmatter_block, body, config, &effective);
    LintOutcome {
        text: frontmatter::join(frontmatter_block.as_deref(), &body),
        rename_to_stem,
    }
}

/// The YAML rules. Returns the (possibly created/edited) frontmatter
/// block and the body. When no YAML rule is on, or nothing needs to
/// change, both come back byte-identical to the split.
fn lint_yaml(
    block: Option<String>,
    body: String,
    config: &LinterConfig,
    context: &LintContext,
) -> (Option<String>, String) {
    if !config.any_yaml() {
        return (block, body);
    }
    let title = context
        .file_stem
        .map(str::trim)
        .filter(|stem| !stem.is_empty());

    let Some(block) = block else {
        // No frontmatter: create one holding exactly the enabled
        // keys, in title/date/tags order. A BOM stays in front of
        // the fence, where it was.
        let (bom, body) = match body.strip_prefix('\u{feff}') {
            Some(rest) => ("\u{feff}", rest.to_string()),
            None => ("", body),
        };
        let mut lines = vec![format!("{bom}---")];
        if config.yaml_title
            && let Some(title) = title
        {
            lines.push(format!("title: {}", yaml_scalar(title)));
        }
        if config.yaml_date {
            lines.push(format!("date: {}", context.today));
        }
        if config.yaml_tags {
            lines.push("tags: []".to_string());
        }
        if lines.len() == 1 {
            // Only the title rule was on and there is no file name
            // to title it with: do not create an empty block.
            return (None, format!("{bom}{body}"));
        }
        lines.push("---".to_string());
        let block = format!("{}\n", lines.join("\n"));
        // One blank line between a fresh block and a non-empty body
        // that does not already start with one.
        let body = if body.is_empty() || body.starts_with('\n') || body.starts_with('\r') {
            body
        } else {
            format!("\n{body}")
        };
        return (Some(block), body);
    };

    // Existing block: edit lines in place. Split keeping terminators
    // so untouched lines stay byte-exact (CRLF included).
    let mut lines = split_lines(&block);
    // The closing fence is the last non-empty line; insertions go
    // just before it, in the block's own line-ending style.
    let Some(close) = lines.iter().rposition(|line| !line.text.trim().is_empty()) else {
        return (Some(block), body);
    };
    let ending = lines
        .iter()
        .map(|line| line.term.as_str())
        .find(|term| !term.is_empty())
        .unwrap_or("\n")
        .to_string();

    let key_line = |lines: &[Line], key: &str| {
        lines[..close].iter().position(|line| {
            top_level_key(&line.text).is_some_and(|found| found.eq_ignore_ascii_case(key))
        })
    };

    let mut insert: Vec<String> = Vec::new();
    if config.yaml_title
        && let Some(title) = title
    {
        match key_line(&lines, "title") {
            Some(index) => {
                // Replace only a plain single-line scalar; a block
                // scalar, list or flow value is the user's data and
                // is left alone. An already-correct title keeps its
                // exact original bytes (quoting included).
                let current = lines[index]
                    .text
                    .split_once(':')
                    .map(|(_, value)| value.trim())
                    .unwrap_or_default();
                let plain = !current.starts_with(['|', '>', '[', '{', '&', '*', '!']);
                if plain && unquote_yaml(current) != title {
                    let key = lines[index]
                        .text
                        .split_once(':')
                        .map(|(key, _)| key.to_string())
                        .unwrap_or_else(|| "title".to_string());
                    lines[index].text = format!("{key}: {}", yaml_scalar(title));
                }
            }
            None => insert.push(format!("title: {}", yaml_scalar(title))),
        }
    }
    if config.yaml_date && key_line(&lines, "date").is_none() {
        insert.push(format!("date: {}", context.today));
    }
    if config.yaml_tags && key_line(&lines, "tags").is_none() && key_line(&lines, "tag").is_none() {
        insert.push("tags: []".to_string());
    }

    if insert.is_empty() {
        // Nothing to add; the title replacement above (if any) is
        // already in `lines`, everything else is byte-exact.
        return (Some(join_lines(&lines)), body);
    }
    // The line before the closing fence might lack a terminator only
    // when it *is* the fence; give inserted lines the block ending
    // and make sure the preceding line ends before them.
    if close > 0 && lines[close - 1].term.is_empty() {
        lines[close - 1].term = ending.clone();
    }
    let inserted: Vec<Line> = insert
        .into_iter()
        .map(|text| Line {
            text,
            term: ending.clone(),
        })
        .collect();
    lines.splice(close..close, inserted);
    (Some(join_lines(&lines)), body)
}

/// The top-level YAML key of a line (`title:` → `title`), or `None`
/// for indented/nested lines, comments and non-key lines. Only
/// column-0 keys count: a nested `title:` under another key is not
/// the note's title.
fn top_level_key(line: &str) -> Option<&str> {
    if line.starts_with([' ', '\t', '#', '-']) {
        return None;
    }
    let (key, _) = line.split_once(':')?;
    let key = key.trim_end();
    if key.is_empty()
        || !key
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | ' '))
    {
        return None;
    }
    Some(key)
}

/// A YAML plain scalar when safe, double-quoted (with escapes)
/// otherwise, so a file name like `Q&A: notes #1` cannot break the
/// frontmatter it lands in.
fn yaml_scalar(value: &str) -> String {
    let needs_quotes = value.is_empty()
        || value.trim() != value
        || value.starts_with([
            '!', '&', '*', '[', ']', '{', '}', ',', '#', '|', '>', '@', '`', '"', '\'', '%', '-',
            '?', ':', '.',
        ])
        || value.contains(": ")
        || value.contains(" #")
        || value.ends_with(':')
        || matches!(
            value.to_ascii_lowercase().as_str(),
            "true" | "false" | "null" | "yes" | "no" | "on" | "off" | "~"
        )
        || value.parse::<f64>().is_ok();
    if needs_quotes {
        format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
    } else {
        value.to_string()
    }
}

/// Strip one layer of YAML quoting for comparison purposes.
fn unquote_yaml(value: &str) -> String {
    let value = value.trim();
    if value.len() >= 2 && value.starts_with('"') && value.ends_with('"') {
        value[1..value.len() - 1]
            .replace("\\\"", "\"")
            .replace("\\\\", "\\")
    } else if value.len() >= 2 && value.starts_with('\'') && value.ends_with('\'') {
        value[1..value.len() - 1].replace("''", "'")
    } else {
        // A trailing ` # comment` is not part of a plain scalar.
        value
            .split_once(" #")
            .map(|(scalar, _)| scalar.trim_end())
            .unwrap_or(value)
            .to_string()
    }
}

// ---- body lines ------------------------------------------------------------

/// One body line: text without its terminator, plus the terminator
/// exactly as found (`\n`, `\r\n`, `\r`, or empty at EOF). Keeping
/// terminators per line is what lets untouched lines — code above
/// all — round-trip byte-exact in CRLF and mixed-ending files.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Line {
    text: String,
    term: String,
}

fn split_lines(source: &str) -> Vec<Line> {
    let mut lines = Vec::new();
    let mut rest = source;
    while !rest.is_empty() {
        match rest.find(['\n', '\r']) {
            Some(index) => {
                let term_len = if rest[index..].starts_with("\r\n") {
                    2
                } else {
                    1
                };
                lines.push(Line {
                    text: rest[..index].to_string(),
                    term: rest[index..index + term_len].to_string(),
                });
                rest = &rest[index + term_len..];
            }
            None => {
                lines.push(Line {
                    text: rest.to_string(),
                    term: String::new(),
                });
                rest = "";
            }
        }
    }
    lines
}

fn join_lines(lines: &[Line]) -> String {
    let mut out = String::new();
    for line in lines {
        out.push_str(&line.text);
        out.push_str(&line.term);
    }
    out
}

/// What a body line is, for the spacing rules. Code/math content is
/// `Protected`: no rule rewrites it, and blank-line insertion only
/// happens at fence boundaries, never inside.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Blank,
    Heading,
    ListItem,
    /// Indented continuation of the list item above.
    ListContinuation,
    FenceStart,
    FenceEnd,
    Protected,
    Text,
}

/// Classify every line, tracking fenced code, `$$` math and
/// indented code. Classification reads the original text; the
/// transforms below never change a line's kind (a heading stays a
/// heading, a list item stays a list item), which is what keeps
/// the pipeline idempotent.
fn classify(lines: &[Line]) -> Vec<Kind> {
    let mut kinds = Vec::with_capacity(lines.len());
    let mut fence: Option<(char, usize)> = None;
    let mut math = false;
    let mut in_list = false;
    for (index, line) in lines.iter().enumerate() {
        let text = &line.text;
        let trimmed = text.trim();
        if let Some((marker, len)) = fence {
            if is_fence_close(text, marker, len) {
                fence = None;
                kinds.push(Kind::FenceEnd);
            } else {
                kinds.push(Kind::Protected);
            }
            continue;
        }
        if math {
            if trimmed == "$$" {
                math = false;
            }
            kinds.push(Kind::Protected);
            continue;
        }
        if trimmed.is_empty() {
            kinds.push(Kind::Blank);
            continue;
        }
        if let Some(open) = fence_open(text) {
            fence = Some(open);
            in_list = false;
            kinds.push(Kind::FenceStart);
            continue;
        }
        if trimmed == "$$" {
            math = true;
            in_list = false;
            kinds.push(Kind::Protected);
            continue;
        }
        if heading_level(text).is_some() {
            in_list = false;
            kinds.push(Kind::Heading);
            continue;
        }
        if list_item(text).is_some() {
            in_list = true;
            kinds.push(Kind::ListItem);
            continue;
        }
        let indent = indent_width(text);
        if in_list && indent >= 2 {
            kinds.push(Kind::ListContinuation);
            continue;
        }
        in_list = false;
        // Indented code: 4+ columns after a blank line (or at the
        // very start). After a paragraph it is a lazy continuation,
        // after a list item it was handled above.
        let previous_blank = index == 0 || kinds[index - 1] == Kind::Blank;
        if indent >= 4 && previous_blank {
            kinds.push(Kind::Protected);
            continue;
        }
        kinds.push(Kind::Text);
    }
    kinds
}

/// ATX heading level (`#`..`######` followed by space/tab/EOL, at
/// most 3 columns of indent), or `None`. `#tag` is not a heading.
fn heading_level(text: &str) -> Option<usize> {
    let indent = text.len() - text.trim_start_matches(' ').len();
    if indent > 3 {
        return None;
    }
    let rest = &text[indent..];
    let hashes = rest.chars().take_while(|c| *c == '#').count();
    if hashes == 0 || hashes > 6 {
        return None;
    }
    match rest[hashes..].chars().next() {
        None => Some(hashes),
        Some(' ' | '\t') => Some(hashes),
        Some(_) => None,
    }
}

/// A fenced-code opening: ``` or ~~~ (3+), at most 3 columns of
/// indent. A backtick fence's info string may not contain backticks.
fn fence_open(text: &str) -> Option<(char, usize)> {
    let indent = text.len() - text.trim_start_matches(' ').len();
    if indent > 3 {
        return None;
    }
    let rest = &text[indent..];
    let marker = rest.chars().next()?;
    if marker != '`' && marker != '~' {
        return None;
    }
    let len = rest.chars().take_while(|c| *c == marker).count();
    if len < 3 {
        return None;
    }
    if marker == '`' && rest[len..].contains('`') {
        return None;
    }
    Some((marker, len))
}

fn is_fence_close(text: &str, marker: char, open_len: usize) -> bool {
    let indent = text.len() - text.trim_start_matches(' ').len();
    if indent > 3 {
        return false;
    }
    let rest = &text[indent..];
    let len = rest.chars().take_while(|c| *c == marker).count();
    len >= open_len && rest[len..].trim().is_empty()
}

/// Indent width in columns (tab = 4).
fn indent_width(text: &str) -> usize {
    let mut width = 0;
    for c in text.chars() {
        match c {
            ' ' => width += 1,
            '\t' => width += 4,
            _ => break,
        }
    }
    width
}

/// One list item line, parsed.
struct ListItem {
    indent: usize,
    /// `Some((number, delimiter))` for ordered items.
    ordered: Option<(u64, char)>,
    /// Byte range of the number within the line (ordered only).
    number_range: std::ops::Range<usize>,
}

fn list_item(text: &str) -> Option<ListItem> {
    let indent_bytes = text.len() - text.trim_start_matches([' ', '\t']).len();
    let indent = indent_width(text);
    if indent > 12 {
        return None;
    }
    let rest = &text[indent_bytes..];
    let mut chars = rest.char_indices();
    let (_, first) = chars.next()?;
    if matches!(first, '-' | '*' | '+') {
        // Bullet: marker, then space/tab or EOL. `---`/`***` rules
        // and `*emphasis*` at line start are not items.
        match rest[first.len_utf8()..].chars().next() {
            None => Some(ListItem {
                indent,
                ordered: None,
                number_range: 0..0,
            }),
            Some(' ' | '\t') => Some(ListItem {
                indent,
                ordered: None,
                number_range: 0..0,
            }),
            Some(_) => None,
        }
    } else if first.is_ascii_digit() {
        let digits: usize = rest.chars().take_while(|c| c.is_ascii_digit()).count();
        if digits > 9 {
            return None;
        }
        let after = &rest[digits..];
        let delimiter = after.chars().next()?;
        if delimiter != '.' && delimiter != ')' {
            return None;
        }
        match after[delimiter.len_utf8()..].chars().next() {
            None | Some(' ' | '\t') => Some(ListItem {
                indent,
                ordered: Some((rest[..digits].parse().ok()?, delimiter)),
                number_range: indent_bytes..indent_bytes + digits,
            }),
            Some(_) => None,
        }
    } else {
        None
    }
}

fn lint_body(body: &str, config: &LinterConfig, context: &LintContext) -> (String, Option<String>) {
    // A BOM would hide the first line from classification (a BOM'd
    // "# Title" is not a heading), so the first pass would skip
    // rules the second pass — BOM now in front of the frontmatter
    // fence — applies. Strip it here; `lint_yaml` re-homes it.
    let (bom, body) = match body.strip_prefix('\u{feff}') {
        Some(rest) => ("\u{feff}", rest),
        None => ("", body),
    };
    let mut lines = split_lines(body);
    let kinds = classify(&lines);

    // Ordered-list counters by indent. The first item of a run keeps
    // its number; following items count up from it. A run ends at a
    // heading, a fence, an unordered item at the same/shallower
    // indent, or text at the same/shallower indent; blank lines and
    // indented continuations keep it alive (loose lists).
    let mut counters: BTreeMap<usize, u64> = BTreeMap::new();

    for (index, line) in lines.iter_mut().enumerate() {
        let kind = kinds[index];
        match kind {
            Kind::Protected | Kind::FenceStart | Kind::FenceEnd => {
                if kind != Kind::Protected {
                    counters.clear();
                }
                // Code/math/fences: byte-exact, always.
                continue;
            }
            Kind::Blank => continue,
            Kind::Heading => {
                counters.clear();
                if config.heading_spacing {
                    line.text = normalize_heading_spacing(&line.text);
                }
                if config.heading_capitalization {
                    line.text = capitalize_heading(&line.text, config.heading_capitalization_style);
                }
            }
            Kind::ListItem => {
                if let Some(item) = list_item(&line.text) {
                    match item.ordered {
                        Some((number, _)) => {
                            counters.retain(|indent, _| *indent <= item.indent);
                            let expected = counters.get(&item.indent).copied();
                            let assigned = expected.unwrap_or(number);
                            if config.ordered_list_renumber && assigned != number {
                                line.text.replace_range(
                                    item.number_range.clone(),
                                    &assigned.to_string(),
                                );
                            }
                            counters.insert(item.indent, assigned + 1);
                        }
                        None => {
                            counters.retain(|indent, _| *indent < item.indent);
                        }
                    }
                }
            }
            Kind::ListContinuation => {}
            Kind::Text => {
                let indent = indent_width(&line.text);
                counters.retain(|counter_indent, _| *counter_indent < indent);
            }
        }
        if config.emphasis_style_enabled {
            line.text = normalize_emphasis(&line.text, config.emphasis_style);
        }
        if config.trailing_spaces {
            let trimmed = line.text.trim_end_matches([' ', '\t']).len();
            line.text.truncate(trimmed);
        }
    }

    // File name ⇄ first heading.
    let mut rename_to_stem = None;
    match config.file_name_heading {
        FileNameHeading::Off => {}
        FileNameHeading::HeadingFromFileName => {
            if let Some(stem) = context
                .file_stem
                .map(str::trim)
                .filter(|stem| !stem.is_empty())
            {
                lines = ensure_first_heading(lines, &kinds, stem, config);
            }
        }
        FileNameHeading::FileNameFromHeading => {
            if let Some(heading) = first_heading_text(&lines, &kinds)
                && let Some(stem) = sanitize_stem(&heading)
                && context.file_stem != Some(stem.as_str())
            {
                rename_to_stem = Some(stem);
            }
        }
    }

    let lines = fix_blank_lines(lines, config);
    (format!("{bom}{}", join_lines(&lines)), rename_to_stem)
}

/// `#    Title ##` → `# Title ##` (closing sequence preserved);
/// `#` alone stays `#`.
fn normalize_heading_spacing(text: &str) -> String {
    let Some(level) = heading_level(text) else {
        return text.to_string();
    };
    let indent = text.len() - text.trim_start_matches(' ').len();
    let rest = text[indent + level..].trim_start_matches([' ', '\t']);
    if rest.is_empty() {
        format!("{}{}", &text[..indent], "#".repeat(level))
    } else {
        format!("{}{} {}", &text[..indent], "#".repeat(level), rest)
    }
}

/// The text of the first H1, inline formatting stripped, for the
/// rename-to-heading mode.
fn first_heading_text(lines: &[Line], kinds: &[Kind]) -> Option<String> {
    for (line, kind) in lines.iter().zip(kinds) {
        if *kind == Kind::Heading && heading_level(&line.text) == Some(1) {
            let indent = line.text.len() - line.text.trim_start_matches(' ').len();
            let text = line.text[indent + 1..].trim();
            let text = text.trim_end_matches('#').trim_end();
            return Some(strip_inline(text));
        }
    }
    None
}

/// Make the first H1 read `stem`, inserting one at the top when the
/// note has none. An existing H1 keeps its position; only its text
/// is replaced (the intended edit of this rule).
fn ensure_first_heading(
    mut lines: Vec<Line>,
    kinds: &[Kind],
    stem: &str,
    config: &LinterConfig,
) -> Vec<Line> {
    for (index, kind) in kinds.iter().enumerate() {
        if *kind == Kind::Heading && heading_level(&lines[index].text) == Some(1) {
            let indent = lines[index].text.len() - lines[index].text.trim_start_matches(' ').len();
            let mut text = format!("{}# {stem}", &lines[index].text[..indent]);
            if config.heading_capitalization {
                text = capitalize_heading(&text, config.heading_capitalization_style);
            }
            lines[index].text = text;
            return lines;
        }
    }
    // No H1: insert one above everything (blank-line rules below
    // separate it from what follows). Skip leading blank lines so
    // the heading lands at the very top.
    let ending = lines
        .iter()
        .map(|line| line.term.clone())
        .find(|term| !term.is_empty())
        .unwrap_or_else(|| "\n".to_string());
    let mut heading = format!("# {stem}");
    if config.heading_capitalization {
        heading = capitalize_heading(&heading, config.heading_capitalization_style);
    }
    let mut out = vec![Line {
        text: heading,
        term: ending.clone(),
    }];
    if !lines.is_empty() {
        out.push(Line {
            text: String::new(),
            term: ending,
        });
    }
    out.extend(lines);
    out
}

/// Strip inline markdown for a file stem: links keep their text,
/// emphasis/code markers go, wikilinks keep the target's last part.
fn strip_inline(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '*' | '_' | '`' | '~' => {}
            '[' => {
                // [text](url) / [[target|alias]]: keep text/alias.
                let mut inner = String::new();
                let mut depth = 1;
                for next in chars.by_ref() {
                    match next {
                        '[' => depth += 1,
                        ']' => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        _ => inner.push(next),
                    }
                }
                if chars.peek() == Some(&'(') {
                    for next in chars.by_ref() {
                        if next == ')' {
                            break;
                        }
                    }
                }
                let inner = inner
                    .rsplit('|')
                    .next()
                    .unwrap_or(&inner)
                    .trim()
                    .to_string();
                out.push_str(&strip_inline(&inner));
            }
            '!' if chars.peek() == Some(&'[') => {}
            _ => out.push(c),
        }
    }
    out.trim().to_string()
}

/// A heading as a file stem: path-hostile characters removed,
/// whitespace collapsed, leading/trailing dots and spaces trimmed.
/// `None` when nothing usable remains.
fn sanitize_stem(heading: &str) -> Option<String> {
    let cleaned: String = heading
        .chars()
        .map(|c| {
            if matches!(
                c,
                '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '#'
            ) || c.is_control()
            {
                ' '
            } else {
                c
            }
        })
        .collect();
    let collapsed = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    let stem = collapsed.trim_matches(['.', ' ']).to_string();
    if stem.is_empty() { None } else { Some(stem) }
}

/// Blank-line rules: collapse runs, strip leading/trailing blanks,
/// insert blanks around headings/lists/code fences, end with one
/// newline. Runs after the per-line transforms; reclassifies
/// because the file-name rule may have inserted a heading.
fn fix_blank_lines(lines: Vec<Line>, config: &LinterConfig) -> Vec<Line> {
    if lines.is_empty() {
        return lines;
    }
    let kinds = classify(&lines);
    let dominant_ending = lines
        .iter()
        .map(|line| line.term.clone())
        .find(|term| !term.is_empty())
        .unwrap_or_else(|| "\n".to_string());

    // First pass: collapse/strip blank runs (only when the rule is
    // on; otherwise blank lines pass through exactly).
    let mut kept: Vec<(Line, Kind)> = Vec::with_capacity(lines.len());
    if config.multiple_blank_lines {
        let max = usize::from(config.max_blank_lines.clamp(1, 3));
        let mut blank_run = 0;
        for (line, kind) in lines.into_iter().zip(kinds) {
            if kind == Kind::Blank {
                blank_run += 1;
                // Runs are capped (a single leading blank, e.g.
                // after frontmatter, is the author's and stays);
                // trailing blanks are trimmed below.
                if blank_run > max {
                    continue;
                }
            } else {
                blank_run = 0;
            }
            kept.push((line, kind));
        }
        while kept.last().is_some_and(|(_, kind)| *kind == Kind::Blank) {
            kept.pop();
        }
    } else {
        kept = lines.into_iter().zip(kinds).collect();
    }

    // Second pass: insert a blank line at boundaries the rules
    // protect. Adjacent blanks (kept above) already satisfy them.
    let mut out: Vec<Line> = Vec::with_capacity(kept.len());
    for (index, (line, kind)) in kept.iter().enumerate() {
        if index > 0 {
            let (previous, previous_kind) = &kept[index - 1];
            if *previous_kind != Kind::Blank
                && *kind != Kind::Blank
                && needs_blank_between(*previous_kind, *kind, config)
            {
                out.push(Line {
                    text: String::new(),
                    term: if previous.term.is_empty() {
                        dominant_ending.clone()
                    } else {
                        previous.term.clone()
                    },
                });
            }
        }
        out.push(line.clone());
    }

    // One trailing newline (part of the multiple-blank-lines rule,
    // so a file that rule leaves alone keeps its exact ending).
    if config.multiple_blank_lines
        && let Some(last) = out.last_mut()
        && last.term.is_empty()
    {
        last.term = dominant_ending;
    }
    out
}

fn needs_blank_between(previous: Kind, next: Kind, config: &LinterConfig) -> bool {
    if config.blank_lines_around_headings && (previous == Kind::Heading || next == Kind::Heading) {
        return true;
    }
    if config.blank_lines_around_code && (previous == Kind::FenceEnd || next == Kind::FenceStart) {
        return true;
    }
    if config.blank_lines_around_lists {
        let previous_list = matches!(previous, Kind::ListItem | Kind::ListContinuation);
        let next_list = matches!(next, Kind::ListItem | Kind::ListContinuation);
        if previous_list != next_list {
            return true;
        }
    }
    false
}

// ---- heading capitalization ------------------------------------------------

const SMALL_WORDS: &[&str] = &[
    "a", "an", "and", "as", "at", "but", "by", "en", "for", "if", "in", "into", "nor", "of", "on",
    "or", "per", "so", "the", "to", "up", "via", "with", "yet",
];

fn capitalize_heading(text: &str, style: HeadingCapitalization) -> String {
    let Some(level) = heading_level(text) else {
        return text.to_string();
    };
    let indent = text.len() - text.trim_start_matches(' ').len();
    let after_hashes = &text[indent + level..];
    let spacing_len = after_hashes.len() - after_hashes.trim_start_matches([' ', '\t']).len();
    let (prefix, heading) = text.split_at(indent + level + spacing_len);
    format!("{prefix}{}", capitalize_text(heading, style))
}

/// Capitalize heading text, leaving inline code spans, link targets
/// and wikilink targets alone. Acronyms (`GPUI`) and mixed-case
/// words (`iPhone`, `McDonald`) are preserved in both styles.
fn capitalize_text(text: &str, style: HeadingCapitalization) -> String {
    // Split into protected (code span / link target) and plain
    // segments; only plain segments are capitalized, and word
    // position counts across segments.
    let segments = protected_segments(text);
    let total_words: usize = segments
        .iter()
        .filter(|(_, protected)| !protected)
        .map(|(segment, _)| count_words(segment))
        .sum();
    let mut word_index = 0;
    let mut out = String::with_capacity(text.len());
    for (segment, protected) in segments {
        if protected {
            out.push_str(segment);
            continue;
        }
        out.push_str(&capitalize_segment(
            segment,
            style,
            &mut word_index,
            total_words,
        ));
    }
    out
}

/// `(segment, is_protected)` pieces of a line: backtick code spans
/// and `(url)` link targets are protected.
fn protected_segments(text: &str) -> Vec<(&str, bool)> {
    let mut segments = Vec::new();
    let bytes = text.as_bytes();
    let mut start = 0;
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'`' => {
                let run = bytes[index..].iter().take_while(|b| **b == b'`').count();
                // Find the closing run of the same length.
                let mut scan = index + run;
                let mut close = None;
                while scan < bytes.len() {
                    if bytes[scan] == b'`' {
                        let close_run = bytes[scan..].iter().take_while(|b| **b == b'`').count();
                        if close_run == run {
                            close = Some(scan + close_run);
                            break;
                        }
                        scan += close_run;
                    } else {
                        scan += 1;
                    }
                }
                if let Some(end) = close {
                    if start < index {
                        segments.push((&text[start..index], false));
                    }
                    segments.push((&text[index..end], true));
                    index = end;
                    start = end;
                } else {
                    index += run;
                }
            }
            b']' if bytes.get(index + 1) == Some(&b'(') => {
                if let Some(close) = text[index + 2..].find(')') {
                    let end = index + 2 + close + 1;
                    segments.push((&text[start..=index], false));
                    segments.push((&text[index + 1..end], true));
                    index = end;
                    start = end;
                } else {
                    index += 1;
                }
            }
            _ => index += 1,
        }
    }
    if start < text.len() {
        segments.push((&text[start..], false));
    }
    if segments.is_empty() {
        segments.push((text, false));
    }
    segments
}

fn count_words(segment: &str) -> usize {
    let mut count = 0;
    let mut in_word = false;
    for c in segment.chars() {
        if c.is_alphabetic() {
            if !in_word {
                count += 1;
                in_word = true;
            }
        } else if c != '\'' && c != '\u{2019}' {
            in_word = false;
        }
    }
    count
}

fn capitalize_segment(
    segment: &str,
    style: HeadingCapitalization,
    word_index: &mut usize,
    total_words: usize,
) -> String {
    let mut out = String::with_capacity(segment.len());
    let mut chars = segment.char_indices().peekable();
    while let Some((index, c)) = chars.next() {
        if !c.is_alphabetic() {
            out.push(c);
            continue;
        }
        // One word: letters plus internal apostrophes.
        let mut end = index + c.len_utf8();
        while let Some(&(next_index, next)) = chars.peek() {
            if next.is_alphabetic() {
                end = next_index + next.len_utf8();
                chars.next();
            } else if (next == '\'' || next == '\u{2019}')
                && segment[next_index + next.len_utf8()..]
                    .chars()
                    .next()
                    .is_some_and(|after| after.is_alphabetic())
            {
                end = next_index + next.len_utf8();
                chars.next();
            } else {
                break;
            }
        }
        let word = &segment[index..end];
        out.push_str(&capitalize_word(word, style, *word_index, total_words));
        *word_index += 1;
    }
    out
}

fn capitalize_word(word: &str, style: HeadingCapitalization, index: usize, total: usize) -> String {
    let has_internal_upper = word.chars().skip(1).any(|c| c.is_uppercase());
    let all_upper = word.chars().count() > 1 && word.chars().all(|c| !c.is_lowercase());
    if all_upper || has_internal_upper {
        return word.to_string();
    }
    let lower = word.to_lowercase();
    let capitalize = match style {
        HeadingCapitalization::Title => {
            index == 0 || index + 1 == total || !SMALL_WORDS.contains(&lower.as_str())
        }
        HeadingCapitalization::Sentence => index == 0 || lower == "i",
    };
    if capitalize {
        let mut chars = lower.chars();
        match chars.next() {
            Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
            None => lower,
        }
    } else {
        lower
    }
}

// ---- emphasis style --------------------------------------------------------

/// Convert emphasis delimiters on one line to the configured style.
/// Conservative by design: only matched pairs on the same line,
/// outside code spans, link targets and math, with non-space
/// content edges. Anything ambiguous is left exactly as written.
fn normalize_emphasis(text: &str, style: EmphasisStyle) -> String {
    let target = style.delimiter();
    let source = if target == '*' { '_' } else { '*' };
    let mut out = String::with_capacity(text.len());
    for (segment, protected) in protected_segments(text) {
        if protected {
            out.push_str(segment);
        } else {
            out.push_str(&convert_emphasis_segment(segment, source, target));
        }
    }
    out
}

fn convert_emphasis_segment(segment: &str, source: char, target: char) -> String {
    let chars: Vec<(usize, char)> = segment.char_indices().collect();
    let mut out = String::with_capacity(segment.len());
    let mut index = 0;
    while index < chars.len() {
        let (byte, c) = chars[index];
        if c == '\\' {
            // Escaped character: copy both, never a delimiter.
            out.push(c);
            if let Some(&(_, next)) = chars.get(index + 1) {
                out.push(next);
                index += 2;
            } else {
                index += 1;
            }
            continue;
        }
        if c != source {
            out.push(c);
            index += 1;
            continue;
        }
        // A delimiter run of 1 (em) or 2 (strong); longer runs
        // (***both***, rules) are left alone.
        let run = chars[index..]
            .iter()
            .take_while(|(_, ch)| *ch == source)
            .count();
        if run > 2 {
            out.extend(std::iter::repeat_n(source, run));
            index += run;
            continue;
        }
        let before_ok = index == 0 || !chars[index - 1].1.is_alphanumeric() || source == '*';
        let content_start = index + run;
        let mut converted = false;
        if before_ok
            && content_start < chars.len()
            && !chars[content_start].1.is_whitespace()
            && chars[content_start].1 != source
        {
            // Find the closing run of the same length.
            let mut scan = content_start;
            while scan < chars.len() {
                if chars[scan].1 == source {
                    let close_run = chars[scan..]
                        .iter()
                        .take_while(|(_, ch)| *ch == source)
                        .count();
                    if close_run == run
                        && scan > content_start
                        && !chars[scan - 1].1.is_whitespace()
                    {
                        let after_ok = chars
                            .get(scan + close_run)
                            .is_none_or(|(_, ch)| !ch.is_alphanumeric() || target == '*');
                        let content: String = chars[content_start..scan]
                            .iter()
                            .map(|(_, ch)| ch)
                            .collect();
                        if after_ok && !content.contains(source) {
                            out.extend(std::iter::repeat_n(target, run));
                            // Nested opposite-style emphasis inside
                            // converts too.
                            out.push_str(&convert_emphasis_segment(&content, source, target));
                            out.extend(std::iter::repeat_n(target, run));
                            index = scan + close_run;
                            converted = true;
                        }
                        break;
                    }
                    scan += close_run;
                } else {
                    scan += 1;
                }
            }
        }
        if !converted {
            out.extend(std::iter::repeat_n(source, run));
            index += run;
            let _ = byte;
        }
    }
    out
}

// ---- settings UI -----------------------------------------------------------

/// One toggleable rule row in Settings → Linter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LinterRule {
    FormatOnSave,
    YamlTitle,
    YamlDate,
    YamlTags,
    HeadingSpacing,
    BlankAroundHeadings,
    BlankAroundLists,
    BlankAroundCode,
    TrailingSpaces,
    MultipleBlankLines,
    HeadingCapitalization,
    OrderedListRenumber,
    EmphasisStyle,
}

impl LinterRule {
    pub(crate) fn get(self, config: &LinterConfig) -> bool {
        match self {
            Self::FormatOnSave => config.format_on_save,
            Self::YamlTitle => config.yaml_title,
            Self::YamlDate => config.yaml_date,
            Self::YamlTags => config.yaml_tags,
            Self::HeadingSpacing => config.heading_spacing,
            Self::BlankAroundHeadings => config.blank_lines_around_headings,
            Self::BlankAroundLists => config.blank_lines_around_lists,
            Self::BlankAroundCode => config.blank_lines_around_code,
            Self::TrailingSpaces => config.trailing_spaces,
            Self::MultipleBlankLines => config.multiple_blank_lines,
            Self::HeadingCapitalization => config.heading_capitalization,
            Self::OrderedListRenumber => config.ordered_list_renumber,
            Self::EmphasisStyle => config.emphasis_style_enabled,
        }
    }

    pub(crate) fn toggle(self, config: &mut LinterConfig) {
        match self {
            Self::FormatOnSave => config.format_on_save = !config.format_on_save,
            Self::YamlTitle => config.yaml_title = !config.yaml_title,
            Self::YamlDate => config.yaml_date = !config.yaml_date,
            Self::YamlTags => config.yaml_tags = !config.yaml_tags,
            Self::HeadingSpacing => config.heading_spacing = !config.heading_spacing,
            Self::BlankAroundHeadings => {
                config.blank_lines_around_headings = !config.blank_lines_around_headings;
            }
            Self::BlankAroundLists => {
                config.blank_lines_around_lists = !config.blank_lines_around_lists;
            }
            Self::BlankAroundCode => {
                config.blank_lines_around_code = !config.blank_lines_around_code;
            }
            Self::TrailingSpaces => config.trailing_spaces = !config.trailing_spaces,
            Self::MultipleBlankLines => {
                config.multiple_blank_lines = !config.multiple_blank_lines;
            }
            Self::HeadingCapitalization => {
                config.heading_capitalization = !config.heading_capitalization;
            }
            Self::OrderedListRenumber => {
                config.ordered_list_renumber = !config.ordered_list_renumber;
            }
            Self::EmphasisStyle => {
                config.emphasis_style_enabled = !config.emphasis_style_enabled;
            }
        }
    }

    fn id(self) -> &'static str {
        match self {
            Self::FormatOnSave => "format-on-save",
            Self::YamlTitle => "yaml-title",
            Self::YamlDate => "yaml-date",
            Self::YamlTags => "yaml-tags",
            Self::HeadingSpacing => "heading-spacing",
            Self::BlankAroundHeadings => "blank-around-headings",
            Self::BlankAroundLists => "blank-around-lists",
            Self::BlankAroundCode => "blank-around-code",
            Self::TrailingSpaces => "trailing-spaces",
            Self::MultipleBlankLines => "multiple-blank-lines",
            Self::HeadingCapitalization => "heading-capitalization",
            Self::OrderedListRenumber => "ordered-list-renumber",
            Self::EmphasisStyle => "emphasis-style",
        }
    }
}

/// Settings → Linter. Every control writes through immediately
/// (per-vault state), like every other settings tab.
pub(crate) fn settings_section(
    app: &NotesApp,
    theme: &Theme,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    let config = app.linter_config().clone();
    let mut col = stack::column().gap(px(theme::layout::space_0()));

    col = col
        .child(crate::settings::group_header(
            theme,
            "Linter",
            None,
            Some("Formatting rules for this vault. Formatting is opt-in."),
        ))
        .child(crate::settings::group_card(theme, [
            rule_row(
        theme,
        "Format on save",
        "Run the enabled rules whenever a note is saved. Off by default.",
        LinterRule::FormatOnSave,
        &config,
        cx,
            ),
            crate::settings::group_actions_row(theme, [
                action_button(
                theme,
                "linter-lint-current",
                "Lint current file",
                cx.listener(|this, _, _, cx| this.lint_current_file(cx)),
            ),
                action_button(
                theme,
                "linter-lint-vault",
                "Lint whole vault",
                cx.listener(|this, _, _, cx| this.lint_vault(cx)),
            ),
                gpui::div()
                    .text_size(crate::ui_tokens::TEXT_SMALL)
                    .text_color(theme.text_faint)
                    .child("Also in the command palette; bind keys in Settings \u{2192} Hotkeys.")
                    .into_any_element(),
            ]),
        ]))
        .child(crate::settings::group_footnote(
            theme,
            "Stored in .mindvault/state.json. Code blocks and existing frontmatter are never rewritten beyond the YAML keys you enable; linting is idempotent, and Kanban boards are skipped. Format on save also runs on autosave and tab close.",
        ));

    col = col
        .child(crate::settings::group_header(
            theme,
            "YAML frontmatter",
            None,
            None,
        ))
        .child(crate::settings::group_card(theme, [
        rule_row(
            theme,
            "YAML title",
            "Keep title: in sync with the file name, creating frontmatter when a note has none.",
            LinterRule::YamlTitle,
            &config,
            cx,
        ),
        rule_row(
            theme,
            "YAML date",
            "Add date: (today) when missing. An existing date is never overwritten.",
            LinterRule::YamlDate,
            &config,
            cx,
        ),
        rule_row(
            theme,
            "YAML tags",
            "Add tags: [] when missing. Existing tags are never touched.",
            LinterRule::YamlTags,
            &config,
            cx,
        ),
        ]));

    col = col
        .child(crate::settings::group_header(theme, "Headings", None, None))
        .child(crate::settings::group_card(theme, [
        rule_row(
            theme,
            "Heading spacing",
            "Exactly one space after the #s of a heading.",
            LinterRule::HeadingSpacing,
            &config,
            cx,
        ),
        rule_row(
            theme,
            "Blank lines around headings",
            "One empty line before and after every heading.",
            LinterRule::BlankAroundHeadings,
            &config,
            cx,
        ),
        rule_row(
            theme,
            "Heading capitalization",
            "Capitalize heading text. Acronyms and mixed-case words are preserved.",
            LinterRule::HeadingCapitalization,
            &config,
            cx,
        ),
        crate::settings::setting_row(
            theme,
            "Capitalization style",
            "Title Case capitalizes every major word; Sentence case only the first.",
            crate::settings::segmented(
                theme,
                [HeadingCapitalization::Title, HeadingCapitalization::Sentence]
                    .into_iter()
                    .map(|style| {
                        crate::settings::segment(
                            theme,
                            SharedString::from(format!(
                                "linter-capitalization-{}",
                                style.label()
                            )),
                            style.label(),
                            config.heading_capitalization_style == style,
                            cx.listener(move |this, _, _, cx| {
                                this.update_linter(cx, |config| {
                                    config.heading_capitalization_style = style;
                                });
                            }),
                        )
                    })
                    .collect(),
            ),
        ),
        crate::settings::setting_row(
            theme,
            "File name and first heading",
            "Keep the file name and the first # heading equal. Runs on Lint, never on save.",
            crate::settings::segmented(
                theme,
                [
                    FileNameHeading::Off,
                    FileNameHeading::HeadingFromFileName,
                    FileNameHeading::FileNameFromHeading,
                ]
                .into_iter()
                .map(|mode| {
                    crate::settings::segment(
                        theme,
                        SharedString::from(format!("linter-file-name-heading-{}", mode.label())),
                        mode.label(),
                        config.file_name_heading == mode,
                        cx.listener(move |this, _, _, cx| {
                            this.update_linter(cx, |config| {
                                config.file_name_heading = mode;
                            });
                        }),
                    )
                })
                .collect(),
            ),
        ),
        ]));

    col = col
        .child(crate::settings::group_footnote(
            theme,
            "Renaming for \u{201c}File name and first heading\u{201d} rewrites links like a manual rename and is skipped on a name collision.",
        ))
        .child(crate::settings::group_header(theme, "Spacing", None, None))
        .child(crate::settings::group_card(theme, [
        rule_row(
            theme,
            "Blank lines around lists",
            "One empty line before and after every list.",
            LinterRule::BlankAroundLists,
            &config,
            cx,
        ),
        rule_row(
            theme,
            "Blank lines around code blocks",
            "One empty line before and after every fenced code block. Code itself is untouched.",
            LinterRule::BlankAroundCode,
            &config,
            cx,
        ),
        rule_row(
            theme,
            "Trailing spaces",
            "Strip spaces and tabs at line ends (never inside code).",
            LinterRule::TrailingSpaces,
            &config,
            cx,
        ),
        rule_row(
            theme,
            "Multiple blank lines",
            "Collapse blank-line runs, drop blanks at the end, end with one newline.",
            LinterRule::MultipleBlankLines,
            &config,
            cx,
        ),
        crate::settings::setting_row(
            theme,
            "Maximum blank lines",
            "How many consecutive empty lines the rule above allows.",
            crate::settings::segmented(
                theme,
                [1u8, 2, 3]
                    .into_iter()
                    .map(|max| {
                        crate::settings::segment(
                            theme,
                            SharedString::from(format!("linter-max-blank-lines-{max}")),
                            max.to_string(),
                            config.max_blank_lines == max,
                            cx.listener(move |this, _, _, cx| {
                                this.update_linter(cx, |config| {
                                    config.max_blank_lines = max;
                                });
                            }),
                        )
                    })
                    .collect(),
            ),
        ),
        ]));
    col.child(crate::settings::group_header(
        theme,
        "Lists and emphasis",
        None,
        None,
    ))
    .child(crate::settings::group_card(
        theme,
        [
            rule_row(
                theme,
                "Ordered list renumbering",
                "Renumber 1. 1. 1. to 1. 2. 3. A list's first number is kept.",
                LinterRule::OrderedListRenumber,
                &config,
                cx,
            ),
            rule_row(
                theme,
                "Emphasis style",
                "Normalize italic/bold delimiters outside code spans and links.",
                LinterRule::EmphasisStyle,
                &config,
                cx,
            ),
            crate::settings::setting_row(
                theme,
                "Emphasis delimiters",
                "*asterisk* or _underscore_ for italic and bold.",
                crate::settings::segmented(
                    theme,
                    [EmphasisStyle::Asterisk, EmphasisStyle::Underscore]
                        .into_iter()
                        .map(|style| {
                            crate::settings::segment(
                                theme,
                                SharedString::from(format!(
                                    "linter-emphasis-delimiters-{}",
                                    style.label()
                                )),
                                style.label(),
                                config.emphasis_style == style,
                                cx.listener(move |this, _, _, cx| {
                                    this.update_linter(cx, |config| {
                                        config.emphasis_style = style;
                                    });
                                }),
                            )
                        })
                        .collect(),
                ),
            ),
        ],
    ))
    .into_any_element()
}

fn rule_row(
    theme: &Theme,
    title: &str,
    description: &str,
    rule: LinterRule,
    config: &LinterConfig,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    crate::settings::setting_row(
        theme,
        title,
        description,
        gpui::div()
            .id(SharedString::from(format!("linter-{}-toggle", rule.id())))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.update_linter(cx, |config| rule.toggle(config));
            }))
            .child(theme.toggle(rule.get(config)))
            .into_any_element(),
    )
}

fn action_button(
    theme: &Theme,
    id: &'static str,
    label: &'static str,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let hover = theme.element_hover;
    gpui::div()
        .id(id)
        .px(px(theme::layout::space_12()))
        .py(px(theme::layout::space_6()))
        .rounded(px(theme::corner::radius(8.0)))
        .bg(theme.surface_raised)
        .border_1()
        .border_color(theme.border_faint)
        .text_size(crate::ui_tokens::TEXT_BODY)
        .text_color(theme.text)
        .hover(move |s| s.bg(hover))
        .cursor_pointer()
        .on_click(on_click)
        .child(label)
        .into_any_element()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn all_on() -> LinterConfig {
        LinterConfig {
            format_on_save: true,
            yaml_title: true,
            yaml_date: true,
            yaml_tags: true,
            heading_spacing: true,
            blank_lines_around_headings: true,
            blank_lines_around_lists: true,
            blank_lines_around_code: true,
            trailing_spaces: true,
            multiple_blank_lines: true,
            max_blank_lines: 1,
            heading_capitalization: true,
            heading_capitalization_style: HeadingCapitalization::Title,
            file_name_heading: FileNameHeading::HeadingFromFileName,
            ordered_list_renumber: true,
            emphasis_style_enabled: true,
            emphasis_style: EmphasisStyle::Asterisk,
        }
    }

    fn run(source: &str, config: &LinterConfig, stem: Option<&str>) -> LintOutcome {
        lint(
            source,
            config,
            &LintContext {
                file_stem: stem,
                today: "2026-12-21",
            },
        )
    }

    fn assert_idempotent(source: &str, config: &LinterConfig, stem: Option<&str>) -> String {
        let once = run(source, config, stem);
        let stem_after = once.rename_to_stem.as_deref().or(stem);
        let twice = run(&once.text, config, stem_after);
        assert_eq!(
            twice.text, once.text,
            "not idempotent for {source:?}:\nfirst:  {:?}\nsecond: {:?}",
            once.text, twice.text
        );
        assert_eq!(
            twice.rename_to_stem, None,
            "rename not settled for {source:?}"
        );
        once.text
    }

    #[test]
    fn defaults_are_opt_in_for_opinionated_rules() {
        let config = LinterConfig::default();
        assert!(!config.format_on_save);
        assert!(!config.yaml_title && !config.yaml_date && !config.yaml_tags);
        assert!(!config.heading_capitalization && !config.emphasis_style_enabled);
        assert_eq!(config.file_name_heading, FileNameHeading::Off);
        assert!(config.heading_spacing && config.trailing_spaces);
    }

    #[test]
    fn yaml_created_with_enabled_keys_in_order() {
        let config = all_on();
        let out = assert_idempotent("# hello world\n\ntext\n", &config, Some("My Note"));
        assert_eq!(
            out,
            "---\ntitle: My Note\ndate: 2026-12-21\ntags: []\n---\n\n# My Note\n\ntext\n"
        );
    }

    #[test]
    fn yaml_title_quoted_when_unsafe() {
        let config = LinterConfig {
            yaml_title: true,
            ..LinterConfig::default()
        };
        let out = assert_idempotent("body\n", &config, Some("Q&A: notes #1"));
        assert!(
            out.starts_with("---\ntitle: \"Q&A: notes #1\"\n---\n"),
            "{out:?}"
        );
    }

    #[test]
    fn existing_frontmatter_byte_exact_when_nothing_to_do() {
        let source = "---\r\n# a comment\r\ntitle:   'My Note'  \r\ntags: [a, b]\r\ndate: 2020-01-01\r\n---\r\n# My Note\r\n\r\nText.\r\n";
        let out = assert_idempotent(source, &all_on(), Some("My Note"));
        assert_eq!(out, source);
    }

    #[test]
    fn yaml_inserts_missing_keys_before_closing_fence_only() {
        let source = "---\nauthor: MD\ncustom: |\n  multi\n  line\n---\n# Note\n\nText.\n";
        let out = assert_idempotent(source, &all_on(), Some("Note"));
        assert_eq!(
            out,
            "---\nauthor: MD\ncustom: |\n  multi\n  line\ntitle: Note\ndate: 2026-12-21\ntags: []\n---\n# Note\n\nText.\n"
        );
    }

    #[test]
    fn yaml_never_overwrites_date_or_tags_and_skips_block_title() {
        let source = "---\ntitle: |\n  Block Title\ndate: 1999-12-31\ntags:\n  - keep\n---\n# Note\n\nText.\n";
        let out = assert_idempotent(source, &all_on(), Some("Note"));
        assert!(out.contains("title: |\n  Block Title\n"), "{out:?}");
        assert!(out.contains("date: 1999-12-31\n"), "{out:?}");
        assert!(out.contains("tags:\n  - keep\n"), "{out:?}");
    }

    #[test]
    fn yaml_title_updates_plain_scalar() {
        let source = "---\ntitle: Old Name\ndate: 2026-01-01\ntags: []\n---\n# New Name\n\nText.\n";
        let out = assert_idempotent(source, &all_on(), Some("New Name"));
        assert!(out.contains("title: New Name\n"), "{out:?}");
    }

    #[test]
    fn code_fences_and_math_untouched() {
        let source = "# Note\n\n```rust\nlet x = 1;   \n# not a heading\n\n\n- not a list\n```\ntext\n$$\n  a_b  \n$$\n";
        let out = assert_idempotent(source, &all_on(), Some("Note"));
        assert!(
            out.contains("let x = 1;   \n# not a heading\n\n\n- not a list\n"),
            "{out:?}"
        );
        assert!(out.contains("$$\n  a_b  \n$$\n"), "{out:?}");
        // Blank lines inserted around the fence, not inside it.
        assert!(out.contains("```\n\ntext\n"), "{out:?}");
    }

    #[test]
    fn indented_code_untouched() {
        let source = "# Note\n\npara\n\n    code   \n    more_code\n\nafter\n";
        let out = assert_idempotent(source, &all_on(), Some("Note"));
        assert!(out.contains("    code   \n    more_code\n"), "{out:?}");
    }

    #[test]
    fn spacing_rules_together() {
        let config = LinterConfig::default();
        let source =
            "\n\n#    Title   \ntext\n- one\n- two\nmore\n\n\n\n## Next\n1. a\n1. b\n7. c\n";
        let out = assert_idempotent(source, &config, Some("Title"));
        assert_eq!(
            out,
            "\n# Title\n\ntext\n\n- one\n- two\n\nmore\n\n## Next\n\n1. a\n2. b\n3. c\n"
        );
    }

    #[test]
    fn ordered_renumber_keeps_first_number_and_nesting() {
        let config = LinterConfig::default();
        let source = "3. a\n3. b\n   1. x\n   1. y\n3. c\n\npara\n\n1. fresh\n1. list\n";
        let out = assert_idempotent(source, &config, None);
        assert_eq!(
            out,
            "3. a\n4. b\n   1. x\n   2. y\n5. c\n\npara\n\n1. fresh\n2. list\n"
        );
    }

    #[test]
    fn heading_capitalization_title_and_sentence() {
        let mut config = LinterConfig {
            heading_capitalization: true,
            ..LinterConfig::default()
        };
        let out = assert_idempotent(
            "# the GPUI guide to iPhone apps and `code_sample` [links](https://example.com/Some_Path)\n",
            &config,
            None,
        );
        assert_eq!(
            out,
            "# The GPUI Guide to iPhone Apps and `code_sample` [Links](https://example.com/Some_Path)\n"
        );
        config.heading_capitalization_style = HeadingCapitalization::Sentence;
        let out = assert_idempotent("# the GPUI guide to rust\n", &config, None);
        assert_eq!(out, "# The GPUI guide to rust\n");
    }

    #[test]
    fn emphasis_styles_convert_both_ways() {
        let mut config = LinterConfig {
            emphasis_style_enabled: true,
            emphasis_style: EmphasisStyle::Asterisk,
            ..LinterConfig::default()
        };
        let out = assert_idempotent(
            "a _em_ and __strong__ and `__code__` and snake_case_name and 2 * 3 * 4\n",
            &config,
            None,
        );
        assert_eq!(
            out,
            "a *em* and **strong** and `__code__` and snake_case_name and 2 * 3 * 4\n"
        );
        config.emphasis_style = EmphasisStyle::Underscore;
        let out = assert_idempotent("a *em* and **strong** and a*b*c\n", &config, None);
        assert_eq!(out, "a _em_ and __strong__ and a*b*c\n");
    }

    #[test]
    fn file_name_heading_both_directions() {
        let mut config = LinterConfig {
            file_name_heading: FileNameHeading::HeadingFromFileName,
            ..LinterConfig::default()
        };
        let out = assert_idempotent("intro\n\n## Section\n", &config, Some("My Note"));
        assert_eq!(out, "# My Note\n\nintro\n\n## Section\n");
        let out = assert_idempotent("# Wrong\n\ntext\n", &config, Some("My Note"));
        assert_eq!(out, "# My Note\n\ntext\n");

        config.file_name_heading = FileNameHeading::FileNameFromHeading;
        let outcome = run(
            "# My *Great* Note: Part 1\n\ntext\n",
            &config,
            Some("old-name"),
        );
        assert_eq!(
            outcome.rename_to_stem.as_deref(),
            Some("My Great Note Part 1")
        );
        assert_idempotent(
            "# My *Great* Note: Part 1\n\ntext\n",
            &config,
            Some("old-name"),
        );
    }

    #[test]
    fn crlf_preserved_including_inserted_blanks() {
        let config = LinterConfig::default();
        let out = assert_idempotent("# Title\r\ntext\r\n- item\r\n", &config, None);
        assert_eq!(out, "# Title\r\n\r\ntext\r\n\r\n- item\r\n");
    }

    #[test]
    fn max_blank_lines_setting() {
        let config = LinterConfig {
            max_blank_lines: 2,
            ..LinterConfig::default()
        };
        let out = assert_idempotent("a\n\n\n\n\nb\n", &config, None);
        assert_eq!(out, "a\n\n\nb\n");
    }

    #[test]
    fn empty_and_frontmatter_only_notes() {
        // Fresh frontmatter gets the same blank line before the
        // heading as the existing-body case above.
        assert_eq!(
            assert_idempotent("", &all_on(), Some("Note")),
            "---\ntitle: Note\ndate: 2026-12-21\ntags: []\n---\n\n# Note\n"
        );
        assert_eq!(
            assert_idempotent(
                "---\ntitle: Note\ndate: 2026-12-21\ntags: []\n---\n",
                &all_on(),
                Some("Note")
            ),
            "---\ntitle: Note\ndate: 2026-12-21\ntags: []\n---\n# Note\n"
        );
        // No stem: YAML title and heading-from-name do nothing.
        let out = assert_idempotent("text\n", &all_on(), None);
        assert!(
            out.starts_with("---\ndate: 2026-12-21\ntags: []\n---\n"),
            "{out:?}"
        );
    }

    #[test]
    fn idempotent_over_messy_corpus_all_rule_combinations() {
        let corpus = [
            "#title-ish\n\n\ntext   \n- a\n- b\n1. x\n1. y\n```\ncode\n```\n##  sub heading here\nmore _em_ __strong__\n",
            "---\ntitle: old\nauthor: x\n---\n# old\ntext\n\n\n\n- [ ] task\n- [x] done\n",
            "para\n\n    indented code\n\n> quote\n> - quoted list\n\n| a | b |\n|---|---|\n| 1 | 2 |\n",
            "# Café Über alles\n\nnaïve *em* text\n\n1) one\n1) two\n",
            "no heading at all\njust text\n",
            "# One\n# Two\n### Three\n",
            "text\n\n---\n\nmore\n",
            "\u{feff}# Bom Note\n\ntext\n",
        ];
        let mut configs = vec![all_on(), LinterConfig::default()];
        let mut underscore = all_on();
        underscore.emphasis_style = EmphasisStyle::Underscore;
        underscore.heading_capitalization_style = HeadingCapitalization::Sentence;
        underscore.file_name_heading = FileNameHeading::FileNameFromHeading;
        underscore.max_blank_lines = 3;
        configs.push(underscore);
        let mut minimal = LinterConfig::default();
        minimal.multiple_blank_lines = false;
        minimal.blank_lines_around_headings = false;
        configs.push(minimal);
        for config in &configs {
            for source in corpus {
                assert_idempotent(source, config, Some("Bom Note"));
                assert_idempotent(source, config, None);
            }
        }
    }

    #[test]
    fn config_serde_defaults_and_sanitize() {
        let config: LinterConfig = serde_json::from_str("{}").unwrap();
        assert_eq!(config, LinterConfig::default());
        let mut config: LinterConfig =
            serde_json::from_str(r#"{"format_on_save":true,"max_blank_lines":99}"#).unwrap();
        assert!(config.format_on_save);
        config.sanitize();
        assert_eq!(config.max_blank_lines, 3);
        let json = serde_json::to_string(&all_on()).unwrap();
        let back: LinterConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(back, all_on());
    }
}
