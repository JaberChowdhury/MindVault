//! Inline text: flattening to runs, painting, carets and selection rects.

use super::*;
use crate::bidi::{Direction, contains_rtl, paragraph_direction};
use ui::{hover_card::HoverCard, input::overdraw::Layers};

/// Inline content flattened for shaping: one string, its runs, and the ranges
/// that need painting underneath (link clicks, inline-code washes, mentions).
///
/// [`Self::text`] is the [`Text`] with every mention replaced by what it shows,
/// so every range here is in its offsets; [`Self::shown`] maps the two.
pub struct Flat {
    pub text: SharedString,
    pub runs: Vec<TextRun>,
    pub links: Vec<(Range<usize>, String)>,
    pub code: Vec<Range<usize>>,
    /// Each run of a [`crate::MarkPaint::background`], painted over the
    /// selection.
    pub washes: Vec<(Range<usize>, Hsla)>,
    pub mentions: Vec<Mention>,
    pub shown: Shown,
}

/// A mention as it is shown: a favicon slot, then its label and title.
#[derive(Clone, Debug)]
pub struct Mention {
    pub url: String,
    /// Everything it shows, the favicon slot included.
    pub range: Range<usize>,
    /// The favicon slot: one em space.
    pub icon: Range<usize>,
    pub favicon: Option<SharedString>,
    /// The app's mark, painted in the slot instead of a favicon.
    pub glyph: Option<ui::icons::Icon>,
    /// What stands in the slot while no favicon has loaded.
    pub initial: SharedString,
}

pub use ui::input::Shown;

/// What stands in a mention's favicon slot. An em space is as wide as the
/// type is tall.
const ICON_SLOT: &str = "\u{2003}";

/// The rows a layer under the text is painted in: [`range_rects`] padded by
/// `pad_x` and inset by `inset_y`, corners rounded by `radius`.
#[derive(Clone, Copy, Debug)]
struct Rows {
    radius: f32,
    pad_x: f32,
    inset_y: f32,
}

impl Rows {
    /// A mark's background.
    const FLUSH: Self = Self {
        radius: 0.0,
        pad_x: 0.0,
        inset_y: 0.0,
    };
    /// A selection or an annotation.
    const ROUNDED: Self = Self {
        radius: 2.0,
        pad_x: 0.0,
        inset_y: 0.0,
    };
    /// Inline code.
    const CODE: Self = Self {
        radius: INLINE_CODE_RADIUS,
        pad_x: INLINE_CODE_PAD_X,
        inset_y: INLINE_CODE_INSET_Y,
    };
}

/// How inline math paints in this text: typeset, or its source where the
/// caret/selection is (the reveal), or its source everywhere when the app
/// has rendering off.
#[derive(Clone, Default)]
pub(super) struct InlineMath {
    pub rendering: bool,
    /// The caret (a point) or selection in this text, if it reaches here.
    pub reveal: Option<Range<usize>>,
}

impl InlineMath {
    pub(super) fn of(overlay: &Overlay, len: usize, cx: &App) -> Self {
        Self {
            rendering: super::math::rendering(cx),
            reveal: overlay
                .selected(len)
                .or_else(|| overlay.caret().map(|at| at..at)),
        }
    }
}

/// Marks are ranges, gpui wants consecutive runs — so cut the text at every
/// mark boundary and ask which marks cover each piece.
pub fn flatten(text: &Text, base_weight: FontWeight, theme: &Theme) -> Flat {
    flatten_with_math(
        text,
        base_weight,
        theme,
        false,
        |_| None,
        |_| None,
        InlineMath {
            rendering: true,
            reveal: None,
        },
    )
}

/// [`flatten_with`] with Obsidian comments revealed — where the caret
/// is, a comment shows dimmed so it can be edited; everywhere else it
/// is hidden, which is the whole point of writing one.
pub fn flatten_revealing(
    text: &Text,
    base_weight: FontWeight,
    theme: &Theme,
    reveal_comments: bool,
    paint: impl Fn(&str) -> Option<crate::MarkPaint>,
    preview: impl Fn(&str) -> Option<preview::Preview>,
) -> Flat {
    flatten_with_math(
        text,
        base_weight,
        theme,
        reveal_comments,
        paint,
        preview,
        InlineMath {
            rendering: true,
            reveal: None,
        },
    )
}

/// [`flatten`] with the app's own marks painted — see [`crate::MarkPaint`] —
/// and each mention described by `preview`. A name the app does not paint
/// reads as the text it wraps. Math typesets; the editor's own flattening
/// goes through [`flatten_with_math`] for the reveal.
pub fn flatten_with(
    text: &Text,
    base_weight: FontWeight,
    theme: &Theme,
    paint: impl Fn(&str) -> Option<crate::MarkPaint>,
    preview: impl Fn(&str) -> Option<preview::Preview>,
) -> Flat {
    flatten_with_math(
        text,
        base_weight,
        theme,
        false,
        paint,
        preview,
        InlineMath {
            rendering: true,
            reveal: None,
        },
    )
}

