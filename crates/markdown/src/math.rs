//! Math: a native TeX-subset engine for `$inline$` and `$$display$$`.
//!
//! The decision, recorded: **native Rust, no bundled engine.** Bezel (the
//! vendored crates) has no math renderer — the mermaid crate is the nearest
//! neighbour and it paints diagrams, not TeX — and the lockfile carries no
//! KaTeX/MathJax/LaTeX crate. The alternatives were a JS engine in a webview
//! (there is no webview; the app is GPUI end to end), shelling out to a TeX
//! installation (not present on every machine, and a process spawn per
//! formula), or a crates.io renderer (the maintained ones target MathML/HTML
//! output, which would still need a GPUI painter written against their AST).
//! So this module is the engine: a KaTeX-compatible subset parsed to a small
//! AST ([`Node`]), painted as GPUI elements by `render::math` for display
//! math and flattened to typeset Unicode ([`linear`]) inline, where the text
//! layout owns the line and a stacked fraction has no box to stand in.
//!
//! Compatibility means: the syntax Obsidian notes actually contain —
//! fractions, roots, scripts, Greek, operators, delimiters, accents,
//! environments (`matrix`, `cases`, `aligned`, …), `\text`, font variants,
//! spacing, colour — parses and paints the way KaTeX would lay it out, at
//! text/display/script sizes. It does not mean all of KaTeX: an unknown
//! command is an honest [`MathError`] naming the command, and the paint
//! shows the source in the danger colour rather than dropping it. Macros
//! (`\newcommand`), `\href`, `\includegraphics` and friends are errors, not
//! silent no-ops.
//!
//! The source is never rewritten here. Parsing is read-only over the TeX the
//! document model carries; what is saved is what was typed (see
//! [`crate::Mark::Math`] and [`crate::BlockKind::Math`]).

use std::fmt;

/// The longest TeX this engine will parse. Past it the formula is an error,
/// not a hang: a note is untrusted input and paint runs per frame.
pub const MAX_TEX_LEN: usize = 20_000;
/// The deepest nesting (`\frac{\frac{…}}`) before the parse gives up.
pub const MAX_DEPTH: usize = 64;
/// The most AST nodes one formula may build — the paint is one element per
/// node, so this bounds a frame the way the fence caps bound a code block.
pub const MAX_NODES: usize = 4_000;

/// Why a formula did not parse. `at` is a byte offset into the TeX.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MathError {
    pub message: String,
    pub at: usize,
}

impl MathError {
    fn new(message: impl Into<String>, at: usize) -> Self {
        Self {
            message: message.into(),
            at,
        }
    }
}

impl fmt::Display for MathError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} (at byte {})", self.message, self.at)
    }
}

impl std::error::Error for MathError {}

