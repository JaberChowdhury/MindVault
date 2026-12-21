//! Obsidian spellings CommonMark does not read: `%%comments%%` and
//! callouts, plus the HTML containers that arrive as several blocks.
//!
//! Comments are lifted out before CommonMark sees the source — the same
//! trick [`super::lift`] plays for registered marks, and for the same
//! reason: a comment's content is literal, may span paragraphs, and may
//! hold markdown that must not be read as markdown. Each comment becomes
//! one placeholder character in the lifted source; after the parse the
//! placeholder is swapped back for the comment's text under a
//! [`Mark::Comment`], so the document holds the words and the preview
//! can hide them.
//!
//! Callouts need no lift: a `[!faq]- Title` first line survives the
//! ordinary parse as paragraph text inside its blockquote (the five GFM
//! kinds alone on a line are already claimed by pulldown), so a
//! post-pass over quote runs promotes it.

use super::*;

/// The placeholder a lifted comment leaves in the source, followed by
/// its index in private-use digits.
const COMMENT: char = '\u{E200}';
const DIGIT: u32 = 0xE210;

/// The source with every `%%comment%%` replaced by its placeholder, the
/// comments themselves, and the alignment back to the original offsets
/// (the shape [`super::lift`] answers in).
pub(super) fn lift_comments(source: &str) -> (String, Vec<String>, Vec<(usize, usize)>) {
    if !source.contains("%%") {
        return (source.to_string(), Vec::new(), Vec::new());
    }
    let skipped = literal(source);
    let mut out = String::with_capacity(source.len());
    let mut comments: Vec<String> = Vec::new();
    let mut aligned = Vec::new();
    let mut at = 0usize;
    while at < source.len() {
        if let Some(range) = skipped
            .iter()
            .find(|range| range.start <= at && at < range.end)
        {
            out.push_str(&source[at..range.end]);
            at = range.end;
            continue;
        }
        let rest = &source[at..];
        if rest.starts_with("\\%") {
            out.push_str("\\%");
            at += 2;
            continue;
        }
        if rest.starts_with("%%")
            && let Some(close) = rest[2..].find("%%")
        {
            let content = &rest[2..2 + close];
            out.push(COMMENT);
            for digit in comments.len().to_string().chars() {
                let code = DIGIT + digit.to_digit(10).unwrap_or(0);
                out.push(char::from_u32(code).unwrap_or(COMMENT));
            }
            comments.push(content.to_string());
            at += 2 + close + 2;
            aligned.push((out.len(), at));
            continue;
        }
        let c = rest.chars().next().unwrap_or_default();
        out.push(c);
        at += c.len_utf8();
    }
    (out, comments, aligned)
}

/// Swap every comment placeholder in `doc` back for its text.
pub(super) fn settle_comments(doc: &mut Doc, comments: &[String]) {
    if comments.is_empty() {
        return;
    }
    for block in &mut doc.blocks {
        if let BlockKind::Html(raw) = &mut block.kind {
            *raw = settle_raw(raw, comments);
        }
        if let Some(title) = block
            .quote
            .as_mut()
            .and_then(|quote| quote.alert.as_mut())
            .and_then(|callout| callout.title.as_mut())
        {
            *title = settle_raw(title, comments);
        }
        let one_line = matches!(
            block.kind,
            BlockKind::Heading { .. } | BlockKind::Table { .. }
        );
        for part in block.parts() {
            if let Some(text) = block.text_at_mut(part) {
                settle_text(text, comments, one_line);
            }
        }
    }
}

/// Placeholders in a raw string (an HTML block, a callout title) go back
/// to their `%%…%%` spelling: those places hold source, not marks.
fn settle_raw(raw: &str, comments: &[String]) -> String {
    if !raw.contains(COMMENT) {
        return raw.to_string();
    }
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(at) = rest.find(COMMENT) {
        out.push_str(&rest[..at]);
        let (ix, width) = placeholder(&rest[at..]);
        match ix.and_then(|ix| comments.get(ix)) {
            Some(content) => {
                out.push_str("%%");
                out.push_str(content);
                out.push_str("%%");
            }
            None => out.push(COMMENT),
        }
        rest = &rest[at + width..];
    }
    out.push_str(rest);
    out
}