pub(super) fn flatten_with_math(
    text: &Text,
    base_weight: FontWeight,
    theme: &Theme,
    reveal_comments: bool,
    paint: impl Fn(&str) -> Option<crate::MarkPaint>,
    preview: impl Fn(&str) -> Option<preview::Preview>,
    math: InlineMath,
) -> Flat {
    let mut cuts: Vec<usize> = text
        .marks
        .iter()
        .flat_map(|span| [span.range.start, span.range.end])
        .chain([0, text.text.len()])
        .filter(|cut| *cut <= text.text.len())
        .collect();
    cuts.sort_unstable();
    cuts.dedup();

    // Atoms in order — mentions and math, whose shown text is not their
    // own; one overlapping an earlier one is text. An empty formula has
    // no segment to stand in, so it is kept apart and emitted at its
    // position between segments.
    enum Atom<'a> {
        Mention(&'a str),
        Math { display: bool },
    }
    let mut atoms: Vec<(Range<usize>, Atom)> = text
        .marks
        .iter()
        .filter_map(|span| match &span.mark {
            Mark::Mention { url, .. } if !span.range.is_empty() => {
                Some((span.range.clone(), Atom::Mention(url.as_str())))
            }
            Mark::Math { display } if !span.range.is_empty() => {
                Some((span.range.clone(), Atom::Math { display: *display }))
            }
            _ => None,
        })
        .collect();
    atoms.sort_by_key(|(range, _)| range.start);
    atoms.dedup_by(|later, earlier| later.0.start < earlier.0.end);
    let empty_math: Vec<Range<usize>> = text
        .marks
        .iter()
        .filter(|span| matches!(span.mark, Mark::Math { .. }) && span.range.is_empty())
        .map(|span| span.range.clone())
        .collect();
    let mut empty_at = 0usize;

    let mut shown = String::with_capacity(text.text.len());
    let mut runs = Vec::new();
    let mut links: Vec<(Range<usize>, String)> = Vec::new();
    let mut code: Vec<Range<usize>> = Vec::new();
    let mut washes: Vec<(Range<usize>, Hsla)> = Vec::new();
    let mut mentions: Vec<Mention> = Vec::new();
    let mut map: Vec<(Range<usize>, Range<usize>)> = Vec::new();

    for pair in cuts.windows(2) {
        let (start, end) = (pair[0], pair[1]);
        // A hidden comment paints nothing and takes no room; the shown
        // map still knows where it sits, so a caret beside it lands
        // where the reader expects.
        if !reveal_comments
            && text.marks.iter().any(|span| {
                span.mark == Mark::Comment && span.range.start <= start && end <= span.range.end
            })
        {
            map.push((start..end, shown.len()..shown.len()));
            continue;
        }
        while empty_at < empty_math.len() && empty_math[empty_at].start <= start {
            let range = empty_math[empty_at].clone();
            empty_at += 1;
            let mut face = font(theme.font_body.clone());
            face.weight = base_weight;
            push_math(
                &mut shown, &mut runs, &mut code, &mut map, "", &range, true, &math, face, theme,
            );
        }
        let atom = atoms
            .iter()
            .find(|(range, _)| range.start <= start && end <= range.end);
        if atom.is_some_and(|(range, _)| range.start != start) {
            continue;
        }
        let covering = text
            .marks
            .iter()
            .filter(|span| span.range.start <= start && span.range.end >= end);

        let (mut bold, mut italic, mut mono, mut strike) = (false, false, false, false);
        let (mut underline_mark, mut comment) = (false, false);
        let mut script: Option<bool> = None; // Some(true) sub, Some(false) sup
        let mut link = None;
        let mut wikilink = false;
        let mut footnote = false;
        // The app's own marks, merged in the order they cover this run: the
        // last one to say something about a field is the one that says it.
        let mut custom = crate::MarkPaint::default();
        for span in covering {
            match &span.mark {
                Mark::Bold => bold = true,
                Mark::Italic => italic = true,
                Mark::Strike => strike = true,
                Mark::Code => mono = true,
                Mark::Underline => underline_mark = true,
                Mark::Subscript => script = Some(true),
                Mark::Superscript => script = Some(false),
                Mark::Kbd => mono = true,
                Mark::Comment => comment = true,
                Mark::Html(_) => {}
                Mark::Mention { .. } => {}
                Mark::Link(target) | Mark::Image(target) => link = Some(target.url.clone()),
                Mark::Math { .. } => {}
                // The click travels as a `wikilink:` URL — see
                // [`crate::Wikilink::to_url`]. Resolving it is the app's.
                Mark::Wikilink(target) => {
                    link = Some(target.to_url());
                    wikilink = true;
                }
                // A footnote reference jumps within the document, the way
                // a `#fragment` link does; the click travels as a
                // `footnote:` URL for `follow` to resolve against the
                // definitions the document holds.
                Mark::FootnoteRef(label) => {
                    link = Some(crate::doc::footnote_url(label));
                    footnote = true;
                }
                Mark::Custom(name) => {
                    let Some(painted) = paint(name) else { continue };
                    custom.color = painted.color.or(custom.color);
                    custom.background = painted.background.or(custom.background);
                    custom.weight = painted.weight.or(custom.weight);
                    custom.italic |= painted.italic;
                    custom.underline |= painted.underline;
                    custom.strikethrough |= painted.strikethrough;
                }
            }
        }
        let (italic, strike) = (italic || custom.italic, strike || custom.strikethrough);

        let mut face = font(if mono && atom.is_none() {
            theme.font_mono.clone()
        } else {
            theme.font_body.clone()
        });
        face.weight = if bold && base_weight.0 < FontWeight::SEMIBOLD.0 {
            FontWeight::SEMIBOLD
        } else {
            custom.weight.unwrap_or(base_weight)
        };
        face.style = if italic {
            FontStyle::Italic
        } else {
            FontStyle::Normal
        };
        let underline = UnderlineStyle {
            color: Some(theme.text_muted),
            thickness: px(theme::layout::LENGTH_1),
            wavy: false,
        };

        if let Some((range, Atom::Math { display })) = atom {
            push_math(
                &mut shown,
                &mut runs,
                &mut code,
                &mut map,
                &text.text[range.clone()],
                range,
                *display,
                &math,
                face,
                theme,
            );
            continue;
        }
        if let Some((range, Atom::Mention(url))) = atom {
            let described = preview(url).unwrap_or_default();
            let host = preview::host(url);
            let own = &text.text[range.clone()];
            let title: SharedString = match &described.title {
                Some(title) => title.clone(),
                None if own != *url => own.to_string().into(),
                None => host.to_string().into(),
            };
            let from = shown.len();
            let mut run = |shown: &mut String,
                           piece: &str,
                           color: Hsla,
                           underline: Option<UnderlineStyle>| {
                shown.push_str(piece);
                runs.push(TextRun {
                    len: piece.len(),
                    font: face.clone(),
                    color,
                    background_color: None,
                    underline,
                    strikethrough: None,
                });
            };
            run(&mut shown, ICON_SLOT, gpui::transparent_black(), None);
            run(&mut shown, " ", theme.text, None);
            run(&mut shown, &title, theme.text, Some(underline));
            let to = shown.len();
            links.push((from..to, url.to_string()));
            mentions.push(Mention {
                url: url.to_string(),
                range: from..to,
                icon: from..from + ICON_SLOT.len(),
                favicon: described.icon,
                glyph: described.glyph,
                initial: host
                    .chars()
                    .next()
                    .unwrap_or('?')
                    .to_uppercase()
                    .to_string()
                    .into(),
            });
            map.push((range.clone(), from..to));
            continue;
        }

        // Sub- and superscripts paint in their Unicode forms where
        // they have them (`H₂O`, `x²`): gpui runs carry no baseline
        // shift, and a smaller-looking glyph is the honest paint.
        let piece: String = match script {
            Some(sub) => text.text[start..end]
                .chars()
                .map(|c| script_char(c, sub).unwrap_or(c))
                .collect(),
            None => text.text[start..end].to_string(),
        };
        let (from, to) = (shown.len(), shown.len() + piece.len());
        if piece.len() != end - start {
            map.push((start..end, from..to));
        }
        shown.push_str(&piece);
        if mono {
            match code.last_mut() {
                Some(range) if range.end == from => range.end = to,
                _ => code.push(from..to),
            }
        }
        if let Some(background) = custom.background {
            match washes.last_mut() {
                Some((range, last)) if range.end == from && *last == background => range.end = to,
                _ => washes.push((from..to, background)),
            }
        }
        if let Some(url) = &link {
            match links.last_mut() {
                Some((range, last)) if range.end == from && last == url => range.end = to,
                _ => links.push((from..to, url.clone())),
            }
        }

        // Inline `#tags` paint in the accent and click through as
        // `tag:` links — the same scanner the vault index counts
        // with, so what paints is what is indexed. Not inside a
        // link, inline code or a comment: there the `#` is
        // machinery or an example. The piece is judged by the
        // character ahead of it, since a mark boundary may have
        // cut it out of a longer word.
        let tags = if link.is_none() && !mono && !comment && piece.contains('#') {
            let before = text.text[..start].chars().next_back();
            crate::tags::inline_tags(&piece, before)
        } else {
            Vec::new()
        };
        for tag in &tags {
            links.push((
                from + tag.range.start..from + tag.range.end,
                format!("tag:{}", tag.name),
            ));
        }

        // The piece as runs: plain stretches and tags, one face.
        let mut segments: Vec<(Range<usize>, bool)> = Vec::new();
        let mut at = 0;
        for tag in &tags {
            if tag.range.start > at {
                segments.push((at..tag.range.start, false));
            }
            segments.push((tag.range.clone(), true));
            at = tag.range.end;
        }
        if at < piece.len() || segments.is_empty() {
            segments.push((at..piece.len(), false));
        }
        for (segment, is_tag) in segments {
            if segment.is_empty() {
                continue;
            }
            runs.push(TextRun {
                len: segment.len(),
                font: face.clone(),
                // Links stay monochrome and underlined; the accent is reserved for
                // primary actions. A wikilink is the exception: it names a note
                // in this vault, and the accent is how Obsidian tells it from a
                // web link at a glance. A tag is the same kind of exception.
                color: match (comment, mono, custom.color) {
                    (true, _, _) => theme.text_faint,
                    (_, _, Some(color)) => color,
                    (_, true, None) => theme.code_text,
                    (_, false, None) if wikilink || footnote || is_tag => theme.accent,
                    (_, false, None) => theme.text,
                },
                background_color: None,
                underline: ((link.is_some() && !footnote) || custom.underline || underline_mark)
                    .then_some(underline),
                strikethrough: strike.then_some(StrikethroughStyle {
                    thickness: px(theme::layout::LENGTH_1),
                    color: Some(theme.text_muted),
                }),
            });
        }
    }

    while empty_at < empty_math.len() {
        let range = empty_math[empty_at].clone();
        empty_at += 1;
        let mut face = font(theme.font_body.clone());
        face.weight = base_weight;
        push_math(
            &mut shown, &mut runs, &mut code, &mut map, "", &range, true, &math, face, theme,
        );
    }

    Flat {
        text: shown.into(),
        runs,
        links,
        code,
        washes,
        mentions,
        shown: Shown::new(map),
    }
}