/// One typeset thing. The paint walks this; [`linear`] flattens it.
#[derive(Debug, Clone, PartialEq)]
pub enum Node {
    /// A horizontal run.
    Row(Vec<Node>),
    /// Lines split by `\\` outside an environment, centred as display math.
    Lines(Vec<Node>),
    Atom(Atom),
    /// `\text{…}` and friends: words, set upright, spaces kept.
    Text {
        text: String,
        bold: bool,
        italic: bool,
        mono: bool,
    },
    Frac {
        numerator: Box<Node>,
        denominator: Box<Node>,
        /// `false` is `\binom`/`\atop`: stacked with no rule.
        rule: bool,
    },
    Sqrt {
        index: Option<Box<Node>>,
        body: Box<Node>,
    },
    Script {
        base: Box<Node>,
        superscript: Option<Box<Node>>,
        subscript: Option<Box<Node>>,
        /// Where the scripts stand for a big operator or `\lim`.
        limits: Limits,
    },
    /// `\hat`, `\overline`, `\underbrace`, …
    Accent {
        /// The combining mark for the linear form, when one exists.
        combining: Option<char>,
        /// What paints above/below in display: a glyph, or a rule.
        mark: AccentMark,
        body: Box<Node>,
    },
    /// `\left( … \right)` and sized delimiters. Either side may be the
    /// invisible `.` delimiter, which paints nothing.
    Delimited {
        left: Option<String>,
        right: Option<String>,
        body: Box<Node>,
        /// A `\big`/`\Big` size multiplier; `1.0` is `\left`-sized (the
        /// paint grows it with the body it wraps).
        scale: f32,
    },
    Matrix {
        env: MatrixEnv,
        rows: Vec<Vec<Node>>,
        /// Column alignments from `\begin{array}{lcr}`; empty is centred.
        aligns: Vec<Align>,
    },
    Boxed(Box<Node>),
    Colored {
        /// A CSS colour as written (`red`, `#f00`); the paint resolves it.
        color: String,
        body: Box<Node>,
    },
    /// Horizontal space, in ems (`\,` is 0.167, `\quad` is 1.0).
    Space(f32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Limits {
    /// The operator's own default: limits in display for `\sum`, side
    /// scripts for `\int`.
    Auto,
    /// `\limits`: above and below.
    Above,
    /// `\nolimits`: beside, as ordinary scripts.
    Beside,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccentMark {
    /// A glyph centred over (or under) the body: `^`, `~`, `→`, `⏞`.
    Glyph(&'static str),
    /// A horizontal rule over the body (`\overline`).
    OverRule,
    /// A horizontal rule under the body (`\underline`).
    UnderRule,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatrixEnv {
    Plain,
    Paren,
    Bracket,
    Brace,
    Bar,
    DoubleBar,
    Cases,
    Aligned,
    Array,
}

/// A leaf: a letter, a digit run, an operator, a symbol.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Atom {
    pub text: String,
    pub kind: AtomKind,
    pub bold: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AtomKind {
    /// A variable: set italic, as TeX sets math letters.
    Var,
    /// Upright: digits, `\mathrm`, function names, blackboard bold.
    Upright,
    /// A binary/relation operator: space either side in the linear form.
    Operator,
    /// Opening punctuation: no space after it.
    Open,
    /// Closing punctuation: no space before it.
    Close,
    /// `,` `;` `:` — a space after, none before.
    Punct,
    /// `\sum`, `\prod`, `\int`, `\lim`: painted large, scripts as limits.
    BigOperator,
}

impl Atom {
    fn new(text: impl Into<String>, kind: AtomKind) -> Self {
        Self {
            text: text.into(),
            kind,
            bold: false,
        }
    }
}

/// Parse TeX into a [`Node`]. The whole input must be consumed; anything
/// left over (a stray `}`, an unmatched `\right`) is an error.
pub fn parse(tex: &str) -> Result<Node, MathError> {
    if tex.len() > MAX_TEX_LEN {
        return Err(MathError::new(
            format!("formula is longer than {MAX_TEX_LEN} bytes"),
            MAX_TEX_LEN,
        ));
    }
    let mut parser = Parser::new(tex);
    let node = parser.parse_lines(End::Top)?;
    parser.skip_space();
    if parser.pos < tex.len() {
        return Err(parser.error_here("unexpected input"));
    }
    Ok(node)
}

/// The formula as one line of typeset Unicode: `α² + β²`, `¹⁄₂`, `√(x+1)`,
/// `∑ᵢ₌₁ⁿ`. This is what inline math paints, and what search/copy see.
pub fn linear(tex: &str) -> Result<String, MathError> {
    let node = parse(tex)?;
    let mut out = String::new();
    write_linear(&node, &mut out);
    Ok(out.trim().to_string())
}

// ---- the parser ----------------------------------------------------------

/// What ends the row being parsed.
#[derive(Clone, Copy, PartialEq, Eq)]
enum End {
    /// The whole formula.
    Top,
    /// A `{…}` group.
    Group,
    /// `\left( … \right)`.
    Right,
    /// A matrix cell: `&`, `\\` or `\end` ends it (none is consumed).
    Cell,
    /// A `\sqrt[…]` index.
    Bracket,
}

/// The font a letter is being read in (`\mathbb{R}`, `\mathbf{x}`, …).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Variant {
    Normal,
    Upright,
    Bold,
    Italic,
    Blackboard,
    Calligraphic,
    Fraktur,
}

struct Parser<'a> {
    tex: &'a str,
    pos: usize,
    depth: usize,
    nodes: usize,
    variant: Variant,
}

impl<'a> Parser<'a> {
    fn new(tex: &'a str) -> Self {
        Self {
            tex,
            pos: 0,
            depth: 0,
            nodes: 0,
            variant: Variant::Normal,
        }
    }

    fn error_here(&self, message: impl Into<String>) -> MathError {
        MathError::new(message, self.pos)
    }

    fn peek(&self) -> Option<char> {
        self.tex[self.pos..].chars().next()
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.pos += c.len_utf8();
        Some(c)
    }

    fn eat(&mut self, c: char) -> bool {
        if self.peek() == Some(c) {
            self.pos += c.len_utf8();
            true
        } else {
            false
        }
    }

    /// TeX eats spaces after a control word and between atoms; `\ ` and
    /// `~` are how a space is actually written.
    fn skip_space(&mut self) {
        while matches!(self.peek(), Some(' ' | '\t' | '\n' | '\r')) {
            self.pos += 1;
        }
    }

    fn count_node(&mut self) -> Result<(), MathError> {
        self.nodes += 1;
        if self.nodes > MAX_NODES {
            return Err(self.error_here(format!("formula has more than {MAX_NODES} parts")));
        }
        Ok(())
    }

    /// A row, with `\\` line breaks at the top level becoming [`Node::Lines`].
    fn parse_lines(&mut self, end: End) -> Result<Node, MathError> {
        let first = self.parse_row(end)?;
        if end == End::Cell || !self.at_line_break() {
            return Ok(first);
        }
        let mut lines = vec![first];
        while self.at_line_break() {
            self.pos += 2;
            self.skip_optional_bracket();
            lines.push(self.parse_row(end)?);
        }
        Ok(Node::Lines(lines))
    }

    fn at_line_break(&self) -> bool {
        self.tex[self.pos..].starts_with("\\\\")
    }

    /// `\\[6pt]` — the spacing argument is read and dropped.
    fn skip_optional_bracket(&mut self) {
        let save = self.pos;
        self.skip_space();
        if self.eat('[') {
            while let Some(c) = self.bump() {
                if c == ']' {
                    return;
                }
            }
            self.pos = save;
        }
    }

    /// Atoms until `end` says stop. The terminator is not consumed, except
    /// a group's `}` and `\right…`, which the caller owns.
    fn parse_row(&mut self, end: End) -> Result<Node, MathError> {
        let mut items = Vec::new();
        loop {
            self.skip_space();
            let Some(c) = self.peek() else {
                return match end {
                    End::Group => Err(self.error_here("missing closing }")),
                    End::Right => Err(self.error_here("missing \\right")),
                    End::Bracket => Err(self.error_here("missing ]")),
                    End::Top | End::Cell => Ok(row(items)),
                };
            };
            match c {
                '}' => match end {
                    End::Group => return Ok(row(items)),
                    _ => return Err(self.error_here("unexpected }")),
                },
                '&' if end == End::Cell => return Ok(row(items)),
                ']' if end == End::Bracket => return Ok(row(items)),
                '^' | '_' => {
                    return Err(self.error_here(format!(
                        "missing base for {}",
                        if c == '^' { "superscript" } else { "subscript" }
                    )));
                }
                '\\' => {
                    if self.at_line_break() {
                        if end == End::Cell || end == End::Top {
                            return Ok(row(items));
                        }
                        return Err(
                            self.error_here("\\\\ is only allowed in a matrix or at the top level")
                        );
                    }
                    let name = self.peek_command();
                    match name.as_deref() {
                        Some("right") => match end {
                            End::Right => return Ok(row(items)),
                            _ => return Err(self.error_here("\\right without \\left")),
                        },
                        Some("end") => match end {
                            End::Cell => return Ok(row(items)),
                            _ => return Err(self.error_here("\\end without \\begin")),
                        },
                        Some("color") => {
                            // `\color{red}` recolours the rest of the group.
                            let at = self.pos;
                            self.read_command();
                            let color = self.read_group_text("\\color")?;
                            validate_color(&color, at)?;
                            if self.depth >= MAX_DEPTH {
                                return Err(self.error_here("formula is nested too deeply"));
                            }
                            self.depth += 1;
                            let rest = self.parse_row(end);
                            self.depth -= 1;
                            let rest = rest?;
                            items.push(Node::Colored {
                                color,
                                body: Box::new(rest),
                            });
                            return Ok(row(items));
                        }
                        _ => {}
                    }
                    let atom = self.parse_atom()?;
                    items.push(self.parse_scripts(atom)?);
                }
                _ => {
                    let atom = self.parse_atom()?;
                    items.push(self.parse_scripts(atom)?);
                }
            }
        }
    }

    /// The command name after the `\` at the cursor, without consuming it.
    /// `None` for a control symbol (`\,`, `\{`, `\\`).
    fn peek_command(&self) -> Option<String> {
        let rest = self.tex[self.pos..].strip_prefix('\\')?;
        let name: String = rest
            .chars()
            .take_while(|c| c.is_ascii_alphabetic())
            .collect();
        (!name.is_empty()).then_some(name)
    }

    /// Consume `\name` (and the spaces TeX eats after it); the cursor is on
    /// the backslash. Returns the name, or the single symbol character.
    fn read_command(&mut self) -> String {
        debug_assert_eq!(self.peek(), Some('\\'));
        self.pos += 1;
        match self.peek() {
            Some(c) if c.is_ascii_alphabetic() => {
                let start = self.pos;
                while self.peek().is_some_and(|c| c.is_ascii_alphabetic()) {
                    self.pos += 1;
                }
                let name = self.tex[start..self.pos].to_string();
                self.skip_space();
                name
            }
            Some(c) => {
                self.pos += c.len_utf8();
                c.to_string()
            }
            None => String::new(),
        }
    }

    /// One argument: a `{…}` group, a single token, or a command — TeX's
    /// rule, so `\frac12` and `\sqrt x` read as KaTeX reads them.
    fn parse_argument(&mut self, what: &str) -> Result<Node, MathError> {
        self.skip_space();
        if self.depth >= MAX_DEPTH {
            return Err(self.error_here("formula is nested too deeply"));
        }
        match self.peek() {
            None => Err(self.error_here(format!("missing argument for {what}"))),
            Some('{') => {
                self.pos += 1;
                self.depth += 1;
                let node = self.parse_lines(End::Group);
                self.depth -= 1;
                let node = node?;
                // parse_row stopped on the `}`.
                self.eat('}');
                Ok(node)
            }
            Some('}') => Err(self.error_here(format!("missing argument for {what}"))),
            Some(_) => {
                // Depth counts argument nesting, group or not:
                // `\frac\frac\frac…` recurses without a single brace.
                // A single-token argument takes no scripts of its own:
                // in `x^2^3` the second `^` belongs to `x`, and errors.
                self.depth += 1;
                let atom = self.parse_atom();
                self.depth -= 1;
                atom
            }
        }
    }

    /// A `{…}` group read as raw text (`\text`, `\color`, `\begin{…}`),
    /// with `\%`-style escapes resolved and nested braces kept balanced.
    fn read_group_text(&mut self, what: &str) -> Result<String, MathError> {
        self.skip_space();
        if !self.eat('{') {
            return Err(self.error_here(format!("{what} needs a {{…}} argument")));
        }
        let mut out = String::new();
        let mut depth = 1usize;
        while let Some(c) = self.bump() {
            match c {
                '{' => {
                    depth += 1;
                    out.push(c);
                }
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        return Ok(out);
                    }
                    out.push(c);
                }
                '\\' => match self.peek() {
                    // Escaped punctuation is the character itself; a control
                    // word inside \text is kept as written (it is an error
                    // in KaTeX, but the words around it still read).
                    Some(next) if !next.is_ascii_alphabetic() => {
                        out.push(next);
                        self.pos += next.len_utf8();
                    }
                    _ => out.push('\\'),
                },
                _ => out.push(c),
            }
        }
        Err(self.error_here(format!("missing closing }} for {what}")))
    }

    /// Scripts and primes after an atom: `x_i^2`, `x^2_i`, `f'`, `\sum\limits`.
    fn parse_scripts(&mut self, base: Node) -> Result<Node, MathError> {
        let mut superscript: Option<Node> = None;
        let mut subscript: Option<Node> = None;
        let mut limits = Limits::Auto;
        let mut primes = String::new();
        loop {
            let save = self.pos;
            self.skip_space();
            match self.peek() {
                Some('^') => {
                    if superscript.is_some() {
                        return Err(self.error_here("double superscript"));
                    }
                    self.pos += 1;
                    superscript = Some(self.parse_argument("^")?);
                }
                Some('_') => {
                    if subscript.is_some() {
                        return Err(self.error_here("double subscript"));
                    }
                    self.pos += 1;
                    subscript = Some(self.parse_argument("_")?);
                }
                Some('\'') => {
                    self.pos += 1;
                    primes.push('′');
                }
                Some('\\') => match self.peek_command().as_deref() {
                    Some("limits") => {
                        self.read_command();
                        limits = Limits::Above;
                    }
                    Some("nolimits") => {
                        self.read_command();
                        limits = Limits::Beside;
                    }
                    Some("prime") => {
                        self.read_command();
                        primes.push('′');
                    }
                    _ => {
                        self.pos = save;
                        break;
                    }
                },
                _ => {
                    self.pos = save;
                    break;
                }
            }
        }
        if !primes.is_empty() {
            let prime = Node::Atom(Atom::new(primes, AtomKind::Upright));
            superscript = Some(match superscript {
                Some(existing) => Node::Row(vec![prime, existing]),
                None => prime,
            });
        }
        if superscript.is_none() && subscript.is_none() && limits == Limits::Auto {
            return Ok(base);
        }
        self.count_node()?;
        Ok(Node::Script {
            base: Box::new(base),
            superscript: superscript.map(Box::new),
            subscript: subscript.map(Box::new),
            limits,
        })
    }
}

fn row(mut items: Vec<Node>) -> Node {
    match items.len() {
        0 => Node::Row(Vec::new()),
        1 => items.pop().unwrap_or(Node::Row(Vec::new())),
        _ => Node::Row(items),
    }
}

impl Parser<'_> {
    /// One atom: a character, a group, or a command with its arguments.
    fn parse_atom(&mut self) -> Result<Node, MathError> {
        self.count_node()?;
        self.skip_space();
        let Some(c) = self.peek() else {
            return Err(self.error_here("unexpected end of formula"));
        };
        match c {
            '{' => self.parse_argument("group"),
            '\\' => self.parse_command(),
            '0'..='9' => {
                // A digit run (with one decimal point) is one number.
                let start = self.pos;
                let mut seen_dot = false;
                while let Some(d) = self.peek() {
                    if d.is_ascii_digit() {
                        self.pos += 1;
                    } else if d == '.'
                        && !seen_dot
                        && self.tex[self.pos + 1..].starts_with(|n: char| n.is_ascii_digit())
                    {
                        seen_dot = true;
                        self.pos += 1;
                    } else {
                        break;
                    }
                }
                Ok(Node::Atom(Atom::new(
                    self.tex[start..self.pos].to_string(),
                    AtomKind::Upright,
                )))
            }
            _ if c.is_alphabetic() => {
                self.pos += c.len_utf8();
                Ok(Node::Atom(self.letter(c)))
            }
            '(' | '[' => {
                self.pos += 1;
                Ok(Node::Atom(Atom::new(c.to_string(), AtomKind::Open)))
            }
            ')' | ']' | '!' | '?' => {
                self.pos += 1;
                Ok(Node::Atom(Atom::new(c.to_string(), AtomKind::Close)))
            }
            ',' | ';' | ':' => {
                self.pos += 1;
                Ok(Node::Atom(Atom::new(c.to_string(), AtomKind::Punct)))
            }
            '+' | '-' | '=' | '<' | '>' | '*' | '/' | '|' => {
                self.pos += 1;
                let text = match c {
                    '-' => "−".to_string(),
                    '*' => "∗".to_string(),
                    _ => c.to_string(),
                };
                Ok(Node::Atom(Atom::new(text, AtomKind::Operator)))
            }
            '~' => {
                self.pos += 1;
                Ok(Node::Space(0.25))
            }
            '.' => {
                self.pos += 1;
                Ok(Node::Atom(Atom::new(".", AtomKind::Punct)))
            }
            _ => Err(self.error_here(format!("unexpected character {c:?}"))),
        }
    }

