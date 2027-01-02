//! Dynamic templates: a clean-room, format-compatible subset of the
//! `<% tp.* %>` template syntax popularised by Obsidian's Templater
//! plugin. No Templater code is reused (it is AGPL); this is an
//! independent implementation of the documented surface syntax only,
//! written for MindVault.
//!
//! Supported:
//!
//! * `<% tp.file.title %>`, `tp.file.path`, `tp.file.folder`,
//!   `tp.file.name`, `tp.file.extension`, `tp.file.tags`,
//!   `tp.file.content`, `tp.file.selection()`,
//!   `tp.file.creation_date(format?)`,
//!   `tp.file.last_modified_date(format?)`, `tp.file.cursor(order?)`.
//! * `tp.date.now(format?, offset?, reference?, reference_format?)`,
//!   `tp.date.yesterday(format?)`, `tp.date.tomorrow(format?)`,
//!   `tp.date.weekday(format?, weekday?)` — moment-style formats, the
//!   same dialect [`crate::templates::format_moment`] renders.
//!   `tp.file.now` / `tp.file.date` alias `tp.date.now`.
//! * `tp.frontmatter.<key>` / `tp.frontmatter["<key>"]` — the target
//!   note's properties (for a note being created, the template's own
//!   frontmatter, since that is what the new note will carry).
//! * `tp.system.prompt(label?, default?, throw_on_cancel?)` and
//!   `tp.system.suggester(text_items, items?, throw_on_cancel?,
//!   placeholder?)` — answered through a dialog, one question at a
//!   time. `await` before them is accepted and ignored: questions are
//!   already sequential here.
//! * Expression blocks `<% expr %>` over a small JS-flavoured
//!   expression language: string/number/boolean/null literals, array
//!   and object literals, template literals with `${…}`, ternary,
//!   `&&`/`||`, comparisons, arithmetic, indexing, member access,
//!   common string/array methods (`toUpperCase`, `trim`, `includes`,
//!   `split`, `join`, `map`, `filter`, …) and arrow functions passed
//!   to those methods.
//! * Execution blocks `<%* … %>` over a *safe statement subset*:
//!   `const`/`let`/`var` declarations, assignment and `+=` (including
//!   to `tR`, the result-so-far string), `if`/`else`, `for (const x of
//!   list)`, and expression statements. There is no host access from
//!   this subset: no `require`, no filesystem, no arbitrary JS.
//! * Whitespace trimming `<%- … -%>` and dynamic blocks `<%+ … %>`
//!   (treated like ordinary expression blocks).
//!
//! Deliberately not supported, each with an honest error naming it
//! rather than a silent empty string: `tp.user.*` scripts,
//! `tp.web.*`, `tp.obsidian.*`, file mutation (`tp.file.create_new`,
//! `move`, `rename`, `delete`, …), `tp.system.clipboard`, regex
//! literals, classes, `while` loops, and anything else outside the
//! grammar above.
//!
//! `tp.system.command("…")` runs a shell command, so it is gated
//! behind a per-vault setting that is **off by default**
//! (`templater_allow_execution` in the vault state; Settings →
//! Templates). With the setting off it is an error, never a silent
//! skip. Command results are cached per template run, so answering a
//! later prompt never re-runs an earlier command.
//!
//! Evaluation is resumable for prompts: [`Session::run`] either
//! finishes, fails, or returns the next [`Question`]; the caller
//! appends the answer with [`Session::answer`] and runs again.
//! Re-running is deterministic — the context (including `now`) is
//! fixed at session start and answers are consumed in order — except
//! for shell commands, which the cache above covers.
//!
//! Bezel-first UI: the prompt/suggester dialog reuses the vendored
//! `ui` crate's `input::TextField`, `popover::menu_row` list rows,
//! `scroll::pane`, `stack` and Lucide glyphs, in the same scrim+card
//! frame as quick capture. Only the frame itself is built here.

use std::collections::HashMap;

use chrono::{Duration, NaiveDateTime};
use gpui::{AnyElement, Context, Entity, SharedString, prelude::*, px};
use theme::Theme;
use ui::icons::glyph;
use ui::input::TextField;
use ui::scroll::{self, Axes};
use ui::stack;
use ui::widgets::{ButtonStyle, Buttons as _};

use crate::app::NotesApp;
use crate::templates::{Expanded, format_moment};

/// The key context the prompt field claims, so Enter submits the
/// answer only while the dialog's field holds the keyboard.
pub(crate) const PROMPT_CONTEXT: &str = "MindVaultTemplatePrompt";

/// A value in the template expression language. `Func`/`Namespace`
/// are the `tp.*` surface; `Bound` is a string/array/number method
/// with its receiver captured.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Value {
    Str(String),
    Num(f64),
    Bool(bool),
    List(Vec<Value>),
    Object(Vec<(String, Value)>),
    Null,
    Undefined,
    Namespace(&'static str),
    Func(&'static str),
    Bound(Box<Value>, &'static str),
}

impl Value {
    /// JS `String(value)`-flavoured rendering, which is what an
    /// expression block inserts.
    pub(crate) fn display(&self) -> String {
        match self {
            Value::Str(text) => text.clone(),
            Value::Num(number) => format_number(*number),
            Value::Bool(value) => value.to_string(),
            Value::List(items) => items
                .iter()
                .map(|item| match item {
                    Value::Null | Value::Undefined => String::new(),
                    other @ (Value::Str(_)
                    | Value::Num(_)
                    | Value::Bool(_)
                    | Value::List(_)
                    | Value::Object(_)
                    | Value::Namespace(_)
                    | Value::Func(_)
                    | Value::Bound(..)) => other.display(),
                })
                .collect::<Vec<_>>()
                .join(","),
            Value::Object(_) => "[object Object]".to_string(),
            Value::Null => "null".to_string(),
            Value::Undefined => "undefined".to_string(),
            Value::Namespace(name) => format!("[object {name}]"),
            Value::Func(name) | Value::Bound(_, name) => format!("[function {name}]"),
        }
    }

    fn truthy(&self) -> bool {
        match self {
            Value::Bool(value) => *value,
            Value::Null | Value::Undefined => false,
            Value::Num(number) => *number != 0.0 && !number.is_nan(),
            Value::Str(text) => !text.is_empty(),
            Value::List(_)
            | Value::Object(_)
            | Value::Namespace(_)
            | Value::Func(_)
            | Value::Bound(_, _) => true,
        }
    }

    /// JS `Number(value)` for the types this language has.
    fn to_number(&self) -> f64 {
        match self {
            Value::Num(number) => *number,
            Value::Bool(value) => {
                if *value {
                    1.0
                } else {
                    0.0
                }
            }
            Value::Null => 0.0,
            Value::Undefined => f64::NAN,
            Value::Str(text) => {
                let text = text.trim();
                if text.is_empty() {
                    0.0
                } else {
                    text.parse().unwrap_or(f64::NAN)
                }
            }
            // JS: Number([]) is 0, Number([5]) is 5, longer lists NaN.
            Value::List(items) => match items.as_slice() {
                [] => 0.0,
                [only] => only.to_number(),
                _ => f64::NAN,
            },
            Value::Object(_) | Value::Namespace(_) | Value::Func(_) | Value::Bound(_, _) => {
                f64::NAN
            }
        }
    }

    fn type_name(&self) -> &'static str {
        match self {
            Value::Str(_) => "string",
            Value::Num(_) => "number",
            Value::Bool(_) => "boolean",
            Value::Undefined => "undefined",
            Value::Func(_) | Value::Bound(_, _) => "function",
            Value::List(_) | Value::Object(_) | Value::Null | Value::Namespace(_) => "object",
        }
    }
}

fn format_number(number: f64) -> String {
    if number.is_nan() {
        return "NaN".to_string();
    }
    if number.is_infinite() {
        return if number > 0.0 {
            "Infinity".to_string()
        } else {
            "-Infinity".to_string()
        };
    }
    if number == number.trunc() && number.abs() < 1e21 {
        format!("{number:.0}")
    } else {
        format!("{number}")
    }
}

/// Everything a template can observe about its target note, fixed at
/// session start so re-runs after a prompt agree with each other.
#[derive(Clone, Debug)]
pub(crate) struct TemplateContext {
    /// Destination note title (`tp.file.title`).
    pub(crate) title: String,
    /// Vault-relative path with `/` separators (`tp.file.path`).
    pub(crate) relative_path: String,
    /// The instant `tp.date.now` reports. For a periodic note this is
    /// the period's date at the current time, matching `{{date}}`.
    pub(crate) now: NaiveDateTime,
    /// File creation time, when the target already exists.
    pub(crate) creation: Option<NaiveDateTime>,
    /// File modification time, when the target already exists.
    pub(crate) modified: Option<NaiveDateTime>,
    /// Target properties for `tp.frontmatter`.
    pub(crate) frontmatter: Vec<(String, Value)>,
    /// Target tags, without `#` (`tp.file.tags`).
    pub(crate) tags: Vec<String>,
    /// Target body (`tp.file.content`); empty for a new note.
    pub(crate) content: String,
    /// Selected text at insertion time (`tp.file.selection()`).
    pub(crate) selection: String,
    /// Whether `tp.system.command` may run shell commands. Off by
    /// default; see the module docs.
    pub(crate) allow_system_commands: bool,
}

/// One question a template asks its user.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Question {
    Prompt {
        label: String,
        default: Option<String>,
    },
    Suggester {
        label: String,
        /// Display strings, parallel to `values`.
        options: Vec<String>,
        values: Vec<Value>,
    },
}

/// What one [`Session::run`] produced.
#[derive(Debug)]
pub(crate) enum Step {
    Done(Expanded),
    Ask(Question),
}

/// A template being expanded, possibly across several prompt dialogs.
pub(crate) struct Session {
    template: String,
    context: TemplateContext,
    /// Answers in the order questions were asked; `None` is a
    /// cancelled prompt/suggester (JS `null`, or an error when the
    /// template passed `throw_on_cancel`).
    answers: Vec<Option<Value>>,
    /// Shell-command results by call occurrence, so resuming after a
    /// prompt never re-runs a command.
    command_cache: HashMap<String, String>,
}

impl Session {
    pub(crate) fn new(template: String, context: TemplateContext) -> Self {
        Self {
            template,
            context,
            answers: Vec::new(),
            command_cache: HashMap::new(),
        }
    }

    /// Whether the template contains any `<% … %>` block at all.
    /// Templates without one take the plain core-variable path and
    /// never need a dialog.
    pub(crate) fn has_dynamic_blocks(template: &str) -> bool {
        template.contains("<%")
    }

    pub(crate) fn answer(&mut self, answer: Option<Value>) {
        self.answers.push(answer);
    }

    /// Run (or resume) expansion. On [`Step::Ask`] the caller shows
    /// the question, calls [`Session::answer`], and runs again.
    pub(crate) fn run(&mut self) -> Result<Step, String> {
        let mut evaluator = Evaluator {
            context: &self.context,
            answers: &self.answers,
            next_answer: 0,
            env: HashMap::new(),
            out: String::new(),
            cursors: Vec::new(),
            command_cache: &mut self.command_cache,
            command_calls: 0,
        };
        match evaluator.run_template(&self.template) {
            Ok(()) => {
                let cursor = evaluator
                    .cursors
                    .iter()
                    .min_by_key(|(order, _)| *order)
                    .map(|(_, offset)| (*offset).min(evaluator.out.len()));
                Ok(Step::Done(Expanded {
                    text: evaluator.out,
                    cursor,
                }))
            }
            Err(Flow::Ask(question)) => Ok(Step::Ask(question)),
            Err(Flow::Error(message)) => Err(message),
        }
    }
}

/// Internal control flow: a question to ask, or a template error.
/// Errors are honest and specific — a template that uses an
/// unsupported feature fails loudly instead of inserting blanks.
enum Flow {
    Ask(Question),
    Error(String),
}

