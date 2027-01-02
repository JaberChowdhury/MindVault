//! Painting display math: the [`crate::math::Node`] tree as GPUI flex
//! boxes — a fraction is a column with a rule, a script is a raised box, a
//! matrix is rows of cells between delimiters. No canvas, no raster: the
//! glyphs are the document's own font at text/script sizes, so a formula
//! follows the theme, the zoom and the glass like any other text.
//!
//! Inline math does not come here: it flattens to typeset Unicode in the
//! text layout (`render::text`), because a line of prose has no box to
//! stack a fraction in. Display math gets the real layout.

use super::*;
use crate::math::{AccentMark, Align, AtomKind, Limits, MatrixEnv, Node};

/// Whether math paints typeset or as its source. Installed by the app from
/// Settings → Editor → Render math; on until told otherwise.
pub(crate) struct Rendering(pub bool);

impl gpui::Global for Rendering {}

pub(crate) fn set_rendering(cx: &mut App, on: bool) {
    cx.set_global(Rendering(on));
}

pub(crate) fn rendering(cx: &App) -> bool {
    cx.try_global::<Rendering>().is_none_or(|held| held.0)
}

/// The typeset formula, centred in its block. `size` is the body size;
/// display math stands a little larger, as KaTeX's display style does.
pub(super) fn display(node: &Node, size: f32, theme: &Theme) -> AnyElement {
    div()
        .flex()
        .flex_row()
        .justify_center()
        .w_full()
        .py(px(size * 0.45))
        .text_color(theme.text)
        .child(paint(node, size * 1.18, true, theme, theme.text))
        .into_any_element()
}

/// Rough height of a node in ems, for delimiter sizing and the column's
/// height guess. An estimate is enough for both: the measured height
/// replaces the guess, and a delimiter a size off still reads.
pub(super) fn height_ems(node: &Node) -> f32 {
    match node {
        Node::Row(items) => items.iter().map(height_ems).fold(1.0, f32::max),
        Node::Lines(lines) => lines.iter().map(height_ems).sum::<f32>() + 0.4 * lines.len() as f32,
        Node::Atom(_) | Node::Text { .. } | Node::Space(_) => 1.0,
        Node::Frac {
            numerator,
            denominator,
            ..
        } => (height_ems(numerator) + height_ems(denominator)) * 0.85 + 0.35,
        Node::Sqrt { body, .. } => height_ems(body) + 0.3,
        Node::Script {
            base,
            superscript,
            subscript,
            limits,
        } => {
            let scripts = superscript.is_some() as u8 + subscript.is_some() as u8;
            match limits {
                Limits::Above => height_ems(base) + 0.75 * scripts as f32,
                _ => height_ems(base).max(1.35),
            }
        }
        Node::Accent { body, .. } => height_ems(body) + 0.45,
        Node::Delimited { body, .. } => height_ems(body),
        Node::Matrix { rows, .. } => rows.len() as f32 * 1.45,
        Node::Boxed(body) | Node::Colored { body, .. } => height_ems(body) + 0.2,
    }
}