    /// A letter in the current variant: italic by default, as TeX sets it.
    fn letter(&self, c: char) -> Atom {
        match self.variant {
            Variant::Normal | Variant::Italic => Atom::new(c.to_string(), AtomKind::Var),
            Variant::Upright => Atom::new(c.to_string(), AtomKind::Upright),
            Variant::Bold => Atom {
                text: c.to_string(),
                kind: AtomKind::Var,
                bold: true,
            },
            Variant::Blackboard => {
                Atom::new(blackboard(c).unwrap_or(c).to_string(), AtomKind::Upright)
            }
            Variant::Calligraphic => {
                Atom::new(calligraphic(c).unwrap_or(c).to_string(), AtomKind::Upright)
            }
            Variant::Fraktur => Atom::new(fraktur(c).unwrap_or(c).to_string(), AtomKind::Upright),
        }
    }

    /// Parse an argument with a font variant in force.
    fn parse_variant(&mut self, variant: Variant, what: &str) -> Result<Node, MathError> {
        let saved = self.variant;
        self.variant = variant;
        let node = self.parse_argument(what);
        self.variant = saved;
        node
    }

    fn parse_command(&mut self) -> Result<Node, MathError> {
        let at = self.pos;
        let name = self.read_command();
        let node = match name.as_str() {
            // Structure.
            "frac" | "dfrac" | "tfrac" | "cfrac" => {
                let numerator = self.parse_argument("\\frac")?;
                let denominator = self.parse_argument("\\frac")?;
                Node::Frac {
                    numerator: Box::new(numerator),
                    denominator: Box::new(denominator),
                    rule: true,
                }
            }
            "binom" | "dbinom" | "tbinom" => {
                let numerator = self.parse_argument("\\binom")?;
                let denominator = self.parse_argument("\\binom")?;
                Node::Delimited {
                    left: Some("(".into()),
                    right: Some(")".into()),
                    body: Box::new(Node::Frac {
                        numerator: Box::new(numerator),
                        denominator: Box::new(denominator),
                        rule: false,
                    }),
                    scale: 1.0,
                }
            }
            "sqrt" => {
                self.skip_space();
                let index = if self.eat('[') {
                    self.depth += 1;
                    let index = self.parse_row(End::Bracket);
                    self.depth -= 1;
                    let index = index?;
                    if !self.eat(']') {
                        return Err(self.error_here("missing ] after \\sqrt index"));
                    }
                    Some(Box::new(index))
                } else {
                    None
                };
                Node::Sqrt {
                    index,
                    body: Box::new(self.parse_argument("\\sqrt")?),
                }
            }
            "left" => return self.parse_delimited(at),
            "right" => return Err(MathError::new("\\right without \\left", at)),
            "begin" => return self.parse_environment(at),
            "end" => return Err(MathError::new("\\end without \\begin", at)),
            "boxed" | "fbox" => Node::Boxed(Box::new(self.parse_argument("\\boxed")?)),
            // Text and font variants.
            "text" | "textbf" | "textit" | "textrm" | "textsf" | "texttt" | "textnormal" => {
                let text = self.read_group_text(&format!("\\{name}"))?;
                Node::Text {
                    text,
                    bold: name == "textbf",
                    italic: name == "textit",
                    mono: name == "texttt",
                }
            }
            "mathrm" | "operatorname" | "textup" => {
                self.parse_variant(Variant::Upright, "\\mathrm")?
            }
            "mathbf" | "boldsymbol" | "bm" => self.parse_variant(Variant::Bold, "\\mathbf")?,
            "mathit" => self.parse_variant(Variant::Italic, "\\mathit")?,
            "mathbb" => self.parse_variant(Variant::Blackboard, "\\mathbb")?,
            "mathcal" | "mathscr" => self.parse_variant(Variant::Calligraphic, "\\mathcal")?,
            "mathfrak" => self.parse_variant(Variant::Fraktur, "\\mathfrak")?,
            "mathsf" | "mathtt" | "mathnormal" => {
                self.parse_variant(Variant::Upright, "\\mathsf")?
            }
            // Colour: `\textcolor{red}{x}`; `\color` is handled in the row.
            "textcolor" | "colorbox" => {
                let color = self.read_group_text("\\textcolor")?;
                validate_color(&color, at)?;
                Node::Colored {
                    color,
                    body: Box::new(self.parse_argument("\\textcolor")?),
                }
            }
            "color" => {
                // Reached as an argument (`\frac{\color{red}x}{y}`): the
                // colour takes the next atom. The row case is in parse_row.
                let color = self.read_group_text("\\color")?;
                validate_color(&color, at)?;
                Node::Colored {
                    color,
                    body: Box::new(self.parse_argument("\\color")?),
                }
            }
            // Accents.
            "hat" | "widehat" => self.accent('\u{0302}', AccentMark::Glyph("^"))?,
            "check" => self.accent('\u{030c}', AccentMark::Glyph("ˇ"))?,
            "tilde" | "widetilde" => self.accent('\u{0303}', AccentMark::Glyph("~"))?,
            "acute" => self.accent('\u{0301}', AccentMark::Glyph("´"))?,
            "grave" => self.accent('\u{0300}', AccentMark::Glyph("`"))?,
            "dot" => self.accent('\u{0307}', AccentMark::Glyph("˙"))?,
            "ddot" => self.accent('\u{0308}', AccentMark::Glyph("¨"))?,
            "breve" => self.accent('\u{0306}', AccentMark::Glyph("˘"))?,
            "bar" => self.accent('\u{0304}', AccentMark::OverRule)?,
            "vec" => self.accent('\u{20d7}', AccentMark::Glyph("→"))?,
            "mathring" => self.accent('\u{030a}', AccentMark::Glyph("˚"))?,
            "overline" => self.accent('\u{0305}', AccentMark::OverRule)?,
            "underline" => self.accent('\u{0332}', AccentMark::UnderRule)?,
            "overbrace" => self.accent('\u{23de}', AccentMark::Glyph("⏞"))?,
            "underbrace" => self.accent('\u{23df}', AccentMark::Glyph("⏟"))?,
            "overleftarrow" => self.accent('\u{20d6}', AccentMark::Glyph("←"))?,
            "overrightarrow" => self.accent('\u{20d7}', AccentMark::Glyph("→"))?,
            "overleftrightarrow" => self.accent('\u{20e1}', AccentMark::Glyph("↔"))?,
            // Sized delimiters: `\big(`, `\Bigg]`, …
            "big" | "Big" | "bigg" | "Bigg" | "bigl" | "bigr" | "Bigl" | "Bigr" | "biggl"
            | "biggr" | "Biggl" | "Biggr" | "bigm" | "Bigm" | "biggm" | "Biggm" => {
                let scale = match name.trim_end_matches(['l', 'r', 'm']) {
                    "big" => 1.2,
                    "Big" => 1.6,
                    "bigg" => 2.0,
                    _ => 2.5,
                };
                let delim = self.read_delimiter(at)?;
                match delim {
                    Some(text) => Node::Delimited {
                        left: Some(text),
                        right: None,
                        body: Box::new(Node::Row(Vec::new())),
                        scale,
                    },
                    None => Node::Space(0.1),
                }
            }
            // Style switches with no argument: accepted, no visual change
            // beyond what display/inline already decides.
            "displaystyle" | "textstyle" | "scriptstyle" | "scriptscriptstyle" | "limits"
            | "nolimits" => Node::Row(Vec::new()),
            // Spacing.
            "," => Node::Space(0.167),
            ":" | ">" => Node::Space(0.222),
            ";" => Node::Space(0.278),
            "!" => Node::Space(-0.167),
            " " => Node::Space(0.25),
            "quad" => Node::Space(1.0),
            "qquad" => Node::Space(2.0),
            "enspace" => Node::Space(0.5),
            "thinspace" => Node::Space(0.167),
            "medspace" => Node::Space(0.222),
            "thickspace" => Node::Space(0.278),
            "negthinspace" | "negmedspace" | "negthickspace" => Node::Space(-0.167),
            "hspace" | "kern" | "mkern" | "mskip" => {
                // A dimension argument, read and approximated as a quad:
                // exact TeX glue is not worth a units parser.
                let _ = self.read_group_text(&format!("\\{name}"))?;
                Node::Space(0.5)
            }
            "pmod" => Node::Row(vec![
                Node::Atom(Atom::new("(mod ", AtomKind::Open)),
                self.parse_argument("\\pmod")?,
                Node::Atom(Atom::new(")", AtomKind::Close)),
            ]),
            "pod" => Node::Row(vec![
                Node::Atom(Atom::new("(", AtomKind::Open)),
                self.parse_argument("\\pod")?,
                Node::Atom(Atom::new(")", AtomKind::Close)),
            ]),
            // Escaped characters.
            "{" | "}" | "$" | "%" | "&" | "#" | "_" => {
                Node::Atom(Atom::new(name.clone(), AtomKind::Upright))
            }
            "|" => Node::Atom(Atom::new("‖", AtomKind::Operator)),
            "/" => Node::Space(0.05),
            // Symbols, Greek, functions, big operators: the tables.
            _ => match symbol(&name) {
                Some((text, kind)) => {
                    let mut atom = Atom::new(text, kind);
                    if self.variant == Variant::Bold {
                        atom.bold = true;
                    }
                    Node::Atom(atom)
                }
                None => {
                    return Err(MathError::new(format!("unsupported command \\{name}"), at));
                }
            },
        };
        Ok(node)
    }

