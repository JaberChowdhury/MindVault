//! `zenuml`: ZenUML sequence diagrams (the syntax Mermaid registers from
//! `@mermaid-js/mermaid-zenuml`), drawn in the same style as `sequence`:
//! a titled frame, typed participant boxes, dashed lifelines, activation
//! bars and hierarchically numbered messages (`1`, `1.1`, `1.2`, …).
//!
//! Supported: `title`, `@Actor`/`@Boundary`/`@Control`/`@Entity`/
//! `@Database`/`@Collections`/`@Queue` participants with `as` aliases,
//! `A->B.method(args) { … }` nested calls, implicit-sender calls inside a
//! block (`B.method()`), `A->B: label`, `return value`, self calls, and
//! `if`/`else`, `while`, `loop`, `opt`, `par`, `try`/`catch`/`finally`
//! fragments. `//` and `/* … */` comments are ignored.

use serde::Serialize;
use std::fmt::Write as _;

use super::{Diagram, Model, Render};
use crate::diagrams::common::db::Titles;
use crate::svg::builder::EscText;
use crate::svg::root::svg_document;
use crate::text::Style;
use crate::{Config, Ctx, Error, Host, ParseLimits, Rendered};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ParticipantKind {
    #[default]
    Participant,
    Actor,
    Boundary,
    Control,
    Entity,
    Database,
    Collections,
    Queue,
}

