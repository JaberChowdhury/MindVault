//! Dataview: the Obsidian Dataview plugin's DQL, built in — the query
//! half only. A ` ```dataview ` fence is a live query over every note
//! in the vault:
//!
//! ```text
//! TABLE status AS "Status", due AS "Due"
//! FROM #project AND -#archived
//! WHERE rating >= 4 AND !done
//! SORT due ASC
//! LIMIT 20
//! ```
//!
//! Supported subset: `TABLE [WITHOUT ID] field AS "Label", …`, `LIST
//! [field]`, `TASK`; `FROM #tag | "folder" | [[link]]` combined with
//! `AND`/`OR`/`-` negation and parentheses; `WHERE` comparisons (`=`,
//! `!=`, `>`, `<`, `>=`, `<=`), `contains()`/`icontains()`/
//! `startswith()`/`endswith()`, `!field`, bare-field truthiness,
//! `AND`/`OR`/`NOT`/parentheses; `SORT field ASC|DESC, …`; `GROUP BY
//! field`; `LIMIT n`. Fields are the `file.*` family (`name`, `path`,
//! `folder`, `ext`, `link`, `tags`, `etags`, `inlinks`, `outlinks`,
//! `aliases`, `mtime`, `ctime`, `size`), frontmatter properties, and
//! inline `key:: value` fields. `TASK` rows additionally answer to
//! `completed`, `text`, `due`, `scheduled`, `start`, `completion`,
//! `created`, `priority`, `status`, `tags` and `line`.
//!
//! There is deliberately no `dataviewjs`: executing JavaScript from a
//! note is a security hole, so that fence renders an honest refusal
//! instead of running anything.
//!
//! The pure half ([`parse_query`], [`run_query`]) knows nothing about
//! GPUI and is unit-tested. The impure half is the fence renderer,
//! reached through the one block-renderer slot `tasks::install`
//! claims: its dispatcher routes `tasks` to the Tasks renderer and
//! `dataview`/`dataviewjs` here, so neither language breaks the other.
//! Pages come from the vault index with live buffers overriding it,
//! and results are cached against the same state key Tasks uses, so
//! painting a frame never rescans the vault.

use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::PathBuf;

use chrono::NaiveDate;
use gpui::{AnyElement, App, CursorStyle, MouseButton, WeakEntity, Window, div, prelude::*, px};
use theme::Theme;

use crate::app::NotesApp;
use crate::properties::PropValue;
use crate::tasks::Task;
use crate::vault_index::IndexedNote;

// ---- values -----------------------------------------------------------------

/// A DQL value: what a field holds and what a literal in the query is.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Value {
    Null,
    Bool(bool),
    Number(f64),
    Text(String),
    Date(NaiveDate),
    /// Seconds since the epoch (`file.mtime` / `file.ctime`).
    DateTime(i64),
    /// A `[[wikilink]]`; `path` is set when it resolves to a vault note,
    /// which is what makes the rendered cell clickable.
    Link {
        target: String,
        path: Option<PathBuf>,
    },
    List(Vec<Value>),
}

impl Value {
    pub(crate) fn display(&self) -> String {
        match self {
            Value::Null => String::new(),
            Value::Bool(value) => value.to_string(),
            Value::Number(value) => format_number(*value),
            Value::Text(text) => text.clone(),
            Value::Date(date) => date.to_string(),
            Value::DateTime(secs) => format_datetime(*secs),
            Value::Link { target, .. } => target.clone(),
            Value::List(items) => items
                .iter()
                .map(Value::display)
                .collect::<Vec<_>>()
                .join(", "),
        }
    }

    fn truthy(&self) -> bool {
        match self {
            Value::Null => false,
            Value::Bool(value) => *value,
            Value::Number(value) => *value != 0.0,
            Value::Text(text) => !text.is_empty(),
            Value::List(items) => !items.is_empty(),
            Value::Date(_) | Value::DateTime(_) | Value::Link { .. } => true,
        }
    }