    fn accent(&mut self, combining: char, mark: AccentMark) -> Result<Node, MathError> {
        Ok(Node::Accent {
            combining: Some(combining),
            mark,
            body: Box::new(self.parse_argument("accent")?),
        })
    }

    /// The delimiter after `\left`, `\right` or `\big`: `(`, `\{`, `|`,
    /// `\langle`, `.` for invisible, …
    fn read_delimiter(&mut self, at: usize) -> Result<Option<String>, MathError> {
        self.skip_space();
        match self.peek() {
            Some(c @ ('(' | ')' | '[' | ']' | '|' | '/' | '<' | '>')) => {
                self.pos += 1;
                Ok(Some(match c {
                    '<' => "⟨".into(),
                    '>' => "⟩".into(),
                    _ => c.to_string(),
                }))
            }
            Some('.') => {
                self.pos += 1;
                Ok(None)
            }
            Some('\\') => {
                let name = self.read_command();
                match name.as_str() {
                    "{" => Ok(Some("{".into())),
                    "}" => Ok(Some("}".into())),
                    "|" => Ok(Some("‖".into())),
                    "langle" => Ok(Some("⟨".into())),
                    "rangle" => Ok(Some("⟩".into())),
                    "lfloor" => Ok(Some("⌊".into())),
                    "rfloor" => Ok(Some("⌋".into())),
                    "lceil" => Ok(Some("⌈".into())),
                    "rceil" => Ok(Some("⌉".into())),
                    "backslash" => Ok(Some("\\".into())),
                    "uparrow" => Ok(Some("↑".into())),
                    "downarrow" => Ok(Some("↓".into())),
                    "updownarrow" => Ok(Some("↕".into())),
                    "Uparrow" => Ok(Some("⇑".into())),
                    "Downarrow" => Ok(Some("⇓".into())),
                    "Updownarrow" => Ok(Some("⇕".into())),
                    _ => Err(MathError::new(format!("\\{name} is not a delimiter"), at)),
                }
            }
            _ => Err(MathError::new("expected a delimiter", at)),
        }
    }