type EvalResult<T> = Result<T, Flow>;

fn error<T>(message: impl Into<String>) -> EvalResult<T> {
    Err(Flow::Error(message.into()))
}

struct Evaluator<'a> {
    context: &'a TemplateContext,
    answers: &'a [Option<Value>],
    next_answer: usize,
    env: HashMap<String, Value>,
    out: String,
    /// `(order, byte offset)` per `tp.file.cursor()`; smallest order
    /// wins, first occurrence breaks ties.
    cursors: Vec<(i64, usize)>,
    command_cache: &'a mut HashMap<String, String>,
    /// How many `tp.system.command` calls this run has made; part
    /// of the cache key so the same command written twice in a
    /// template still runs twice, while a resume after a prompt
    /// replays the same occurrences from cache.
    command_calls: usize,
}

impl Evaluator<'_> {
    fn run_template(&mut self, template: &str) -> EvalResult<()> {
        let mut rest = template;
        loop {
            let Some(open) = rest.find("<%") else {
                self.out.push_str(rest);
                return Ok(());
            };
            self.out.push_str(&rest[..open]);
            let after_open = &rest[open + 2..];
            // Modifiers, in any order Templater accepts them:
            // `*` execution, `+` dynamic, `-` trim before.
            let mut execution = false;
            let mut trim_before = false;
            let mut body_start = 0;
            for ch in after_open.chars() {
                match ch {
                    '*' => execution = true,
                    '+' => {}
                    '-' => trim_before = true,
                    _ => break,
                }
                body_start += ch.len_utf8();
            }
            if trim_before {
                let trimmed = self.out.trim_end().len();
                self.out.truncate(trimmed);
            }
            let body = &after_open[body_start..];
            let Some((code, consumed, trim_after)) = scan_block_end(body) else {
                return error("unclosed template block: `<%` without a matching `%>`");
            };
            if execution {
                self.run_execution_block(code)?;
            } else {
                let expr = Parser::new(code).parse_expression_full()?;
                self.sync_tr_from_out();
                let value = self.eval(&expr)?;
                // `tp.file.cursor()` returns "" and records its
                // position; every other value inserts its display.
                self.out.push_str(&value.display());
            }
            rest = &body[consumed..];
            if trim_after {
                rest = rest.trim_start();
            }
        }
    }

    fn run_execution_block(&mut self, code: &str) -> EvalResult<()> {
        let statements = Parser::new(code).parse_statements_full()?;
        self.sync_tr_from_out();
        self.run_statements(&statements)?;
        self.sync_out_from_tr();
        Ok(())
    }

    /// `tR` is the result-so-far string templates append to.
    fn sync_tr_from_out(&mut self) {
        self.env
            .insert("tR".to_string(), Value::Str(self.out.clone()));
    }

    fn sync_out_from_tr(&mut self) {
        if let Some(value) = self.env.get("tR") {
            self.out = value.display();
        }
    }

    fn run_statements(&mut self, statements: &[Stmt]) -> EvalResult<()> {
        for statement in statements {
            self.run_statement(statement)?;
        }
        Ok(())
    }

    fn run_statement(&mut self, statement: &Stmt) -> EvalResult<()> {
        match statement {
            Stmt::Declare { name, value } => {
                let value = match value {
                    Some(expr) => self.eval(expr)?,
                    None => Value::Undefined,
                };
                self.env.insert(name.clone(), value);
                Ok(())
            }
            Stmt::Assign {
                name,
                value,
                append,
            } => {
                let value = self.eval(value)?;
                let value = if *append {
                    let current = self.env.get(name).cloned().unwrap_or(Value::Undefined);
                    add_values(&current, &value)
                } else {
                    value
                };
                self.env.insert(name.clone(), value);
                Ok(())
            }
            Stmt::Expr(expr) => {
                self.eval(expr)?;
                Ok(())
            }
            Stmt::If {
                condition,
                then_branch,
                else_branch,
            } => {
                if self.eval(condition)?.truthy() {
                    self.run_statements(then_branch)
                } else {
                    self.run_statements(else_branch)
                }
            }
            Stmt::ForOf {
                name,
                iterable,
                body,
            } => {
                let iterable = self.eval(iterable)?;
                let items = match iterable {
                    Value::List(items) => items,
                    Value::Str(text) => text.chars().map(|ch| Value::Str(ch.to_string())).collect(),
                    other @ (Value::Num(_)
                    | Value::Bool(_)
                    | Value::Object(_)
                    | Value::Null
                    | Value::Undefined
                    | Value::Namespace(_)
                    | Value::Func(_)
                    | Value::Bound(..)) => {
                        return error(format!("for…of needs a list, got {}", other.type_name()));
                    }
                };
                let previous = self.env.remove(name);
                let mut result = Ok(());
                for item in items {
                    self.env.insert(name.clone(), item);
                    result = self.run_statements(body);
                    if result.is_err() {
                        break;
                    }
                }
                match previous {
                    Some(value) => {
                        self.env.insert(name.clone(), value);
                    }
                    None => {
                        self.env.remove(name);
                    }
                }
                result
            }
        }
    }

    fn eval(&mut self, expr: &Expr) -> EvalResult<Value> {
        match expr {
            Expr::Literal(value) => Ok(value.clone()),
            Expr::Ident(name) => self.eval_ident(name),
            Expr::Array(items) => {
                let mut values = Vec::with_capacity(items.len());
                for item in items {
                    values.push(self.eval(item)?);
                }
                Ok(Value::List(values))
            }
            Expr::Object(pairs) => {
                let mut values = Vec::with_capacity(pairs.len());
                for (key, value) in pairs {
                    values.push((key.clone(), self.eval(value)?));
                }
                Ok(Value::Object(values))
            }
            Expr::Template(parts) => {
                let mut text = String::new();
                for part in parts {
                    match part {
                        TemplatePart::Text(chunk) => text.push_str(chunk),
                        TemplatePart::Expr(inner) => {
                            text.push_str(&self.eval(inner)?.display());
                        }
                    }
                }
                Ok(Value::Str(text))
            }
            Expr::Member(object, key) => {
                let object = self.eval(object)?;
                self.member(&object, key)
            }
            Expr::Index(object, index) => {
                let object = self.eval(object)?;
                let index = self.eval(index)?;
                self.index(&object, &index)
            }
            Expr::Call(callee, args) => {
                let callee = self.eval(callee)?;
                // List methods taking an arrow function: the arrow
                // is an expression, not a Value, so it is applied
                // here with each item bound to its parameters.
                if let (Value::Bound(receiver, name), Some(Expr::Arrow(params, body))) =
                    (&callee, args.first())
                    && matches!(
                        *name,
                        "list.map" | "list.filter" | "list.find" | "list.some" | "list.every"
                    )
                {
                    let Value::List(items) = receiver.as_ref() else {
                        return error("list method called on a non-list");
                    };
                    let items = items.clone();
                    return self.call_list_arrow(&items, name, params, body);
                }
                let mut values = Vec::with_capacity(args.len());
                for arg in args {
                    values.push(self.eval(arg)?);
                }
                self.call(&callee, &values)
            }
            Expr::Unary(op, inner) => {
                let value = self.eval(inner)?;
                Ok(match op {
                    UnaryOp::Not => Value::Bool(!value.truthy()),
                    UnaryOp::Negate => Value::Num(-value.to_number()),
                    UnaryOp::Plus => Value::Num(value.to_number()),
                    UnaryOp::TypeOf => Value::Str(value.type_name().to_string()),
                })
            }
            Expr::Binary(op, left, right) => self.eval_binary(*op, left, right),
            Expr::Ternary(condition, then_expr, else_expr) => {
                if self.eval(condition)?.truthy() {
                    self.eval(then_expr)
                } else {
                    self.eval(else_expr)
                }
            }
            Expr::Arrow(_, _) => error(
                "arrow functions are only supported as arguments to list methods like map/filter",
            ),
        }
    }

    fn eval_ident(&mut self, name: &str) -> EvalResult<Value> {
        match name {
            "tp" => Ok(Value::Namespace("tp")),
            "undefined" => Ok(Value::Undefined),
            _ => match self.env.get(name) {
                Some(value) => Ok(value.clone()),
                None => error(format!(
                    "unknown variable `{name}` in template (only `tp`, `tR` and variables the template declares are available)"
                )),
            },
        }
    }

    fn eval_binary(&mut self, op: BinaryOp, left: &Expr, right: &Expr) -> EvalResult<Value> {
        // Short-circuiting operators must not evaluate the side that
        // does not run — it may contain a prompt.
        match op {
            BinaryOp::And => {
                let left = self.eval(left)?;
                if left.truthy() {
                    self.eval(right)
                } else {
                    Ok(left)
                }
            }
            BinaryOp::Or => {
                let left = self.eval(left)?;
                if left.truthy() {
                    Ok(left)
                } else {
                    self.eval(right)
                }
            }
            BinaryOp::Nullish => {
                let left = self.eval(left)?;
                if matches!(left, Value::Null | Value::Undefined) {
                    self.eval(right)
                } else {
                    Ok(left)
                }
            }
            BinaryOp::Add
            | BinaryOp::Subtract
            | BinaryOp::Multiply
            | BinaryOp::Divide
            | BinaryOp::Modulo
            | BinaryOp::Equal
            | BinaryOp::NotEqual
            | BinaryOp::StrictEqual
            | BinaryOp::StrictNotEqual
            | BinaryOp::Less
            | BinaryOp::LessOrEqual
            | BinaryOp::Greater
            | BinaryOp::GreaterOrEqual => {
                let left = self.eval(left)?;
                let right = self.eval(right)?;
                Ok(match op {
                    BinaryOp::Add => add_values(&left, &right),
                    BinaryOp::Subtract => Value::Num(left.to_number() - right.to_number()),
                    BinaryOp::Multiply => Value::Num(left.to_number() * right.to_number()),
                    BinaryOp::Divide => Value::Num(left.to_number() / right.to_number()),
                    BinaryOp::Modulo => Value::Num(left.to_number() % right.to_number()),
                    BinaryOp::StrictEqual => Value::Bool(strict_equal(&left, &right)),
                    BinaryOp::StrictNotEqual => Value::Bool(!strict_equal(&left, &right)),
                    BinaryOp::Equal => Value::Bool(loose_equal(&left, &right)),
                    BinaryOp::NotEqual => Value::Bool(!loose_equal(&left, &right)),
                    BinaryOp::Less => Value::Bool(compare(&left, &right).is_some_and(|o| o < 0)),
                    BinaryOp::LessOrEqual => {
                        Value::Bool(compare(&left, &right).is_some_and(|o| o <= 0))
                    }
                    BinaryOp::Greater => Value::Bool(compare(&left, &right).is_some_and(|o| o > 0)),
                    BinaryOp::GreaterOrEqual => {
                        Value::Bool(compare(&left, &right).is_some_and(|o| o >= 0))
                    }
                    // Short-circuit operators returned above.
                    BinaryOp::And | BinaryOp::Or | BinaryOp::Nullish => Value::Undefined,
                })
            }
        }
    }

    fn member(&mut self, object: &Value, key: &str) -> EvalResult<Value> {
        match object {
            Value::Namespace(name) => self.namespace_member(name, key),
            Value::Object(pairs) => Ok(pairs
                .iter()
                .find(|(candidate, _)| candidate == key)
                .map(|(_, value)| value.clone())
                .unwrap_or(Value::Undefined)),
            Value::Str(text) => match key {
                "length" => Ok(Value::Num(text.chars().count() as f64)),
                "toUpperCase" | "toLowerCase" | "trim" | "trimStart" | "trimEnd" | "includes"
                | "startsWith" | "endsWith" | "indexOf" | "replace" | "replaceAll" | "split"
                | "slice" | "substring" | "repeat" | "padStart" | "padEnd" | "charAt" => {
                    Ok(Value::Bound(Box::new(object.clone()), bound_id("str", key)))
                }
                _ => error(format!("string has no property `{key}` in templates")),
            },
            Value::List(items) => match key {
                "length" => Ok(Value::Num(items.len() as f64)),
                "join" | "includes" | "indexOf" | "slice" | "concat" | "map" | "filter"
                | "find" | "some" | "every" | "flat" => Ok(Value::Bound(
                    Box::new(object.clone()),
                    bound_id("list", key),
                )),
                _ => error(format!("list has no property `{key}` in templates")),
            },
            Value::Num(_) => match key {
                "toFixed" | "toString" => {
                    Ok(Value::Bound(Box::new(object.clone()), bound_id("num", key)))
                }
                _ => error(format!("number has no property `{key}` in templates")),
            },
            Value::Bool(_) => match key {
                "toString" => Ok(Value::Bound(Box::new(object.clone()), "bool.toString")),
                _ => error(format!("boolean has no property `{key}` in templates")),
            },
            Value::Null | Value::Undefined => error(format!(
                "cannot read `{key}` of {} in template",
                object.display()
            )),
            Value::Func(name) | Value::Bound(_, name) => error(format!(
                "`{name}` is a function; call it instead of reading `{key}`"
            )),
        }
    }

    fn index(&mut self, object: &Value, index: &Value) -> EvalResult<Value> {
        match (object, index) {
            (Value::List(items), Value::Num(number)) => {
                let position = *number as i64;
                if position < 0 {
                    return Ok(Value::Undefined);
                }
                Ok(items
                    .get(position as usize)
                    .cloned()
                    .unwrap_or(Value::Undefined))
            }
            (Value::Str(text), Value::Num(number)) => {
                let position = *number as i64;
                if position < 0 {
                    return Ok(Value::Undefined);
                }
                Ok(text
                    .chars()
                    .nth(position as usize)
                    .map(|ch| Value::Str(ch.to_string()))
                    .unwrap_or(Value::Undefined))
            }
            (_, Value::Str(key)) => self.member(object, key),
            _ => error(format!(
                "cannot index {} with {} in template",
                object.type_name(),
                index.type_name()
            )),
        }
    }

    fn namespace_member(&mut self, namespace: &str, key: &str) -> EvalResult<Value> {
        let ctx = self.context;
        match (namespace, key) {
            ("tp", "file") => Ok(Value::Namespace("tp.file")),
            ("tp", "date") => Ok(Value::Namespace("tp.date")),
            ("tp", "system") => Ok(Value::Namespace("tp.system")),
            ("tp", "frontmatter") => Ok(Value::Object(ctx.frontmatter.clone())),
            ("tp.file", "title") => Ok(Value::Str(ctx.title.clone())),
            ("tp.file", "path") => Ok(Value::Str(ctx.relative_path.clone())),
            ("tp.file", "folder") => Ok(Value::Str(folder_of(&ctx.relative_path))),
            ("tp.file", "name") => Ok(Value::Str(file_name_of(&ctx.relative_path, &ctx.title))),
            ("tp.file", "extension") => Ok(Value::Str("md".to_string())),
            ("tp.file", "tags") => Ok(Value::List(
                ctx.tags.iter().cloned().map(Value::Str).collect(),
            )),
            ("tp.file", "content") => Ok(Value::Str(ctx.content.clone())),
            ("tp.file", "cursor") => Ok(Value::Func("tp.file.cursor")),
            ("tp.file", "creation_date") => Ok(Value::Func("tp.file.creation_date")),
            ("tp.file", "last_modified_date") => Ok(Value::Func("tp.file.last_modified_date")),
            ("tp.file", "now") | ("tp.file", "date") => Ok(Value::Func("tp.date.now")),
            ("tp.file", "selection") => Ok(Value::Func("tp.file.selection")),
            ("tp.date", "now") => Ok(Value::Func("tp.date.now")),
            ("tp.date", "yesterday") => Ok(Value::Func("tp.date.yesterday")),
            ("tp.date", "tomorrow") => Ok(Value::Func("tp.date.tomorrow")),
            ("tp.date", "weekday") => Ok(Value::Func("tp.date.weekday")),
            ("tp.system", "prompt") => Ok(Value::Func("tp.system.prompt")),
            ("tp.system", "suggester") => Ok(Value::Func("tp.system.suggester")),
            ("tp.system", "command") => Ok(Value::Func("tp.system.command")),
            _ => error(format!(
                "`{namespace}.{key}` is not supported by MindVault dynamic templates"
            )),
        }
    }

    fn call(&mut self, callee: &Value, args: &[Value]) -> EvalResult<Value> {
        match callee {
            Value::Func(name) => self.call_function(name, args),
            Value::Bound(receiver, name) => self.call_bound(receiver, name, args),
            other @ (Value::Str(_)
            | Value::Num(_)
            | Value::Bool(_)
            | Value::List(_)
            | Value::Object(_)
            | Value::Null
            | Value::Undefined
            | Value::Namespace(_)) => {
                error(format!("{} is not callable in templates", other.display()))
            }
        }
    }

    fn call_function(&mut self, name: &str, args: &[Value]) -> EvalResult<Value> {
        match name {
            "tp.file.cursor" => {
                self.sync_out_from_tr();
                let order = args.first().map(Value::to_number).unwrap_or(0.0) as i64;
                self.cursors.push((order, self.out.len()));
                self.sync_tr_from_out();
                Ok(Value::Str(String::new()))
            }
            "tp.file.selection" => Ok(Value::Str(self.context.selection.clone())),
            "tp.file.creation_date" => Ok(Value::Str(format_moment(
                self.context.creation.unwrap_or(self.context.now),
                &string_arg(args, 0).unwrap_or_else(|| "YYYY-MM-DD HH:mm".to_string()),
            ))),
            "tp.file.last_modified_date" => Ok(Value::Str(format_moment(
                self.context
                    .modified
                    .or(self.context.creation)
                    .unwrap_or(self.context.now),
                &string_arg(args, 0).unwrap_or_else(|| "YYYY-MM-DD HH:mm".to_string()),
            ))),
            "tp.date.now" => self.date_now(args),
            "tp.date.yesterday" => Ok(Value::Str(format_moment(
                self.context.now - Duration::days(1),
                &string_arg(args, 0).unwrap_or_else(|| "YYYY-MM-DD".to_string()),
            ))),
            "tp.date.tomorrow" => Ok(Value::Str(format_moment(
                self.context.now + Duration::days(1),
                &string_arg(args, 0).unwrap_or_else(|| "YYYY-MM-DD".to_string()),
            ))),
            "tp.date.weekday" => self.date_weekday(args),
            "tp.system.prompt" => self.prompt(args),
            "tp.system.suggester" => self.suggester(args),
            "tp.system.command" => self.system_command(args),
            _ => error(format!(
                "`{name}` is not supported by MindVault dynamic templates"
            )),
        }
    }

    fn date_now(&mut self, args: &[Value]) -> EvalResult<Value> {
        let format = string_arg(args, 0).unwrap_or_else(|| "YYYY-MM-DD".to_string());
        let offset = match args.get(1) {
            None | Some(Value::Null | Value::Undefined) => Duration::zero(),
            Some(Value::Num(days)) => Duration::days(*days as i64),
            Some(Value::Str(text)) => parse_offset(text)?,
            Some(other) => {
                return error(format!(
                    "tp.date.now offset must be a number of days, got {}",
                    other.type_name()
                ));
            }
        };
        let base = match args.get(2) {
            None | Some(Value::Null | Value::Undefined) => self.context.now,
            Some(Value::Str(reference)) => {
                parse_reference(reference, string_arg(args, 3).as_deref(), self.context.now)?
            }
            Some(other) => {
                return error(format!(
                    "tp.date.now reference must be a date string, got {}",
                    other.type_name()
                ));
            }
        };
        Ok(Value::Str(format_moment(base + offset, &format)))
    }

    fn date_weekday(&mut self, args: &[Value]) -> EvalResult<Value> {
        use chrono::Datelike;
        let format = string_arg(args, 0).unwrap_or_else(|| "YYYY-MM-DD".to_string());
        let wanted = args.get(1).map(Value::to_number).unwrap_or(0.0) as i64;
        if !(0..=6).contains(&wanted) {
            return error("tp.date.weekday weekday must be 0 (Sunday) to 6 (Saturday)");
        }
        let base = match args.get(2) {
            None | Some(Value::Null | Value::Undefined) => self.context.now,
            Some(Value::Str(reference)) => {
                parse_reference(reference, string_arg(args, 3).as_deref(), self.context.now)?
            }
            Some(other) => {
                return error(format!(
                    "tp.date.weekday reference must be a date string, got {}",
                    other.type_name()
                ));
            }
        };
        let current = i64::from(base.date().weekday().num_days_from_sunday());
        Ok(Value::Str(format_moment(
            base + Duration::days(wanted - current),
            &format,
        )))
    }

    fn prompt(&mut self, args: &[Value]) -> EvalResult<Value> {
        let label = string_arg(args, 0).unwrap_or_else(|| "Enter a value".to_string());
        let default = string_arg(args, 1);
        let throw_on_cancel = args.get(2).is_some_and(Value::truthy);
        match self.next_answer() {
            Some(Some(value)) => Ok(value),
            Some(None) => {
                if throw_on_cancel {
                    error(format!("prompt “{label}” was cancelled"))
                } else {
                    Ok(Value::Null)
                }
            }
            None => Err(Flow::Ask(Question::Prompt { label, default })),
        }
    }

    fn suggester(&mut self, args: &[Value]) -> EvalResult<Value> {
        let Some(Value::List(text_items)) = args.first() else {
            return error("tp.system.suggester needs a list of options as its first argument");
        };
        let options: Vec<String> = text_items.iter().map(Value::display).collect();
        let values: Vec<Value> = match args.get(1) {
            None | Some(Value::Null | Value::Undefined) => {
                options.iter().cloned().map(Value::Str).collect()
            }
            Some(Value::List(items)) => items.clone(),
            Some(other) => {
                return error(format!(
                    "tp.system.suggester values must be a list, got {}",
                    other.type_name()
                ));
            }
        };
        if options.is_empty() {
            return error("tp.system.suggester was given no options");
        }
        let throw_on_cancel = args.get(2).is_some_and(Value::truthy);
        let label = string_arg(args, 3).unwrap_or_else(|| "Choose one".to_string());
        match self.next_answer() {
            Some(Some(value)) => Ok(value),
            Some(None) => {
                if throw_on_cancel {
                    error(format!("suggester “{label}” was cancelled"))
                } else {
                    Ok(Value::Null)
                }
            }
            None => Err(Flow::Ask(Question::Suggester {
                label,
                options,
                values,
            })),
        }
    }

    fn next_answer(&mut self) -> Option<Option<Value>> {
        let answer = self.answers.get(self.next_answer).cloned();
        if answer.is_some() {
            self.next_answer += 1;
        }
        answer
    }

    fn system_command(&mut self, args: &[Value]) -> EvalResult<Value> {
        if !self.context.allow_system_commands {
            return error(
                "tp.system.command is disabled: enable “Allow system commands in templates” \
                 in Settings → Templates to let templates run shell commands",
            );
        }
        let Some(command) = string_arg(args, 0).filter(|command| !command.trim().is_empty()) else {
            return error("tp.system.command needs a command string");
        };
        let key = format!("{}\0{command}", self.command_calls);
        self.command_calls += 1;
        if let Some(cached) = self.command_cache.get(&key) {
            return Ok(Value::Str(cached.clone()));
        }
        let output = run_shell_command(&command)?;
        self.command_cache.insert(key, output.clone());
        Ok(Value::Str(output))
    }

    fn call_list_arrow(
        &mut self,
        items: &[Value],
        name: &str,
        params: &[String],
        body: &Expr,
    ) -> EvalResult<Value> {
        let saved: Vec<(String, Option<Value>)> = params
            .iter()
            .map(|param| (param.clone(), self.env.remove(param)))
            .collect();
        let mut mapped = Vec::new();
        let mut result: EvalResult<Value> = Ok(Value::Undefined);
        for (index, item) in items.iter().enumerate() {
            if let Some(param) = params.first() {
                self.env.insert(param.clone(), item.clone());
            }
            if let Some(param) = params.get(1) {
                self.env.insert(param.clone(), Value::Num(index as f64));
            }
            match self.eval(body) {
                Ok(value) => match name {
                    "list.map" => mapped.push(value),
                    "list.filter" => {
                        if value.truthy() {
                            mapped.push(item.clone());
                        }
                    }
                    "list.find" => {
                        if value.truthy() {
                            result = Ok(item.clone());
                            break;
                        }
                    }
                    "list.some" => {
                        if value.truthy() {
                            result = Ok(Value::Bool(true));
                            break;
                        }
                    }
                    "list.every" => {
                        if !value.truthy() {
                            result = Ok(Value::Bool(false));
                            break;
                        }
                    }
                    _ => {}
                },
                Err(flow) => {
                    result = Err(flow);
                    break;
                }
            }
        }
        for (param, previous) in saved {
            match previous {
                Some(value) => {
                    self.env.insert(param, value);
                }
                None => {
                    self.env.remove(&param);
                }
            }
        }
        match name {
            "list.map" | "list.filter" => result.map(|_| Value::List(mapped)),
            "list.find" => result,
            "list.some" => result.map(|value| {
                if matches!(value, Value::Bool(true)) {
                    value
                } else {
                    Value::Bool(false)
                }
            }),
            "list.every" => result.map(|value| {
                if matches!(value, Value::Bool(false)) {
                    value
                } else {
                    Value::Bool(true)
                }
            }),
            _ => result,
        }
    }

    fn call_bound(&mut self, receiver: &Value, name: &str, args: &[Value]) -> EvalResult<Value> {
        match (receiver, name) {
            (Value::Str(text), _) => call_string_method(text, name, args),
            (Value::List(items), _) => self.call_list_method(items, name, args),
            (Value::Num(number), "num.toFixed") => {
                let digits = args.first().map(Value::to_number).unwrap_or(0.0);
                let digits = digits.clamp(0.0, 20.0) as usize;
                Ok(Value::Str(format!("{number:.digits$}")))
            }
            (Value::Num(_), "num.toString") | (Value::Bool(_), "bool.toString") => {
                Ok(Value::Str(receiver.display()))
            }
            _ => error(format!(
                "`{name}` is not supported on {}",
                receiver.type_name()
            )),
        }
    }

    fn call_list_method(
        &mut self,
        items: &[Value],
        name: &str,
        args: &[Value],
    ) -> EvalResult<Value> {
        match name {
            "list.join" => {
                let separator = string_arg(args, 0).unwrap_or_else(|| ",".to_string());
                Ok(Value::Str(
                    items
                        .iter()
                        .map(|item| match item {
                            Value::Null | Value::Undefined => String::new(),
                            other @ (Value::Str(_)
                            | Value::Num(_)
                            | Value::Bool(_)
                            | Value::List(_)
                            | Value::Object(_)
                            | Value::Namespace(_)
                            | Value::Func(_)
                            | Value::Bound(..)) => other.display(),
                        })
                        .collect::<Vec<_>>()
                        .join(&separator),
                ))
            }
            "list.includes" => {
                Ok(Value::Bool(args.first().is_some_and(|needle| {
                    items.iter().any(|item| strict_equal(item, needle))
                })))
            }
            "list.indexOf" => Ok(Value::Num(
                args.first()
                    .and_then(|needle| items.iter().position(|item| strict_equal(item, needle)))
                    .map(|position| position as f64)
                    .unwrap_or(-1.0),
            )),
            "list.slice" => {
                let (start, end) = slice_bounds(
                    items.len(),
                    args.first().map(Value::to_number),
                    args.get(1).map(Value::to_number),
                );
                Ok(Value::List(items[start..end].to_vec()))
            }
            "list.concat" => {
                let mut out = items.to_vec();
                for arg in args {
                    match arg {
                        Value::List(more) => out.extend(more.iter().cloned()),
                        other @ (Value::Str(_)
                        | Value::Num(_)
                        | Value::Bool(_)
                        | Value::Object(_)
                        | Value::Null
                        | Value::Undefined
                        | Value::Namespace(_)
                        | Value::Func(_)
                        | Value::Bound(..)) => out.push(other.clone()),
                    }
                }
                Ok(Value::List(out))
            }
            "list.flat" => {
                let mut out = Vec::new();
                for item in items {
                    match item {
                        Value::List(inner) => out.extend(inner.iter().cloned()),
                        other @ (Value::Str(_)
                        | Value::Num(_)
                        | Value::Bool(_)
                        | Value::Object(_)
                        | Value::Null
                        | Value::Undefined
                        | Value::Namespace(_)
                        | Value::Func(_)
                        | Value::Bound(..)) => out.push(other.clone()),
                    }
                }
                Ok(Value::List(out))
            }
            // map/filter/find/some/every take arrow functions, which
            // are not Values; the parser keeps them as expressions
            // and `eval` rejects them outside this path, so these
            // arrive here only through `call` with evaluated args —
            // see `eval_call_with_arrows` below.
            _ => error(format!("`{name}` is not supported in templates")),
        }
    }
}