impl ParticipantKind {
    fn from_annotation(name: &str) -> Option<Self> {
        Some(match name.to_ascii_lowercase().as_str() {
            "actor" => Self::Actor,
            "boundary" => Self::Boundary,
            "control" => Self::Control,
            "entity" => Self::Entity,
            "database" => Self::Database,
            "collections" | "collection" => Self::Collections,
            "queue" => Self::Queue,
            "participant" => Self::Participant,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Participant {
    pub id: String,
    pub label: String,
    pub kind: ParticipantKind,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Event {
    Message {
        from: usize,
        to: usize,
        label: String,
        number: String,
        /// Index of the last event inside this call's block (itself if leaf).
        end: usize,
        returning: bool,
    },
    Fragment {
        label: String,
        depth: usize,
        end: usize,
    },
    Divider {
        label: String,
        depth: usize,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ZenUmlModel {
    #[serde(rename = "type")]
    pub kind: &'static str,
    #[serde(flatten)]
    pub titles: Titles,
    pub participants: Vec<Participant>,
    pub events: Vec<Event>,
}

pub struct ZenUml;

impl Diagram for ZenUml {
    fn parse(
        &self,
        source: &str,
        _config: &Config,
        title: Option<&str>,
        line_offset: usize,
        _limits: &ParseLimits,
    ) -> Result<Model, Error> {
        let mut model = parse(source, line_offset)?;
        if let Some(title) = title.filter(|t| !t.is_empty()) {
            model.titles.set_title(title);
        }
        Ok(Model::ZenUml(Box::new(model)))
    }
}

// ---------------------------------------------------------------- parser

enum Frame {
    Call { receiver: usize, event: usize },
    Fragment { event: usize },
}

struct Parser {
    participants: Vec<Participant>,
    events: Vec<Event>,
    stack: Vec<Frame>,
    counters: Vec<usize>,
    title: Option<String>,
}

impl Parser {
    fn participant(&mut self, id: &str) -> usize {
        if let Some(at) = self.participants.iter().position(|p| p.id == id) {
            return at;
        }
        self.participants.push(Participant {
            id: id.to_string(),
            label: id.to_string(),
            kind: ParticipantKind::Participant,
        });
        self.participants.len() - 1
    }

    fn declare(&mut self, kind: ParticipantKind, id: &str, label: &str) {
        let at = self.participant(id);
        self.participants[at].kind = kind;
        self.participants[at].label = label.to_string();
    }

    fn call_depth(&self) -> usize {
        self.stack
            .iter()
            .filter(|f| matches!(f, Frame::Call { .. }))
            .count()
    }

    fn sender(&self) -> Option<usize> {
        self.stack.iter().rev().find_map(|f| match f {
            Frame::Call { receiver, .. } => Some(*receiver),
            Frame::Fragment { .. } => None,
        })
    }

    fn number(&mut self) -> String {
        let level = self.call_depth();
        self.counters.truncate(level + 1);
        while self.counters.len() <= level {
            self.counters.push(0);
        }
        self.counters[level] += 1;
        self.counters
            .iter()
            .map(usize::to_string)
            .collect::<Vec<_>>()
            .join(".")
    }

    fn message(&mut self, from: usize, to: usize, label: String, returning: bool) -> usize {
        let number = self.number();
        self.events.push(Event::Message {
            from,
            to,
            label,
            number,
            end: self.events.len(),
            returning,
        });
        self.events.len() - 1
    }

    fn close_block(&mut self) {
        if let Some(frame) = self.stack.pop() {
            let event = match frame {
                Frame::Call { event, .. } | Frame::Fragment { event } => event,
            };
            let end = self.events.len().saturating_sub(1).max(event);
            match &mut self.events[event] {
                Event::Message { end: e, .. } | Event::Fragment { end: e, .. } => *e = end,
                Event::Divider { .. } => {}
            }
        }
    }
}

fn is_ident(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .next()
            .is_some_and(|c| c.is_alphabetic() || c == '_')
        && s.chars().all(|c| c.is_alphanumeric() || c == '_')
}

/// Strip `//` / `/* */` comments outside string literals.
fn strip_comments(src: &str) -> String {
    let mut out = String::with_capacity(src.len());
    let mut chars = src.chars().peekable();
    let mut in_str = false;
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                in_str = !in_str;
                out.push(c);
            }
            '/' if !in_str && chars.peek() == Some(&'/') => {
                for c in chars.by_ref() {
                    if c == '\n' {
                        out.push('\n');
                        break;
                    }
                }
            }
            '/' if !in_str && chars.peek() == Some(&'*') => {
                chars.next();
                let mut prev = '\0';
                for c in chars.by_ref() {
                    if c == '\n' {
                        out.push('\n');
                    }
                    if prev == '*' && c == '/' {
                        break;
                    }
                    prev = c;
                }
                out.push(' ');
            }
            _ => out.push(c),
        }
    }
    out
}

fn syntax(line: usize, text: &str) -> Error {
    let mut e = Error::syntax(format!("ZenUML: cannot parse line {}: {text}", line + 1));
    e.line = line + 1;
    e
}

pub fn parse(source: &str, line_offset: usize) -> Result<ZenUmlModel, Error> {
    let cleaned = strip_comments(source);
    let mut p = Parser {
        participants: Vec::new(),
        events: Vec::new(),
        stack: Vec::new(),
        counters: Vec::new(),
        title: None,
    };
    let mut seen_header = false;
    for (idx, raw) in cleaned.lines().enumerate() {
        let line_no = idx + line_offset;
        let mut line = raw.trim().trim_end_matches(';').trim().to_string();
        if line.is_empty() {
            continue;
        }
        if !seen_header {
            if line.eq_ignore_ascii_case("zenuml") {
                seen_header = true;
                continue;
            }
            return Err(syntax(line_no, &line));
        }
        // `} else {`, `} catch {` etc: close, then handle the rest.
        while let Some(rest) = line.strip_prefix('}') {
            p.close_block();
            line = rest.trim().to_string();
            if line.is_empty() {
                break;
            }
        }
        if line.is_empty() {
            continue;
        }
        let opens = line.ends_with('{');
        if opens {
            line = line.trim_end_matches('{').trim().to_string();
        }
        if let Some(rest) = strip_keyword(&line, "title") {
            p.title = Some(unquote(rest.trim()));
            continue;
        }
        if let Some(rest) = strip_keyword(&line, "accTitle") {
            let _ = rest;
            continue;
        }
        // Fragment openers / dividers.
        let frag = [
            "if", "while", "loop", "opt", "par", "try", "section", "group",
        ]
        .iter()
        .find_map(|kw| strip_keyword(&line, kw).map(|rest| (*kw, rest)));
        if let Some((kw, rest)) = frag {
            let cond = rest
                .trim()
                .trim_start_matches('(')
                .trim_end_matches(')')
                .trim();
            let label = if cond.is_empty() {
                kw.to_string()
            } else {
                format!("{kw} [{cond}]")
            };
            let depth = p.stack.len();
            p.events.push(Event::Fragment {
                label,
                depth,
                end: p.events.len(),
            });
            let event = p.events.len() - 1;
            if opens {
                p.stack.push(Frame::Fragment { event });
            }
            continue;
        }
        let divider = ["else if", "else", "catch", "finally", "and"]
            .iter()
            .find_map(|kw| strip_keyword(&line, kw).map(|rest| (*kw, rest)));
        if let Some((kw, rest)) = divider {
            let cond = rest
                .trim()
                .trim_start_matches('(')
                .trim_end_matches(')')
                .trim();
            let label = if cond.is_empty() {
                format!("[{kw}]")
            } else {
                format!("[{kw} {cond}]")
            };
            let depth = p.stack.len();
            p.events.push(Event::Divider { label, depth });
            if opens {
                // The divider's block belongs to the enclosing fragment:
                // push a fragment frame anchored at the divider so `}`
                // closes only this section.
                let event = p.events.len() - 1;
                p.stack.push(Frame::Fragment { event });
            }
            continue;
        }
        // Participant declaration: `@Actor Name`, `@Database DB as Database`,
        // `Name as Label`.
        if let Some(rest) = line.strip_prefix('@') {
            let mut parts = rest.splitn(2, char::is_whitespace);
            let (Some(kind_name), Some(tail)) = (parts.next(), parts.next()) else {
                return Err(syntax(line_no, &line));
            };
            let Some(kind) = ParticipantKind::from_annotation(kind_name) else {
                return Err(syntax(line_no, &line));
            };
            let (id, label) = split_alias(tail.trim());
            if !is_ident(id) {
                return Err(syntax(line_no, &line));
            }
            p.declare(kind, id, label);
            continue;
        }
        // return [value]
        if let Some(rest) = strip_keyword(&line, "return") {
            let Some(from) = p.sender() else {
                return Err(syntax(line_no, &line));
            };
            // Caller is the sender of the enclosing call.
            let to = enclosing_caller(&p).unwrap_or(from);
            let label = unquote(rest.trim());
            p.message(from, to, label, true);
            continue;
        }
        // Message: A->B.method(args) | A->B: label | B.method(args) | new B()
        if let Some(rest) = strip_keyword(&line, "new") {
            let id = rest.trim().trim_end_matches("()").trim();
            if !is_ident(id) {
                return Err(syntax(line_no, &line));
            }
            let to = p.participant(id);
            let from = p.sender().unwrap_or(to);
            let event = p.message(from, to, format!("new {id}()"), false);
            if opens {
                p.stack.push(Frame::Call {
                    receiver: to,
                    event,
                });
            }
            continue;
        }
        let (from_id, rest) = match line.split_once("->") {
            Some((a, b)) if is_ident(a.trim()) => (Some(a.trim().to_string()), b.trim()),
            _ => (None, line.as_str()),
        };
        let Some((to_id, label)) = split_target(rest) else {
            // Bare declaration `Name` or `Name as Label`.
            let (id, label) = split_alias(&line);
            if is_ident(id) && p.events.is_empty() {
                p.declare(ParticipantKind::Participant, id, label);
                continue;
            }
            return Err(syntax(line_no, &line));
        };
        let to = p.participant(to_id);
        let from = match &from_id {
            Some(id) => p.participant(id),
            None => p.sender().unwrap_or(to),
        };
        let event = p.message(from, to, label, false);
        if opens {
            p.stack.push(Frame::Call {
                receiver: to,
                event,
            });
        }
    }
    while !p.stack.is_empty() {
        p.close_block();
    }
    if p.participants.is_empty() {
        return Err(Error::semantic("ZenUML: no participants"));
    }
    let mut titles = Titles::default();
    if let Some(title) = p.title {
        titles.set_title(&title);
    }
    Ok(ZenUmlModel {
        kind: "zenuml",
        titles,
        participants: p.participants,
        events: p.events,
    })
}

fn enclosing_caller(p: &Parser) -> Option<usize> {
    let mut calls = p.stack.iter().rev().filter_map(|f| match f {
        Frame::Call { event, .. } => Some(*event),
        Frame::Fragment { .. } => None,
    });
    let current = calls.next()?;
    match &p.events[current] {
        Event::Message { from, .. } => Some(*from),
        _ => None,
    }
}

fn strip_keyword<'a>(line: &'a str, kw: &str) -> Option<&'a str> {
    let rest = line.strip_prefix(kw)?;
    if rest.is_empty() || rest.starts_with(char::is_whitespace) || rest.starts_with('(') {
        Some(rest)
    } else {
        None
    }
}

fn split_alias(s: &str) -> (&str, &str) {
    match s.split_once(" as ") {
        Some((id, label)) => (id.trim(), label.trim()),
        None => (s.trim(), s.trim()),
    }
}

fn unquote(s: &str) -> String {
    let s = s.trim();
    s.strip_prefix('"')
        .and_then(|t| t.strip_suffix('"'))
        .unwrap_or(s)
        .to_string()
}

/// `B.method(args)` -> (B, "method(args)"); `B: label` -> (B, label);
/// `B` alone -> None (a declaration).
fn split_target(rest: &str) -> Option<(&str, String)> {
    if let Some((id, label)) = rest.split_once(':') {
        let id = id.trim();
        if is_ident(id) {
            return Some((id, label.trim().to_string()));
        }
    }
    let (id, tail) = rest.split_once('.')?;
    let id = id.trim();
    if is_ident(id) && !tail.trim().is_empty() {
        return Some((id, tail.trim().to_string()));
    }
    None
}

// ---------------------------------------------------------------- render

const ROW: f64 = 46.0;
const HEAD: f64 = 44.0;

impl Render for ZenUmlModel {
    fn render(&self, _config: &Config, ctx: &Ctx<'_, impl Host>) -> Result<Rendered, Error> {
        let size = ctx.options.font_size;
        let pad = ctx.options.padding.unwrap_or(16.0);
        let title = self.titles.title.as_deref().unwrap_or("");
        let title_h = if title.is_empty() { 0.0 } else { 38.0 };

        // Column centres from participant label widths.
        let mut widths: Vec<f64> = self
            .participants
            .iter()
            .map(|p| (ctx.host.width(&p.label, size, Style::BOLD) + 64.0).max(150.0))
            .collect();
        // Widen columns so message labels fit between neighbours.
        for event in &self.events {
            if let Event::Message {
                from, to, label, ..
            } = event
            {
                if from != to {
                    let need = ctx.host.width(label, size, 0) + 70.0;
                    let span = widths[*from.min(to)..=*from.max(to)].iter().sum::<f64>();
                    if span < need {
                        let extra = (need - span) / 2.0;
                        widths[*from] += extra;
                        widths[*to] += extra;
                    }
                }
            }
        }
        let mut centres = Vec::with_capacity(widths.len());
        let mut x = pad;
        for w in &widths {
            centres.push(x + w / 2.0);
            x += w;
        }
        let width = x + pad;
        let head_y = pad + title_h;
        let rows_y = head_y + HEAD + 18.0;
        let height = rows_y + self.events.len() as f64 * ROW + pad;
        let row_y = |i: usize| rows_y + i as f64 * ROW + ROW / 2.0;

        let mut s = String::new();
        // Frame + title header.
        let _ = write!(
            s,
            "<rect x=\"{:.1}\" y=\"{:.1}\" width=\"{:.1}\" height=\"{:.1}\" rx=\"var(--bezel-radius,4px)\" fill=\"var(--_bg)\" stroke=\"var(--_b)\"/>",
            pad / 2.0,
            pad / 2.0,
            width - pad,
            height - pad
        );
        if !title.is_empty() {
            let _ = write!(
                s,
                "<text x=\"{:.1}\" y=\"{:.1}\" fill=\"var(--_c)\" font-weight=\"var(--_tw)\">{}</text><line x1=\"{:.1}\" y1=\"{:.1}\" x2=\"{:.1}\" y2=\"{:.1}\" stroke=\"var(--_b)\"/>",
                pad,
                pad + 24.0,
                EscText(title),
                pad / 2.0,
                pad / 2.0 + title_h,
                width - pad / 2.0,
                pad / 2.0 + title_h
            );
        }
        // Lifelines.
        for c in &centres {
            let _ = write!(
                s,
                "<line x1=\"{c:.1}\" y1=\"{:.1}\" x2=\"{c:.1}\" y2=\"{:.1}\" stroke=\"var(--_b)\" stroke-dasharray=\"4 4\"/>",
                head_y + HEAD,
                height - pad
            );
        }
        // Fragment boxes (behind messages).
        for (i, event) in self.events.iter().enumerate() {
            if let Event::Fragment { label, depth, end } = event {
                let inset = pad * 0.75 + *depth as f64 * 10.0;
                let top = row_y(i) - ROW / 2.0 + 4.0;
                let bottom = row_y(*end) + ROW / 2.0 - 4.0;
                let _ = write!(
                    s,
                    "<rect x=\"{inset:.1}\" y=\"{top:.1}\" width=\"{:.1}\" height=\"{:.1}\" fill=\"none\" stroke=\"var(--_b)\"/><path d=\"M{inset:.1} {top:.1} h{:.1} l-8 14 h-{:.1} z\" fill=\"var(--_a)\" stroke=\"var(--_b)\"/><text x=\"{:.1}\" y=\"{:.1}\" font-size=\"{:.1}\">{}</text>",
                    width - 2.0 * inset,
                    bottom - top,
                    ctx.host.width(label, size * 0.8, Style::BOLD) + 20.0,
                    ctx.host.width(label, size * 0.8, Style::BOLD) + 12.0,
                    inset + 6.0,
                    top + 11.0,
                    size * 0.8,
                    EscText(label)
                );
            }
            if let Event::Divider { label, depth } = event {
                let inset = pad * 0.75 + depth.saturating_sub(1) as f64 * 10.0;
                let y = row_y(i);
                let _ = write!(
                    s,
                    "<line x1=\"{inset:.1}\" y1=\"{y:.1}\" x2=\"{:.1}\" y2=\"{y:.1}\" stroke=\"var(--_b)\" stroke-dasharray=\"5 4\"/><text x=\"{:.1}\" y=\"{:.1}\" font-size=\"{:.1}\" fill=\"var(--_m)\">{}</text>",
                    width - inset,
                    inset + 6.0,
                    y - 4.0,
                    size * 0.8,
                    EscText(label)
                );
            }
        }
        // Activation bars.
        let mut active: Vec<(usize, usize, usize)> = Vec::new(); // (participant, start, end)
        for (i, event) in self.events.iter().enumerate() {
            if let Event::Message {
                to, end, returning, ..
            } = event
            {
                if !returning {
                    active.push((*to, i, *end));
                }
            }
        }
        for (n, (who, start, end)) in active.iter().enumerate() {
            let depth = active[..n]
                .iter()
                .filter(|(w, s0, e0)| w == who && s0 <= start && end <= e0)
                .count();
            let cx = centres[*who] - 5.0 + depth as f64 * 5.0;
            let top = row_y(*start);
            let bottom = if end > start {
                row_y(*end) + 12.0
            } else {
                top + 16.0
            };
            let _ = write!(
                s,
                "<rect x=\"{cx:.1}\" y=\"{top:.1}\" width=\"10\" height=\"{:.1}\" fill=\"var(--_a)\" stroke=\"var(--_b)\"/>",
                (bottom - top).max(8.0)
            );
        }
        // Messages.
        for (i, event) in self.events.iter().enumerate() {
            let Event::Message {
                from,
                to,
                label,
                number,
                returning,
                ..
            } = event
            else {
                continue;
            };
            let y = row_y(i);
            let (x1, x2) = (centres[*from], centres[*to]);
            let dash = if *returning {
                " stroke-dasharray=\"5 4\""
            } else {
                ""
            };
            if from == to {
                let _ = write!(
                    s,
                    "<path d=\"M{x1:.1} {y:.1} h44 v18 h-38\" fill=\"none\" stroke=\"var(--_l)\"{dash}/><path d=\"M{:.1} {:.1} l7 -3.5 v7 z\" fill=\"var(--_l)\"/><text x=\"{:.1}\" y=\"{:.1}\">{}</text>",
                    x1 + 6.0,
                    y + 18.0,
                    x1 + 52.0,
                    y + 12.0,
                    EscText(label)
                );
            } else {
                let dir = if x2 > x1 { 1.0 } else { -1.0 };
                let tip = x2 - dir * 6.0;
                let _ = write!(
                    s,
                    "<line x1=\"{x1:.1}\" y1=\"{y:.1}\" x2=\"{tip:.1}\" y2=\"{y:.1}\" stroke=\"var(--_l)\"{dash}/><path d=\"M{tip:.1} {y:.1} l{:.1} -3.5 v7 z\" fill=\"var(--_l)\"/><text x=\"{:.1}\" y=\"{:.1}\" text-anchor=\"middle\">{}</text>",
                    -dir * 8.0,
                    (x1 + x2) / 2.0,
                    y - 7.0,
                    EscText(label)
                );
            }
            // Number badge at the sender end.
            let bx = if from == to {
                x1 - 14.0
            } else {
                x1 + if x2 > x1 { 12.0 } else { -12.0 }
            };
            let bw = ctx.host.width(number, size * 0.75, Style::BOLD) + 10.0;
            let _ = write!(
                s,
                "<rect x=\"{:.1}\" y=\"{:.1}\" width=\"{bw:.1}\" height=\"{:.1}\" rx=\"{:.1}\" fill=\"var(--_a)\"/><text x=\"{bx:.1}\" y=\"{:.1}\" text-anchor=\"middle\" font-size=\"{:.1}\" font-weight=\"var(--_w)\">{}</text>",
                bx - bw / 2.0,
                y - size * 0.55,
                size * 1.1,
                size * 0.55,
                y + size * 0.28,
                size * 0.75,
                EscText(number)
            );
        }
        // Participant boxes on top.
        for (p, (c, w)) in self.participants.iter().zip(centres.iter().zip(&widths)) {
            let bw = (w - 18.0).min(ctx.host.width(&p.label, size, Style::BOLD) + 58.0);
            let bx = c - bw / 2.0;
            let _ = write!(
                s,
                "<rect x=\"{bx:.1}\" y=\"{head_y:.1}\" width=\"{bw:.1}\" height=\"{HEAD:.1}\" rx=\"var(--bezel-radius,4px)\" fill=\"var(--_s)\" stroke=\"var(--_b)\"/>"
            );
            s.push_str(&kind_icon(p.kind, bx + 16.0, head_y + HEAD / 2.0));
            let _ = write!(
                s,
                "<text x=\"{:.1}\" y=\"{:.1}\" text-anchor=\"middle\" font-weight=\"var(--_w)\">{}</text>",
                c + 10.0,
                head_y + HEAD / 2.0 + size * 0.35,
                EscText(&p.label)
            );
        }
        Ok(Rendered {
            svg: svg_document(
                "zenuml",
                width,
                height,
                size,
                ctx,
                self.titles.accessible(),
                &s,
            ),
            width,
            height,
            links: Vec::new(),
        })
    }
}

/// The stereotype glyph inside a participant box, centred at (x, y).
fn kind_icon(kind: ParticipantKind, x: f64, y: f64) -> String {
    let stroke = "fill=\"none\" stroke=\"var(--_l)\" stroke-width=\"1.4\"";
    match kind {
        ParticipantKind::Participant => String::new(),
        ParticipantKind::Actor => format!(
            "<g {stroke}><circle cx=\"{x:.1}\" cy=\"{:.1}\" r=\"4\"/><path d=\"M{x:.1} {:.1} v9 M{:.1} {:.1} h14 M{x:.1} {:.1} l-5 8 M{x:.1} {:.1} l5 8\"/></g>",
            y - 10.0,
            y - 6.0,
            x - 7.0,
            y - 1.0,
            y + 3.0,
            y + 3.0
        ),
        ParticipantKind::Boundary => format!(
            "<g {stroke}><path d=\"M{:.1} {:.1} v16 M{:.1} {y:.1} h7\"/><circle cx=\"{:.1}\" cy=\"{y:.1}\" r=\"7\"/></g>",
            x - 9.0,
            y - 8.0,
            x - 9.0,
            x + 5.0
        ),
        ParticipantKind::Control => format!(
            "<g {stroke}><circle cx=\"{x:.1}\" cy=\"{y:.1}\" r=\"8\"/><path d=\"M{x:.1} {:.1} l5 -4 M{:.1} {:.1} h4 v4\"/></g>",
            y - 8.0,
            x + 1.0,
            y - 12.0
        ),
        ParticipantKind::Entity => format!(
            "<g {stroke}><circle cx=\"{x:.1}\" cy=\"{:.1}\" r=\"7\"/><path d=\"M{:.1} {:.1} h16\"/></g>",
            y - 2.0,
            x - 8.0,
            y + 8.0
        ),
        ParticipantKind::Database => format!(
            "<g {stroke}><ellipse cx=\"{x:.1}\" cy=\"{:.1}\" rx=\"8\" ry=\"3.5\"/><path d=\"M{:.1} {:.1} v11 a8 3.5 0 0 0 16 0 v-11\"/></g>",
            y - 7.0,
            x - 8.0,
            y - 7.0
        ),
        ParticipantKind::Collections => format!(
            "<g {stroke}><rect x=\"{:.1}\" y=\"{:.1}\" width=\"14\" height=\"14\"/><path d=\"M{:.1} {:.1} h14 v14\"/></g>",
            x - 9.0,
            y - 5.0,
            x - 5.0,
            y - 9.0
        ),
        ParticipantKind::Queue => format!(
            "<g {stroke}><ellipse cx=\"{:.1}\" cy=\"{y:.1}\" rx=\"3.5\" ry=\"8\"/><path d=\"M{:.1} {:.1} h11 a3.5 8 0 0 1 0 16 h-11\"/></g>",
            x - 7.0,
            x - 7.0,
            y - 8.0
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Metrics, Options};

    const SHOWCASE: &str = "zenuml\n    title Order Service\n    @Actor Customer\n    @Boundary OrderController\n    @Database OrderDB\n    Customer->OrderController.createOrder() {\n        OrderController->OrderDB.save()\n        return \"Order Created\"\n    }\n";

    #[test]
    fn parses_showcase() {
        let m = parse(SHOWCASE, 0).expect("parse");
        assert_eq!(m.titles.title.as_deref(), Some("Order Service"));
        assert_eq!(m.participants.len(), 3);
        assert_eq!(m.participants[0].kind, ParticipantKind::Actor);
        assert_eq!(m.participants[2].kind, ParticipantKind::Database);
        let numbers: Vec<&str> = m
            .events
            .iter()
            .filter_map(|e| match e {
                Event::Message { number, .. } => Some(number.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(numbers, ["1", "1.1", "1.2"]);
    }

    #[test]
    fn renders_svg() {
        let d = crate::render(SHOWCASE, &Options::default(), &Metrics).expect("render");
        assert_eq!(d.kind, crate::Kind::ZenUml);
        for needle in [
            "Order Service",
            "Customer",
            "createOrder()",
            "save()",
            "Order Created",
            "1.1",
        ] {
            assert!(d.svg.contains(needle), "missing {needle}");
        }
        assert!(d.width > 300.0 && d.height > 150.0);
    }

    #[test]
    fn fragments_aliases_and_implicit_sender() {
        let src = "zenuml\n@Database DB as Database\nUser->Api.fetch() {\n if (cached) {\n  Api->DB.query()\n } else {\n  DB.warm()\n }\n return ok\n}\n";
        let m = parse(src, 0).expect("parse");
        assert_eq!(m.participants[0].label, "Database");
        assert!(matches!(m.events[1], Event::Fragment { .. }));
        assert!(m.events.iter().any(|e| matches!(e, Event::Divider { .. })));
        let d = crate::render(src, &Options::default(), &Metrics).expect("render");
        assert!(d.svg.contains("if [cached]"));
    }

    #[test]
    fn rejects_garbage() {
        assert!(parse("zenuml\n???\n", 0).is_err());
        assert!(crate::detect_type("zenuml\nA->B.hi()\n").is_some());
    }
}