/// The comment index a placeholder at the head of `tail` names, and its
/// byte width.
fn placeholder(tail: &str) -> (Option<usize>, usize) {
    let mut width = COMMENT.len_utf8();
    let mut ix: Option<usize> = None;
    for c in tail[COMMENT.len_utf8()..].chars() {
        let code = c as u32;
        if !(DIGIT..DIGIT + 10).contains(&code) {
            break;
        }
        ix = Some(ix.unwrap_or(0) * 10 + (code - DIGIT) as usize);
        width += c.len_utf8();
    }
    (ix, width)
}

fn settle_text(text: &mut Text, comments: &[String], one_line: bool) {
    let mut from = 0;
    while let Some(found) = text.text[from..].find(COMMENT) {
        let at = from + found;
        let (ix, width) = placeholder(&text.text[at..]);
        let Some(content) = ix.and_then(|ix| comments.get(ix)) else {
            // Not a placeholder this parse planted — a private-use
            // character the author typed. Leave it and move past it.
            from = at + width;
            continue;
        };
        let content = if one_line {
            content.replace('\n', " ")
        } else {
            content.clone()
        };
        let end = at + width;
        let delta = content.len() as isize - width as isize;
        for span in &mut text.marks {
            if span.range.start >= end {
                span.range.start = (span.range.start as isize + delta) as usize;
                span.range.end = (span.range.end as isize + delta) as usize;
            } else if span.range.end >= end {
                // A mark over the placeholder is a mark over the comment.
                span.range.end = (span.range.end as isize + delta) as usize;
            } else if span.range.end > at {
                span.range.end = at;
            }
        }
        text.text.replace_range(at..end, &content);
        text.marks.push(MarkSpan {
            range: at..at + content.len(),
            mark: Mark::Comment,
        });
        text.marks.sort_by(|a, b| {
            a.range
                .start
                .cmp(&b.range.start)
                .then(b.range.end.cmp(&a.range.end))
        });
    }
}