fn paint(node: &Node, size: f32, display: bool, theme: &Theme, color: Hsla) -> AnyElement {
    match node {
        Node::Row(items) => {
            let mut row = div().flex().flex_row().items_center();
            let mut previous: Option<&Node> = None;
            for item in items {
                if matches!(item, Node::Row(items) if items.is_empty()) {
                    continue;
                }
                let element = paint(item, size, display, theme, color);
                // Binary/relation operators breathe, unless unary (at the
                // start, or after another operator or an opening bracket).
                let unary = previous.is_none_or(|previous| match previous {
                    Node::Atom(atom) => {
                        matches!(atom.kind, AtomKind::Operator | AtomKind::Open)
                    }
                    _ => false,
                });
                let element = match item {
                    Node::Atom(atom) if atom.kind == AtomKind::Operator && !unary => {
                        div().px(px(size * 0.22)).child(element).into_any_element()
                    }
                    Node::Atom(atom) if atom.kind == AtomKind::Punct => {
                        div().pr(px(size * 0.18)).child(element).into_any_element()
                    }
                    _ => element,
                };
                row = row.child(element);
                previous = Some(item);
            }
            row.into_any_element()
        }
        Node::Lines(lines) => div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(size * 0.45))
            .children(
                lines
                    .iter()
                    .map(|line| paint(line, size, display, theme, color)),
            )
            .into_any_element(),
        Node::Atom(atom) => {
            let big = atom.kind == AtomKind::BigOperator;
            let glyph_size = if big && display {
                size * 1.55
            } else if big {
                size * 1.2
            } else {
                size
            };
            div()
                .flex_none()
                .text_size(px(glyph_size))
                .line_height(px(glyph_size * 1.18))
                .text_color(color)
                .when(atom.kind == AtomKind::Var, |el| el.italic())
                .when(atom.bold, |el| el.font_weight(FontWeight::BOLD))
                .child(SharedString::from(atom.text.clone()))
                .into_any_element()
        }
        Node::Text {
            text,
            bold,
            italic,
            mono,
        } => div()
            .flex_none()
            .text_size(px(size))
            .line_height(px(size * 1.18))
            .text_color(color)
            .when(*bold, |el| el.font_weight(FontWeight::BOLD))
            .when(*italic, |el| el.italic())
            .when(*mono, |el| el.font_family(theme.font_mono.clone()))
            .child(SharedString::from(text.clone()))
            .into_any_element(),
        Node::Space(ems) => {
            if *ems >= 0.0 {
                div().flex_none().w(px(size * ems)).into_any_element()
            } else {
                div()
                    .flex_none()
                    .w(px(theme::layout::WIDTH_0))
                    .ml(px(size * ems))
                    .into_any_element()
            }
        }
        Node::Frac {
            numerator,
            denominator,
            rule,
        } => {
            let inner = if display { size * 0.94 } else { size * 0.8 };
            div()
                .flex()
                .flex_col()
                .items_center()
                .flex_none()
                .px(px(size * 0.16))
                .child(paint(numerator, inner, false, theme, color))
                .when(*rule, |el| {
                    el.child(
                        div()
                            .w_full()
                            .h(px(theme::layout::HEIGHT_1))
                            .my(px(size * 0.14))
                            .bg(color),
                    )
                })
                .when(!*rule, |el| el.child(div().h(px(size * 0.22))))
                .child(paint(denominator, inner, false, theme, color))
                .into_any_element()
        }
        Node::Sqrt { index, body } => {
            let mut row = div().flex().flex_row().items_stretch().flex_none();
            if let Some(index) = index {
                row = row.child(div().flex().flex_col().justify_start().child(paint(
                    index,
                    size * 0.62,
                    false,
                    theme,
                    color,
                )));
            }
            row.child(
                div()
                    .flex()
                    .items_center()
                    .text_size(px(size * 1.12))
                    .line_height(px(size * 1.18))
                    .text_color(color)
                    .child("√"),
            )
            .child(
                div()
                    .border_t_1()
                    .border_color(color)
                    .px(px(size * 0.14))
                    .pt(px(size * 0.08))
                    .flex()
                    .items_center()
                    .child(paint(body, size, display, theme, color)),
            )
            .into_any_element()
        }
        Node::Script {
            base,
            superscript,
            subscript,
            limits,
        } => {
            let big =
                matches!(base.as_ref(), Node::Atom(atom) if atom.kind == AtomKind::BigOperator);
            let above = match limits {
                Limits::Above => true,
                Limits::Beside => false,
                Limits::Auto => display && big,
            };
            let script = size * 0.7;
            if above {
                let mut column = div().flex().flex_col().items_center().flex_none();
                if let Some(sup) = superscript {
                    column = column.child(paint(sup, script, false, theme, color));
                }
                column = column.child(paint(base, size, display, theme, color));
                if let Some(sub) = subscript {
                    column = column.child(paint(sub, script, false, theme, color));
                }
                return column.into_any_element();
            }
            let scripts = match (superscript, subscript) {
                (Some(sup), Some(sub)) => div()
                    .flex()
                    .flex_col()
                    .justify_between()
                    .h(px(size * 1.32))
                    .child(paint(sup, script, false, theme, color))
                    .child(paint(sub, script, false, theme, color))
                    .into_any_element(),
                (Some(sup), None) => div()
                    .flex()
                    .flex_col()
                    .justify_start()
                    .h(px(size * 1.18))
                    .child(paint(sup, script, false, theme, color))
                    .into_any_element(),
                (None, Some(sub)) => div()
                    .flex()
                    .flex_col()
                    .justify_end()
                    .h(px(size * 1.18))
                    .child(paint(sub, script, false, theme, color))
                    .into_any_element(),
                (None, None) => div().into_any_element(),
            };
            div()
                .flex()
                .flex_row()
                .items_center()
                .flex_none()
                .child(paint(base, size, display, theme, color))
                .child(div().pl(px(size * 0.04)).child(scripts))
                .into_any_element()
        }
        Node::Accent { mark, body, .. } => match mark {
            AccentMark::OverRule => div()
                .flex_none()
                .border_t_1()
                .border_color(color)
                .px(px(size * 0.08))
                .pt(px(size * 0.06))
                .child(paint(body, size, display, theme, color))
                .into_any_element(),
            AccentMark::UnderRule => div()
                .flex_none()
                .border_b_1()
                .border_color(color)
                .px(px(size * 0.08))
                .pb(px(size * 0.06))
                .child(paint(body, size, display, theme, color))
                .into_any_element(),
            AccentMark::Glyph(glyph) => {
                let under = *glyph == "⏟";
                let mark_el = div()
                    .text_size(px(size * 0.85))
                    .line_height(px(size * 0.7))
                    .text_color(color)
                    .child(SharedString::from(*glyph));
                let body_el = paint(body, size, display, theme, color);
                if under {
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .flex_none()
                        .child(body_el)
                        .child(mark_el)
                        .into_any_element()
                } else {
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .flex_none()
                        .child(mark_el)
                        .child(div().mt(px(-size * 0.18)).child(body_el))
                        .into_any_element()
                }
            }
        },
        Node::Delimited {
            left,
            right,
            body,
            scale,
        } => {
            let delim_size = size
                * scale
                * height_ems(body).clamp(1.0, 3.6).sqrt().max(1.0)
                * if height_ems(body) > 1.4 { 1.25 } else { 1.0 };
            let delim = |text: &String| {
                div()
                    .flex_none()
                    .text_size(px(delim_size))
                    .line_height(px(delim_size * 1.05))
                    .text_color(color)
                    .child(SharedString::from(text.clone()))
                    .into_any_element()
            };
            div()
                .flex()
                .flex_row()
                .items_center()
                .flex_none()
                .children(left.as_ref().map(delim))
                .child(paint(body, size, display, theme, color))
                .children(right.as_ref().map(delim))
                .into_any_element()
        }
        Node::Matrix { env, rows, aligns } => {
            let (left, right) = match env {
                MatrixEnv::Plain | MatrixEnv::Aligned | MatrixEnv::Array => (None, None),
                MatrixEnv::Paren => (Some("("), Some(")")),
                MatrixEnv::Bracket => (Some("["), Some("]")),
                MatrixEnv::Brace => (Some("{"), Some("}")),
                MatrixEnv::Bar => (Some("|"), Some("|")),
                MatrixEnv::DoubleBar => (Some("‖"), Some("‖")),
                MatrixEnv::Cases => (Some("{"), None),
            };
            let cell_size = if display { size * 0.94 } else { size * 0.85 };
            let delim_size = size * (rows.len() as f32).clamp(1.0, 4.0).sqrt() * 1.6;
            let delim = |text: &str| {
                div()
                    .flex_none()
                    .text_size(px(delim_size))
                    .line_height(px(delim_size * 1.05))
                    .text_color(color)
                    .child(SharedString::from(text.to_string()))
                    .into_any_element()
            };
            let align_of = |column: usize| match env {
                MatrixEnv::Cases => Align::Left,
                MatrixEnv::Aligned => {
                    if column.is_multiple_of(2) {
                        Align::Right
                    } else {
                        Align::Left
                    }
                }
                _ => aligns.get(column).copied().unwrap_or(Align::Center),
            };
            let body = div()
                .flex()
                .flex_col()
                .gap(px(size * 0.32))
                .px(px(size * 0.3))
                .children(rows.iter().map(|row| {
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(size
                            * if *env == MatrixEnv::Aligned {
                                0.35
                            } else {
                                0.95
                            }))
                        .children(row.iter().enumerate().map(|(column, cell)| {
                            let cell_el = div()
                                .flex()
                                .flex_row()
                                .child(paint(cell, cell_size, false, theme, color));
                            match align_of(column) {
                                Align::Left => cell_el.justify_start(),
                                Align::Center => cell_el.justify_center(),
                                Align::Right => cell_el.justify_end(),
                            }
                            .into_any_element()
                        }))
                        .into_any_element()
                }));
            div()
                .flex()
                .flex_row()
                .items_center()
                .flex_none()
                .children(left.map(delim))
                .child(body)
                .children(right.map(delim))
                .into_any_element()
        }
        Node::Boxed(body) => div()
            .flex_none()
            .border_1()
            .border_color(color)
            .px(px(size * 0.3))
            .py(px(size * 0.12))
            .child(paint(body, size, display, theme, color))
            .into_any_element(),
        Node::Colored { color: name, body } => paint(
            body,
            size,
            display,
            theme,
            resolve_color(name).unwrap_or(color),
        ),
    }
}