    /// The comparable scalar behind a value, for `=`/`<`/`>` and `SORT`.
    /// Dates and datetimes compare as epoch seconds; a date-like string
    /// compares as the date it names, so `due > "2026-01-01"` works
    /// whether `due` came from frontmatter as a date or as text.
    fn scalar(&self) -> Scalar {
        match self {
            Value::Null => Scalar::Null,
            Value::Bool(value) => Scalar::Bool(*value),
            Value::Number(value) => Scalar::Number(*value),
            Value::Date(date) => Scalar::Moment(date_midnight(*date)),
            Value::DateTime(secs) => Scalar::Moment(*secs as f64),
            Value::Text(text) => match parse_date(text) {
                Some(date) => Scalar::Moment(date_midnight(date)),
                None => Scalar::Text(text.to_lowercase()),
            },
            Value::Link { target, .. } => Scalar::Text(target.to_lowercase()),
            Value::List(_) => Scalar::Null,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Scalar {
    Null,
    Bool(bool),
    Number(f64),
    Moment(f64),
    Text(String),
}

impl Scalar {
    /// Total order for sorting: nulls last, then bools, numbers and
    /// moments together, then text. Mixed-type columns still order
    /// deterministically instead of depending on input order.
    fn cmp(&self, other: &Scalar) -> std::cmp::Ordering {
        use std::cmp::Ordering;
        fn rank(scalar: &Scalar) -> u8 {
            match scalar {
                Scalar::Bool(_) => 0,
                Scalar::Number(_) | Scalar::Moment(_) => 1,
                Scalar::Text(_) => 2,
                Scalar::Null => 3,
            }
        }
        let (left, right) = (rank(self), rank(other));
        if left != right {
            return left.cmp(&right);
        }
        match (self, other) {
            (Scalar::Bool(a), Scalar::Bool(b)) => a.cmp(b),
            (Scalar::Number(a) | Scalar::Moment(a), Scalar::Number(b) | Scalar::Moment(b)) => {
                a.partial_cmp(b).unwrap_or(Ordering::Equal)
            }
            (Scalar::Text(a), Scalar::Text(b)) => a.cmp(b),
            _ => Ordering::Equal,
        }
    }
}

fn date_midnight(date: NaiveDate) -> f64 {
    date.and_hms_opt(0, 0, 0)
        .map(|moment| moment.and_utc().timestamp() as f64)
        .unwrap_or(0.0)
}

fn parse_date(text: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(text.trim(), "%Y-%m-%d").ok()
}

fn format_number(value: f64) -> String {
    if value.fract() == 0.0 && value.abs() < 1e15 {
        format!("{}", value as i64)
    } else {
        let text = format!("{value:.4}");
        text.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

fn format_datetime(secs: i64) -> String {
    chrono::DateTime::from_timestamp(secs, 0)
        .map(|moment| {
            moment
                .with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_default()
}

/// A scalar written in a note (frontmatter text, an inline field, a
/// list item): recognise booleans, numbers, dates and wikilinks, keep
/// everything else as text.
fn scalar_from_text(text: &str) -> Value {
    let text = text.trim();
    if text.is_empty() {
        return Value::Null;
    }
    match text.to_lowercase().as_str() {
        "true" | "yes" => return Value::Bool(true),
        "false" | "no" => return Value::Bool(false),
        "null" | "~" => return Value::Null,
        _ => {}
    }
    if let Some(inner) = text.strip_prefix("[[").and_then(|t| t.strip_suffix("]]")) {
        let target = inner.split('|').next().unwrap_or(inner).trim().to_string();
        return Value::Link { target, path: None };
    }
    if let Ok(number) = text.parse::<f64>() {
        return Value::Number(number);
    }
    if let Some(date) = parse_date(text) {
        return Value::Date(date);
    }
    Value::Text(text.to_string())
}

fn value_from_prop(value: &PropValue) -> Value {
    match value {
        PropValue::Text(text) | PropValue::Raw(text) => scalar_from_text(text),
        PropValue::Number(text) => text
            .parse::<f64>()
            .map(Value::Number)
            .unwrap_or_else(|_| Value::Text(text.clone())),
        PropValue::Bool(value) => Value::Bool(*value),
        PropValue::Date(text) => parse_date(text)
            .map(Value::Date)
            .unwrap_or_else(|| Value::Text(text.clone())),
        PropValue::List(items) => {
            Value::List(items.iter().map(|item| scalar_from_text(item)).collect())
        }
        PropValue::Tags(tags) => Value::List(
            tags.iter()
                .map(|tag| Value::Text(format!("#{tag}")))
                .collect(),
        ),
        PropValue::Empty => Value::Null,
    }
}

// ---- pages ------------------------------------------------------------------

/// One note as a query sees it.
#[derive(Clone, Debug)]
pub(crate) struct Page {
    pub(crate) path: Option<PathBuf>,
    /// File stem (`file.name`).
    pub(crate) name: String,
    /// Vault-relative path with extension (`file.path`).
    pub(crate) relative: String,
    /// Vault-relative folder, empty at the root (`file.folder`).
    pub(crate) folder: String,
    /// Tags without the leading `#`, frontmatter and body merged.
    pub(crate) tags: Vec<String>,
    /// Outgoing wikilink targets as written (`file.outlinks`).
    pub(crate) outlinks: Vec<String>,
    /// Names of notes linking here (`file.inlinks`); filled in once
    /// every page is known.
    pub(crate) inlinks: Vec<String>,
    pub(crate) aliases: Vec<String>,
    pub(crate) mtime: Option<i64>,
    pub(crate) ctime: Option<i64>,
    pub(crate) size: u64,
    /// Frontmatter properties plus inline fields, keys lowercased.
    pub(crate) fields: Vec<(String, Value)>,
    /// Body text, for `TASK` rows. Shared with the vault index
    /// (Wave 16): building pages for a query used to clone every
    /// note body in the vault.
    pub(crate) body: std::sync::Arc<str>,
}

impl Page {
    fn field(&self, name: &str) -> Value {
        let lower = name.to_lowercase();
        match lower.as_str() {
            "file.name" => Value::Text(self.name.clone()),
            "file.path" => Value::Text(self.relative.clone()),
            "file.folder" => Value::Text(self.folder.clone()),
            "file.ext" => Value::Text("md".to_string()),
            "file.link" => Value::Link {
                target: self.name.clone(),
                path: self.path.clone(),
            },
            "file.tags" | "file.etags" => Value::List(
                self.tags
                    .iter()
                    .map(|tag| Value::Text(format!("#{tag}")))
                    .collect(),
            ),
            "file.outlinks" => Value::List(
                self.outlinks
                    .iter()
                    .map(|target| Value::Link {
                        target: target.clone(),
                        path: None,
                    })
                    .collect(),
            ),
            "file.inlinks" => Value::List(
                self.inlinks
                    .iter()
                    .map(|target| Value::Link {
                        target: target.clone(),
                        path: None,
                    })
                    .collect(),
            ),
            "file.aliases" => Value::List(
                self.aliases
                    .iter()
                    .map(|alias| Value::Text(alias.clone()))
                    .collect(),
            ),
            "file.mtime" => self.mtime.map(Value::DateTime).unwrap_or(Value::Null),
            "file.ctime" => self.ctime.map(Value::DateTime).unwrap_or(Value::Null),
            "file.size" => Value::Number(self.size as f64),
            _ => self
                .fields
                .iter()
                .find(|(key, _)| *key == lower)
                .map(|(_, value)| value.clone())
                .unwrap_or(Value::Null),
        }
    }

    fn has_tag(&self, wanted: &str) -> bool {
        let wanted = wanted.trim_start_matches('#').to_lowercase();
        self.tags.iter().any(|tag| {
            let tag = tag.to_lowercase();
            tag == wanted || tag.starts_with(&format!("{wanted}/"))
        })
    }
}

/// Inline fields: `key:: value`, `[key:: value]` and `(key:: value)`,
/// the Dataview forms that need no frontmatter. Frontmatter wins on a
/// duplicate key (the caller inserts those first).
fn inline_fields(body: &str) -> Vec<(String, Value)> {
    let mut fields = Vec::new();
    let mut in_fence = false;
    for line in body.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        let text = trimmed
            .trim_start_matches(['-', '*', '+', '>'])
            .trim_start()
            .trim_start_matches('[')
            .trim_start_matches('(');
        let Some((key, rest)) = text.split_once("::") else {
            continue;
        };
        let key = key.trim().to_lowercase();
        if key.is_empty()
            || !key
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | ' '))
        {
            continue;
        }
        let value = rest
            .trim()
            .trim_end_matches(']')
            .trim_end_matches(')')
            .trim();
        if !value.is_empty() {
            fields.push((key, scalar_from_text(value)));
        }
    }
    fields
}

// ---- the query language -----------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum View {
    Table,
    List,
    Task,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Column {
    pub(crate) field: String,
    pub(crate) label: String,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Source {
    Tag(String),
    Folder(String),
    Link(String),
    Not(Box<Source>),
    And(Vec<Source>),
    Or(Vec<Source>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Op {
    Eq,
    NotEq,
    Gt,
    Lt,
    GtEq,
    LtEq,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Expr {
    And(Vec<Expr>),
    Or(Vec<Expr>),
    Not(Box<Expr>),
    Compare {
        field: String,
        op: Op,
        value: Value,
    },
    Call {
        name: String,
        field: String,
        value: Value,
    },
    Truthy(String),
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Query {
    pub(crate) view: View,
    pub(crate) without_id: bool,
    pub(crate) columns: Vec<Column>,
    pub(crate) list_field: Option<String>,
    pub(crate) from: Option<Source>,
    pub(crate) filter: Option<Expr>,
    /// `(field, ascending)` in priority order.
    pub(crate) sort: Vec<(String, bool)>,
    pub(crate) group_by: Option<String>,
    pub(crate) limit: Option<usize>,
}

#[derive(Clone, Debug, PartialEq)]
enum Token {
    Ident(String),
    Str(String),
    Number(f64),
    Tag(String),
    Link(String),
    Op(Op),
    Comma,
    LParen,
    RParen,
    Bang,
    Minus,
}

impl Token {
    fn describe(&self) -> String {
        match self {
            Token::Ident(name) => format!("'{name}'"),
            Token::Str(text) => format!("\"{text}\""),
            Token::Number(value) => format_number(*value),
            Token::Tag(tag) => format!("#{tag}"),
            Token::Link(target) => format!("[[{target}]]"),
            Token::Op(op) => match op {
                Op::Eq => "=".to_string(),
                Op::NotEq => "!=".to_string(),
                Op::Gt => ">".to_string(),
                Op::Lt => "<".to_string(),
                Op::GtEq => ">=".to_string(),
                Op::LtEq => "<=".to_string(),
            },
            Token::Comma => "','".to_string(),
            Token::LParen => "'('".to_string(),
            Token::RParen => "')'".to_string(),
            Token::Bang => "'!'".to_string(),
            Token::Minus => "'-'".to_string(),
        }
    }
}

fn tokenize(code: &str) -> Result<Vec<(Token, usize)>, String> {
    let chars: Vec<char> = code.chars().collect();
    let mut tokens = Vec::new();
    let mut index = 0;
    let mut line = 1usize;
    while index < chars.len() {
        let c = chars[index];
        match c {
            '\n' => {
                line += 1;
                index += 1;
            }
            c if c.is_whitespace() => index += 1,
            ',' => {
                tokens.push((Token::Comma, line));
                index += 1;
            }
            '(' => {
                tokens.push((Token::LParen, line));
                index += 1;
            }
            ')' => {
                tokens.push((Token::RParen, line));
                index += 1;
            }
            '!' => {
                if chars.get(index + 1) == Some(&'=') {
                    tokens.push((Token::Op(Op::NotEq), line));
                    index += 2;
                } else {
                    tokens.push((Token::Bang, line));
                    index += 1;
                }
            }
            '=' => {
                tokens.push((Token::Op(Op::Eq), line));
                index += 1;
            }
            '>' | '<' => {
                let equal = chars.get(index + 1) == Some(&'=');
                let op = match (c, equal) {
                    ('>', true) => Op::GtEq,
                    ('>', false) => Op::Gt,
                    (_, true) => Op::LtEq,
                    _ => Op::Lt,
                };
                tokens.push((Token::Op(op), line));
                index += if equal { 2 } else { 1 };
            }
            '"' | '\'' => {
                let start_line = line;
                let mut text = String::new();
                index += 1;
                let mut closed = false;
                while index < chars.len() {
                    match chars[index] {
                        '\\' if index + 1 < chars.len() => {
                            text.push(chars[index + 1]);
                            index += 2;
                        }
                        ch if ch == c => {
                            closed = true;
                            index += 1;
                            break;
                        }
                        '\n' => {
                            line += 1;
                            text.push('\n');
                            index += 1;
                        }
                        ch => {
                            text.push(ch);
                            index += 1;
                        }
                    }
                }
                if !closed {
                    return Err(format!("line {start_line}: unterminated string"));
                }
                tokens.push((Token::Str(text), start_line));
            }
            '[' if chars.get(index + 1) == Some(&'[') => {
                let start_line = line;
                let mut text = String::new();
                index += 2;
                let mut closed = false;
                while index < chars.len() {
                    if chars[index] == ']' && chars.get(index + 1) == Some(&']') {
                        closed = true;
                        index += 2;
                        break;
                    }
                    if chars[index] == '\n' {
                        line += 1;
                    }
                    text.push(chars[index]);
                    index += 1;
                }
                if !closed {
                    return Err(format!("line {start_line}: unterminated [[link]]"));
                }
                let target = text.split('|').next().unwrap_or("").trim().to_string();
                tokens.push((Token::Link(target), start_line));
            }
            '#' => {
                let mut tag = String::new();
                index += 1;
                while index < chars.len()
                    && (chars[index].is_alphanumeric() || matches!(chars[index], '_' | '-' | '/'))
                {
                    tag.push(chars[index]);
                    index += 1;
                }
                if tag.is_empty() {
                    return Err(format!("line {line}: '#' with no tag after it"));
                }
                tokens.push((Token::Tag(tag), line));
            }
            '-' if !chars
                .get(index + 1)
                .is_some_and(|next| next.is_ascii_digit()) =>
            {
                tokens.push((Token::Minus, line));
                index += 1;
            }
            c if c.is_ascii_digit()
                || (c == '-' && chars.get(index + 1).is_some_and(|n| n.is_ascii_digit()))
                || (c == '.' && chars.get(index + 1).is_some_and(|n| n.is_ascii_digit())) =>
            {
                let start = index;
                if c == '-' {
                    index += 1;
                }
                let mut seen_dot = false;
                while index < chars.len() {
                    match chars[index] {
                        ch if ch.is_ascii_digit() => index += 1,
                        '.' if !seen_dot
                            && chars.get(index + 1).is_some_and(|n| n.is_ascii_digit()) =>
                        {
                            seen_dot = true;
                            index += 1;
                        }
                        _ => break,
                    }
                }
                let text: String = chars[start..index].iter().collect();
                let value = text
                    .parse::<f64>()
                    .map_err(|_| format!("line {line}: '{text}' is not a number"))?;
                tokens.push((Token::Number(value), line));
            }
            c if c.is_alphabetic() || c == '_' => {
                let start = index;
                while index < chars.len() {
                    let ch = chars[index];
                    // Dots join `file.name`; hyphens join `due-date`
                    // only between word characters, so `-#tag` and
                    // `a - b` never glue together.
                    let joins = ch.is_alphanumeric()
                        || ch == '_'
                        || (ch == '.'
                            && chars
                                .get(index + 1)
                                .is_some_and(|n| n.is_alphabetic() || *n == '_'))
                        || (ch == '-' && chars.get(index + 1).is_some_and(|n| n.is_alphanumeric()));
                    if !joins {
                        break;
                    }
                    index += 1;
                }
                let text: String = chars[start..index].iter().collect();
                tokens.push((Token::Ident(text), line));
            }
            other => {
                return Err(format!("line {line}: unexpected character '{other}'"));
            }
        }
    }
    Ok(tokens)
}

const CLAUSES: [&str; 6] = ["from", "where", "sort", "group", "limit", "flatten"];

struct Parser {
    tokens: Vec<(Token, usize)>,
    pos: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.pos).map(|(token, _)| token)
    }

    fn line(&self) -> usize {
        self.tokens
            .get(self.pos)
            .or_else(|| self.tokens.last())
            .map(|(_, line)| *line)
            .unwrap_or(1)
    }

    fn bump(&mut self) -> Option<Token> {
        let token = self.peek().cloned();
        if token.is_some() {
            self.pos += 1;
        }
        token
    }

    fn error(&self, message: &str) -> String {
        match self.peek() {
            Some(token) => format!(
                "line {}: {message}, found {}",
                self.line(),
                token.describe()
            ),
            None => format!("line {}: {message}, found end of query", self.line()),
        }
    }

    fn peek_keyword(&self, keyword: &str) -> bool {
        matches!(self.peek(), Some(Token::Ident(name)) if name.eq_ignore_ascii_case(keyword))
    }

    fn eat_keyword(&mut self, keyword: &str) -> bool {
        if self.peek_keyword(keyword) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn expect_keyword(&mut self, keyword: &str) -> Result<(), String> {
        if self.eat_keyword(keyword) {
            Ok(())
        } else {
            Err(self.error(&format!("expected {keyword}")))
        }
    }

    fn at_clause(&self) -> bool {
        matches!(self.peek(), Some(Token::Ident(name))
            if CLAUSES.iter().any(|clause| name.eq_ignore_ascii_case(clause)))
    }

    fn field(&mut self) -> Result<String, String> {
        match self.bump() {
            Some(Token::Ident(name)) => Ok(name),
            _ => Err(self.error("expected a field name")),
        }
    }

    fn value(&mut self) -> Result<Value, String> {
        match self.bump() {
            Some(Token::Str(text)) => Ok(scalar_from_text(&text)),
            Some(Token::Number(number)) => Ok(Value::Number(number)),
            Some(Token::Tag(tag)) => Ok(Value::Text(format!("#{tag}"))),
            Some(Token::Link(target)) => Ok(Value::Link { target, path: None }),
            Some(Token::Ident(name)) => {
                let lower = name.to_lowercase();
                match lower.as_str() {
                    "true" => Ok(Value::Bool(true)),
                    "false" => Ok(Value::Bool(false)),
                    "null" => Ok(Value::Null),
                    // date("2026-01-01"), as in DQL.
                    "date" if self.peek() == Some(&Token::LParen) => {
                        self.bump();
                        let inner = match self.bump() {
                            Some(Token::Str(text)) => text,
                            _ => return Err(self.error("date(...) takes a \"YYYY-MM-DD\" string")),
                        };
                        if self.bump() != Some(Token::RParen) {
                            return Err(self.error("expected ')' after date(...)"));
                        }
                        parse_date(&inner)
                            .map(Value::Date)
                            .ok_or_else(|| format!("'{inner}' is not a YYYY-MM-DD date"))
                    }
                    // A bare word is read as text: `status = done`.
                    _ => Ok(Value::Text(name)),
                }
            }
            _ => {
                Err(self.error("expected a value (\"text\", a number, true/false, null, [[link]])"))
            }
        }
    }

    fn source(&mut self) -> Result<Source, String> {
        let mut parts = vec![self.source_and()?];
        while self.eat_keyword("or") {
            parts.push(self.source_and()?);
        }
        if parts.len() == 1 {
            Ok(parts.remove(0))
        } else {
            Ok(Source::Or(parts))
        }
    }

    fn source_and(&mut self) -> Result<Source, String> {
        let mut parts = vec![self.source_atom()?];
        while self.eat_keyword("and") {
            parts.push(self.source_atom()?);
        }
        if parts.len() == 1 {
            Ok(parts.remove(0))
        } else {
            Ok(Source::And(parts))
        }
    }

    fn source_atom(&mut self) -> Result<Source, String> {
        match self.bump() {
            Some(Token::Minus) => Ok(Source::Not(Box::new(self.source_atom()?))),
            Some(Token::Tag(tag)) => Ok(Source::Tag(tag)),
            Some(Token::Str(folder)) => Ok(Source::Folder(folder)),
            Some(Token::Link(target)) => Ok(Source::Link(target)),
            Some(Token::LParen) => {
                let inner = self.source()?;
                if self.bump() != Some(Token::RParen) {
                    return Err(self.error("expected ')' in FROM"));
                }
                Ok(inner)
            }
            _ => Err(self.error("FROM takes #tag, \"folder\", [[link]], or -#tag to exclude")),
        }
    }

    fn expr(&mut self) -> Result<Expr, String> {
        let mut parts = vec![self.expr_and()?];
        while self.eat_keyword("or") {
            parts.push(self.expr_and()?);
        }
        if parts.len() == 1 {
            Ok(parts.remove(0))
        } else {
            Ok(Expr::Or(parts))
        }
    }

    fn expr_and(&mut self) -> Result<Expr, String> {
        let mut parts = vec![self.expr_atom()?];
        while self.eat_keyword("and") {
            parts.push(self.expr_atom()?);
        }
        if parts.len() == 1 {
            Ok(parts.remove(0))
        } else {
            Ok(Expr::And(parts))
        }
    }

    fn expr_atom(&mut self) -> Result<Expr, String> {
        if self.eat_keyword("not") || self.peek() == Some(&Token::Bang) {
            if self.peek() == Some(&Token::Bang) {
                self.bump();
            }
            return Ok(Expr::Not(Box::new(self.expr_atom()?)));
        }
        if self.peek() == Some(&Token::LParen) {
            self.bump();
            let inner = self.expr()?;
            if self.bump() != Some(Token::RParen) {
                return Err(self.error("expected ')' in WHERE"));
            }
            return Ok(inner);
        }
        let name = self.field()?;
        let lower = name.to_lowercase();
        if matches!(
            lower.as_str(),
            "contains" | "icontains" | "startswith" | "endswith"
        ) && self.peek() == Some(&Token::LParen)
        {
            self.bump();
            let field = self.field()?;
            if self.bump() != Some(Token::Comma) {
                return Err(self.error(&format!("{lower}(field, value) needs a comma")));
            }
            let value = self.value()?;
            if self.bump() != Some(Token::RParen) {
                return Err(self.error(&format!("expected ')' after {lower}(...)")));
            }
            return Ok(Expr::Call {
                name: lower,
                field,
                value,
            });
        }
        if let Some(Token::Op(op)) = self.peek().cloned() {
            self.bump();
            let value = self.value()?;
            return Ok(Expr::Compare {
                field: name,
                op,
                value,
            });
        }
        Ok(Expr::Truthy(name))
    }
}

/// Parse a DQL query. Errors name the line and what was found, so the
/// fence can show them verbatim instead of failing silently.
pub(crate) fn parse_query(code: &str) -> Result<Query, String> {
    let mut parser = Parser {
        tokens: tokenize(code)?,
        pos: 0,
    };
    let view = if parser.eat_keyword("table") {
        View::Table
    } else if parser.eat_keyword("list") {
        View::List
    } else if parser.eat_keyword("task") {
        View::Task
    } else if parser.peek_keyword("calendar") {
        return Err("CALENDAR view is not supported yet — use TABLE, LIST or TASK".to_string());
    } else {
        return Err(parser.error("a query starts with TABLE, LIST or TASK"));
    };

    let mut query = Query {
        view,
        without_id: false,
        columns: Vec::new(),
        list_field: None,
        from: None,
        filter: None,
        sort: Vec::new(),
        group_by: None,
        limit: None,
    };

    match view {
        View::Table => {
            if parser.eat_keyword("without") {
                parser.expect_keyword("id")?;
                query.without_id = true;
            }
            if !parser.at_clause() && parser.peek().is_some() {
                loop {
                    let field = parser.field()?;
                    let label = if parser.eat_keyword("as") {
                        match parser.bump() {
                            Some(Token::Str(text)) => text,
                            Some(Token::Ident(name)) => name,
                            _ => return Err(parser.error("AS takes a \"label\"")),
                        }
                    } else {
                        field.clone()
                    };
                    query.columns.push(Column { field, label });
                    if parser.peek() == Some(&Token::Comma) {
                        parser.bump();
                        if parser.at_clause() || parser.peek().is_none() {
                            break;
                        }
                    } else {
                        break;
                    }
                }
            }
        }
        View::List => {
            if !parser.at_clause() && matches!(parser.peek(), Some(Token::Ident(_))) {
                query.list_field = Some(parser.field()?);
            }
        }
        View::Task => {}
    }

    while parser.peek().is_some() {
        if parser.eat_keyword("from") {
            if query.from.is_some() {
                return Err(parser.error("only one FROM clause"));
            }
            query.from = Some(parser.source()?);
        } else if parser.eat_keyword("where") {
            if query.filter.is_some() {
                return Err(parser.error("only one WHERE clause"));
            }
            query.filter = Some(parser.expr()?);
        } else if parser.eat_keyword("sort") {
            loop {
                let field = parser.field()?;
                let ascending = if parser.eat_keyword("desc") {
                    false
                } else {
                    parser.eat_keyword("asc");
                    true
                };
                query.sort.push((field, ascending));
                if parser.peek() == Some(&Token::Comma) {
                    parser.bump();
                } else {
                    break;
                }
            }
        } else if parser.eat_keyword("group") {
            parser.expect_keyword("by")?;
            query.group_by = Some(parser.field()?);
            if parser.eat_keyword("as") {
                match parser.bump() {
                    Some(Token::Str(_)) | Some(Token::Ident(_)) => {}
                    _ => return Err(parser.error("AS takes a \"label\"")),
                }
            }
        } else if parser.eat_keyword("limit") {
            match parser.bump() {
                Some(Token::Number(number)) if number >= 0.0 => {
                    query.limit = Some(number as usize);
                }
                _ => return Err(parser.error("LIMIT takes a count, e.g. LIMIT 20")),
            }
        } else if parser.peek_keyword("flatten") {
            return Err("FLATTEN is not supported yet".to_string());
        } else {
            return Err(parser.error("expected FROM, WHERE, SORT, GROUP BY or LIMIT"));
        }
    }
    Ok(query)
}

// ---- evaluation -------------------------------------------------------------

fn source_matches(source: &Source, page: &Page) -> bool {
    match source {
        Source::Tag(tag) => page.has_tag(tag),
        Source::Folder(folder) => {
            let folder = folder.trim_matches('/');
            folder.is_empty()
                || page.folder == folder
                || page.folder.starts_with(&format!("{folder}/"))
        }
        // Pages that link to the named note, as in DQL.
        Source::Link(target) => page
            .outlinks
            .iter()
            .any(|link| link_matches(link, &page_name_of(target))),
        Source::Not(inner) => !source_matches(inner, page),
        Source::And(parts) => parts.iter().all(|part| source_matches(part, page)),
        Source::Or(parts) => parts.iter().any(|part| source_matches(part, page)),
    }
}

/// The note name a link target refers to: `Projects/Alpha#Top` → `Alpha`.
fn page_name_of(target: &str) -> String {
    let target = target.split('#').next().unwrap_or(target);
    let target = target.strip_suffix(".md").unwrap_or(target);
    target
        .rsplit('/')
        .next()
        .unwrap_or(target)
        .trim()
        .to_string()
}

fn link_matches(link: &str, name: &str) -> bool {
    page_name_of(link).eq_ignore_ascii_case(name)
        || link
            .strip_suffix(".md")
            .unwrap_or(link)
            .eq_ignore_ascii_case(name)
}

fn values_equal(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::List(items), other) | (other, Value::List(items)) => {
            items.iter().any(|item| values_equal(item, other))
        }
        // Tag spellings: "#work", "work" and a stored "#work" are one.
        (Value::Text(a), Value::Text(b)) if a.starts_with('#') || b.starts_with('#') => a
            .trim_start_matches('#')
            .eq_ignore_ascii_case(b.trim_start_matches('#')),
        _ => {
            left.scalar() == right.scalar() && left.scalar() != Scalar::Null
                || (matches!(left, Value::Null) && matches!(right, Value::Null))
        }
    }
}

fn compare(op: Op, left: &Value, right: &Value) -> bool {
    match op {
        Op::Eq => values_equal(left, right),
        Op::NotEq => !values_equal(left, right),
        Op::Gt | Op::Lt | Op::GtEq | Op::LtEq => {
            if matches!(left, Value::Null) || matches!(right, Value::Null) {
                return false;
            }
            // A list compares by its best member, so `file.tags > "#a"`
            // is not a trap; the common case is a scalar anyway.
            let order = left.scalar().cmp(&right.scalar());
            match op {
                Op::Gt => order == std::cmp::Ordering::Greater,
                Op::Lt => order == std::cmp::Ordering::Less,
                Op::GtEq => order != std::cmp::Ordering::Less,
                Op::LtEq => order != std::cmp::Ordering::Greater,
                // Handled by the outer match; false, never a panic, if
                // this arm is ever reached by a future refactor.
                Op::Eq | Op::NotEq => false,
            }
        }
    }
}

fn call_matches(name: &str, field: &Value, needle: &Value) -> bool {
    match field {
        Value::List(items) => items.iter().any(|item| call_matches(name, item, needle)),
        Value::Text(text) | Value::Link { target: text, .. } => {
            let needle = needle.display();
            match name {
                "contains" => {
                    text.contains(&needle)
                        || (needle.starts_with('#')
                            && text
                                .trim_start_matches('#')
                                .eq_ignore_ascii_case(needle.trim_start_matches('#')))
                }
                "icontains" => text.to_lowercase().contains(&needle.to_lowercase()),
                "startswith" => text.starts_with(&needle),
                "endswith" => text.ends_with(&needle),
                _ => false,
            }
        }
        other @ (Value::Null
        | Value::Bool(_)
        | Value::Number(_)
        | Value::Date(_)
        | Value::DateTime(_)) => name == "contains" && values_equal(other, needle),
    }
}

fn expr_matches(expr: &Expr, lookup: &dyn Fn(&str) -> Value) -> bool {
    match expr {
        Expr::And(parts) => parts.iter().all(|part| expr_matches(part, lookup)),
        Expr::Or(parts) => parts.iter().any(|part| expr_matches(part, lookup)),
        Expr::Not(inner) => !expr_matches(inner, lookup),
        Expr::Compare { field, op, value } => compare(*op, &lookup(field), value),
        Expr::Call { name, field, value } => call_matches(name, &lookup(field), value),
        Expr::Truthy(field) => lookup(field).truthy(),
    }
}

/// One rendered row of a TABLE/LIST result.
#[derive(Clone, Debug)]
pub(crate) struct Row {
    pub(crate) path: Option<PathBuf>,
    pub(crate) name: String,
    pub(crate) cells: Vec<Value>,
}

#[derive(Clone, Debug)]
pub(crate) enum Results {
    Pages {
        view: View,
        without_id: bool,
        columns: Vec<Column>,
        list_field: Option<String>,
        groups: Vec<(Option<String>, Vec<Row>)>,
        total: usize,
    },
    Tasks {
        groups: Vec<(Option<String>, Vec<Task>)>,
        total: usize,
    },
}

fn group_rows<T>(
    items: Vec<T>,
    group_by: Option<&str>,
    key: impl Fn(&T) -> String,
) -> Vec<(Option<String>, Vec<T>)> {
    let Some(_) = group_by else {
        return vec![(None, items)];
    };
    let mut groups: Vec<(Option<String>, Vec<T>)> = Vec::new();
    for item in items {
        let label = key(&item);
        let label = if label.is_empty() {
            "(none)".to_string()
        } else {
            label
        };
        match groups
            .iter_mut()
            .find(|(name, _)| name.as_deref() == Some(&label))
        {
            Some((_, rows)) => rows.push(item),
            None => groups.push((Some(label), vec![item])),
        }
    }
    groups.sort_by(|a, b| a.0.cmp(&b.0));
    groups
}

/// Run a parsed query over the vault's pages.
pub(crate) fn run_query(pages: &[Page], query: &Query) -> Results {
    let selected: Vec<&Page> = pages
        .iter()
        .filter(|page| {
            query
                .from
                .as_ref()
                .is_none_or(|source| source_matches(source, page))
        })
        .collect();

    if query.view == View::Task {
        let mut tasks: Vec<(Task, &Page)> = Vec::new();
        for page in &selected {
            for task in
                crate::tasks::collect(&page.body, page.path.clone(), &page.relative, &page.name)
            {
                let lookup = |field: &str| task_field(&task, page, field);
                if query
                    .filter
                    .as_ref()
                    .is_none_or(|expr| expr_matches(expr, &lookup))
                {
                    tasks.push((task, page));
                }
            }
        }
        tasks.sort_by(|(a, page_a), (b, page_b)| {
            for (field, ascending) in &query.sort {
                let order = task_field(a, page_a, field)
                    .scalar()
                    .cmp(&task_field(b, page_b, field).scalar());
                let order = if *ascending { order } else { order.reverse() };
                if order != std::cmp::Ordering::Equal {
                    return order;
                }
            }
            a.relative
                .cmp(&b.relative)
                .then_with(|| a.line.cmp(&b.line))
        });
        if let Some(limit) = query.limit {
            tasks.truncate(limit);
        }
        let total = tasks.len();
        let group_field = query.group_by.clone();
        let groups = group_rows(tasks, group_field.as_deref(), |(task, page)| {
            group_field
                .as_deref()
                .map(|field| task_field(task, page, field).display())
                .unwrap_or_default()
        })
        .into_iter()
        .map(|(label, rows)| {
            (
                label,
                rows.into_iter().map(|(task, _)| task).collect::<Vec<_>>(),
            )
        })
        .collect();
        return Results::Tasks { groups, total };
    }

    let mut matched: Vec<&Page> = selected
        .into_iter()
        .filter(|page| {
            query
                .filter
                .as_ref()
                .is_none_or(|expr| expr_matches(expr, &|field| page.field(field)))
        })
        .collect();
    matched.sort_by(|a, b| {
        for (field, ascending) in &query.sort {
            let order = a.field(field).scalar().cmp(&b.field(field).scalar());
            let order = if *ascending { order } else { order.reverse() };
            if order != std::cmp::Ordering::Equal {
                return order;
            }
        }
        a.relative.to_lowercase().cmp(&b.relative.to_lowercase())
    });
    if let Some(limit) = query.limit {
        matched.truncate(limit);
    }
    let total = matched.len();
    let group_field = query.group_by.clone();
    let rows: Vec<Row> = matched
        .into_iter()
        .map(|page| {
            let cells = match query.view {
                View::Table => query
                    .columns
                    .iter()
                    .map(|column| page.field(&column.field))
                    .collect(),
                View::List => query
                    .list_field
                    .as_ref()
                    .map(|field| vec![page.field(field)])
                    .unwrap_or_default(),
                View::Task => Vec::new(),
            };
            // The group key rides along as a trailing cell, stripped
            // back off after grouping.
            let mut cells = cells;
            if let Some(field) = &group_field {
                cells.push(page.field(field));
            }
            Row {
                path: page.path.clone(),
                name: page.name.clone(),
                cells,
            }
        })
        .collect();
    let groups = group_rows(rows, group_field.as_deref(), |row| {
        row.cells.last().map(Value::display).unwrap_or_default()
    })
    .into_iter()
    .map(|(label, rows)| {
        let rows = rows
            .into_iter()
            .map(|mut row| {
                if group_field.is_some() {
                    row.cells.pop();
                }
                row
            })
            .collect();
        (label, rows)
    })
    .collect();
    Results::Pages {
        view: query.view,
        without_id: query.without_id,
        columns: query.columns.clone(),
        list_field: query.list_field.clone(),
        groups,
        total,
    }
}

fn task_field(task: &Task, page: &Page, field: &str) -> Value {
    let date = |value: Option<NaiveDate>| value.map(Value::Date).unwrap_or(Value::Null);
    match field.to_lowercase().as_str() {
        "completed" | "fullycompleted" => Value::Bool(task.status.is_done()),
        "checked" => Value::Bool(task.status.is_done()),
        "text" => Value::Text(task.description.clone()),
        "status" => Value::Text(task.status.to_char().to_string()),
        "due" => date(task.due),
        "scheduled" => date(task.scheduled),
        "start" => date(task.start),
        "completion" => date(task.done_date),
        "created" => date(task.created),
        "priority" => Value::Number(f64::from(task.priority.rank())),
        "line" => Value::Number(task.line as f64),
        "tags" => Value::List(
            task.tags
                .iter()
                .map(|tag| Value::Text(format!("#{tag}")))
                .collect(),
        ),
        "path" => Value::Text(task.relative.clone()),
        _ => page.field(field),
    }
}

// ---- the running app --------------------------------------------------------

impl NotesApp {
    /// Every note as a Dataview page: the index's copy of each note,
    /// with open buffers (unsaved edits included) overriding it — the
    /// same sourcing as `all_tasks`.
    pub(crate) fn dataview_pages(&self) -> Vec<Page> {
        let open_paths: std::collections::HashSet<PathBuf> = self
            .open
            .keys()
            .filter_map(|note| self.notes.get(*note).and_then(|note| note.path.clone()))
            .collect();
        let mut pages = Vec::new();
        let mut indexed: std::collections::HashSet<PathBuf> = std::collections::HashSet::new();
        for entry in self.index.entries() {
            indexed.insert(entry.path.clone());
            if open_paths.contains(&entry.path) {
                continue;
            }
            pages.push(self.page_from_index(entry, entry.body.clone()));
        }
        for (index, note) in self.notes.iter().enumerate() {
            let live = self.open.contains_key(&index);
            let unindexed_with_source = note
                .path
                .as_ref()
                .is_none_or(|path| !indexed.contains(path))
                && !note.source.is_empty();
            if !live && !unindexed_with_source {
                continue;
            }
            // The live body over the indexed frontmatter: properties
            // edited in the pane re-index on save, body edits are here.
            let frontmatter = note
                .path
                .as_ref()
                .and_then(|path| self.index.get(path))
                .and_then(|entry| entry.frontmatter.clone());
            let entry = IndexedNote::from_parts(
                note.path.clone().unwrap_or_default(),
                note.title.clone(),
                frontmatter,
                &note.source,
            );
            let mut page = self.page_from_index(&entry, std::sync::Arc::from(note.source.as_str()));
            page.path = note.path.clone();
            if page.path.is_none() {
                page.relative = note.title.clone();
                page.folder = String::new();
            }
            pages.push(page);
        }
        finish_pages(&mut pages);
        pages
    }

    fn page_from_index(&self, entry: &IndexedNote, body: std::sync::Arc<str>) -> Page {
        let relative = match self.vault_path.as_deref() {
            Some(vault) => crate::vault_config::relativize(vault, &entry.path),
            None => entry
                .path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or(&entry.title)
                .to_string(),
        };
        let folder = relative
            .rsplit_once('/')
            .map(|(folder, _)| folder.to_string())
            .unwrap_or_default();
        let metadata = std::fs::metadata(&entry.path).ok();
        let (mtime, ctime, size) = match &metadata {
            Some(metadata) => (
                metadata
                    .modified()
                    .ok()
                    .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|elapsed| elapsed.as_secs() as i64),
                ctime_of(metadata),
                metadata.len(),
            ),
            None => (None, None, body.len() as u64),
        };
        let mut fields: Vec<(String, Value)> =
            crate::properties::parse(entry.frontmatter.as_deref())
                .into_iter()
                .map(|property| {
                    (
                        property.key.to_lowercase(),
                        value_from_prop(&property.value),
                    )
                })
                .collect();
        for (key, value) in inline_fields(&body) {
            if !fields.iter().any(|(existing, _)| *existing == key) {
                fields.push((key, value));
            }
        }
        Page {
            path: Some(entry.path.clone()),
            name: entry.title.clone(),
            relative,
            folder,
            tags: entry.tags.clone(),
            outlinks: entry
                .links
                .iter()
                .filter(|link| link.wikilink && !link.embed)
                .map(|link| link.target.clone())
                .collect(),
            inlinks: Vec::new(),
            aliases: entry.aliases.clone(),
            mtime,
            ctime,
            size,
            fields,
            body,
        }
    }
}

#[cfg(unix)]
fn ctime_of(metadata: &std::fs::Metadata) -> Option<i64> {
    use std::os::unix::fs::MetadataExt;
    Some(metadata.ctime())
}

#[cfg(not(unix))]
fn ctime_of(metadata: &std::fs::Metadata) -> Option<i64> {
    metadata
        .created()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|elapsed| elapsed.as_secs() as i64)
}

/// Fill in `file.inlinks` and resolve link values to note paths so
/// rendered cells can be clicked through.
fn finish_pages(pages: &mut [Page]) {
    let mut by_name: HashMap<String, usize> = HashMap::new();
    for (index, page) in pages.iter().enumerate() {
        by_name.entry(page.name.to_lowercase()).or_insert(index);
        let no_ext = page
            .relative
            .strip_suffix(".md")
            .unwrap_or(&page.relative)
            .to_lowercase();
        by_name.entry(no_ext).or_insert(index);
        for alias in &page.aliases {
            by_name.entry(alias.to_lowercase()).or_insert(index);
        }
    }
    let resolve = |target: &str| -> Option<usize> {
        let full = target
            .split('#')
            .next()
            .unwrap_or(target)
            .strip_suffix(".md")
            .unwrap_or(target)
            .to_lowercase();
        by_name
            .get(&full)
            .or_else(|| by_name.get(&page_name_of(target).to_lowercase()))
            .copied()
    };
    let mut inlinks: Vec<Vec<String>> = vec![Vec::new(); pages.len()];
    for page in pages.iter() {
        for target in &page.outlinks {
            if let Some(index) = resolve(target) {
                inlinks[index].push(page.name.clone());
            }
        }
    }
    for (page, links) in pages.iter_mut().zip(inlinks) {
        page.inlinks = links;
    }
    let paths: Vec<Option<PathBuf>> = pages.iter().map(|page| page.path.clone()).collect();
    for page in pages.iter_mut() {
        for (_, value) in &mut page.fields {
            resolve_value_links(value, &resolve, &paths);
        }
    }
}

fn resolve_value_links(
    value: &mut Value,
    resolve: &dyn Fn(&str) -> Option<usize>,
    paths: &[Option<PathBuf>],
) {
    match value {
        Value::Link { target, path } => {
            if let Some(index) = resolve(target) {
                *path = paths.get(index).cloned().flatten();
            }
        }
        Value::List(items) => {
            for item in items {
                resolve_value_links(item, resolve, paths);
            }
        }
        Value::Null
        | Value::Bool(_)
        | Value::Number(_)
        | Value::Text(_)
        | Value::Date(_)
        | Value::DateTime(_) => {}
    }
}

// ---- the ```dataview fence ---------------------------------------------------

thread_local! {
    /// Rendered results by (query hash, app state key). Painting is
    /// per-frame; scanning the vault is not.
    static CACHE: RefCell<HashMap<(u64, u64), Results>> = RefCell::new(HashMap::new());
}

/// Render a `dataview` (or refuse a `dataviewjs`) fence. Called from
/// the dispatcher in `tasks::install`, which owns markdown's one
/// block-renderer slot.
pub(crate) fn render_fence(
    fence: &markdown::Fence<'_>,
    host: &WeakEntity<NotesApp>,
    _window: &mut Window,
    cx: &mut App,
) -> Option<AnyElement> {
    let theme = Theme::of(cx).clone();
    if fence.language == "dataviewjs" {
        return Some(error_element(
            &theme,
            "DataviewJS is not supported: MindVault does not execute JavaScript from notes. \
             Rewrite this as a ```dataview DQL query.",
        ));
    }
    let query = match parse_query(fence.code) {
        Ok(query) => query,
        Err(message) => {
            return Some(error_element(
                &theme,
                &format!("Dataview query error: {message}"),
            ));
        }
    };
    let mut code_hasher = DefaultHasher::new();
    fence.code.hash(&mut code_hasher);
    let code_key = code_hasher.finish();
    let state_key = host.read_with(cx, |app, _| app.task_cache_key()).ok()?;
    let cached = CACHE.with(|cache| cache.borrow().get(&(code_key, state_key)).cloned());
    let results = match cached {
        Some(hit) => hit,
        None => {
            let pages = host.read_with(cx, |app, _| app.dataview_pages()).ok()?;
            let results = run_query(&pages, &query);
            CACHE.with(|cache| {
                let mut cache = cache.borrow_mut();
                if cache.len() >= 16 {
                    cache.clear();
                }
                cache.insert((code_key, state_key), results.clone());
            });
            results
        }
    };
    Some(results_element(host, &theme, &results))
}

fn card(theme: &Theme) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap(px(theme::layout::space_2()))
        .rounded(px(theme::corner::radius(8.0)))
        .border_1()
        .border_color(theme.border)
        .bg(theme.surface_card)
        .px(px(theme::layout::space_12()))
        .py(px(theme::layout::space_10()))
}

fn error_element(theme: &Theme, message: &str) -> AnyElement {
    card(theme)
        .child(
            div()
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme.text_muted)
                .child("Dataview"),
        )
        .child(
            div()
                .text_size(crate::ui_tokens::TEXT_SMALL_PLUS)
                .text_color(theme.danger)
                .child(message.to_string()),
        )
        .into_any_element()
}

fn header_element(theme: &Theme, total: usize, noun: &str) -> AnyElement {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(theme::layout::space_8()))
        .child(
            div()
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme.text_muted)
                .child("Dataview"),
        )
        .child(
            div()
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(theme.text_faint)
                .child(format!("{total} {noun}")),
        )
        .into_any_element()
}