/// Run a shell command for `tp.system.command`, returning stdout with
/// one trailing newline removed (Templater trims the same way). Only
/// reachable when the per-vault setting is on.
fn run_shell_command(command: &str) -> EvalResult<String> {
    #[cfg(windows)]
    let mut process = {
        let mut process = crate::platform::hidden_command("cmd");
        process.args(["/C", command]);
        process
    };
    #[cfg(not(windows))]
    let mut process = {
        let mut process = crate::platform::hidden_command("sh");
        process.args(["-c", command]);
        process
    };
    match process.output() {
        Ok(output) if output.status.success() => {
            let text = String::from_utf8_lossy(&output.stdout).to_string();
            Ok(text
                .strip_suffix('\n')
                .map(|text| text.strip_suffix('\r').unwrap_or(text).to_string())
                .unwrap_or(text))
        }
        Ok(output) => error(format!(
            "tp.system.command failed ({}): {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        )),
        Err(failure) => error(format!("tp.system.command could not run: {failure}")),
    }
}

fn bound_id(kind: &str, key: &str) -> &'static str {
    // The member tables above only admit known keys, so leaking a
    // formatted id per call would be wasteful; match the full set.
    match (kind, key) {
        ("str", "toUpperCase") => "str.toUpperCase",
        ("str", "toLowerCase") => "str.toLowerCase",
        ("str", "trim") => "str.trim",
        ("str", "trimStart") => "str.trimStart",
        ("str", "trimEnd") => "str.trimEnd",
        ("str", "includes") => "str.includes",
        ("str", "startsWith") => "str.startsWith",
        ("str", "endsWith") => "str.endsWith",
        ("str", "indexOf") => "str.indexOf",
        ("str", "replace") => "str.replace",
        ("str", "replaceAll") => "str.replaceAll",
        ("str", "split") => "str.split",
        ("str", "slice") => "str.slice",
        ("str", "substring") => "str.substring",
        ("str", "repeat") => "str.repeat",
        ("str", "padStart") => "str.padStart",
        ("str", "padEnd") => "str.padEnd",
        ("str", "charAt") => "str.charAt",
        ("list", "join") => "list.join",
        ("list", "includes") => "list.includes",
        ("list", "indexOf") => "list.indexOf",
        ("list", "slice") => "list.slice",
        ("list", "concat") => "list.concat",
        ("list", "map") => "list.map",
        ("list", "filter") => "list.filter",
        ("list", "find") => "list.find",
        ("list", "some") => "list.some",
        ("list", "every") => "list.every",
        ("list", "flat") => "list.flat",
        ("num", "toFixed") => "num.toFixed",
        ("num", "toString") => "num.toString",
        _ => "unknown",
    }
}

fn call_string_method(text: &str, name: &str, args: &[Value]) -> EvalResult<Value> {
    let arg = |index: usize| string_arg(args, index).unwrap_or_default();
    Ok(match name {
        "str.toUpperCase" => Value::Str(text.to_uppercase()),
        "str.toLowerCase" => Value::Str(text.to_lowercase()),
        "str.trim" => Value::Str(text.trim().to_string()),
        "str.trimStart" => Value::Str(text.trim_start().to_string()),
        "str.trimEnd" => Value::Str(text.trim_end().to_string()),
        "str.includes" => Value::Bool(text.contains(&arg(0))),
        "str.startsWith" => Value::Bool(text.starts_with(&arg(0))),
        "str.endsWith" => Value::Bool(text.ends_with(&arg(0))),
        "str.indexOf" => Value::Num(
            text.find(&arg(0))
                .map(|byte| text[..byte].chars().count() as f64)
                .unwrap_or(-1.0),
        ),
        "str.replace" => Value::Str(text.replacen(&arg(0), &arg(1), 1)),
        "str.replaceAll" => Value::Str(text.replace(&arg(0), &arg(1))),
        "str.split" => {
            let separator = arg(0);
            let parts: Vec<Value> = if separator.is_empty() {
                text.chars().map(|ch| Value::Str(ch.to_string())).collect()
            } else {
                text.split(&separator)
                    .map(|part| Value::Str(part.to_string()))
                    .collect()
            };
            Value::List(parts)
        }
        "str.slice" | "str.substring" => {
            let chars: Vec<char> = text.chars().collect();
            let (start, end) = slice_bounds(
                chars.len(),
                args.first().map(Value::to_number),
                args.get(1).map(Value::to_number),
            );
            Value::Str(chars[start..end].iter().collect())
        }
        "str.repeat" => {
            let count = args.first().map(Value::to_number).unwrap_or(0.0);
            if !(0.0..=10_000.0).contains(&count) {
                return error("string repeat count out of range in template");
            }
            Value::Str(text.repeat(count as usize))
        }
        "str.padStart" | "str.padEnd" => {
            let width = args.first().map(Value::to_number).unwrap_or(0.0) as usize;
            let fill = string_arg(args, 1).unwrap_or_else(|| " ".to_string());
            let missing = width.saturating_sub(text.chars().count());
            let padding: String = fill.chars().cycle().take(missing).collect();
            if name == "str.padStart" {
                Value::Str(format!("{padding}{text}"))
            } else {
                Value::Str(format!("{text}{padding}"))
            }
        }
        "str.charAt" => {
            let position = args.first().map(Value::to_number).unwrap_or(0.0) as i64;
            Value::Str(
                usize::try_from(position)
                    .ok()
                    .and_then(|position| text.chars().nth(position))
                    .map(|ch| ch.to_string())
                    .unwrap_or_default(),
            )
        }
        _ => return error(format!("`{name}` is not supported in templates")),
    })
}

fn slice_bounds(len: usize, start: Option<f64>, end: Option<f64>) -> (usize, usize) {
    let resolve = |value: Option<f64>, fallback: usize| match value {
        None => fallback,
        Some(number) if number < 0.0 => len.saturating_sub((-number) as usize),
        Some(number) => (number as usize).min(len),
    };
    let start = resolve(start, 0);
    let end = resolve(end, len).max(start);
    (start, end)
}

fn string_arg(args: &[Value], index: usize) -> Option<String> {
    match args.get(index) {
        None | Some(Value::Null | Value::Undefined) => None,
        Some(value) => Some(value.display()),
    }
}

fn folder_of(relative_path: &str) -> String {
    relative_path
        .rsplit_once('/')
        .map(|(folder, _)| folder.to_string())
        .unwrap_or_default()
}

fn file_name_of(relative_path: &str, title: &str) -> String {
    let last = relative_path.rsplit('/').next().unwrap_or_default();
    if last.is_empty() {
        format!("{title}.md")
    } else {
        last.to_string()
    }
}

fn add_values(left: &Value, right: &Value) -> Value {
    if matches!(left, Value::Str(_) | Value::List(_) | Value::Object(_))
        || matches!(right, Value::Str(_) | Value::List(_) | Value::Object(_))
    {
        Value::Str(format!("{}{}", left.display(), right.display()))
    } else {
        Value::Num(left.to_number() + right.to_number())
    }
}

fn strict_equal(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Num(a), Value::Num(b)) => a == b,
        _ => left == right,
    }
}