/// A `\color` name or `#hex` as a GPUI colour. The parser already refused
/// names outside its list; this is the same list, resolved.
fn resolve_color(name: &str) -> Option<Hsla> {
    if let Some(hex) = name.strip_prefix('#') {
        let value = u32::from_str_radix(hex, 16).ok()?;
        let (r, g, b) = match hex.len() {
            3 => (
                ((value >> 8) & 0xf) * 17,
                ((value >> 4) & 0xf) * 17,
                (value & 0xf) * 17,
            ),
            6 | 8 => ((value >> 16) & 0xff, (value >> 8) & 0xff, value & 0xff),
            _ => return None,
        };
        return Some(gpui::rgb((r << 16) | (g << 8) | b).into());
    }
    let rgb = match name {
        "red" => 0xff0000,
        "green" => 0x008000,
        "blue" => 0x0000ff,
        "black" => 0x000000,
        "white" => 0xffffff,
        "gray" | "grey" => 0x808080,
        "orange" => 0xffa500,
        "purple" => 0x800080,
        "brown" => 0xa52a2a,
        "pink" => 0xffc0cb,
        "yellow" => 0xffff00,
        "cyan" => 0x00ffff,
        "magenta" => 0xff00ff,
        "lime" => 0x00ff00,
        "olive" => 0x808000,
        "navy" => 0x000080,
        "teal" => 0x008080,
        "maroon" => 0x800000,
        "silver" => 0xc0c0c0,
        "gold" => 0xffd700,
        "violet" => 0xee82ee,
        "indigo" => 0x4b0082,
        "coral" => 0xff7f50,
        "salmon" => 0xfa8072,
        "khaki" => 0xf0e68c,
        "beige" => 0xf5f5dc,
        "ivory" => 0xfffff0,
        "turquoise" => 0x40e0d0,
        "tan" => 0xd2b48c,
        "skyblue" => 0x87ceeb,
        "lavender" => 0xe6e6fa,
        _ => return None,
    };
    Some(gpui::rgb(rgb).into())
}