fn group_header(theme: &Theme, label: &str) -> AnyElement {
    div()
        .pt(px(theme::layout::space_8()))
        .pb(px(theme::layout::space_2()))
        .text_size(crate::ui_tokens::TEXT_LABEL)
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(theme.text_faint)
        .child(label.to_string())
        .into_any_element()
}

/// A clickable note name — the cell/row affordance every view shares.
fn note_link(
    host: &WeakEntity<NotesApp>,
    theme: &Theme,
    path: Option<PathBuf>,
    name: String,
    seed: &str,
) -> AnyElement {
    let mut hasher = DefaultHasher::new();
    seed.hash(&mut hasher);
    path.hash(&mut hasher);
    name.hash(&mut hasher);
    let id = hasher.finish();
    let open_host = host.clone();
    let open_name = name.clone();
    div()
        .id(gpui::ElementId::Name(format!("dataview-link-{id}").into()))
        .truncate()
        .text_color(theme.accent)
        .cursor(CursorStyle::PointingHand)
        .hover(|el| el.underline())
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |_, _, cx| {
            open_host
                .update(cx, |app, cx| {
                    app.open_task_note(path.as_deref(), &open_name, cx);
                })
                .ok();
        })
        .child(name)
        .into_any_element()
}

fn cell_element(
    host: &WeakEntity<NotesApp>,
    theme: &Theme,
    value: &Value,
    seed: &str,
) -> AnyElement {
    match value {
        Value::Link { target, path } => note_link(host, theme, path.clone(), target.clone(), seed),
        Value::Null => div()
            .text_color(theme.text_faint)
            .child("\u{2014}")
            .into_any_element(),
        Value::Bool(true) => div().child("\u{2713}").into_any_element(),
        Value::Bool(false) => div()
            .text_color(theme.text_faint)
            .child("\u{2014}")
            .into_any_element(),
        other @ (Value::Number(_)
        | Value::Text(_)
        | Value::Date(_)
        | Value::DateTime(_)
        | Value::List(_)) => div().truncate().child(other.display()).into_any_element(),
    }
}