/// One formula into the shown text. Typeset, it is the linear form
/// ([`crate::math::linear`]) with letters italic as TeX sets them, and the
/// whole span is one atom in the shown map — a click lands on the nearer
/// end, which reveals the source. Revealed (caret or selection touching
/// it, rendering off, or a parse error), it is `$tex$` itself in mono,
/// the dollars muted — or danger-coloured when it failed to parse, the
/// way KaTeX shows a broken formula. The map then has two empty pairs,
/// one for each dollar, so offsets inside the TeX shift by exactly the
/// opening delimiter and the caret edits the source it sees.
#[allow(clippy::too_many_arguments)]
fn push_math(
    shown: &mut String,
    runs: &mut Vec<TextRun>,
    code: &mut Vec<Range<usize>>,
    map: &mut Vec<(Range<usize>, Range<usize>)>,
    tex: &str,
    range: &Range<usize>,
    display: bool,
    math: &InlineMath,
    face: gpui::Font,
    theme: &Theme,
) {
    let revealed = math
        .reveal
        .as_ref()
        .is_some_and(|reveal| reveal.start <= range.end && range.start <= reveal.end);
    let typeset = if math.rendering && !revealed {
        crate::math::linear(tex).ok()
    } else {
        None
    };
    let from = shown.len();
    let mut run = |shown: &mut String, piece: &str, font: gpui::Font, color: Hsla| {
        if piece.is_empty() {
            return;
        }
        shown.push_str(piece);
        runs.push(TextRun {
            len: piece.len(),
            font,
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        });
    };
    match typeset {
        Some(linear) if !linear.is_empty() => {
            // Letters italic, everything else upright: `sin θ` keeps its
            // function name roman because the linear form's letters are
            // the variables — close enough at line height, and the
            // display painter does it properly.
            let mut piece = String::new();
            let mut piece_italic: Option<bool> = None;
            for c in linear.chars() {
                let italic = c.is_alphabetic();
                if piece_italic.is_some_and(|held| held != italic) {
                    let mut font = face.clone();
                    font.style = if piece_italic == Some(true) {
                        FontStyle::Italic
                    } else {
                        FontStyle::Normal
                    };
                    run(shown, &piece, font, theme.text);
                    piece.clear();
                }
                piece_italic = Some(italic);
                piece.push(c);
            }
            let mut font = face.clone();
            font.style = if piece_italic == Some(true) {
                FontStyle::Italic
            } else {
                FontStyle::Normal
            };
            run(shown, &piece, font, theme.text);
            if display {
                // Display math among words keeps a wash, so it reads as
                // the block it would be on its own line.
                code.push(from..shown.len());
            }
            map.push((range.clone(), from..shown.len()));
        }
        Some(_) => {
            // An empty formula, typeset: the dollars, faint, so there is
            // something to click back into.
            run(shown, "$$", face, theme.text_faint);
            map.push((range.clone(), from..shown.len()));
        }
        None => {
            let broken = math.rendering && !revealed;
            let dollars = if display || tex.is_empty() { "$$" } else { "$" };
            let mut mono = font(theme.font_mono.clone());
            mono.weight = face.weight;
            let (dollar_color, tex_color) = if broken {
                (theme.danger, theme.danger)
            } else {
                (theme.text_faint, theme.code_text)
            };
            run(shown, dollars, mono.clone(), dollar_color);
            run(shown, tex, mono.clone(), tex_color);
            run(shown, dollars, mono, dollar_color);
            map.push((range.start..range.start, from..from + dollars.len()));
            map.push((
                range.end..range.end,
                shown.len() - dollars.len()..shown.len(),
            ));
        }
    }
}