fn loose_equal(left: &Value, right: &Value) -> bool {
    if strict_equal(left, right) {
        return true;
    }
    let nullish = |value: &Value| matches!(value, Value::Null | Value::Undefined);
    if nullish(left) || nullish(right) {
        return nullish(left) && nullish(right);
    }
    match (left, right) {
        (Value::Bool(_), _) | (_, Value::Bool(_)) => left.to_number() == right.to_number(),
        (Value::Num(_), Value::Str(_)) | (Value::Str(_), Value::Num(_)) => {
            left.to_number() == right.to_number()
        }
        _ => false,
    }
}

/// -1/0/1, or `None` when NaN makes the comparison false (JS rules:
/// two strings compare lexicographically, anything else numerically).
fn compare(left: &Value, right: &Value) -> Option<i32> {
    if let (Value::Str(a), Value::Str(b)) = (left, right) {
        return Some(match a.cmp(b) {
            std::cmp::Ordering::Less => -1,
            std::cmp::Ordering::Equal => 0,
            std::cmp::Ordering::Greater => 1,
        });
    }
    let (a, b) = (left.to_number(), right.to_number());
    if a.is_nan() || b.is_nan() {
        None
    } else if a < b {
        Some(-1)
    } else if a > b {
        Some(1)
    } else {
        Some(0)
    }
}