fn results_element(host: &WeakEntity<NotesApp>, theme: &Theme, results: &Results) -> AnyElement {
    match results {
        Results::Tasks { groups, total } => {
            let mut card = card(theme).child(header_element(theme, *total, "tasks"));
            if *total == 0 {
                card = card.child(empty_element(theme));
            }
            let day = crate::tasks::today();
            for (label, tasks) in groups {
                if let Some(label) = label {
                    card = card.child(group_header(theme, label));
                }
                for task in tasks {
                    card = card.child(crate::tasks::task_row(host, theme, task, day));
                }
            }
            card.into_any_element()
        }
        Results::Pages {
            view,
            without_id,
            columns,
            list_field,
            groups,
            total,
        } => {
            let mut card = card(theme).child(header_element(theme, *total, "results"));
            if *total == 0 {
                card = card.child(empty_element(theme));
                return card.into_any_element();
            }
            for (label, rows) in groups {
                if let Some(label) = label {
                    card = card.child(group_header(theme, label));
                }
                card = match view {
                    View::Table => {
                        card.child(table_element(host, theme, *without_id, columns, rows))
                    }
                    View::List | View::Task => {
                        let mut list = div().flex().flex_col();
                        for row in rows {
                            list = list.child(list_row(host, theme, row, list_field.is_some()));
                        }
                        card.child(list)
                    }
                };
            }
            card.into_any_element()
        }
    }
}