pub(super) fn text_element(
    text: &Text,
    size: f32,
    line_height: f32,
    weight: FontWeight,
    overlay: Overlay,
    theme: &Theme,
    cx: &App,
) -> AnyElement {
    let flat = flatten_with_math(
        text,
        weight,
        theme,
        overlay.selection_touches_block(),
        |name| crate::paint::marks::paint_of(cx, name, theme),
        |url| crate::app::link::preview(crate::Link::new(url, overlay.base), cx),
        InlineMath::of(&overlay, text.text.len(), cx),
    );
    // Auto-direction, per paragraph: the first strong character
    // decides which edge the text hangs from, as `dir=auto` does.
    // The glyphs themselves were already reordered by the shaper;
    // this is only where the line sits in its box.
    let align = match paragraph_direction(&flat.text) {
        Direction::Rtl => TextAlign::Right,
        Direction::Ltr => TextAlign::Left,
    };
    painted_text(
        flat,
        text.text.len(),
        size,
        line_height,
        overlay,
        theme,
        align,
    )
}

/// Cut `runs` at every underlined range and give the pieces inside
/// one an underline in its colour — wavy for a misspelling, straight
/// for an IME composition. Ranges are in shown offsets, the same
/// space the runs cover; a range reaching past the runs (a stale
/// annotation) simply underlines what it still covers.
pub(super) fn with_underlines(
    runs: Vec<TextRun>,
    underlined: &[(Range<usize>, Hsla, bool)],
) -> Vec<TextRun> {
    if underlined.is_empty() {
        return runs;
    }
    let mut out = Vec::with_capacity(runs.len() + underlined.len() * 2);
    let mut offset = 0usize;
    for run in runs {
        let (start, end) = (offset, offset + run.len);
        offset = end;
        // Every cut inside this run: its own ends plus each
        // underline boundary that falls within it.
        let mut cuts: Vec<usize> = vec![start, end];
        for (range, _, _) in underlined {
            for cut in [range.start, range.end] {
                if start < cut && cut < end {
                    cuts.push(cut);
                }
            }
        }
        cuts.sort_unstable();
        cuts.dedup();
        for pair in cuts.windows(2) {
            let (from, to) = (pair[0], pair[1]);
            let mut piece = run.clone();
            piece.len = to - from;
            if let Some((_, color, wavy)) = underlined
                .iter()
                .find(|(range, _, _)| range.start <= from && to <= range.end)
            {
                piece.underline = Some(UnderlineStyle {
                    color: Some(*color),
                    thickness: px(theme::layout::LENGTH_1),
                    wavy: *wavy,
                });
            }
            out.push(piece);
        }
    }
    out
}