/// `tp.date.now` string offsets: a bare day count (`"-1"`, `"7"`) or
/// a suffixed duration (`"P1D"`, `"-2w"`, `"1M"`, `"1y"`).
fn parse_offset(text: &str) -> EvalResult<Duration> {
    let text = text.trim();
    let text = text.strip_prefix('P').unwrap_or(text);
    let (number, unit) = match text.chars().last() {
        Some(unit @ ('d' | 'D' | 'w' | 'W' | 'M' | 'y' | 'Y')) => {
            (&text[..text.len() - unit.len_utf8()], unit)
        }
        _ => (text, 'd'),
    };
    let count: i64 = number
        .trim()
        .parse()
        .map_err(|_| Flow::Error(format!("cannot parse date offset “{text}”")))?;
    Ok(match unit {
        'w' | 'W' => Duration::weeks(count),
        // Months/years as fixed day counts: templates use these for
        // rough jumps, and exact calendar arithmetic would need the
        // base date threaded through here.
        'M' => Duration::days(count * 30),
        'y' | 'Y' => Duration::days(count * 365),
        _ => Duration::days(count),
    })
}

/// Parse a `tp.date.now` reference date: with an explicit moment
/// format when given, else ISO-ish (`YYYY-MM-DD`, optionally with a
/// time). Missing time parts fall back to `now`'s.
fn parse_reference(
    reference: &str,
    reference_format: Option<&str>,
    now: NaiveDateTime,
) -> EvalResult<NaiveDateTime> {
    if let Some(format) = reference_format {
        return parse_moment(reference, format, now).ok_or_else(|| {
            Flow::Error(format!(
                "cannot parse reference date “{reference}” with format “{format}”"
            ))
        });
    }
    let reference = reference.trim();
    for format in [
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%d %H:%M",
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%dT%H:%M",
    ] {
        if let Ok(parsed) = NaiveDateTime::parse_from_str(reference, format) {
            return Ok(parsed);
        }
    }
    if let Ok(date) = chrono::NaiveDate::parse_from_str(reference, "%Y-%m-%d") {
        return Ok(date.and_time(now.time()));
    }
    error(format!("cannot parse reference date “{reference}”"))
}

/// Inverse of the common [`format_moment`] tokens, for reference
/// dates: `YYYY YY MM M DD D HH H hh h mm m ss s A a MMM MMMM` and
/// `[literal]` escapes; other format characters must match literally.
fn parse_moment(value: &str, format: &str, now: NaiveDateTime) -> Option<NaiveDateTime> {
    use chrono::{Datelike, Timelike};
    let mut year = now.year();
    let mut month = now.month();
    let mut day = now.day();
    let mut hour = now.hour();
    let mut minute = now.minute();
    let mut second = now.second();
    let mut pm: Option<bool> = None;
    let mut rest = value;
    let mut format_rest = format;
    let take_number = |rest: &mut &str, max_digits: usize| -> Option<u32> {
        let digits: String = rest
            .chars()
            .take_while(char::is_ascii_digit)
            .take(max_digits)
            .collect();
        if digits.is_empty() {
            return None;
        }
        *rest = &rest[digits.len()..];
        digits.parse().ok()
    };
    while !format_rest.is_empty() {
        if let Some(literal) = format_rest.strip_prefix('[') {
            let close = literal.find(']')?;
            rest = rest.strip_prefix(&literal[..close])?;
            format_rest = &literal[close + 1..];
            continue;
        }
        let token = [
            "YYYY", "MMMM", "MMM", "YY", "MM", "DD", "HH", "hh", "mm", "ss", "M", "D", "H", "h",
            "m", "s", "A", "a",
        ]
        .iter()
        .find(|token| format_rest.starts_with(**token));
        match token {
            Some(&"YYYY") => {
                year = take_number(&mut rest, 4)? as i32;
                format_rest = &format_rest[4..];
            }
            Some(&"YY") => {
                year = 2000 + take_number(&mut rest, 2)? as i32;
                format_rest = &format_rest[2..];
            }
            Some(&"MMMM") | Some(&"MMM") => {
                let token_len = if format_rest.starts_with("MMMM") {
                    4
                } else {
                    3
                };
                let names = [
                    "January",
                    "February",
                    "March",
                    "April",
                    "May",
                    "June",
                    "July",
                    "August",
                    "September",
                    "October",
                    "November",
                    "December",
                ];
                let found = names.iter().enumerate().find(|(_, name)| {
                    rest.to_lowercase().starts_with(&name.to_lowercase())
                        || rest.to_lowercase().starts_with(&name[..3].to_lowercase())
                })?;
                month = found.0 as u32 + 1;
                let consumed = if rest.to_lowercase().starts_with(&found.1.to_lowercase()) {
                    found.1.len()
                } else {
                    3
                };
                rest = &rest[consumed..];
                format_rest = &format_rest[token_len..];
            }
            Some(token) => {
                let width = token.len();
                match *token {
                    "MM" | "M" => month = take_number(&mut rest, 2)?,
                    "DD" | "D" => day = take_number(&mut rest, 2)?,
                    "HH" | "H" => hour = take_number(&mut rest, 2)?,
                    "hh" | "h" => hour = take_number(&mut rest, 2)? % 12,
                    "mm" | "m" => minute = take_number(&mut rest, 2)?,
                    "ss" | "s" => second = take_number(&mut rest, 2)?,
                    "A" | "a" => {
                        let upper = rest.to_uppercase();
                        if upper.starts_with("PM") {
                            pm = Some(true);
                        } else if upper.starts_with("AM") {
                            pm = Some(false);
                        } else {
                            return None;
                        }
                        rest = &rest[2..];
                    }
                    _ => return None,
                }
                format_rest = &format_rest[width..];
            }
            None => {
                let mut chars = format_rest.chars();
                let expected = chars.next()?;
                rest = rest.strip_prefix(expected)?;
                format_rest = chars.as_str();
            }
        }
    }
    if pm == Some(true) && hour < 12 {
        hour += 12;
    }
    chrono::NaiveDate::from_ymd_opt(year, month, day)?.and_hms_opt(hour, minute, second)
}

/// Find the `%>` closing a block whose body starts at `body`,
/// honouring string literals, template literals and comments so a
/// `%>` inside them does not end the block. Returns the code, bytes
/// consumed including the closer, and whether `-%>` asked to trim
/// following whitespace.
fn scan_block_end(body: &str) -> Option<(&str, usize, bool)> {
    let bytes = body.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'\'' | b'"' | b'`' => {
                let quote = bytes[index];
                index += 1;
                while index < bytes.len() {
                    match bytes[index] {
                        b'\\' => index += 2,
                        byte if byte == quote => {
                            index += 1;
                            break;
                        }
                        _ => index += 1,
                    }
                }
            }
            b'/' if bytes.get(index + 1) == Some(&b'/') => {
                while index < bytes.len() && bytes[index] != b'\n' {
                    index += 1;
                }
            }
            b'/' if bytes.get(index + 1) == Some(&b'*') => {
                index += 2;
                while index + 1 < bytes.len() && !(bytes[index] == b'*' && bytes[index + 1] == b'/')
                {
                    index += 1;
                }
                index = (index + 2).min(bytes.len());
            }
            b'%' if bytes.get(index + 1) == Some(&b'>') => {
                return Some((&body[..index], index + 2, false));
            }
            b'-' if bytes.get(index + 1) == Some(&b'%') && bytes.get(index + 2) == Some(&b'>') => {
                return Some((&body[..index], index + 3, true));
            }
            _ => index += 1,
        }
    }
    None
}

// ---- parser ---------------------------------------------------------------
//
// A small recursive-descent parser for the expression/statement
// subset documented at the top of this module. It builds an AST
// (rather than evaluating as it parses) so short-circuit operators,
// ternaries and `if` branches never evaluate — or prompt from — the
// side that does not run.

#[derive(Clone, Debug)]
enum Expr {
    Literal(Value),
    Ident(String),
    Array(Vec<Expr>),
    Object(Vec<(String, Expr)>),
    Template(Vec<TemplatePart>),
    Member(Box<Expr>, String),
    Index(Box<Expr>, Box<Expr>),
    Call(Box<Expr>, Vec<Expr>),
    Unary(UnaryOp, Box<Expr>),
    Binary(BinaryOp, Box<Expr>, Box<Expr>),
    Ternary(Box<Expr>, Box<Expr>, Box<Expr>),
    Arrow(Vec<String>, Box<Expr>),
}

#[derive(Clone, Debug)]
enum TemplatePart {
    Text(String),
    Expr(Expr),
}

#[derive(Clone, Copy, Debug)]
enum UnaryOp {
    Not,
    Negate,
    Plus,
    TypeOf,
}

#[derive(Clone, Copy, Debug)]
enum BinaryOp {
    Add,
    Subtract,
    Multiply,
    Divide,
    Modulo,
    Equal,
    NotEqual,
    StrictEqual,
    StrictNotEqual,
    Less,
    LessOrEqual,
    Greater,
    GreaterOrEqual,
    And,
    Or,
    Nullish,
}

#[derive(Clone, Debug)]
enum Stmt {
    Declare {
        name: String,
        value: Option<Expr>,
    },
    Assign {
        name: String,
        value: Expr,
        append: bool,
    },
    Expr(Expr),
    If {
        condition: Expr,
        then_branch: Vec<Stmt>,
        else_branch: Vec<Stmt>,
    },
    ForOf {
        name: String,
        iterable: Expr,
        body: Vec<Stmt>,
    },
}

struct Parser {
    chars: Vec<char>,
    pos: usize,
}

impl Parser {
    fn new(code: &str) -> Self {
        Self {
            chars: code.chars().collect(),
            pos: 0,
        }
    }

    fn parse_expression_full(mut self) -> EvalResult<Expr> {
        let expr = self.parse_expression()?;
        self.skip_space();
        if self.pos < self.chars.len() {
            return error(format!(
                "unexpected `{}` in template expression",
                self.remaining()
            ));
        }
        Ok(expr)
    }