fn empty_element(theme: &Theme) -> AnyElement {
    div()
        .text_size(crate::ui_tokens::TEXT_BODY)
        .text_color(theme.text_faint)
        .child("No results match this query.")
        .into_any_element()
}

/// The TABLE view, on Bezel's `ui::table` so columns line up with the
/// rest of the app.
fn table_element(
    host: &WeakEntity<NotesApp>,
    theme: &Theme,
    without_id: bool,
    columns: &[Column],
    rows: &[Row],
) -> AnyElement {
    let mut table_columns: Vec<ui::table::Column> = Vec::new();
    if !without_id {
        table_columns.push(ui::table::Column::new("File", ui::table::Width::Flex(1.4)));
    }
    for column in columns {
        table_columns.push(ui::table::Column::new(
            column.label.clone(),
            ui::table::Width::Flex(1.0),
        ));
    }
    if table_columns.is_empty() {
        // `TABLE WITHOUT ID` with no columns: nothing to paint but names.
        table_columns.push(ui::table::Column::new("File", ui::table::Width::Flex(1.0)));
    }
    let header = ui::table::header(theme).children(
        table_columns
            .iter()
            .map(|column| ui::table::header_cell(theme, column, None)),
    );
    let mut table = ui::table::table(theme).child(header);
    for (index, row) in rows.iter().enumerate() {
        let mut cells: Vec<AnyElement> = Vec::new();
        if !without_id || columns.is_empty() {
            cells.push(note_link(
                host,
                theme,
                row.path.clone(),
                row.name.clone(),
                &format!("table-{index}"),
            ));
        }
        for (cell_index, value) in row.cells.iter().enumerate() {
            cells.push(cell_element(
                host,
                theme,
                value,
                &format!("table-{index}-{cell_index}"),
            ));
        }
        table = table.child(ui::table::row(
            theme,
            &table_columns,
            index == 0,
            theme::Selection::None,
            cells,
        ));
    }
    table.into_any_element()
}