    fn parse_delimited(&mut self, at: usize) -> Result<Node, MathError> {
        let left = self.read_delimiter(at)?;
        if self.depth >= MAX_DEPTH {
            return Err(self.error_here("formula is nested too deeply"));
        }
        self.depth += 1;
        let body = self.parse_row(End::Right);
        self.depth -= 1;
        let body = body?;
        // parse_row stopped on `\right`.
        let right_at = self.pos;
        let name = self.read_command();
        if name != "right" {
            return Err(MathError::new("missing \\right", right_at));
        }
        let right = self.read_delimiter(right_at)?;
        Ok(Node::Delimited {
            left,
            right,
            body: Box::new(body),
            scale: 1.0,
        })
    }

    fn parse_environment(&mut self, at: usize) -> Result<Node, MathError> {
        let env_name = self.read_group_text("\\begin")?;
        let env = match env_name.as_str() {
            "matrix" | "smallmatrix" => MatrixEnv::Plain,
            "pmatrix" => MatrixEnv::Paren,
            "bmatrix" => MatrixEnv::Bracket,
            "Bmatrix" => MatrixEnv::Brace,
            "vmatrix" => MatrixEnv::Bar,
            "Vmatrix" => MatrixEnv::DoubleBar,
            "cases" | "dcases" | "rcases" => MatrixEnv::Cases,
            "aligned" | "align" | "align*" | "gathered" | "split" | "equation" | "equation*" => {
                MatrixEnv::Aligned
            }
            "array" => MatrixEnv::Array,
            _ => {
                return Err(MathError::new(
                    format!("unsupported environment {env_name}"),
                    at,
                ));
            }
        };
        let mut aligns = Vec::new();
        if env == MatrixEnv::Array {
            let spec = self.read_group_text("\\begin{array}")?;
            for c in spec.chars() {
                match c {
                    'l' => aligns.push(Align::Left),
                    'c' => aligns.push(Align::Center),
                    'r' => aligns.push(Align::Right),
                    '|' | ' ' => {}
                    _ => {
                        return Err(MathError::new(
                            format!("unsupported array column {c:?}"),
                            at,
                        ));
                    }
                }
            }
        }
        if self.depth >= MAX_DEPTH {
            return Err(self.error_here("formula is nested too deeply"));
        }
        self.depth += 1;
        let rows = self.parse_matrix_rows(&env_name, at);
        self.depth -= 1;
        Ok(Node::Matrix {
            env,
            rows: rows?,
            aligns,
        })
    }

    fn parse_matrix_rows(
        &mut self,
        env_name: &str,
        at: usize,
    ) -> Result<Vec<Vec<Node>>, MathError> {
        let mut rows: Vec<Vec<Node>> = Vec::new();
        let mut row: Vec<Node> = Vec::new();
        loop {
            let cell = self.parse_row(End::Cell)?;
            row.push(cell);
            self.skip_space();
            if self.eat('&') {
                continue;
            }
            if self.at_line_break() {
                self.pos += 2;
                self.skip_optional_bracket();
                rows.push(std::mem::take(&mut row));
                continue;
            }
            if self.peek_command().as_deref() == Some("end") {
                self.read_command();
                let closing = self.read_group_text("\\end")?;
                if closing != env_name {
                    return Err(MathError::new(
                        format!("\\begin{{{env_name}}} closed by \\end{{{closing}}}"),
                        at,
                    ));
                }
                rows.push(row);
                // A trailing `\\` leaves an empty last row TeX would drop.
                if rows.len() > 1
                    && rows
                        .last()
                        .is_some_and(|last| last.len() == 1 && last[0] == Node::Row(Vec::new()))
                {
                    rows.pop();
                }
                return Ok(rows);
            }
            return Err(self.error_here(format!("expected &, \\\\ or \\end{{{env_name}}}")));
        }
    }
}

fn validate_color(color: &str, at: usize) -> Result<(), MathError> {
    let named = matches!(
        color,
        "red"
            | "green"
            | "blue"
            | "black"
            | "white"
            | "gray"
            | "grey"
            | "orange"
            | "purple"
            | "brown"
            | "pink"
            | "yellow"
            | "cyan"
            | "magenta"
            | "lime"
            | "olive"
            | "navy"
            | "teal"
            | "maroon"
            | "silver"
            | "gold"
            | "violet"
            | "indigo"
            | "coral"
            | "salmon"
            | "khaki"
            | "beige"
            | "ivory"
            | "turquoise"
            | "tan"
            | "skyblue"
            | "lavender"
    );
    let hex = color.strip_prefix('#').is_some_and(|digits| {
        matches!(digits.len(), 3 | 4 | 6 | 8) && digits.chars().all(|c| c.is_ascii_hexdigit())
    });
    if named || hex {
        Ok(())
    } else {
        Err(MathError::new(format!("unknown colour {color:?}"), at))
    }
}

// ---- symbol tables -------------------------------------------------------