/// Shaped inline content with the editing overlay under it: the selection, the
/// caret, the inline-code wash, and the layout a click resolves against.
///
/// Takes a [`Flat`] rather than a [`Text`] because a table has to shape every
/// cell to measure the columns before it can paint one.
pub(super) fn painted_text(
    flat: Flat,
    len: usize,
    size: f32,
    line_height: f32,
    overlay: Overlay,
    theme: &Theme,
    align: TextAlign,
) -> AnyElement {
    let (ix, part) = (overlay.block, overlay.part);
    let shown = flat.shown.clone();
    let caret = overlay.caret_painted().map(|offset| shown.at(offset));
    let affinity = overlay.affinity();
    let selected = overlay.selected(len).map(|range| shown.range(&range));
    let span = 0..len;
    // Only where the caret already is, and only while there is nothing to
    // read: a hint on every empty block would be a page of grey.
    let hint = overlay
        .placeholder
        // The caret's own presence, not the blink's phase — a hint that came
        // and went twice a second would be unreadable.
        .filter(|_| len == 0 && overlay.caret().is_some())
        .map(|hint| {
            div()
                .absolute()
                .text_color(theme.text_faint)
                .child(hint.clone())
        });
    let (shape, height, hollow) = (
        overlay.caret_shape,
        overlay.caret_height,
        overlay.caret_hollow(),
    );
    let glyph = caret
        .filter(|_| shape.cuts_out(hollow))
        .and_then(|offset| overlay.covered(&flat.text, offset));
    // Annotations resolved once: washes paint under the text below,
    // misspellings cut the runs here so gpui paints their wavy
    // underline with the glyphs.
    let annotated: Vec<_> = overlay
        .annotated(len, theme)
        .into_iter()
        .map(|(range, paint)| (shown.range(&range), paint))
        .collect();
    let underlined: Vec<(Range<usize>, Hsla, bool)> = annotated
        .iter()
        .filter_map(|(range, paint)| match paint {
            AnnotationPaint::Misspelled(color) => Some((range.clone(), *color, true)),
            AnnotationPaint::Composing(color) => Some((range.clone(), *color, false)),
            AnnotationPaint::Wash(_) => None,
        })
        .collect();
    // The overdraw re-inks glyphs over a selection plate by walking
    // logical offsets as if they were visual ones, at the layout's
    // own origin. Over RTL text, or text aligned away from that
    // origin, it would paint its plates and glyphs in the wrong
    // places; the underlay's rects still carry the selection.
    // Gpui's decoration runs walk the same logical order, so an
    // underline it paints over an RTL run starts at the run's
    // visual right end and extends past the text; there the
    // underlay paints the underlines from the shaped cells.
    let overdraw_ok = align == TextAlign::Left && !contains_rtl(&flat.text);
    let runs = if overdraw_ok {
        with_underlines(flat.runs, &underlined)
    } else {
        flat.runs
    };
    let styled = StyledText::new(flat.text).with_runs(runs.clone());
    let layout = styled.layout().clone();

    let mentions = flat.mentions;
    let link_ranges: Vec<Range<usize>> =
        flat.links.iter().map(|(range, _)| range.clone()).collect();
    let press_layout = layout.clone();
    let painted: AnyElement = if flat.links.is_empty() {
        styled.into_any_element()
    } else {
        let hovered = flat.links.clone();
        let (ranges, urls): (Vec<_>, Vec<_>) = flat.links.into_iter().unzip();
        let jump = overlay.jump.cloned();
        let base = overlay.base.map(Path::to_path_buf);
        let hover_base = base.clone();
        let delay_base = base.clone();
        let trigger = InteractiveText::new(ElementId::named_usize("md-text", ix), styled).on_click(
            ranges,
            move |clicked, window, cx| {
                if let Some(url) = urls.get(clicked) {
                    let link = crate::Link::new(url, base.as_deref());
                    crate::app::link::follow(link, jump.as_ref(), window, cx);
                }
            },
        );
        let delayed = hovered.clone();
        HoverCard::attach_text_delayed(
            trigger,
            move |at, cx| {
                let Some((_, url)) = delayed.iter().find(|(range, _)| range.contains(&at)) else {
                    return std::time::Duration::ZERO;
                };
                let link = crate::Link::new(url, delay_base.as_deref());
                crate::app::link::hover_delay(link, cx)
            },
            move |at, _, _| {
                let (_, url) = hovered.iter().find(|(range, _)| range.contains(&at))?;
                let url = url.clone();
                let base = hover_base.clone();
                Some(move |window: &mut Window, cx: &mut App| {
                    let link = crate::Link::new(&url, base.as_deref());
                    crate::app::link::hover(link, window, cx)
                })
            },
        )
        .into_any_element()
    };

    // The wash is painted before the text — an earlier sibling is underneath —
    // reading glyph geometry from the text's own layout handle. Pure paint,
    // never part of layout.
    let wash = theme.code_wash;
    let code_ranges = flat.code;
    let washes = flat.washes;
    let (icon_color, icon_wash) = (theme.text_muted, theme.element_hover);
    let caret_color = theme.caret;
    let layouts = overlay.layouts.cloned();
    // One quad per visual row of each, so a wrapped selection is a stack of
    // rows rather than a box around all of them.
    let mut layers = Layers::new();
    for (range, color) in washes {
        layers = layers.wash(range, color, Rows::FLUSH);
    }
    for (range, paint) in annotated {
        if let AnnotationPaint::Wash(color) = paint {
            layers = layers.wash(range, color, Rows::ROUNDED);
        }
    }
    for range in code_ranges {
        layers = layers.wash(range, wash, Rows::CODE);
    }
    if let Some(range) = selected {
        layers = layers.select(range, theme.selection, Rows::ROUNDED);
    }
    let overdraws = if overdraw_ok {
        ui::input::overdraw::overdraws(&runs, theme.bg, &layers)
    } else {
        Vec::new()
    };
    // Over the text, which a solid block hides: the glyph it covers is painted
    // again on top of it.
    let caret_layout = layout.clone();
    let cover = caret.map_or(caret_color, |offset| {
        ui::input::caret::cover(&runs, offset, theme.bg, &layers, caret_color)
    });
    let over = canvas(
        |_, _, _| (),
        move |_, _, window, cx| {
            ui::input::overdraw::paint(
                caret_layout.line_layouts().iter().map(|line| &**line),
                caret_layout.bounds().origin,
                caret_layout.line_height(),
                px(theme::layout::LENGTH_2),
                &overdraws,
                window,
            );
            let Some(offset) = caret else {
                return;
            };
            let face = font(Theme::of(cx).font_body.clone());
            paint_caret(
                &caret_layout,
                offset,
                affinity,
                align,
                glyph.as_ref(),
                CaretPaint {
                    shape,
                    height,
                    hollow,
                    color: caret_color,
                    cover,
                    size,
                    face,
                },
                window,
            );
        },
    )
    .absolute()
    .size_full();
    let underlay = canvas(
        {
            let mentions = mentions.clone();
            move |_, window, cx| {
                mentions
                    .iter()
                    .map(|mention| {
                        let favicon = mention.favicon.clone()?;
                        let source = gpui::Resource::Uri(favicon.to_string().into());
                        window
                            .use_asset::<gpui::ImgResourceLoader>(&source, cx)?
                            .ok()
                    })
                    .collect::<Vec<_>>()
            }
        },
        move |_, favicons, window, cx| {
            if let Some(layouts) = &layouts {
                layouts.record(ix, part, span.clone(), layout.clone(), shown.clone(), align);
            }
            if !overdraw_ok {
                for (range, color, wavy) in &underlined {
                    for rect in range_rects(&layout, range, 0.0, 0.0, align) {
                        paint_underline(rect, *color, *wavy, window);
                    }
                }
            }
            // Under the glyphs.
            for (range, color, rows) in layers.painted() {
                for rect in range_rects(&layout, range, rows.pad_x, rows.inset_y, align) {
                    window.paint_quad(quad(
                        rect,
                        px(rows.radius),
                        color,
                        px(theme::layout::LENGTH_0),
                        gpui::transparent_black(),
                        BorderStyle::default(),
                    ));
                }
            }
            for (mention, favicon) in mentions.iter().zip(favicons) {
                let Some(slot) = range_rects(&layout, &mention.icon, 0.0, 0.0, align).pop() else {
                    continue;
                };
                let side = slot.size.width.min(px(size));
                let icon = Bounds::new(
                    slot.origin
                        + point(px(theme::layout::LENGTH_0), (slot.size.height - side) / 2.0),
                    gpui::size(side, side),
                );
                let radius = gpui::Corners::all(side / 4.0);
                if let Some((data, key)) = mention
                    .glyph
                    .as_ref()
                    .and_then(|glyph| glyph.data().zip(glyph.key()))
                {
                    window
                        .paint_svg(
                            icon,
                            key,
                            Some(data),
                            gpui::TransformationMatrix::unit(),
                            icon_color,
                            cx,
                        )
                        .ok();
                    continue;
                }
                if let Some(favicon) = favicon {
                    window
                        .paint_image(icon, icon, radius, favicon, 0, false)
                        .ok();
                    continue;
                }
                window.paint_quad(quad(
                    icon,
                    side / 4.0,
                    icon_wash,
                    px(theme::layout::LENGTH_0),
                    gpui::transparent_black(),
                    BorderStyle::default(),
                ));
                let font = font(Theme::of(cx).font_body.clone());
                let letter = window.text_system().shape_line(
                    mention.initial.clone(),
                    side * 0.55,
                    &[TextRun {
                        len: mention.initial.len(),
                        font,
                        color: icon_color,
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    }],
                    None,
                );
                let at = point(icon.center().x - letter.width / 2.0, icon.origin.y);
                letter
                    .paint(at, side, gpui::TextAlign::Left, None, window, cx)
                    .ok();
            }
        },
    )
    .absolute()
    .size_full();

    div()
        .w_full()
        .min_w_0()
        .text_size(px(size))
        .line_height(px(line_height))
        .when(align == TextAlign::Right, |div| div.text_right())
        .when(align == TextAlign::Center, |div| div.text_center())
        .relative()
        .child(underlay)
        .children(hint)
        .child(painted)
        .child(over)
        // A shift-press on a link is the link's: the host follows it on the
        // release, and the editor around would take the press as extending
        // the selection.
        .on_mouse_down(MouseButton::Left, move |event, _, cx| {
            // MindVault local change: InteractiveText's click carries
            // no modifiers, so record the press's for `follow`.
            crate::app::link::note_press(event.modifiers);
            let on_link = index_at_position(&press_layout, event.position, align)
                .is_some_and(|at| link_ranges.iter().any(|range| range.contains(&at)));
            if event.modifiers.shift && on_link {
                cx.stop_propagation();
            }
        })
        .into_any_element()
}