/// Promote a quote whose first block opens with a callout marker line
/// into the callout it spells. The marker line leaves the text; the
/// callout rides on every block of the run, the way a GFM alert does.
/// Adjacent callouts separated by a blank line are one blockquote to
/// CommonMark, so a later paragraph in the run that opens with a
/// marker starts the next callout there, the way Obsidian reads it.
pub(super) fn settle_callouts(doc: &mut Doc, starts: &mut Vec<usize>, source: &str) {
    // Runs are read once: promoting a callout changes the quote value
    // on its run, but not where runs begin, and a removed marker
    // paragraph removes its run entry with it.
    let mut runs = crate::doc::quote_runs(
        doc.blocks
            .iter()
            .map(|block| (block.quote.clone(), block.indent)),
    );
    let mut ix = 0;
    while ix < doc.blocks.len() {
        let Some(run) = runs.get(ix).copied().flatten() else {
            ix += 1;
            continue;
        };
        // The head of a run that already carries a callout is a GFM
        // alert pulldown read; a later paragraph may still open the
        // next callout in the same blockquote.
        if run.first
            && doc.blocks[ix]
                .quote
                .as_ref()
                .is_none_or(|quote| quote.alert.is_some())
        {
            ix += 1;
            continue;
        }
        if !run.first && !matches!(doc.blocks[ix].kind, BlockKind::Paragraph(_)) {
            ix += 1;
            continue;
        }
        let Some(text) = doc.blocks[ix].text_at(Part::Body).cloned() else {
            ix += 1;
            continue;
        };
        let first_line = text.text.split('\n').next().unwrap_or_default();
        let Some(callout) = Callout::parse_marker(first_line) else {
            ix += 1;
            continue;
        };
        // An escaped marker (`> \[!TIP\]`) is text the author fenced
        // off from meaning anything; pulldown has already taken the
        // backslash out of the text, so the source is the only place
        // the escape still exists.
        if let Some(start) = starts.get(ix)
            && let Some(line) = source[*start..].lines().next()
            && line.contains("\\[!")
        {
            ix += 1;
            continue;
        }
        // The run this callout heads: following blocks in the same
        // quote, up to the next paragraph that opens a callout of its
        // own.
        let mut end = ix + 1;
        while end < doc.blocks.len() && runs[end].is_some_and(|run| !run.first) {
            if matches!(doc.blocks[end].kind, BlockKind::Paragraph(_))
                && doc.blocks[end].text_at(Part::Body).is_some_and(|text| {
                    Callout::parse_marker(text.text.split('\n').next().unwrap_or_default())
                        .is_some()
                })
                && !starts
                    .get(end)
                    .and_then(|start| source[*start..].lines().next())
                    .is_some_and(|line| line.contains("\\[!"))
            {
                break;
            }
            end += 1;
        }
        let cut = (first_line.len() + 1).min(text.text.len());
        let mut body = text;
        body.text.drain(..cut);
        body.marks = body
            .marks
            .into_iter()
            .filter_map(|span| {
                let start = span.range.start.saturating_sub(cut);
                let end = span.range.end.saturating_sub(cut);
                // An empty mark at the cut is the body's first thing
                // (an image with no alt at the head of the body line),
                // not part of the marker line.
                (span.range.end > cut
                    || (span.range.end == cut && span.range.start == span.range.end))
                    .then_some(MarkSpan {
                        range: start..end,
                        mark: span.mark,
                    })
            })
            .collect();
        // Blank quote lines between the marker and the body leave the
        // body starting with newlines the ordinary parse would have
        // trimmed from a paragraph of its own.
        let lead = body.text.len() - body.text.trim_start_matches('\n').len();
        if lead > 0 {
            body.text.drain(..lead);
            for span in &mut body.marks {
                span.range.start = span.range.start.saturating_sub(lead);
                span.range.end = span.range.end.saturating_sub(lead);
            }
        }
        let trail = body.text.len() - body.text.trim_end_matches('\n').len();
        if trail > 0 {
            let keep = body.text.len() - trail;
            body.text.truncate(keep);
            for span in &mut body.marks {
                span.range.start = span.range.start.min(keep);
                span.range.end = span.range.end.min(keep);
            }
        }
        for block in &mut doc.blocks[ix..end] {
            if let Some(quote) = &mut block.quote {
                quote.alert = Some(callout.clone());
            }
        }
        if body.text.is_empty()
            && body.marks.is_empty()
            && end == ix + 1
            && ix > 0
            && doc.blocks[ix - 1]
                .quote
                .as_ref()
                .and_then(|quote| quote.alert.as_ref())
                == Some(&callout)
        {
            // A repeated marker with nothing under it, identical to the
            // callout above: the two are one run to every reader of the
            // model, and keeping the empty paragraph would write a
            // stray `>` that the next parse drops.
            doc.blocks.remove(ix);
            runs.remove(ix);
            if ix < starts.len() {
                starts.remove(ix);
            }
            continue;
        }
        if body.text.is_empty() && body.marks.is_empty() && end > ix + 1 {
            // The marker stood in a paragraph of its own; the body is the
            // blocks after it, and an empty paragraph in front of them
            // would write back as a stray `>` line.
            doc.blocks.remove(ix);
            runs.remove(ix);
            if ix < starts.len() {
                starts.remove(ix);
            }
            continue;
        }
        // A body that is nothing but an image or a bookmark link was
        // kept a paragraph by the marker line above it; with the marker
        // gone it is the block the ordinary parse would have made, and
        // anything else would change shape on the next save.
        let promoted = match body.marks.as_slice() {
            [
                MarkSpan {
                    range,
                    mark: Mark::Image(url),
                },
            ] if range.start == 0 && range.end == body.text.len() => {
                let (caption, width) = super::split_width(&body.text);
                Some(BlockKind::Image {
                    url: url.url.clone(),
                    alt: Text::plain(caption.to_string()),
                    width,
                    title: url.title.clone(),
                    reference: url.reference.clone(),
                })
            }
            [
                MarkSpan {
                    range,
                    mark: Mark::Mention { url, form },
                },
            ] if range.start == 0
                && range.end == body.text.len()
                && *form != Form::Chip
                && body.text == *url
                && super::is_link(url) =>
            {
                Some(BlockKind::Bookmark {
                    url: url.clone(),
                    form: *form,
                })
            }
            _ => None,
        };
        match promoted {
            Some(kind) if matches!(doc.blocks[ix].kind, BlockKind::Paragraph(_)) => {
                doc.blocks[ix].kind = kind;
            }
            _ => {
                if let Some(slot) = doc.blocks[ix].text_at_mut(Part::Body) {
                    *slot = body;
                }
            }
        }
        ix = end;
    }
    // An empty marker-only callout beside an identical callout is one
    // run to the model: keeping the empty paragraph writes a stray
    // `>` line the next parse reads as part of its neighbour. Drop
    // the empty duplicate; a lone empty callout stays.
    let mut ix = 0;
    while ix < doc.blocks.len() {
        let alert = doc.blocks[ix]
            .quote
            .as_ref()
            .and_then(|quote| quote.alert.clone());
        let empty = matches!(
            &doc.blocks[ix].kind,
            BlockKind::Paragraph(text) if text.text.is_empty() && text.marks.is_empty()
        );
        let neighbour_same = [ix.checked_sub(1), ix.checked_add(1)]
            .into_iter()
            .flatten()
            .any(|at| {
                doc.blocks.get(at).is_some_and(|block| {
                    block.quote.as_ref().and_then(|quote| quote.alert.as_ref()) == alert.as_ref()
                        && block.indent == doc.blocks[ix].indent
                })
            });
        if empty && alert.is_some() && neighbour_same {
            doc.blocks.remove(ix);
            if ix < starts.len() {
                starts.remove(ix);
            }
        } else {
            ix += 1;
        }
    }
}