/// A command that is just a glyph: Greek, operators, relations, arrows,
/// function names, big operators. `None` is an unsupported command.
fn symbol(name: &str) -> Option<(&'static str, AtomKind)> {
    use AtomKind::{BigOperator, Close, Open, Operator, Punct, Upright, Var};
    let found = match name {
        // Greek.
        "alpha" => ("α", Var),
        "beta" => ("β", Var),
        "gamma" => ("γ", Var),
        "delta" => ("δ", Var),
        "epsilon" => ("ϵ", Var),
        "varepsilon" => ("ε", Var),
        "zeta" => ("ζ", Var),
        "eta" => ("η", Var),
        "theta" => ("θ", Var),
        "vartheta" => ("ϑ", Var),
        "iota" => ("ι", Var),
        "kappa" => ("κ", Var),
        "lambda" => ("λ", Var),
        "mu" => ("μ", Var),
        "nu" => ("ν", Var),
        "xi" => ("ξ", Var),
        "pi" => ("π", Var),
        "varpi" => ("ϖ", Var),
        "rho" => ("ρ", Var),
        "varrho" => ("ϱ", Var),
        "sigma" => ("σ", Var),
        "varsigma" => ("ς", Var),
        "tau" => ("τ", Var),
        "upsilon" => ("υ", Var),
        "phi" => ("ϕ", Var),
        "varphi" => ("φ", Var),
        "chi" => ("χ", Var),
        "psi" => ("ψ", Var),
        "omega" => ("ω", Var),
        "Gamma" => ("Γ", Upright),
        "Delta" => ("Δ", Upright),
        "Theta" => ("Θ", Upright),
        "Lambda" => ("Λ", Upright),
        "Xi" => ("Ξ", Upright),
        "Pi" => ("Π", Upright),
        "Sigma" => ("Σ", Upright),
        "Upsilon" => ("Υ", Upright),
        "Phi" => ("Φ", Upright),
        "Psi" => ("Ψ", Upright),
        "Omega" => ("Ω", Upright),
        // Constants and miscellany.
        "infty" => ("∞", Upright),
        "partial" => ("∂", Upright),
        "nabla" => ("∇", Upright),
        "emptyset" | "varnothing" => ("∅", Upright),
        "ell" => ("ℓ", Var),
        "hbar" => ("ℏ", Upright),
        "imath" => ("ı", Var),
        "jmath" => ("ȷ", Var),
        "aleph" => ("ℵ", Upright),
        "wp" => ("℘", Upright),
        "Re" => ("ℜ", Upright),
        "Im" => ("ℑ", Upright),
        "prime" => ("′", Upright),
        "degree" => ("°", Upright),
        "angle" => ("∠", Upright),
        "triangle" => ("△", Upright),
        "square" => ("□", Upright),
        "blacksquare" => ("■", Upright),
        "checkmark" => ("✓", Upright),
        "top" => ("⊤", Upright),
        "bot" => ("⊥", Upright),
        "flat" => ("♭", Upright),
        "natural" => ("♮", Upright),
        "sharp" => ("♯", Upright),
        "clubsuit" => ("♣", Upright),
        "diamondsuit" => ("♢", Upright),
        "heartsuit" => ("♡", Upright),
        "spadesuit" => ("♠", Upright),
        // Binary operators.
        "pm" => ("±", Operator),
        "mp" => ("∓", Operator),
        "times" => ("×", Operator),
        "div" => ("÷", Operator),
        "cdot" => ("·", Operator),
        "ast" => ("∗", Operator),
        "star" => ("⋆", Operator),
        "circ" => ("∘", Operator),
        "bullet" => ("•", Operator),
        "oplus" => ("⊕", Operator),
        "ominus" => ("⊖", Operator),
        "otimes" => ("⊗", Operator),
        "oslash" => ("⊘", Operator),
        "odot" => ("⊙", Operator),
        "cup" => ("∪", Operator),
        "cap" => ("∩", Operator),
        "uplus" => ("⊎", Operator),
        "sqcup" => ("⊔", Operator),
        "sqcap" => ("⊓", Operator),
        "vee" | "lor" => ("∨", Operator),
        "wedge" | "land" => ("∧", Operator),
        "setminus" => ("∖", Operator),
        "wr" => ("≀", Operator),
        "diamond" => ("⋄", Operator),
        "bigtriangleup" => ("△", Operator),
        "bigtriangledown" => ("▽", Operator),
        "triangleleft" => ("◁", Operator),
        "triangleright" => ("▷", Operator),
        "amalg" => ("⨿", Operator),
        "dagger" => ("†", Operator),
        "ddagger" => ("‡", Operator),
        // Relations.
        "le" | "leq" => ("≤", Operator),
        "ge" | "geq" => ("≥", Operator),
        "ne" | "neq" => ("≠", Operator),
        "approx" => ("≈", Operator),
        "equiv" => ("≡", Operator),
        "sim" => ("∼", Operator),
        "simeq" => ("≃", Operator),
        "cong" => ("≅", Operator),
        "propto" => ("∝", Operator),
        "ll" => ("≪", Operator),
        "gg" => ("≫", Operator),
        "subset" => ("⊂", Operator),
        "supset" => ("⊃", Operator),
        "subseteq" => ("⊆", Operator),
        "supseteq" => ("⊇", Operator),
        "sqsubseteq" => ("⊑", Operator),
        "sqsupseteq" => ("⊒", Operator),
        "in" => ("∈", Operator),
        "notin" => ("∉", Operator),
        "ni" => ("∋", Operator),
        "perp" => ("⊥", Operator),
        "parallel" => ("∥", Operator),
        "nparallel" => ("∦", Operator),
        "mid" => ("∣", Operator),
        "nmid" => ("∤", Operator),
        "vdash" => ("⊢", Operator),
        "dashv" => ("⊣", Operator),
        "models" => ("⊨", Operator),
        "prec" => ("≺", Operator),
        "succ" => ("≻", Operator),
        "preceq" => ("≼", Operator),
        "succeq" => ("≽", Operator),
        "asymp" => ("≍", Operator),
        "bowtie" => ("⋈", Operator),
        "smile" => ("⌣", Operator),
        "frown" => ("⌢", Operator),
        "doteq" => ("≐", Operator),
        // Logic.
        "forall" => ("∀", Upright),
        "exists" => ("∃", Upright),
        "nexists" => ("∄", Upright),
        "neg" | "lnot" => ("¬", Operator),
        "implies" => ("⟹", Operator),
        "impliedby" => ("⟸", Operator),
        "iff" => ("⟺", Operator),
        "therefore" => ("∴", Operator),
        "because" => ("∵", Operator),
        // Arrows.
        "to" | "rightarrow" => ("→", Operator),
        "leftarrow" | "gets" => ("←", Operator),
        "leftrightarrow" => ("↔", Operator),
        "Rightarrow" => ("⇒", Operator),
        "Leftarrow" => ("⇐", Operator),
        "Leftrightarrow" => ("⇔", Operator),
        "mapsto" => ("↦", Operator),
        "longmapsto" => ("⟼", Operator),
        "longrightarrow" => ("⟶", Operator),
        "longleftarrow" => ("⟵", Operator),
        "longleftrightarrow" => ("⟷", Operator),
        "Longrightarrow" => ("⟹", Operator),
        "Longleftarrow" => ("⟸", Operator),
        "Longleftrightarrow" => ("⟺", Operator),
        "uparrow" => ("↑", Operator),
        "downarrow" => ("↓", Operator),
        "updownarrow" => ("↕", Operator),
        "Uparrow" => ("⇑", Operator),
        "Downarrow" => ("⇓", Operator),
        "Updownarrow" => ("⇕", Operator),
        "nearrow" => ("↗", Operator),
        "searrow" => ("↘", Operator),
        "swarrow" => ("↙", Operator),
        "nwarrow" => ("↖", Operator),
        "hookrightarrow" => ("↪", Operator),
        "hookleftarrow" => ("↩", Operator),
        "rightharpoonup" => ("⇀", Operator),
        "rightharpoondown" => ("⇁", Operator),
        "leftharpoonup" => ("↼", Operator),
        "leftharpoondown" => ("↽", Operator),
        "rightleftharpoons" => ("⇌", Operator),
        "leadsto" => ("⇝", Operator),
        // Dots.
        "ldots" | "dots" => ("…", Punct),
        "cdots" => ("⋯", Operator),
        "vdots" => ("⋮", Operator),
        "ddots" => ("⋱", Operator),
        // Delimiters written bare.
        "langle" => ("⟨", Open),
        "rangle" => ("⟩", Close),
        "lfloor" => ("⌊", Open),
        "rfloor" => ("⌋", Close),
        "lceil" => ("⌈", Open),
        "rceil" => ("⌉", Close),
        "lbrace" => ("{", Open),
        "rbrace" => ("}", Close),
        "backslash" => ("\\", Operator),
        "vert" => ("|", Operator),
        "Vert" => ("‖", Operator),
        // Big operators.
        "sum" => ("∑", BigOperator),
        "prod" => ("∏", BigOperator),
        "coprod" => ("∐", BigOperator),
        "int" => ("∫", BigOperator),
        "iint" => ("∬", BigOperator),
        "iiint" => ("∭", BigOperator),
        "oint" => ("∮", BigOperator),
        "bigcup" => ("⋃", BigOperator),
        "bigcap" => ("⋂", BigOperator),
        "bigvee" => ("⋁", BigOperator),
        "bigwedge" => ("⋀", BigOperator),
        "bigoplus" => ("⨁", BigOperator),
        "bigotimes" => ("⨂", BigOperator),
        "bigodot" => ("⨀", BigOperator),
        "biguplus" => ("⨄", BigOperator),
        "bigsqcup" => ("⨆", BigOperator),
        // Function names: upright words.
        "sin" => ("sin", Upright),
        "cos" => ("cos", Upright),
        "tan" => ("tan", Upright),
        "sec" => ("sec", Upright),
        "csc" => ("csc", Upright),
        "cot" => ("cot", Upright),
        "arcsin" => ("arcsin", Upright),
        "arccos" => ("arccos", Upright),
        "arctan" => ("arctan", Upright),
        "sinh" => ("sinh", Upright),
        "cosh" => ("cosh", Upright),
        "tanh" => ("tanh", Upright),
        "coth" => ("coth", Upright),
        "log" => ("log", Upright),
        "ln" => ("ln", Upright),
        "lg" => ("lg", Upright),
        "exp" => ("exp", Upright),
        "min" => ("min", Upright),
        "max" => ("max", Upright),
        "sup" => ("sup", Upright),
        "inf" => ("inf", Upright),
        "det" => ("det", Upright),
        "dim" => ("dim", Upright),
        "ker" => ("ker", Upright),
        "gcd" => ("gcd", Upright),
        "lcm" => ("lcm", Upright),
        "arg" => ("arg", Upright),
        "deg" => ("deg", Upright),
        "Pr" => ("Pr", Upright),
        "hom" => ("hom", Upright),
        "lim" => ("lim", BigOperator),
        "limsup" => ("lim sup", BigOperator),
        "liminf" => ("lim inf", BigOperator),
        "mod" => ("mod", Operator),
        "bmod" => ("mod", Operator),
        _ => return None,
    };
    Some(found)
}