/// An underline under one visual row of a range: straight for an
/// IME composition, wavy for a misspelling, in the last two
/// pixels of the line box where gpui puts its own.
fn paint_underline(rect: Bounds<Pixels>, color: Hsla, wavy: bool, window: &mut Window) {
    let y = rect.bottom() - px(theme::layout::LENGTH_2);
    if !wavy {
        window.paint_quad(quad(
            Bounds::new(
                point(rect.left(), y),
                size(rect.size.width, px(theme::layout::LENGTH_1)),
            ),
            px(theme::layout::LENGTH_0),
            color,
            px(theme::layout::LENGTH_0),
            gpui::transparent_black(),
            BorderStyle::default(),
        ));
        return;
    }
    let mut x = rect.left();
    let mut up = false;
    while x < rect.right() {
        let width = (rect.right() - x).min(px(theme::layout::LENGTH_3));
        window.paint_quad(quad(
            Bounds::new(
                point(
                    x,
                    if up {
                        y - px(theme::layout::LENGTH_1)
                    } else {
                        y
                    },
                ),
                size(width, px(theme::layout::LENGTH_1)),
            ),
            px(theme::layout::LENGTH_0),
            color,
            px(theme::layout::LENGTH_0),
            gpui::transparent_black(),
            BorderStyle::default(),
        ));
        x += width;
        up = !up;
    }
}

/// The caret's quad: the text's own size, centred in the line box.
///
/// The leading is not the caret's to take. A document is set with air around
/// its lines, and a caret filling all of it reads as a second, larger font
/// standing where the text should be.
pub(super) fn caret_quad(head: Point<Pixels>, size: f32, line_height: Pixels) -> Bounds<Pixels> {
    let inset = (line_height - px(size)) / 2.0;
    Bounds::new(
        head + point(px(theme::layout::LENGTH_0), inset),
        gpui::size(px(CARET_WIDTH), px(size)),
    )
}

/// The grapheme after `offset` on its line, if there is one.
pub(super) fn glyph_at(text: &str, offset: usize) -> Option<Range<usize>> {
    (offset < text.len() && text.is_char_boundary(offset) && !text[offset..].starts_with('\n'))
        .then(|| offset..ui::input::next_boundary(text, offset))
}

/// How a caret is drawn, apart from where.
pub(super) struct CaretPaint {
    pub shape: ui::input::CaretShape,
    pub height: ui::input::CaretHeight,
    pub hollow: bool,
    pub color: Hsla,
    /// The colour of the glyph a solid block covers.
    pub cover: Hsla,
    /// The text's font size, in pixels.
    pub size: f32,
    /// The font a wide caret measures its empty slot in.
    pub face: gpui::Font,
}

/// One shaped glyph as a cell on its row: the logical range it
/// covers and where it sits. Glyphs arrive from the shaper in
/// visual order — an Arabic run's indices descend left to right —
/// so every geometry question here is answered from cells, never
/// from `x_for_index`, which reads the first glyph whose index is
/// at or past the target and so puts an RTL caret at the wrong
/// end of its line.
#[derive(Clone, Copy)]
pub(super) struct Cell {
    /// Byte offset of the cluster this glyph belongs to.
    pub index: usize,
    /// Byte offset just past that cluster.
    pub end: usize,
    /// Left edge, in the unwrapped line's coordinates.
    pub x: Pixels,
    pub width: Pixels,
    /// Whether the cluster reads right to left: its logical start
    /// is its right edge.
    pub rtl: bool,
}

/// A visual row of a line: its cells left to right, and where the
/// row starts in the unwrapped line (a wrapped row's glyphs keep
/// the x they had before the wrap).
pub(super) struct Row {
    pub cells: Vec<Cell>,
    pub start_x: Pixels,
    /// The row's width as gpui's alignment measures it: to the
    /// next row's first glyph, trailing space included.
    pub width: Pixels,
}

impl Row {
    /// The logical range the row covers.
    pub fn range(&self) -> Range<usize> {
        match (
            self.cells.iter().map(|cell| cell.index).min(),
            self.cells.iter().map(|cell| cell.end).max(),
        ) {
            (Some(start), Some(end)) => start..end,
            _ => 0..0,
        }
    }

    /// Where alignment puts this row's left edge inside a box
    /// `box_width` wide — gpui paints the glyphs there but does
    /// not say so in the layout, so the overlay has to agree with
    /// it by the same arithmetic.
    fn align_offset(&self, align: TextAlign, box_width: Pixels) -> Pixels {
        match align {
            TextAlign::Left => px(theme::layout::LENGTH_0),
            TextAlign::Center => (box_width - self.width) / 2.0,
            TextAlign::Right => box_width - self.width,
        }
    }

    /// A cell's left edge within the box.
    fn cell_left(&self, cell: &Cell, align: TextAlign, box_width: Pixels) -> Pixels {
        self.align_offset(align, box_width) + (cell.x - self.start_x)
    }
}

/// The visual rows of one shaped line.
pub(super) fn line_rows(line: &gpui::WrappedLineLayout) -> Vec<Row> {
    let shaped = &line.unwrapped_layout;
    let boundaries: Vec<(usize, usize)> = line
        .wrap_boundaries()
        .iter()
        .map(|wrap| (wrap.run_ix, wrap.glyph_ix))
        .collect();
    // Every glyph in visual order, with the x the next one starts
    // at for its width. A cluster's end is the next index the
    // shaper used, or the line's end.
    let mut indices: Vec<usize> = shaped
        .runs
        .iter()
        .flat_map(|run| run.glyphs.iter().map(|glyph| glyph.index))
        .collect();
    indices.sort_unstable();
    indices.dedup();
    let cluster_end = |index: usize| {
        indices
            .get(indices.partition_point(|held| *held <= index))
            .copied()
            .unwrap_or(line.len())
    };
    let mut rows: Vec<Row> = vec![Row {
        cells: Vec::new(),
        start_x: px(theme::layout::LENGTH_0),
        width: px(theme::layout::LENGTH_0),
    }];
    let mut glyphs = shaped
        .runs
        .iter()
        .enumerate()
        .flat_map(|(run_ix, run)| {
            run.glyphs
                .iter()
                .enumerate()
                .map(move |(glyph_ix, glyph)| (run_ix, glyph_ix, glyph))
        })
        .peekable();
    while let Some((run_ix, glyph_ix, glyph)) = glyphs.next() {
        if boundaries.contains(&(run_ix, glyph_ix)) {
            if let Some(row) = rows.last_mut() {
                row.width = glyph.position.x - row.start_x;
            }
            rows.push(Row {
                cells: Vec::new(),
                start_x: glyph.position.x,
                width: px(theme::layout::LENGTH_0),
            });
        }
        let next_x = glyphs
            .peek()
            .map_or(shaped.width, |(_, _, next)| next.position.x);
        if let Some(row) = rows.last_mut() {
            row.cells.push(Cell {
                index: glyph.index,
                end: cluster_end(glyph.index),
                x: glyph.position.x,
                width: (next_x - glyph.position.x).max(px(theme::layout::LENGTH_0)),
                rtl: false,
            });
        }
    }
    if let Some(row) = rows.last_mut() {
        row.width = shaped.width - row.start_x;
    }
    // A cell reads right to left when its visual neighbours'
    // indices run against it.
    for row in &mut rows {
        let order: Vec<usize> = row.cells.iter().map(|cell| cell.index).collect();
        for (ix, cell) in row.cells.iter_mut().enumerate() {
            let before = ix.checked_sub(1).and_then(|at| order.get(at));
            let after = order.get(ix + 1);
            cell.rtl = before.is_some_and(|held| *held > cell.index)
                || after.is_some_and(|held| *held < cell.index);
        }
    }
    rows
}

