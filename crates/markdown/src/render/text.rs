//! Inline text: flattening to runs, painting, carets and selection rects.

use super::*;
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
            thickness: px(1.0),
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

        runs.push(TextRun {
            len: piece.len(),
            font: face,
            // Links stay monochrome and underlined; the accent is reserved for
            // primary actions. A wikilink is the exception: it names a note
            // in this vault, and the accent is how Obsidian tells it from a
            // web link at a glance.
            color: match (comment, mono, custom.color) {
                (true, _, _) => theme.text_faint,
                (_, _, Some(color)) => color,
                (_, true, None) => theme.code_text,
                (_, false, None) if wikilink || footnote => theme.accent,
                (_, false, None) => theme.text,
            },
            background_color: None,
            underline: ((link.is_some() && !footnote) || custom.underline || underline_mark)
                .then_some(underline),
            strikethrough: strike.then_some(StrikethroughStyle {
                thickness: px(1.0),
                color: Some(theme.text_muted),
            }),
        });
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
    painted_text(flat, text.text.len(), size, line_height, overlay, theme)
}

/// Cut `runs` at every misspelled range and give the pieces inside
/// one a wavy underline in its colour. Ranges are in shown offsets,
/// the same space the runs cover; a range reaching past the runs (a
/// stale annotation) simply underlines what it still covers.
fn with_misspellings(runs: Vec<TextRun>, misspelled: &[(Range<usize>, Hsla)]) -> Vec<TextRun> {
    if misspelled.is_empty() {
        return runs;
    }
    let mut out = Vec::with_capacity(runs.len() + misspelled.len() * 2);
    let mut offset = 0usize;
    for run in runs {
        let (start, end) = (offset, offset + run.len);
        offset = end;
        // Every cut inside this run: its own ends plus each
        // misspelling boundary that falls within it.
        let mut cuts: Vec<usize> = vec![start, end];
        for (range, _) in misspelled {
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
            if let Some((_, color)) = misspelled
                .iter()
                .find(|(range, _)| range.start <= from && to <= range.end)
            {
                piece.underline = Some(UnderlineStyle {
                    color: Some(*color),
                    thickness: px(1.0),
                    wavy: true,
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
    let misspelled: Vec<(Range<usize>, Hsla)> = annotated
        .iter()
        .filter_map(|(range, paint)| match paint {
            AnnotationPaint::Misspelled(color) => Some((range.clone(), *color)),
            AnnotationPaint::Wash(_) => None,
        })
        .collect();
    let runs = with_misspellings(flat.runs, &misspelled);
    let styled = StyledText::new(flat.text).with_runs(runs.clone());
    let layout = styled.layout().clone();

    let mentions = flat.mentions;
    let link_ranges: Vec<Range<usize>> =
        flat.links.iter().map(|(range, _)| range.clone()).collect();
    let press_layout = layout.clone();
    let painted: AnyElement =
        if flat.links.is_empty() {
            styled.into_any_element()
        } else {
            let hovered = flat.links.clone();
            let (ranges, urls): (Vec<_>, Vec<_>) = flat.links.into_iter().unzip();
            let jump = overlay.jump.cloned();
            let base = overlay.base.map(Path::to_path_buf);
            let hover_base = base.clone();
            let trigger = InteractiveText::new(ElementId::named_usize("md-text", ix), styled)
                .on_click(ranges, move |clicked, window, cx| {
                    if let Some(url) = urls.get(clicked) {
                        let link = crate::Link::new(url, base.as_deref());
                        crate::app::link::follow(link, jump.as_ref(), window, cx);
                    }
                });
            HoverCard::attach_text(trigger, move |at, _, _| {
                let (_, url) = hovered.iter().find(|(range, _)| range.contains(&at))?;
                let url = url.clone();
                let base = hover_base.clone();
                Some(move |window: &mut Window, cx: &mut App| {
                    let link = crate::Link::new(&url, base.as_deref());
                    crate::app::link::hover(link, window, cx)
                })
            })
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
    let overdraws = ui::input::overdraw::overdraws(&runs, theme.bg, &layers);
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
                px(2.0),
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
                layouts.record(ix, part, span.clone(), layout.clone(), shown.clone());
            }
            // Under the glyphs.
            for (range, color, rows) in layers.painted() {
                for rect in range_rects(&layout, range, rows.pad_x, rows.inset_y) {
                    window.paint_quad(quad(
                        rect,
                        px(rows.radius),
                        color,
                        px(0.0),
                        gpui::transparent_black(),
                        BorderStyle::default(),
                    ));
                }
            }
            for (mention, favicon) in mentions.iter().zip(favicons) {
                let Some(slot) = range_rects(&layout, &mention.icon, 0.0, 0.0).pop() else {
                    continue;
                };
                let side = slot.size.width.min(px(size));
                let icon = Bounds::new(
                    slot.origin + point(px(0.0), (slot.size.height - side) / 2.0),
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
                    px(0.0),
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
        .text_size(px(size))
        .line_height(px(line_height))
        .relative()
        .child(underlay)
        .children(hint)
        .child(painted)
        .child(over)
        // A shift-press on a link is the link's: the host follows it on the
        // release, and the editor around would take the press as extending
        // the selection.
        .on_mouse_down(MouseButton::Left, move |event, _, cx| {
            let on_link = press_layout
                .index_for_position(event.position)
                .is_ok_and(|at| link_ranges.iter().any(|range| range.contains(&at)));
            if event.modifiers.shift && on_link {
                cx.stop_propagation();
            }
        })
        .into_any_element()
}

/// The caret's quad: the text's own size, centred in the line box.
///
/// The leading is not the caret's to take. A document is set with air around
/// its lines, and a caret filling all of it reads as a second, larger font
/// standing where the text should be.
pub(super) fn caret_quad(head: Point<Pixels>, size: f32, line_height: Pixels) -> Bounds<Pixels> {
    let inset = (line_height - px(size)) / 2.0;
    Bounds::new(
        head + point(px(0.0), inset),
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

/// Where a caret at `offset` paints in `layout`, on the row `affinity` names
/// at a soft wrap.
pub(super) fn caret_position(
    layout: &TextLayout,
    offset: usize,
    affinity: Affinity,
) -> Option<Point<Pixels>> {
    if affinity == Affinity::Downstream
        && let Some(start) = wrapped_row_start(layout, offset)
    {
        return Some(start);
    }
    layout.position_for_index(offset)
}

/// The origin of the row a soft wrap at `offset` starts, or `None` when no
/// wrap falls there.
fn wrapped_row_start(layout: &TextLayout, offset: usize) -> Option<Point<Pixels>> {
    let line_height = layout.line_height();
    let mut origin = layout.bounds().origin;
    let mut line_start = 0;
    for line in layout.line_layouts() {
        if offset > line_start + line.len() {
            origin.y += line.size(line_height).height;
            line_start += line.len() + 1;
            continue;
        }
        let shaped = &line.unwrapped_layout;
        let row = line.wrap_boundaries().iter().position(|wrap| {
            line_start + shaped.runs[wrap.run_ix].glyphs[wrap.glyph_ix].index == offset
        })?;
        return Some(origin + point(px(0.0), line_height * (row + 1) as f32));
    }
    None
}

/// Paints the caret at `offset` in `layout`, over the text. A `glyph` is what
/// a solid block covers, on whichever row it shaped, painted again over it.
pub(super) fn paint_caret(
    layout: &TextLayout,
    offset: usize,
    affinity: Affinity,
    glyph: Option<&Range<usize>>,
    paint: CaretPaint,
    window: &mut Window,
) {
    let line_height = layout.line_height();
    let covered = glyph.and_then(|glyph| range_rects(layout, glyph, 0.0, 0.0).into_iter().next());
    let (head, width) = match covered {
        Some(rect) => (rect.origin, rect.size.width),
        None => {
            let Some(head) = caret_position(layout, offset, affinity) else {
                return;
            };
            let width = match paint.shape {
                ui::input::CaretShape::Bar => px(0.0),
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

/// The rectangles a byte range occupies, one per visual row.
pub(super) fn range_rects(
    layout: &gpui::TextLayout,
    range: &Range<usize>,
    pad_x: f32,
    inset_y: f32,
) -> Vec<Bounds<Pixels>> {
    let mut rects = Vec::new();
    let line_height = layout.line_height();
    let mut origin = layout.bounds().origin;
    let mut line_start = 0;
    for line in layout.line_layouts() {
        let shaped = &line.unwrapped_layout;
        // A wrap boundary index is both the end of one row and the start of
        // the next.
        let row_ends = line
            .wrap_boundaries()
            .iter()
            .map(|wrap| shaped.runs[wrap.run_ix].glyphs[wrap.glyph_ix].index)
            .chain([line.len()]);
        let mut row_start = 0;
        for (row, row_end) in row_ends.enumerate() {
            let from = range
                .start
                .saturating_sub(line_start)
                .clamp(row_start, row_end);
            let to = range.end.saturating_sub(line_start).min(row_end);
            let row_x = shaped.x_for_index(row_start);
            let (left, right) = (shaped.x_for_index(from), shaped.x_for_index(to));
            if from < to && right > left {
                rects.push(Bounds::new(
                    origin
                        + point(
                            left - row_x - px(pad_x),
                            line_height * row as f32 + px(inset_y),
                        ),
                    size(
                        right - left + px(2.0 * pad_x),
                        line_height - px(2.0 * inset_y),
                    ),
                ));
            }
            row_start = row_end;
        }
        origin.y += line.size(line_height).height;
        // The newline between two lines is a byte of the text and of neither.
        line_start += line.len() + 1;
    }
    rects
}

/// Resolve the advance in the same shaped line that owns the caret position.
pub(super) fn caret_advance(layout: &TextLayout, offset: usize) -> Option<Pixels> {
    let text = layout.text();
    let mut start = 0;
    for line in layout.line_layouts() {
        let end = start + line.len();
        if offset <= end {
            return ui::input::caret::character_advance(&line, &text[start..end], offset - start);
        }
        start = end + 1;
    }
    None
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
        let out = with_misspellings(vec![run(7)], &[(0..3, red)]);
        let lens: Vec<usize> = out.iter().map(|piece| piece.len).collect();
        assert_eq!(lens, vec![3, 4]);
        let underline = out[0].underline.expect("the word is underlined");
        assert!(underline.wavy);
        assert_eq!(underline.color, Some(red));
        assert!(out[1].underline.is_none());

        // A word spanning two runs (a bold boundary inside it) waves
        // in both, and the total length never changes.
        let out = with_misspellings(vec![run(2), run(5)], &[(1..4, red)]);
        assert_eq!(out.iter().map(|piece| piece.len).sum::<usize>(), 7);
        let waved: Vec<usize> = out
            .iter()
            .filter(|piece| piece.underline.is_some_and(|u| u.wavy))
            .map(|piece| piece.len)
            .collect();
        assert_eq!(waved, vec![1, 2]);

        // No misspellings: runs pass through untouched.
        let out = with_misspellings(vec![run(3)], &[]);
        assert_eq!(out.len(), 1);
        assert!(out[0].underline.is_none());
    }
}