/// `\mathbb`: the double-struck alphabet, holes and all.
fn blackboard(c: char) -> Option<char> {
    Some(match c {
        'C' => 'ℂ',
        'H' => 'ℍ',
        'N' => 'ℕ',
        'P' => 'ℙ',
        'Q' => 'ℚ',
        'R' => 'ℝ',
        'Z' => 'ℤ',
        'A'..='Z' => char::from_u32(0x1D538 + (c as u32 - 'A' as u32))?,
        'a'..='z' => char::from_u32(0x1D552 + (c as u32 - 'a' as u32))?,
        '0'..='9' => char::from_u32(0x1D7D8 + (c as u32 - '0' as u32))?,
        _ => return None,
    })
}

/// `\mathcal`: script capitals (lowercase falls back to the letter).
fn calligraphic(c: char) -> Option<char> {
    Some(match c {
        'B' => 'ℬ',
        'E' => 'ℰ',
        'F' => 'ℱ',
        'H' => 'ℋ',
        'I' => 'ℐ',
        'L' => 'ℒ',
        'M' => 'ℳ',
        'R' => 'ℛ',
        'A'..='Z' => char::from_u32(0x1D49C + (c as u32 - 'A' as u32))?,
        _ => return None,
    })
}

/// `\mathfrak`: fraktur, with its five holes.
fn fraktur(c: char) -> Option<char> {
    Some(match c {
        'C' => 'ℭ',
        'H' => 'ℌ',
        'I' => 'ℑ',
        'R' => 'ℜ',
        'Z' => 'ℨ',
        'A'..='Z' => char::from_u32(0x1D504 + (c as u32 - 'A' as u32))?,
        'a'..='z' => char::from_u32(0x1D51E + (c as u32 - 'a' as u32))?,
        _ => return None,
    })
}

// ---- the linear form -----------------------------------------------------

/// Whether a space stands between two neighbours in the linear form:
/// around operators, after punctuation, never inside brackets.
fn space_between(left: &Node, right: &Node) -> bool {
    let kind = |node: &Node| match node {
        Node::Atom(atom) => Some(atom.kind),
        Node::Delimited { .. } => Some(AtomKind::Close),
        // A scripted base keeps its kind: `cos² θ`, `∑ᵢ₌₁ⁿ i`.
        Node::Script { base, .. } => match base.as_ref() {
            Node::Atom(atom) => Some(atom.kind),
            _ => None,
        },
        _ => None,
    };
    match (kind(left), kind(right)) {
        (_, Some(AtomKind::Close | AtomKind::Punct)) => false,
        (Some(AtomKind::Open), _) => false,
        (Some(AtomKind::Punct), _) => true,
        (Some(AtomKind::Operator), _) | (_, Some(AtomKind::Operator)) => true,
        // A big operator's body stands off from its limits: `∑ᵢ₌₁ⁿ i`.
        (Some(AtomKind::BigOperator), _) => true,
        // A function name keeps a space before its argument: `sin x`.
        (Some(AtomKind::Upright), Some(AtomKind::Var)) => {
            let base = match left {
                Node::Script { base, .. } => base.as_ref(),
                other => other,
            };
            matches!(base, Node::Atom(atom) if atom.text.chars().count() > 1)
        }
        _ => false,
    }
}

fn write_linear(node: &Node, out: &mut String) {
    match node {
        Node::Row(items) => {
            let mut previous: Option<&Node> = None;
            for item in items {
                if matches!(item, Node::Row(items) if items.is_empty()) {
                    continue;
                }
                if let Some(previous) = previous
                    && space_between(previous, item)
                    && !out.ends_with(' ')
                {
                    out.push(' ');
                }
                write_linear(item, out);
                previous = Some(item);
            }
        }
        Node::Lines(lines) => {
            for (ix, line) in lines.iter().enumerate() {
                if ix > 0 {
                    out.push_str("; ");
                }
                write_linear(line, out);
            }
        }
        Node::Atom(atom) => out.push_str(&atom.text),
        Node::Text { text, .. } => out.push_str(text),
        Node::Space(ems) => {
            if *ems >= 0.5 {
                out.push_str("  ");
            } else if *ems > 0.0 {
                out.push(' ');
            }
        }
        Node::Frac {
            numerator,
            denominator,
            rule,
        } => {
            let (num, den) = (linear_of(numerator), linear_of(denominator));
            if !rule {
                out.push_str(&format!("C({num}, {den})"));
            } else if let (Some(top), Some(bottom)) =
                (script_form(&num, true), script_form(&den, false))
            {
                out.push_str(&top);
                out.push('⁄');
                out.push_str(&bottom);
            } else {
                out.push_str(&format!("({num})/({den})"));
            }
        }
        Node::Sqrt { index, body } => {
            match index {
                None => out.push('√'),
                Some(index) => {
                    let index = linear_of(index);
                    match index.as_str() {
                        "3" => out.push('∛'),
                        "4" => out.push('∜'),
                        _ => {
                            if let Some(sup) = script_form(&index, true) {
                                out.push_str(&sup);
                            } else {
                                out.push_str(&format!("^({index})"));
                            }
                            out.push('√');
                        }
                    }
                }
            }
            let body = linear_of(body);
            if body.chars().count() == 1 {
                out.push_str(&body);
            } else {
                out.push_str(&format!("({body})"));
            }
        }
        Node::Script {
            base,
            superscript,
            subscript,
            ..
        } => {
            write_linear(base, out);
            if let Some(sub) = subscript {
                write_script(sub, false, out);
            }
            if let Some(sup) = superscript {
                write_script(sup, true, out);
            }
        }
        Node::Accent {
            combining, body, ..
        } => {
            write_linear(body, out);
            if let Some(mark) = combining {
                out.push(*mark);
            }
        }
        Node::Delimited {
            left, right, body, ..
        } => {
            // `\binom` is a parenthesised rule-less fraction; linearly
            // it is `C(n, k)`, not `(C(n, k))`.
            let binom = left.as_deref() == Some("(")
                && right.as_deref() == Some(")")
                && matches!(body.as_ref(), Node::Frac { rule: false, .. });
            if !binom && let Some(left) = left {
                out.push_str(left);
            }
            write_linear(body, out);
            if !binom && let Some(right) = right {
                out.push_str(right);
            }
        }
        Node::Matrix { env, rows, .. } => {
            let (open, close) = match env {
                MatrixEnv::Paren => ("(", ")"),
                MatrixEnv::Bracket => ("[", "]"),
                MatrixEnv::Brace | MatrixEnv::Cases => ("{", "}"),
                MatrixEnv::Bar => ("|", "|"),
                MatrixEnv::DoubleBar => ("‖", "‖"),
                MatrixEnv::Plain | MatrixEnv::Aligned | MatrixEnv::Array => ("[", "]"),
            };
            out.push_str(open);
            for (ix, row) in rows.iter().enumerate() {
                if ix > 0 {
                    out.push_str("; ");
                }
                for (cell_ix, cell) in row.iter().enumerate() {
                    if cell_ix > 0 {
                        out.push(' ');
                    }
                    write_linear(cell, out);
                }
            }
            out.push_str(close);
        }
        Node::Boxed(body) => {
            out.push('[');
            write_linear(body, out);
            out.push(']');
        }
        Node::Colored { body, .. } => write_linear(body, out),
    }
}

fn linear_of(node: &Node) -> String {
    let mut out = String::new();
    write_linear(node, &mut out);
    out.trim().to_string()
}