/// Where a caret at `offset` paints in `layout`, on the row
/// `affinity` names at a soft wrap.
pub(super) fn caret_position(
    layout: &TextLayout,
    offset: usize,
    affinity: Affinity,
    align: TextAlign,
) -> Option<Point<Pixels>> {
    let bounds = layout.bounds();
    let line_height = layout.line_height();
    let mut origin = bounds.origin;
    let mut line_start = 0;
    for line in layout.line_layouts() {
        let line_end = line_start + line.len();
        if offset > line_end {
            origin.y += line.size(line_height).height;
            line_start = line_end + 1;
            continue;
        }
        let at = offset - line_start;
        let rows = line_rows(&line);
        // The row holding the offset; at a wrap the offset ends
        // one row and starts the next, and affinity says which.
        let mut chosen = rows.len().saturating_sub(1);
        for (ix, row) in rows.iter().enumerate() {
            let range = row.range();
            if at < range.start {
                chosen = ix;
                break;
            }
            if at <= range.end {
                chosen = match (at == range.end, affinity, rows.get(ix + 1)) {
                    (true, Affinity::Downstream, Some(next)) if next.range().start <= at => ix + 1,
                    _ => ix,
                };
                break;
            }
        }
        let row = rows.get(chosen)?;
        let y = origin.y + line_height * chosen as f32;
        let Some(cell) = row
            .cells
            .iter()
            .find(|cell| cell.index <= at && at < cell.end)
            .or_else(|| {
                // Past the last cluster, or on a boundary no cell
                // starts: the nearest cell by logical distance.
                row.cells
                    .iter()
                    .min_by_key(|cell| cell.index.abs_diff(at).min(cell.end.abs_diff(at)))
            })
        else {
            // An empty line: the caret hangs from the aligned edge.
            let empty = Row {
                cells: Vec::new(),
                start_x: px(theme::layout::LENGTH_0),
                width: px(theme::layout::LENGTH_0),
            };
            return Some(point(
                bounds.origin.x + empty.align_offset(align, bounds.size.width),
                y,
            ));
        };
        let left = bounds.origin.x + row.cell_left(cell, align, bounds.size.width);
        // Inside a cluster the caret interpolates from the edge it
        // entered by: the left for LTR, the right for RTL.
        let span = (cell.end - cell.index).max(1) as f32;
        let through = (at.saturating_sub(cell.index) as f32 / span).clamp(0.0, 1.0);
        let x = if cell.rtl {
            left + cell.width * (1.0 - through)
        } else {
            left + cell.width * through
        };
        return Some(point(x, y));
    }
    None
}

/// Paints the caret at `offset` in `layout`, over the text. A `glyph` is what
/// a solid block covers, on whichever row it shaped, painted again over it.
pub(super) fn paint_caret(
    layout: &TextLayout,
    offset: usize,
    affinity: Affinity,
    align: TextAlign,
    glyph: Option<&Range<usize>>,
    paint: CaretPaint,
    window: &mut Window,
) {
    let line_height = layout.line_height();
    let covered = glyph.and_then(|glyph| {
        range_rects(layout, glyph, 0.0, 0.0, align)
            .into_iter()
            .next()
    });
    let (head, width) = match covered {
        Some(rect) => (rect.origin, rect.size.width),
        None => {
            let Some(head) = caret_position(layout, offset, affinity, align) else {
                return;
            };
            let width = match paint.shape {
                ui::input::CaretShape::Bar => px(theme::layout::LENGTH_0),
                _ => caret_advance(layout, offset).unwrap_or_else(|| {
                    ui::input::caret::zero_width(paint.face, px(paint.size), window)
                }),
            };
            (head, width)
        }
    };
    window.paint_quad(paint.shape.quad(
        caret_quad(head, paint.size, line_height),
        line_height,
        paint.height,
        width,
        paint.color,
        paint.hollow,
    ));
    if let Some(glyph) = glyph
        && covered.is_some()
        && let Some((line, range)) = line_of(layout, glyph)
    {
        ui::input::caret::paint_covered(
            &line.unwrapped_layout,
            &range,
            head,
            line_height,
            paint.cover,
            window,
        );
    }
}

/// The shaped line `range` falls in, and `range` within that line.
fn line_of(
    layout: &TextLayout,
    range: &Range<usize>,
) -> Option<(Arc<gpui::WrappedLineLayout>, Range<usize>)> {
    let mut start = 0;
    for line in layout.line_layouts() {
        let end = start + line.len();
        if range.start <= end {
            return (range.end <= end).then(|| (line, range.start - start..range.end - start));
        }
        start = end + 1;
    }
    None
}

/// The rectangles a byte range occupies: one per contiguous visual
/// run of it on each row. A logical range crossing a direction
/// boundary is two runs on screen with unselected glyphs between
/// them, and painting one box would claim those too.
pub(super) fn range_rects(
    layout: &gpui::TextLayout,
    range: &Range<usize>,
    pad_x: f32,
    inset_y: f32,
    align: TextAlign,
) -> Vec<Bounds<Pixels>> {
    let mut rects = Vec::new();
    let bounds = layout.bounds();
    let line_height = layout.line_height();
    let mut origin = bounds.origin;
    let mut line_start = 0;
    for line in layout.line_layouts() {
        let from = range.start.saturating_sub(line_start).min(line.len());
        let to = range.end.saturating_sub(line_start).min(line.len());
        if from < to {
            for (row_ix, row) in line_rows(&line).iter().enumerate() {
                let mut run: Option<(Pixels, Pixels)> = None;
                let flush = |run: &mut Option<(Pixels, Pixels)>, rects: &mut Vec<_>| {
                    if let Some((left, right)) = run.take()
                        && right > left
                    {
                        rects.push(Bounds::new(
                            point(
                                bounds.origin.x + left - px(pad_x),
                                origin.y + line_height * row_ix as f32 + px(inset_y),
                            ),
                            size(
                                right - left + px(2.0 * pad_x),
                                line_height - px(2.0 * inset_y),
                            ),
                        ));
                    }
                };
                for cell in &row.cells {
                    if cell.index < to && from < cell.end {
                        let left = row.cell_left(cell, align, bounds.size.width);
                        let right = left + cell.width;
                        match &mut run {
                            Some((_, held)) if left <= *held + px(theme::layout::LENGTH_0_5) => {
                                *held = (*held).max(right);
                            }
                            _ => {
                                flush(&mut run, &mut rects);
                                run = Some((left, right));
                            }
                        }
                    } else {
                        flush(&mut run, &mut rects);
                    }
                }
                flush(&mut run, &mut rects);
            }
        }
        origin.y += line.size(line_height).height;
        // The newline between two lines is a byte of the text and of neither.
        line_start += line.len() + 1;
    }
    rects
}