fn list_row(host: &WeakEntity<NotesApp>, theme: &Theme, row: &Row, with_field: bool) -> AnyElement {
    let mut line = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(theme::layout::space_8()))
        .py(px(theme::layout::space_2()))
        .text_size(crate::ui_tokens::TEXT_BODY)
        .child(div().text_color(theme.text_faint).child("\u{2022}"))
        .child(note_link(
            host,
            theme,
            row.path.clone(),
            row.name.clone(),
            "list",
        ));
    if with_field {
        if let Some(value) = row.cells.first() {
            line = line
                .child(div().text_color(theme.text_faint).child("\u{2014}"))
                .child(cell_element(host, theme, value, "list-field"));
        }
    }
    line.into_any_element()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn page(name: &str, folder: &str, tags: &[&str], fields: &[(&str, Value)]) -> Page {
        Page {
            path: Some(PathBuf::from(format!("/vault/{folder}{name}.md"))),
            name: name.to_string(),
            relative: format!("{folder}{name}.md"),
            folder: folder.trim_end_matches('/').to_string(),
            tags: tags.iter().map(|tag| tag.to_string()).collect(),
            outlinks: Vec::new(),
            inlinks: Vec::new(),
            aliases: Vec::new(),
            mtime: Some(1_700_000_000),
            ctime: Some(1_600_000_000),
            size: 512,
            fields: fields
                .iter()
                .map(|(key, value)| (key.to_string(), value.clone()))
                .collect(),
            body: std::sync::Arc::from(""),
        }
    }

    fn vault() -> Vec<Page> {
        let mut alpha = page(
            "Alpha",
            "Projects/",
            &["project", "project/active"],
            &[
                ("status", Value::Text("doing".to_string())),
                ("rating", Value::Number(5.0)),
                ("due", scalar_from_text("2026-12-24")),
                ("done", Value::Bool(false)),
            ],
        );
        alpha.outlinks = vec!["Beta".to_string()];
        alpha.body =
            "- [ ] Ship alpha #work 📅 2026-12-24\n- [x] Draft alpha ✅ 2026-12-20\n".into();
        let mut beta = page(
            "Beta",
            "Projects/",
            &["project", "archived"],
            &[
                ("status", Value::Text("done".to_string())),
                ("rating", Value::Number(3.0)),
                ("done", Value::Bool(true)),
            ],
        );
        beta.body = "- [ ] Polish beta\n".into();
        let gamma = page(
            "Gamma",
            "Notes/",
            &["idea"],
            &[("rating", Value::Number(4.0))],
        );
        let mut pages = vec![alpha, beta, gamma];
        finish_pages(&mut pages);
        pages
    }

    fn names(results: &Results) -> Vec<String> {
        match results {
            Results::Pages { groups, .. } => groups
                .iter()
                .flat_map(|(_, rows)| rows.iter().map(|row| row.name.clone()))
                .collect(),
            Results::Tasks { .. } => panic!("expected page results"),
        }
    }

    fn run(code: &str) -> Results {
        let query = parse_query(code).unwrap();
        run_query(&vault(), &query)
    }

    #[test]
    fn parses_table_with_labels_and_clauses() {
        let query = parse_query(
            "TABLE status AS \"Status\", rating\nFROM #project\nWHERE rating >= 4\nSORT due ASC\nLIMIT 20",
        )
        .unwrap();
        assert_eq!(query.view, View::Table);
        assert_eq!(
            query.columns,
            vec![
                Column {
                    field: "status".to_string(),
                    label: "Status".to_string()
                },
                Column {
                    field: "rating".to_string(),
                    label: "rating".to_string()
                },
            ]
        );
        assert_eq!(query.limit, Some(20));
        assert_eq!(query.sort, vec![("due".to_string(), true)]);
    }

    #[test]
    fn table_from_tag_excluding_archived() {
        let results = run("TABLE status FROM #project AND -#archived");
        assert_eq!(names(&results), vec!["Alpha"]);
    }

    #[test]
    fn nested_tag_matches_parent_source() {
        // #project/active under Alpha matches FROM #project.
        let results = run("LIST FROM #project/active");
        assert_eq!(names(&results), vec!["Alpha"]);
        let results = run("LIST FROM #project");
        assert_eq!(names(&results), vec!["Alpha", "Beta"]);
    }

    #[test]
    fn from_folder_and_link_and_or() {
        assert_eq!(names(&run("LIST FROM \"Projects\"")), vec!["Alpha", "Beta"]);
        // FROM [[Beta]] = pages linking to Beta.
        assert_eq!(names(&run("LIST FROM [[Beta]]")), vec!["Alpha"]);
        assert_eq!(
            names(&run("LIST FROM #idea OR \"Projects\"")),
            vec!["Gamma", "Alpha", "Beta"]
        );
    }

    #[test]
    fn where_comparisons_and_logic() {
        assert_eq!(
            names(&run("LIST WHERE rating >= 4 AND !done")),
            vec!["Gamma", "Alpha"]
        );
        assert_eq!(names(&run("LIST WHERE status = \"doing\"")), vec!["Alpha"]);
        assert_eq!(names(&run("LIST WHERE status = done")), vec!["Beta"]);
        assert_eq!(
            names(&run("LIST WHERE rating < 4 OR status = \"doing\"")),
            vec!["Alpha", "Beta"]
        );
        assert_eq!(names(&run("LIST WHERE due != null")), vec!["Alpha"]);
        assert_eq!(
            names(&run("LIST WHERE due > date(\"2026-01-01\")")),
            vec!["Alpha"]
        );
        assert_eq!(names(&run("LIST WHERE NOT done")), vec!["Gamma", "Alpha"]);
        assert_eq!(
            names(&run(
                "LIST WHERE (rating = 3 OR rating = 4) AND file.folder = \"Notes\""
            )),
            vec!["Gamma"]
        );
    }

    #[test]
    fn where_contains_family() {
        assert_eq!(
            names(&run("LIST WHERE contains(file.tags, \"#project\")")),
            vec!["Alpha", "Beta"]
        );
        assert_eq!(
            names(&run("LIST WHERE icontains(file.name, \"alp\")")),
            vec!["Alpha"]
        );
        assert_eq!(
            names(&run("LIST WHERE startswith(file.path, \"Projects/\")")),
            vec!["Alpha", "Beta"]
        );
    }

    #[test]
    fn sort_desc_limit_and_group() {
        assert_eq!(
            names(&run("LIST SORT rating DESC LIMIT 2")),
            vec!["Alpha", "Gamma"]
        );
        assert_eq!(
            names(&run("LIST SORT rating ASC")),
            vec!["Beta", "Gamma", "Alpha"]
        );
        let results = run("TABLE rating GROUP BY file.folder");
        match &results {
            Results::Pages { groups, total, .. } => {
                assert_eq!(*total, 3);
                let labels: Vec<Option<String>> =
                    groups.iter().map(|(label, _)| label.clone()).collect();
                assert_eq!(
                    labels,
                    vec![Some("Notes".to_string()), Some("Projects".to_string())]
                );
            }
            Results::Tasks { .. } => panic!("expected page results"),
        }
    }

    #[test]
    fn file_fields() {
        let alpha = &vault()[0];
        assert_eq!(alpha.field("file.name").display(), "Alpha");
        assert_eq!(alpha.field("file.path").display(), "Projects/Alpha.md");
        assert_eq!(alpha.field("file.folder").display(), "Projects");
        assert_eq!(alpha.field("file.size").display(), "512");
        assert_eq!(
            alpha.field("file.tags").display(),
            "#project, #project/active"
        );
        assert_eq!(alpha.field("file.outlinks").display(), "Beta");
        // Beta is linked from Alpha.
        assert_eq!(vault()[1].field("file.inlinks").display(), "Alpha");
        assert!(matches!(alpha.field("file.mtime"), Value::DateTime(_)));
        assert_eq!(alpha.field("missing"), Value::Null);
    }

    #[test]
    fn task_view_filters_and_sorts() {
        let results = run("TASK FROM #project WHERE !completed SORT due ASC");
        match &results {
            Results::Tasks { groups, total } => {
                assert_eq!(*total, 2);
                let descriptions: Vec<String> = groups
                    .iter()
                    .flat_map(|(_, tasks)| tasks.iter().map(|task| task.description.clone()))
                    .collect();
                assert_eq!(descriptions, vec!["Ship alpha", "Polish beta"]);
            }
            Results::Pages { .. } => panic!("expected task results"),
        }
        let results = run("TASK WHERE completed");
        match &results {
            Results::Tasks { total, .. } => assert_eq!(*total, 1),
            Results::Pages { .. } => panic!("expected task results"),
        }
    }

    #[test]
    fn inline_fields_parse() {
        let fields = inline_fields(
            "rating:: 4\n- [owner:: [[Alpha]]]\n```\nnope:: 1\n```\nplain text :: not a field?\n",
        );
        assert!(fields.contains(&("rating".to_string(), Value::Number(4.0))));
        assert!(fields.iter().any(|(key, _)| key == "owner"));
        assert!(!fields.iter().any(|(key, _)| key == "nope"));
    }

    #[test]
    fn parse_errors_are_honest() {
        assert!(parse_query("").unwrap_err().contains("TABLE, LIST or TASK"));
        assert!(parse_query("TABLE FROM").is_err());
        assert!(parse_query("LIST WHERE rating >").is_err());
        assert!(parse_query("LIST LIMIT many").is_err());
        assert!(
            parse_query("CALENDAR due")
                .unwrap_err()
                .contains("not supported")
        );
        assert!(
            parse_query("LIST FLATTEN file.tags")
                .unwrap_err()
                .contains("FLATTEN")
        );
        assert!(parse_query("LIST WHERE (rating = 4").is_err());
    }

    #[test]
    fn without_id_and_list_field() {
        let query = parse_query("TABLE WITHOUT ID rating AS \"Score\"").unwrap();
        assert!(query.without_id);
        let results = run("LIST rating WHERE rating >= 5");
        match &results {
            Results::Pages { groups, .. } => {
                assert_eq!(groups[0].1[0].cells[0].display(), "5");
            }
            Results::Tasks { .. } => panic!("expected page results"),
        }
    }
}