fn write_script(node: &Node, superscript: bool, out: &mut String) {
    let text = linear_of(node);
    if let Some(script) = script_form(&text, superscript) {
        out.push_str(&script);
    } else if text.chars().count() == 1 {
        out.push(if superscript { '^' } else { '_' });
        out.push_str(&text);
    } else {
        out.push_str(if superscript { "^(" } else { "_(" });
        out.push_str(&text);
        out.push(')');
    }
}

/// `text` in Unicode super/subscripts, when every character has one.
fn script_form(text: &str, superscript: bool) -> Option<String> {
    // Spaces drop: `i = 1` under a sum is `ᵢ₌₁`, as TeX sets it tight.
    let mut out = String::new();
    for c in text.chars().filter(|c| *c != ' ') {
        out.push(if superscript {
            superscript_char(c)?
        } else {
            subscript_char(c)?
        });
    }
    (!out.is_empty()).then_some(out)
}

fn superscript_char(c: char) -> Option<char> {
    Some(match c {
        '0' => '⁰',
        '1' => '¹',
        '2' => '²',
        '3' => '³',
        '4' => '⁴',
        '5' => '⁵',
        '6' => '⁶',
        '7' => '⁷',
        '8' => '⁸',
        '9' => '⁹',
        '+' => '⁺',
        '-' | '−' => '⁻',
        '=' => '⁼',
        '(' => '⁽',
        ')' => '⁾',
        'a' => 'ᵃ',
        'b' => 'ᵇ',
        'c' => 'ᶜ',
        'd' => 'ᵈ',
        'e' => 'ᵉ',
        'f' => 'ᶠ',
        'g' => 'ᵍ',
        'h' => 'ʰ',
        'i' => 'ⁱ',
        'j' => 'ʲ',
        'k' => 'ᵏ',
        'l' => 'ˡ',
        'm' => 'ᵐ',
        'n' => 'ⁿ',
        'o' => 'ᵒ',
        'p' => 'ᵖ',
        'r' => 'ʳ',
        's' => 'ˢ',
        't' => 'ᵗ',
        'u' => 'ᵘ',
        'v' => 'ᵛ',
        'w' => 'ʷ',
        'x' => 'ˣ',
        'y' => 'ʸ',
        'z' => 'ᶻ',
        'α' => 'ᵅ',
        'β' => 'ᵝ',
        'γ' => 'ᵞ',
        'δ' => 'ᵟ',
        'ε' => 'ᵋ',
        'θ' => 'ᶿ',
        'ι' => 'ᶥ',
        'φ' => 'ᵠ',
        'χ' => 'ᵡ',
        '∞' => '∞',
        '′' => '′',
        _ => return None,
    })
}

fn subscript_char(c: char) -> Option<char> {
    Some(match c {
        '0' => '₀',
        '1' => '₁',
        '2' => '₂',
        '3' => '₃',
        '4' => '₄',
        '5' => '₅',
        '6' => '₆',
        '7' => '₇',
        '8' => '₈',
        '9' => '₉',
        '+' => '₊',
        '-' | '−' => '₋',
        '=' => '₌',
        '(' => '₍',
        ')' => '₎',
        'a' => 'ₐ',
        'e' => 'ₑ',
        'h' => 'ₕ',
        'i' => 'ᵢ',
        'j' => 'ⱼ',
        'k' => 'ₖ',
        'l' => 'ₗ',
        'm' => 'ₘ',
        'n' => 'ₙ',
        'o' => 'ₒ',
        'p' => 'ₚ',
        'r' => 'ᵣ',
        's' => 'ₛ',
        't' => 'ₜ',
        'u' => 'ᵤ',
        'v' => 'ᵥ',
        'x' => 'ₓ',
        'β' => 'ᵦ',
        'γ' => 'ᵧ',
        'ρ' => 'ᵨ',
        'φ' => 'ᵩ',
        'χ' => 'ᵪ',
        _ => return None,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn lin(tex: &str) -> String {
        linear(tex).unwrap_or_else(|err| panic!("{tex:?}: {err}"))
    }

    #[test]
    fn basics_typeset() {
        assert_eq!(lin("x^2 + y^2 = z^2"), "x² + y² = z²");
        assert_eq!(lin("\\alpha + \\beta"), "α + β");
        assert_eq!(lin("e^{i\\pi} + 1 = 0"), "e^(iπ) + 1 = 0");
        assert_eq!(lin("x_i + x_{ij}"), "xᵢ + xᵢⱼ");
        assert_eq!(lin("a \\le b \\ne c"), "a ≤ b ≠ c");
        assert_eq!(lin("\\sin x + \\cos^2 \\theta"), "sin x + cos² θ");
        assert_eq!(lin("f'(x)"), "f′(x)");
        assert_eq!(lin("x \\in \\mathbb{R}"), "x ∈ ℝ");
        assert_eq!(lin("\\mathcal{L}"), "ℒ");
    }

    #[test]
    fn fractions_roots_and_big_operators() {
        assert_eq!(lin("\\frac{1}{2}"), "¹⁄₂");
        assert_eq!(lin("\\frac{a+b}{c}"), "(a + b)/(c)");
        assert_eq!(lin("\\sqrt{x}"), "√x");
        assert_eq!(lin("\\sqrt{x+1}"), "√(x + 1)");
        assert_eq!(lin("\\sqrt[3]{x}"), "∛x");
        assert_eq!(lin("\\sum_{i=1}^{n} i"), "∑ᵢ₌₁ⁿ i");
        assert_eq!(lin("\\int_0^1 x \\, dx"), "∫₀¹ x dx");
        assert_eq!(lin("\\lim_{x \\to 0} f(x)"), "lim_(x → 0) f(x)");
        assert_eq!(lin("\\binom{n}{k}"), "C(n, k)");
    }

    #[test]
    fn delimiters_environments_and_text() {
        assert_eq!(lin("\\left( \\frac{a}{b} \\right)"), "((a)/(b))");
        assert_eq!(
            lin("\\begin{pmatrix} a & b \\\\ c & d \\end{pmatrix}"),
            "(a b; c d)"
        );
        assert_eq!(
            lin("\\begin{cases} x & a \\\\ y & b \\end{cases}"),
            "{x a; y b}"
        );
        assert_eq!(lin("x \\text{ if } y"), "x if y");
        assert_eq!(lin("\\hat{x} + \\bar{y}"), "x\u{0302} + y\u{0304}");
        assert_eq!(lin("a \\\\ b"), "a; b");
    }

    #[test]
    fn errors_are_honest() {
        for (tex, needle) in [
            ("\\nosuchcommand", "unsupported command"),
            ("\\frac{1}", "missing argument"),
            ("x^2^3", "double superscript"),
            ("{x", "missing closing }"),
            ("x}", "unexpected }"),
            ("\\left( x", "missing \\right"),
            ("\\begin{matrix} a \\end{pmatrix}", "closed by"),
            ("\\begin{nope} a \\end{nope}", "unsupported environment"),
            ("^2", "missing base"),
            ("\\textcolor{notacolour}{x}", "unknown colour"),
        ] {
            let err = parse(tex).unwrap_err();
            assert!(
                err.message.contains(needle),
                "{tex:?}: {:?} should mention {needle:?}",
                err.message
            );
        }
    }

    #[test]
    fn hostile_input_is_bounded() {
        let deep = "\\frac{".repeat(500);
        assert!(parse(&deep).is_err());
        let chain = "\\frac".repeat(500);
        assert!(parse(&chain).is_err());
        let long = "x+".repeat(MAX_TEX_LEN);
        assert!(parse(&long).is_err());
        let wide = "x".repeat(MAX_NODES + 1);
        assert!(parse(&wide).is_err());
    }

    #[test]
    fn empty_and_space() {
        assert_eq!(lin(""), "");
        assert_eq!(lin("a \\quad b"), "a  b");
        assert_eq!(lin("\\boxed{x}"), "[x]");
        assert_eq!(lin("\\color{red} x + y"), "x + y");
    }
}