/// The advance of the cluster at `offset` in the line that owns
/// it, or `None` at a line's end — what a block caret covers.
pub(super) fn caret_advance(layout: &TextLayout, offset: usize) -> Option<Pixels> {
    let mut start = 0;
    for line in layout.line_layouts() {
        let end = start + line.len();
        if offset <= end {
            let at = offset - start;
            if at >= line.len() {
                return None;
            }
            return line_rows(&line)
                .iter()
                .flat_map(|row| row.cells.iter())
                .find(|cell| cell.index <= at && at < cell.end)
                .map(|cell| cell.width)
                .filter(|width| *width > px(theme::layout::LENGTH_0));
        }
        start = end + 1;
    }
    None
}

/// The byte offset a press at `position` lands on, in the
/// layout's own offsets. The nearer edge of the cell under the
/// press decides, read in the cell's direction: the right half
/// of an Arabic letter is its logical start.
pub(super) fn index_at_position(
    layout: &TextLayout,
    position: Point<Pixels>,
    align: TextAlign,
) -> Option<usize> {
    let bounds = layout.bounds();
    let line_height = layout.line_height();
    let mut origin = bounds.origin;
    let mut line_start = 0;
    for line in layout.line_layouts() {
        let height = line.size(line_height).height;
        if position.y >= origin.y + height && line_start + line.len() < layout.text().len() {
            origin.y += height;
            line_start += line.len() + 1;
            continue;
        }
        let row_ix =
            (((position.y - origin.y) / line_height) as usize).min(line.wrap_boundaries().len());
        let rows = line_rows(&line);
        let row = rows.get(row_ix).or_else(|| rows.last())?;
        return Some(
            line_start + row_index_at(row, position.x - bounds.origin.x, align, bounds.size.width),
        );
    }
    None
}

/// [`index_at_position`] for one row: `x` from the box's left edge.
pub(super) fn row_index_at(row: &Row, x: Pixels, align: TextAlign, box_width: Pixels) -> usize {
    let cells: Vec<Cell> = row
        .cells
        .iter()
        .copied()
        .filter(|cell| cell.width > px(theme::layout::LENGTH_0))
        .collect();
    let (Some(first), Some(last)) = (cells.first(), cells.last()) else {
        return row.range().start;
    };
    let (first, last) = (*first, *last);
    let left_edge = |cell: &Cell| {
        if cell.rtl { cell.end } else { cell.index }
    };
    let right_edge = |cell: &Cell| {
        if cell.rtl { cell.index } else { cell.end }
    };
    if x <= row.cell_left(&first, align, box_width) {
        return left_edge(&first);
    }
    if x >= row.cell_left(&last, align, box_width) + last.width {
        return right_edge(&last);
    }
    for cell in &cells {
        let left = row.cell_left(cell, align, box_width);
        if x < left + cell.width {
            let nearer_left = x - left < cell.width / 2.0;
            return if nearer_left {
                left_edge(cell)
            } else {
                right_edge(cell)
            };
        }
    }
    right_edge(&last)
}

/// The Unicode sub- or superscript form of `c`, where one exists.
fn script_char(c: char, sub: bool) -> Option<char> {
    Some(match (c, sub) {
        ('0', true) => '₀',
        ('1', true) => '₁',
        ('2', true) => '₂',
        ('3', true) => '₃',
        ('4', true) => '₄',
        ('5', true) => '₅',
        ('6', true) => '₆',
        ('7', true) => '₇',
        ('8', true) => '₈',
        ('9', true) => '₉',
        ('+', true) => '₊',
        ('-', true) => '₋',
        ('=', true) => '₌',
        ('(', true) => '₍',
        (')', true) => '₎',
        ('a', true) => 'ₐ',
        ('e', true) => 'ₑ',
        ('o', true) => 'ₒ',
        ('x', true) => 'ₓ',
        ('0', false) => '⁰',
        ('1', false) => '¹',
        ('2', false) => '²',
        ('3', false) => '³',
        ('4', false) => '⁴',
        ('5', false) => '⁵',
        ('6', false) => '⁶',
        ('7', false) => '⁷',
        ('8', false) => '⁸',
        ('9', false) => '⁹',
        ('+', false) => '⁺',
        ('-', false) => '⁻',
        ('=', false) => '⁼',
        ('(', false) => '⁽',
        (')', false) => '⁾',
        ('n', false) => 'ⁿ',
        ('i', false) => 'ⁱ',
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(len: usize) -> TextRun {
        TextRun {
            len,
            font: font("test"),
            color: Hsla::default(),
            background_color: None,
            underline: None,
            strikethrough: None,
        }
    }

    #[test]
    fn misspellings_cut_runs_and_wave_only_the_word() {
        let red = Hsla {
            h: 0.0,
            s: 1.0,
            l: 0.5,
            a: 1.0,
        };
        // "teh cat" as one run; only "teh" is misspelled.
        let out = with_underlines(vec![run(7)], &[(0..3, red, true)]);
        let lens: Vec<usize> = out.iter().map(|piece| piece.len).collect();
        assert_eq!(lens, vec![3, 4]);
        let underline = out[0].underline.expect("the word is underlined");
        assert!(underline.wavy);
        assert_eq!(underline.color, Some(red));
        assert!(out[1].underline.is_none());

        // A word spanning two runs (a bold boundary inside it) waves
        // in both, and the total length never changes.
        let out = with_underlines(vec![run(2), run(5)], &[(1..4, red, true)]);
        assert_eq!(out.iter().map(|piece| piece.len).sum::<usize>(), 7);
        let waved: Vec<usize> = out
            .iter()
            .filter(|piece| piece.underline.is_some_and(|u| u.wavy))
            .map(|piece| piece.len)
            .collect();
        assert_eq!(waved, vec![1, 2]);

        // No misspellings: runs pass through untouched.
        let out = with_underlines(vec![run(3)], &[]);
        assert_eq!(out.len(), 1);
        assert!(out[0].underline.is_none());
    }
}