    fn parse_statements_full(mut self) -> EvalResult<Vec<Stmt>> {
        let statements = self.parse_statements(false)?;
        self.skip_space();
        if self.pos < self.chars.len() {
            return error(format!(
                "unexpected `{}` in template execution block",
                self.remaining()
            ));
        }
        Ok(statements)
    }

    fn remaining(&self) -> String {
        self.chars[self.pos..].iter().take(24).collect()
    }

    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn peek_at(&self, offset: usize) -> Option<char> {
        self.chars.get(self.pos + offset).copied()
    }

    fn skip_space(&mut self) {
        loop {
            match self.peek() {
                Some(ch) if ch.is_whitespace() => self.pos += 1,
                Some('/') if self.peek_at(1) == Some('/') => {
                    while let Some(ch) = self.peek() {
                        if ch == '\n' {
                            break;
                        }
                        self.pos += 1;
                    }
                }
                Some('/') if self.peek_at(1) == Some('*') => {
                    self.pos += 2;
                    while self.pos < self.chars.len()
                        && !(self.peek() == Some('*') && self.peek_at(1) == Some('/'))
                    {
                        self.pos += 1;
                    }
                    self.pos = (self.pos + 2).min(self.chars.len());
                }
                _ => break,
            }
        }
    }

    fn eat(&mut self, text: &str) -> bool {
        self.skip_space();
        let wanted: Vec<char> = text.chars().collect();
        if self.chars.len() - self.pos >= wanted.len()
            && self.chars[self.pos..self.pos + wanted.len()] == wanted[..]
        {
            self.pos += wanted.len();
            true
        } else {
            false
        }
    }

    fn expect_token(&mut self, text: &str) -> EvalResult<()> {
        if self.eat(text) {
            Ok(())
        } else {
            error(format!(
                "expected `{text}` in template, found `{}`",
                self.remaining()
            ))
        }
    }

    /// A keyword only counts when it is not the prefix of a longer
    /// identifier (`letter` is not `let`).
    fn eat_keyword(&mut self, keyword: &str) -> bool {
        self.skip_space();
        let start = self.pos;
        if self.eat(keyword)
            && !self
                .peek()
                .is_some_and(|ch| ch.is_alphanumeric() || ch == '_' || ch == '$')
        {
            true
        } else {
            self.pos = start;
            false
        }
    }

    fn parse_ident(&mut self) -> EvalResult<String> {
        self.skip_space();
        let start = self.pos;
        match self.peek() {
            Some(ch) if ch.is_alphabetic() || ch == '_' || ch == '$' => self.pos += 1,
            _ => {
                return error(format!(
                    "expected a name in template, found `{}`",
                    self.remaining()
                ));
            }
        }
        while self
            .peek()
            .is_some_and(|ch| ch.is_alphanumeric() || ch == '_' || ch == '$')
        {
            self.pos += 1;
        }
        Ok(self.chars[start..self.pos].iter().collect())
    }

    fn parse_statements(&mut self, in_block: bool) -> EvalResult<Vec<Stmt>> {
        let mut statements = Vec::new();
        loop {
            self.skip_space();
            match self.peek() {
                None => {
                    if in_block {
                        return error("unclosed `{` in template execution block");
                    }
                    break;
                }
                Some('}') => {
                    if in_block {
                        break;
                    }
                    return error("unexpected `}` in template execution block");
                }
                Some(';') => {
                    self.pos += 1;
                }
                _ => statements.push(self.parse_statement()?),
            }
        }
        Ok(statements)
    }

    fn parse_block_or_statement(&mut self) -> EvalResult<Vec<Stmt>> {
        self.skip_space();
        if self.eat("{") {
            let statements = self.parse_statements(true)?;
            self.expect_token("}")?;
            Ok(statements)
        } else {
            Ok(vec![self.parse_statement()?])
        }
    }

    fn parse_statement(&mut self) -> EvalResult<Stmt> {
        self.skip_space();
        if self.eat_keyword("const") || self.eat_keyword("let") || self.eat_keyword("var") {
            let name = self.parse_ident()?;
            let value = if self.eat("=") {
                Some(self.parse_expression()?)
            } else {
                None
            };
            self.eat(";");
            return Ok(Stmt::Declare { name, value });
        }
        if self.eat_keyword("if") {
            self.expect_token("(")?;
            let condition = self.parse_expression()?;
            self.expect_token(")")?;
            let then_branch = self.parse_block_or_statement()?;
            let else_branch = if self.eat_keyword("else") {
                if self.peek_is_keyword("if") {
                    vec![self.parse_statement()?]
                } else {
                    self.parse_block_or_statement()?
                }
            } else {
                Vec::new()
            };
            return Ok(Stmt::If {
                condition,
                then_branch,
                else_branch,
            });
        }
        if self.eat_keyword("for") {
            self.expect_token("(")?;
            let _ = self.eat_keyword("const") || self.eat_keyword("let") || self.eat_keyword("var");
            let name = self.parse_ident()?;
            if !self.eat_keyword("of") {
                return error(
                    "only `for (const x of list)` loops are supported in template execution blocks",
                );
            }
            let iterable = self.parse_expression()?;
            self.expect_token(")")?;
            let body = self.parse_block_or_statement()?;
            return Ok(Stmt::ForOf {
                name,
                iterable,
                body,
            });
        }
        for keyword in [
            "while", "do", "switch", "try", "class", "function", "return",
        ] {
            if self.peek_is_keyword(keyword) {
                return error(format!(
                    "`{keyword}` is not supported in template execution blocks (safe subset: declarations, assignment, if/else, for…of)"
                ));
            }
        }
        // Assignment: `name = …` / `name += …`, but not `name == …`.
        let saved = self.pos;
        if let Ok(name) = self.parse_ident() {
            self.skip_space();
            if self.peek() == Some('+') && self.peek_at(1) == Some('=') {
                self.pos += 2;
                let value = self.parse_expression()?;
                self.eat(";");
                return Ok(Stmt::Assign {
                    name,
                    value,
                    append: true,
                });
            }
            if self.peek() == Some('=')
                && self.peek_at(1) != Some('=')
                && self.peek_at(1) != Some('>')
            {
                self.pos += 1;
                let value = self.parse_expression()?;
                self.eat(";");
                return Ok(Stmt::Assign {
                    name,
                    value,
                    append: false,
                });
            }
            self.pos = saved;
        }
        let expr = self.parse_expression()?;
        self.eat(";");
        Ok(Stmt::Expr(expr))
    }

    fn peek_is_keyword(&mut self, keyword: &str) -> bool {
        let saved = self.pos;
        let found = self.eat_keyword(keyword);
        self.pos = saved;
        found
    }

    fn parse_expression(&mut self) -> EvalResult<Expr> {
        self.parse_ternary()
    }

    fn parse_ternary(&mut self) -> EvalResult<Expr> {
        let condition = self.parse_binary(0)?;
        self.skip_space();
        // `?.` optional chaining is not in the subset; a bare `?`
        // starts a ternary, `??` was consumed by parse_binary.
        if self.peek() == Some('?') && self.peek_at(1) != Some('.') {
            self.pos += 1;
            let then_expr = self.parse_expression()?;
            self.expect_token(":")?;
            let else_expr = self.parse_expression()?;
            return Ok(Expr::Ternary(
                Box::new(condition),
                Box::new(then_expr),
                Box::new(else_expr),
            ));
        }
        Ok(condition)
    }