/// Container elements whose markdown body arrives as its own blocks,
/// between an opening and a closing HTML block: `<details>` around a
/// paragraph, a `<div>` around a list. Merged back into one raw block
/// so the fold, the wrapper and the round trip are one thing. The body
/// is written with the ordinary serializer, so what merges is exactly
/// what the next parse reads.
const CONTAINERS: [&str; 10] = [
    "details",
    "div",
    "section",
    "article",
    "aside",
    "figure",
    "blockquote",
    "table",
    "ul",
    "ol",
];

pub(super) fn merge_containers(doc: &mut Doc, starts: &mut Vec<usize>) {
    let mut ix = 0;
    while ix < doc.blocks.len() {
        let Some(name) = opening_container(&doc.blocks[ix].kind) else {
            ix += 1;
            continue;
        };
        // Walk to the block that closes it, counting nested opens of the
        // same element in the HTML blocks between.
        let mut depth = 1usize;
        let mut close = None;
        for (at, block) in doc.blocks.iter().enumerate().skip(ix + 1) {
            if block.quote != doc.blocks[ix].quote {
                break;
            }
            if let BlockKind::Html(raw) = &block.kind {
                depth = depth
                    .saturating_add(count_tags(raw, &name, false))
                    .saturating_sub(count_tags(raw, &name, true));
                if depth == 0 {
                    close = Some(at);
                    break;
                }
            }
        }
        let Some(close) = close else {
            ix += 1;
            continue;
        };
        let opening = match &doc.blocks[ix].kind {
            BlockKind::Html(raw) => raw.trim().to_string(),
            _ => String::new(),
        };
        let closing = match &doc.blocks[close].kind {
            BlockKind::Html(raw) => raw.trim().to_string(),
            _ => String::new(),
        };
        let body = crate::serialize::serialize(&Doc {
            blocks: doc.blocks[ix + 1..close].to_vec(),
        });
        let mut raw = opening;
        if !body.trim().is_empty() {
            raw.push_str("\n\n");
            raw.push_str(body.trim());
        }
        raw.push_str("\n\n");
        raw.push_str(&closing);
        doc.blocks[ix].kind = BlockKind::Html(raw);
        doc.blocks.drain(ix + 1..=close);
        if close < starts.len() {
            starts.drain(ix + 1..=close);
        }
        ix += 1;
    }
}

/// The container element a raw block opens without closing, if any.
fn opening_container(kind: &BlockKind) -> Option<String> {
    let BlockKind::Html(raw) = kind else {
        return None;
    };
    let name = crate::raw_html::first_element(raw)?;
    if !CONTAINERS.contains(&name.as_str()) {
        return None;
    }
    (count_tags(raw, &name, false) > count_tags(raw, &name, true)).then_some(name)
}

/// How many `<name …>` (or `</name>`) tags `raw` holds. A substring
/// count, not a parse: `<div>` inside a quoted attribute is the rare
/// lie this accepts, and the merge it could cause still round-trips.
fn count_tags(raw: &str, name: &str, closing: bool) -> usize {
    let lower = raw.to_ascii_lowercase();
    if closing {
        return lower.matches(&format!("</{name}>")).count()
            + lower.matches(&format!("</{name} ")).count();
    }
    let mut count = 0;
    let mut rest = lower.as_str();
    while let Some(at) = rest.find(&format!("<{name}")) {
        let after = &rest[at + name.len() + 1..];
        if after.starts_with(['>', ' ', '\t', '\n', '/']) && !after.starts_with("/>") {
            // A self-closing `<div/>` opens nothing.
            let tag = &rest[at..];
            if !tag[..tag.find('>').unwrap_or(tag.len())].ends_with('/') {
                count += 1;
            }
        }
        rest = &rest[at + name.len() + 1..];
    }
    count
}