    /// Precedence-climbing binary parser. Levels, loosest first:
    /// `??`, `||`, `&&`, equality, comparison, additive,
    /// multiplicative.
    fn parse_binary(&mut self, level: usize) -> EvalResult<Expr> {
        const LEVELS: &[&[(&str, BinaryOp)]] = &[
            &[("??", BinaryOp::Nullish)],
            &[("||", BinaryOp::Or)],
            &[("&&", BinaryOp::And)],
            &[
                ("===", BinaryOp::StrictEqual),
                ("!==", BinaryOp::StrictNotEqual),
                ("==", BinaryOp::Equal),
                ("!=", BinaryOp::NotEqual),
            ],
            &[
                ("<=", BinaryOp::LessOrEqual),
                (">=", BinaryOp::GreaterOrEqual),
                ("<", BinaryOp::Less),
                (">", BinaryOp::Greater),
            ],
            &[("+", BinaryOp::Add), ("-", BinaryOp::Subtract)],
            &[
                ("*", BinaryOp::Multiply),
                ("/", BinaryOp::Divide),
                ("%", BinaryOp::Modulo),
            ],
        ];
        if level >= LEVELS.len() {
            return self.parse_unary();
        }
        let mut left = self.parse_binary(level + 1)?;
        loop {
            self.skip_space();
            // `=>` and `+=`/`-=` belong to arrows/statements, not
            // binary operators; `**` is not in the subset.
            if self.peek() == Some('=') && self.peek_at(1) == Some('>') {
                break;
            }
            let matched = LEVELS[level].iter().find(|(text, _)| {
                let wanted: Vec<char> = text.chars().collect();
                self.chars.len() - self.pos >= wanted.len()
                    && self.chars[self.pos..self.pos + wanted.len()] == wanted[..]
                    // `+` must not swallow `+=`, `-` must not
                    // swallow `->`/`-=` (the latter is unsupported
                    // and should error, not parse as subtraction).
                    && !((*text == "+" || *text == "-") && self.peek_at(1) == Some('='))
            });
            let Some((text, op)) = matched else {
                break;
            };
            let (text, op) = (*text, *op);
            self.pos += text.len();
            let right = self.parse_binary(level + 1)?;
            left = Expr::Binary(op, Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn parse_unary(&mut self) -> EvalResult<Expr> {
        self.skip_space();
        if self.eat_keyword("await") {
            // Questions are sequential here, so awaiting is a no-op.
            return self.parse_unary();
        }
        if self.eat_keyword("typeof") {
            return Ok(Expr::Unary(UnaryOp::TypeOf, Box::new(self.parse_unary()?)));
        }
        match self.peek() {
            Some('!') if self.peek_at(1) != Some('=') => {
                self.pos += 1;
                Ok(Expr::Unary(UnaryOp::Not, Box::new(self.parse_unary()?)))
            }
            Some('-') => {
                self.pos += 1;
                Ok(Expr::Unary(UnaryOp::Negate, Box::new(self.parse_unary()?)))
            }
            Some('+') => {
                self.pos += 1;
                Ok(Expr::Unary(UnaryOp::Plus, Box::new(self.parse_unary()?)))
            }
            _ => self.parse_postfix(),
        }
    }

    fn parse_postfix(&mut self) -> EvalResult<Expr> {
        let mut expr = self.parse_primary()?;
        loop {
            self.skip_space();
            match self.peek() {
                Some('.') => {
                    self.pos += 1;
                    let key = self.parse_ident()?;
                    expr = Expr::Member(Box::new(expr), key);
                }
                Some('[') => {
                    self.pos += 1;
                    let index = self.parse_expression()?;
                    self.expect_token("]")?;
                    expr = Expr::Index(Box::new(expr), Box::new(index));
                }
                Some('(') => {
                    self.pos += 1;
                    let mut args = Vec::new();
                    self.skip_space();
                    if self.peek() != Some(')') {
                        loop {
                            args.push(self.parse_argument()?);
                            if !self.eat(",") {
                                break;
                            }
                        }
                    }
                    self.expect_token(")")?;
                    expr = Expr::Call(Box::new(expr), args);
                }
                _ => break,
            }
        }
        Ok(expr)
    }

    /// A call argument: an arrow function (`x => …`, `(x, i) => …`)
    /// or an ordinary expression.
    fn parse_argument(&mut self) -> EvalResult<Expr> {
        self.skip_space();
        let saved = self.pos;
        // Single-parameter arrow without parentheses.
        if let Ok(name) = self.parse_ident() {
            self.skip_space();
            if self.peek() == Some('=') && self.peek_at(1) == Some('>') {
                self.pos += 2;
                let body = self.parse_expression()?;
                return Ok(Expr::Arrow(vec![name], Box::new(body)));
            }
            self.pos = saved;
        }
        // Parenthesised parameter list.
        if self.peek() == Some('(') {
            let mut probe = self.pos + 1;
            let mut params = Vec::new();
            let mut is_arrow = true;
            loop {
                while self.chars.get(probe).is_some_and(|ch| ch.is_whitespace()) {
                    probe += 1;
                }
                match self.chars.get(probe) {
                    Some(')') => {
                        probe += 1;
                        break;
                    }
                    Some(ch) if ch.is_alphabetic() || *ch == '_' || *ch == '$' => {
                        let start = probe;
                        while self
                            .chars
                            .get(probe)
                            .is_some_and(|ch| ch.is_alphanumeric() || *ch == '_' || *ch == '$')
                        {
                            probe += 1;
                        }
                        params.push(self.chars[start..probe].iter().collect::<String>());
                        while self.chars.get(probe).is_some_and(|ch| ch.is_whitespace()) {
                            probe += 1;
                        }
                        match self.chars.get(probe) {
                            Some(',') => probe += 1,
                            Some(')') => {
                                probe += 1;
                                break;
                            }
                            _ => {
                                is_arrow = false;
                                break;
                            }
                        }
                    }
                    _ => {
                        is_arrow = false;
                        break;
                    }
                }
            }
            while self.chars.get(probe).is_some_and(|ch| ch.is_whitespace()) {
                probe += 1;
            }
            if is_arrow
                && self.chars.get(probe) == Some(&'=')
                && self.chars.get(probe + 1) == Some(&'>')
            {
                self.pos = probe + 2;
                let body = self.parse_expression()?;
                return Ok(Expr::Arrow(params, Box::new(body)));
            }
        }
        self.parse_expression()
    }

    fn parse_primary(&mut self) -> EvalResult<Expr> {
        self.skip_space();
        match self.peek() {
            Some('(') => {
                self.pos += 1;
                let expr = self.parse_expression()?;
                self.expect_token(")")?;
                Ok(expr)
            }
            Some('[') => {
                self.pos += 1;
                let mut items = Vec::new();
                self.skip_space();
                if self.peek() != Some(']') {
                    loop {
                        items.push(self.parse_expression()?);
                        if !self.eat(",") {
                            break;
                        }
                        self.skip_space();
                        if self.peek() == Some(']') {
                            break;
                        }
                    }
                }
                self.expect_token("]")?;
                Ok(Expr::Array(items))
            }
            Some('{') => {
                self.pos += 1;
                let mut pairs = Vec::new();
                self.skip_space();
                if self.peek() != Some('}') {
                    loop {
                        self.skip_space();
                        let key = match self.peek() {
                            Some('\'' | '"') => self.parse_string()?,
                            _ => self.parse_ident()?,
                        };
                        self.expect_token(":")?;
                        let value = self.parse_expression()?;
                        pairs.push((key, value));
                        if !self.eat(",") {
                            break;
                        }
                        self.skip_space();
                        if self.peek() == Some('}') {
                            break;
                        }
                    }
                }
                self.expect_token("}")?;
                Ok(Expr::Object(pairs))
            }
            Some('\'' | '"') => Ok(Expr::Literal(Value::Str(self.parse_string()?))),
            Some('`') => self.parse_template_literal(),
            Some(ch)
                if ch.is_ascii_digit()
                    || (ch == '.' && self.peek_at(1).is_some_and(|next| next.is_ascii_digit())) =>
            {
                self.parse_number()
            }
            Some(ch) if ch.is_alphabetic() || ch == '_' || ch == '$' => {
                let name = self.parse_ident()?;
                Ok(match name.as_str() {
                    "true" => Expr::Literal(Value::Bool(true)),
                    "false" => Expr::Literal(Value::Bool(false)),
                    "null" => Expr::Literal(Value::Null),
                    "undefined" => Expr::Literal(Value::Undefined),
                    _ => Expr::Ident(name),
                })
            }
            _ => error(format!(
                "unexpected `{}` in template expression",
                self.remaining()
            )),
        }
    }

    fn parse_number(&mut self) -> EvalResult<Expr> {
        let start = self.pos;
        while self.peek().is_some_and(|ch| ch.is_ascii_digit()) {
            self.pos += 1;
        }
        if self.peek() == Some('.') && self.peek_at(1).is_some_and(|ch| ch.is_ascii_digit()) {
            self.pos += 1;
            while self.peek().is_some_and(|ch| ch.is_ascii_digit()) {
                self.pos += 1;
            }
        }
        if matches!(self.peek(), Some('e' | 'E')) {
            let saved = self.pos;
            self.pos += 1;
            if matches!(self.peek(), Some('+' | '-')) {
                self.pos += 1;
            }
            if self.peek().is_some_and(|ch| ch.is_ascii_digit()) {
                while self.peek().is_some_and(|ch| ch.is_ascii_digit()) {
                    self.pos += 1;
                }
            } else {
                self.pos = saved;
            }
        }
        let text: String = self.chars[start..self.pos].iter().collect();
        text.parse::<f64>()
            .map(|number| Expr::Literal(Value::Num(number)))
            .map_err(|_| Flow::Error(format!("cannot parse number `{text}` in template")))
    }

    fn parse_string(&mut self) -> EvalResult<String> {
        let quote = self.peek().unwrap_or('"');
        self.pos += 1;
        let mut out = String::new();
        loop {
            match self.peek() {
                None => return error("unterminated string in template"),
                Some(ch) if ch == quote => {
                    self.pos += 1;
                    return Ok(out);
                }
                Some('\\') => {
                    self.pos += 1;
                    out.push(self.parse_escape()?);
                }
                Some(ch) => {
                    out.push(ch);
                    self.pos += 1;
                }
            }
        }
    }

    fn parse_escape(&mut self) -> EvalResult<char> {
        let ch = self
            .peek()
            .ok_or_else(|| Flow::Error("unterminated escape in template string".to_string()))?;
        self.pos += 1;
        Ok(match ch {
            'n' => '\n',
            't' => '\t',
            'r' => '\r',
            '0' => '\0',
            'u' => {
                // \uXXXX, the form JS templates actually carry.
                let hex: String = self.chars[self.pos..].iter().take(4).collect();
                if hex.len() == 4 && hex.chars().all(|ch| ch.is_ascii_hexdigit()) {
                    self.pos += 4;
                    u32::from_str_radix(&hex, 16)
                        .ok()
                        .and_then(char::from_u32)
                        .unwrap_or('\u{fffd}')
                } else {
                    'u'
                }
            }
            other => other,
        })
    }

    fn parse_template_literal(&mut self) -> EvalResult<Expr> {
        self.pos += 1; // opening backtick
        let mut parts = Vec::new();
        let mut text = String::new();
        loop {
            match self.peek() {
                None => return error("unterminated template literal in template"),
                Some('`') => {
                    self.pos += 1;
                    break;
                }
                Some('\\') => {
                    self.pos += 1;
                    text.push(self.parse_escape()?);
                }
                Some('$') if self.peek_at(1) == Some('{') => {
                    if !text.is_empty() {
                        parts.push(TemplatePart::Text(std::mem::take(&mut text)));
                    }
                    self.pos += 2;
                    let expr = self.parse_expression()?;
                    self.expect_token("}")?;
                    parts.push(TemplatePart::Expr(expr));
                }
                Some(ch) => {
                    text.push(ch);
                    self.pos += 1;
                }
            }
        }
        if !text.is_empty() || parts.is_empty() {
            parts.push(TemplatePart::Text(text));
        }
        Ok(Expr::Template(parts))
    }
}

// ---- prompt dialog --------------------------------------------------------
//
// Bezel-first: `input::TextField` for the prompt answer (and the
// suggester filter), `popover::menu_row` for suggester options,
// `scroll::pane`, `stack`, Lucide glyphs — the same primitives and
// scrim+card frame as quick capture. Only the frame is built here.

use std::path::PathBuf;

/// What to do with the expanded template once every question is
/// answered. Captured when the template starts, so the dialog can
/// take as long as it likes without the target shifting underneath.
pub(crate) enum TemplateAction {
    /// Splice into `note` over the captured source range.
    Insert {
        note: usize,
        source: String,
        start: usize,
        end: usize,
        name: String,
    },
    /// Create and open a note at `path` (or an untitled in-memory
    /// note when `path` is `None`).
    Create {
        path: Option<PathBuf>,
        title: String,
    },
    /// Create/open a periodic note; on a template error the caller
    /// falls back to a plain heading instead of failing the daily
    /// note outright.
    Period { path: PathBuf, title: String },
}

/// A template run paused on a question, with its dialog state.
pub(crate) struct PendingTemplate {
    pub(crate) session: Session,
    pub(crate) action: TemplateAction,
    pub(crate) question: Question,
    /// Answer field (prompt) or filter field (suggester).
    pub(crate) field: Entity<TextField>,
    pub(crate) focus_next: bool,
    /// Template display name for the dialog header.
    pub(crate) template_name: String,
    /// Destination title and instant, for expanding core
    /// `{{title}}`/`{{date}}` variables after the dynamic blocks.
    pub(crate) title: String,
    pub(crate) now: NaiveDateTime,
}

impl PendingTemplate {
    /// Suggester options matching the filter field, as
    /// `(original index, label)` pairs.
    pub(crate) fn filtered_options(&self, cx: &gpui::App) -> Vec<(usize, String)> {
        let Question::Suggester { options, .. } = &self.question else {
            return Vec::new();
        };
        let filter = self.field.read(cx).content().to_lowercase();
        options
            .iter()
            .enumerate()
            .filter(|(_, option)| {
                filter.trim().is_empty() || option.to_lowercase().contains(filter.trim())
            })
            .map(|(index, option)| (index, option.clone()))
            .collect()
    }
}

pub(crate) fn render_prompt(
    app: &NotesApp,
    theme: &Theme,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    let Some(pending) = app.template_prompt() else {
        return gpui::div().into_any_element();
    };
    let hover = theme.element_hover;
    let (label, is_suggester) = match &pending.question {
        Question::Prompt { label, .. } => (label.clone(), false),
        Question::Suggester { label, .. } => (label.clone(), true),
    };

    let mut card = gpui::div()
        .id("template-prompt-card")
        .w(px(theme::layout::WIDTH_520))
        // Compact windows: never wider/taller than the window.
        .max_w_full()
        .max_h_full()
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
            stack::row()
                .items_center()
                .gap(px(theme::layout::space_8()))
                .child(
                    ui::icons::icon(glyph::Sparkles)
                        .size(crate::ui_tokens::icon_16())
                        .text_color(theme.accent),
                )
                .child(
                    gpui::div()
                        .flex_1()
                        .text_size(crate::ui_tokens::TEXT_HEADLINE)
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme.text)
                        .child(format!("Template: {}", pending.template_name)),
                )
                .child(
                    gpui::div()
                        .id("template-prompt-close")
                        .px(px(theme::layout::space_6()))
                        .py(px(theme::layout::space_4()))
                        .rounded(px(theme::corner::radius(6.0)))
                        .cursor_pointer()
                        .hover(move |style| style.bg(hover))
                        .on_click(cx.listener(|this, _, _, cx| this.abort_template_prompt(cx)))
                        .child(
                            ui::icons::icon(glyph::X)
                                .size(crate::ui_tokens::icon_14())
                                .text_color(theme.text_muted),
                        ),
                ),
        )
        .child(
            gpui::div()
                .text_size(crate::ui_tokens::TEXT_BODY)
                .text_color(theme.text)
                .child(label),
        )
        .child(pending.field.clone());

    if is_suggester {
        let options = pending.filtered_options(cx);
        let mut list = stack::column().gap(px(theme::layout::space_4()));
        if options.is_empty() {
            list = list.child(
                gpui::div()
                    .py(px(theme::layout::space_12()))
                    .text_size(crate::ui_tokens::TEXT_SMALL)
                    .text_color(theme.text_muted)
                    .child("No options match the filter."),
            );
        }
        for (index, option) in options {
            list = list.child(
                ui::popover::menu_row(theme, false, None)
                    .id(SharedString::from(format!("template-option-{index}")))
                    .w_full()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.choose_template_option(index, cx);
                    }))
                    .child(
                        gpui::div()
                            .flex_1()
                            .min_w_0()
                            .text_size(crate::ui_tokens::TEXT_BODY)
                            .text_color(theme.text)
                            .child(option),
                    ),
            );
        }
        card = card.child(
            scroll::pane("template-prompt-options", Axes::Vertical)
                .max_h(px(theme::layout::HEIGHT_260))
                .child(list),
        );
    }

    card = card
        .child(
            stack::row()
                .items_center()
                .gap(px(theme::layout::space_8()))
                .child(gpui::div().flex_1())
                .child(prompt_button(
                    theme,
                    "template-prompt-cancel",
                    "Cancel",
                    false,
                    cx.listener(|this, _, _, cx| this.cancel_template_prompt(cx)),
                ))
                .when(!is_suggester, |row| {
                    row.child(prompt_button(
                        theme,
                        "template-prompt-submit",
                        "Insert",
                        true,
                        cx.listener(|this, _, _, cx| this.submit_template_prompt(cx)),
                    ))
                }),
        )
        .child(
            gpui::div()
                .text_size(crate::ui_tokens::TEXT_LABEL)
                .text_color(theme.text_faint)
                .child(if is_suggester {
                    "Click an option to choose it · Cancel answers null · Esc abandons the template."
                } else {
                    "Enter to answer · Cancel answers null · Esc abandons the template."
                }),
        );

    gpui::div()
        .id("template-prompt-overlay")
        .absolute()
        .inset_0()
        .occlude()
        .flex()
        .items_center()
        .justify_center()
        .bg(theme.scrim())
        .on_mouse_down(
            gpui::MouseButton::Left,
            cx.listener(|this, _, _, cx| this.abort_template_prompt(cx)),
        )
        .on_scroll(cx.listener(|_, _, _, cx| cx.stop_propagation()))
        .child(card)
        .into_any_element()
}

fn prompt_button(
    theme: &Theme,
    id: &'static str,
    label: &'static str,
    primary: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let style = if primary {
        ButtonStyle::Prominent
    } else {
        ButtonStyle::Secondary
    };
    theme
        .button(label, style, None)
        .id(id)
        .on_click(on_click)
        .into_any_element()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use chrono::NaiveDate;

    fn context() -> TemplateContext {
        TemplateContext {
            title: "2026-12-21".to_string(),
            relative_path: "Daily/2026-12-21.md".to_string(),
            // 2026-12-21 is a Monday.
            now: NaiveDate::from_ymd_opt(2026, 12, 21)
                .unwrap()
                .and_hms_opt(15, 44, 9)
                .unwrap(),
            creation: Some(
                NaiveDate::from_ymd_opt(2026, 12, 20)
                    .unwrap()
                    .and_hms_opt(9, 5, 0)
                    .unwrap(),
            ),
            modified: None,
            frontmatter: vec![
                ("author".to_string(), Value::Str("MD".to_string())),
                ("rating".to_string(), Value::Num(4.0)),
                (
                    "aliases".to_string(),
                    Value::List(vec![Value::Str("today".to_string())]),
                ),
            ],
            tags: vec!["journal".to_string(), "work/deep".to_string()],
            content: "body".to_string(),
            selection: "picked".to_string(),
            allow_system_commands: false,
        }
    }

    fn expand(template: &str) -> Expanded {
        expand_with(template, context())
    }

    fn expand_with(template: &str, context: TemplateContext) -> Expanded {
        let mut session = Session::new(template.to_string(), context);
        match session.run().unwrap() {
            Step::Done(expanded) => expanded,
            Step::Ask(question) => panic!("unexpected question: {question:?}"),
        }
    }

    fn expand_err(template: &str) -> String {
        let mut session = Session::new(template.to_string(), context());
        session.run().unwrap_err()
    }

    #[test]
    fn file_and_date_surface() {
        let expanded = expand(
            "# <% tp.file.title %>\n<% tp.file.path %> in <% tp.file.folder %> (<% tp.file.name %>)\n\
             tags: <% tp.file.tags.join(\" \") %>\n\
             created <% tp.file.creation_date() %> / <% tp.file.creation_date(\"dddd\") %>\n\
             now <% tp.date.now() %> <% tp.date.now(\"HH:mm\") %> <% tp.file.now(\"YYYY\") %>\n\
             yesterday <% tp.date.yesterday() %> tomorrow <% tp.date.tomorrow(\"DD/MM\") %>\n\
             offset <% tp.date.now(\"YYYY-MM-DD\", 7) %> <% tp.date.now(\"YYYY-MM-DD\", \"-1\") %>\n\
             reference <% tp.date.now(\"YYYY-MM-DD\", 1, \"2026-01-31\") %>\n\
             weekday <% tp.date.weekday(\"YYYY-MM-DD\", 0) %> <% tp.date.weekday(\"YYYY-MM-DD\", 5) %>",
        );
        assert_eq!(
            expanded.text,
            "# 2026-12-21\nDaily/2026-12-21.md in Daily (2026-12-21.md)\n\
             tags: journal work/deep\n\
             created 2026-12-20 09:05 / Sunday\n\
             now 2026-12-21 15:44 2026\n\
             yesterday 2026-12-20 tomorrow 22/12\n\
             offset 2026-12-28 2026-12-20\n\
             reference 2026-02-01\n\
             weekday 2026-12-20 2026-12-25"
        );
    }

    #[test]
    fn frontmatter_and_missing_keys() {
        let expanded = expand(
            "<% tp.frontmatter.author %> <% tp.frontmatter[\"rating\"] + 1 %> \
             <% tp.frontmatter.aliases %> <% tp.frontmatter.missing ?? \"none\" %>",
        );
        assert_eq!(expanded.text, "MD 5 today none");
    }

    #[test]
    fn expressions_ternary_logic_and_methods() {
        let expanded = expand(
            "<% tp.file.title.startsWith(\"2026\") ? \"this year\" : \"other\" %> \
             <% \"a,b,c\".split(\",\").map(x => x.toUpperCase()).join(\"-\") %> \
             <% [1, 2, 3, 4].filter(n => n % 2 === 0).join(\"+\") %> \
             <% `hi ${tp.frontmatter.author}` %> \
             <% 1 + 2 * 3 %> <% \"n=\" + 42 %> <% !false && true %>",
        );
        assert_eq!(expanded.text, "this year A-B-C 2+4 hi MD 7 n=42 true");
    }

    #[test]
    fn short_circuit_never_prompts() {
        // The prompt sits in branches that do not run: no question.
        let expanded = expand(
            "<% false && tp.system.prompt(\"no\") %>|\
             <% true ? \"yes\" : tp.system.prompt(\"no\") %>|\
             <% \"kept\" || tp.system.prompt(\"no\") %>",
        );
        assert_eq!(expanded.text, "false|yes|kept");
    }

    #[test]
    fn cursor_placement_and_order() {
        let expanded = expand("ab<% tp.file.cursor() %>cd");
        assert_eq!(expanded.text, "abcd");
        assert_eq!(expanded.cursor, Some(2));
        // Smallest order wins regardless of position.
        let expanded = expand("a<% tp.file.cursor(2) %>b<% tp.file.cursor(1) %>c");
        assert_eq!(expanded.cursor, Some(2));
    }

    #[test]
    fn whitespace_trim_and_dynamic_blocks() {
        let expanded = expand("a  \n<%- tp.file.title -%>  \n b");
        assert_eq!(expanded.text, "a2026-12-21b");
        let expanded = expand("<%+ tp.date.now() %>");
        assert_eq!(expanded.text, "2026-12-21");
    }

    #[test]
    fn execution_block_safe_subset() {
        let expanded = expand(
            "<%*\nconst who = tp.frontmatter.author;\nlet total = 0;\n\
             for (const n of [1, 2, 3]) { total += n; }\n\
             if (total > 5) { tR += `Hello ${who}, total ${total}`; } else { tR += \"small\"; }\n%>\nDone.",
        );
        assert_eq!(expanded.text, "Hello MD, total 6\nDone.");
    }

    #[test]
    fn execution_block_rejects_host_access() {
        assert!(expand_err("<%* const fs = require(\"fs\"); %>").contains("unknown variable"));
        assert!(expand_err("<%* while (true) {} %>").contains("not supported"));
        assert!(expand_err("<% tp.user.script() %>").contains("not supported"));
        assert!(expand_err("<% tp.file.create_new(\"x\") %>").contains("not supported"));
        assert!(expand_err("<% tp.web.daily_quote() %>").contains("not supported"));
    }

    #[test]
    fn system_command_gated_off_by_default() {
        let message = expand_err("<% tp.system.command(\"echo hi\") %>");
        assert!(message.contains("disabled"), "{message}");
        let mut context = context();
        context.allow_system_commands = true;
        let expanded = expand_with("<% tp.system.command(\"printf hello\") %>", context);
        assert_eq!(expanded.text, "hello");
    }

    #[test]
    fn prompt_and_suggester_resume() {
        let mut session = Session::new(
            "Mood: <% await tp.system.prompt(\"How are you?\", \"fine\") %> / \
             <% tp.system.suggester([\"Low\", \"High\"], [\"low\", \"high\"], false, \"Energy\") %>"
                .to_string(),
            context(),
        );
        match session.run().unwrap() {
            Step::Ask(Question::Prompt { label, default }) => {
                assert_eq!(label, "How are you?");
                assert_eq!(default.as_deref(), Some("fine"));
            }
            other @ (Step::Done(_) | Step::Ask(_)) => panic!("expected prompt, got {other:?}"),
        }
        session.answer(Some(Value::Str("great".to_string())));
        match session.run().unwrap() {
            Step::Ask(Question::Suggester {
                label,
                options,
                values,
            }) => {
                assert_eq!(label, "Energy");
                assert_eq!(options, vec!["Low", "High"]);
                assert_eq!(values.len(), 2);
                session.answer(Some(values[1].clone()));
            }
            other @ (Step::Done(_) | Step::Ask(_)) => panic!("expected suggester, got {other:?}"),
        }
        match session.run().unwrap() {
            Step::Done(expanded) => assert_eq!(expanded.text, "Mood: great / high"),
            other => panic!("expected done, got {other:?}"),
        }
    }

    #[test]
    fn cancelled_prompt_is_null_unless_throw() {
        let mut session = Session::new(
            "<% tp.system.prompt(\"Name\") ?? \"anonymous\" %>".to_string(),
            context(),
        );
        assert!(matches!(session.run().unwrap(), Step::Ask(_)));
        session.answer(None);
        match session.run().unwrap() {
            Step::Done(expanded) => assert_eq!(expanded.text, "anonymous"),
            other => panic!("expected done, got {other:?}"),
        }

        let mut session = Session::new(
            "<% tp.system.prompt(\"Name\", \"\", true) %>".to_string(),
            context(),
        );
        assert!(matches!(session.run().unwrap(), Step::Ask(_)));
        session.answer(None);
        assert!(session.run().unwrap_err().contains("cancelled"));
    }

    #[test]
    fn unclosed_and_malformed_blocks_error() {
        assert!(expand_err("<% tp.file.title").contains("unclosed"));
        assert!(expand_err("<% tp.file. %>").contains("expected a name"));
        assert!(expand_err("<% nope %>").contains("unknown variable"));
        // A `%>` inside a string does not close the block early.
        assert_eq!(expand("<% \"a%>b\" %>").text, "a%>b");
    }

    #[test]
    fn selection_and_content() {
        let expanded = expand("<% tp.file.selection() %>/<% tp.file.content %>");
        assert_eq!(expanded.text, "picked/body");
    }
}
