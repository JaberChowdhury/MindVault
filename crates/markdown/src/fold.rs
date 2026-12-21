//! Folding: which blocks a folded heading or list item hides.
//!
//! Pure, like [`crate::doc`] and [`crate::edit`]: a fold is view state over
//! the flat block list, never document content, so nothing here mutates a
//! [`Doc`] and a folded note serializes exactly as an unfolded one does.
//! The editor owns the set of folded root blocks; this module answers what
//! that set means — what is foldable, what a fold hides, and which fold a
//! progressive fold-more / fold-less press lands on.
//!
//! Two kinds, matching Obsidian's Editor settings:
//!
//! * **Fold heading** — a heading hides everything under it, up to the
//!   next heading of its level or above (subheadings included).
//! * **Fold indent** — a block hides the blocks nested under it (deeper
//!   `indent`), which in practice is a list item hiding its children and
//!   their continuation blocks. Blank paragraphs do not end the run: a
//!   loose list is still one list.
//!
//! A fold rooted inside a blockquote ends where the quote does; a fold
//! rooted outside one reaches across quoted blocks, as a heading section
//! containing a callout should.

use std::collections::BTreeSet;
use std::ops::Range;

use crate::doc::{Block, BlockKind, SharedBlock};

/// Which folding affordances are on. Obsidian's "Fold heading" and
/// "Fold indent" Editor toggles; both on by default there and here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FoldOptions {
    pub heading: bool,
    pub indent: bool,
}

impl Default for FoldOptions {
    fn default() -> Self {
        Self {
            heading: true,
            indent: true,
        }
    }
}

/// What kind of fold a block roots.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FoldKind {
    Heading,
    Indent,
}

/// The blocks `root` hides when folded — `root + 1..end`, never including
/// the root itself — or `None` when there is nothing under it to hide.
/// Options are not consulted: this is the shape of the fold, and
/// [`foldable`] is the gate.
pub fn fold_range(blocks: &[SharedBlock], root: usize) -> Option<Range<usize>> {
    let block = blocks.get(root)?;
    let end = match &block.kind {
        BlockKind::Heading { level, .. } => {
            let mut end = root + 1;
            while end < blocks.len() {
                let next = &blocks[end];
                if block.quote.is_some() && next.quote != block.quote {
                    break;
                }
                if matches!(&next.kind, BlockKind::Heading { level: next_level, .. } if next_level <= level)
                {
                    break;
                }
                end += 1;
            }
            end
        }
        _ => {
            // Deeper blocks, with blank paragraphs ridden over (a loose
            // list) but not trailing: the range ends at the last block
            // that is actually nested, so the blank line after a folded
            // list stays visible as the gap it is.
            let mut end = root + 1;
            let mut scan = root + 1;
            while scan < blocks.len() {
                let next = &blocks[scan];
                if block.quote.is_some() && next.quote != block.quote {
                    break;
                }
                if next.indent > block.indent {
                    scan += 1;
                    end = scan;
                } else if is_blank(next) {
                    scan += 1;
                } else {
                    break;
                }
            }
            end
        }
    };
    (end > root + 1).then_some(root + 1..end)
}

fn is_blank(block: &Block) -> bool {
    matches!(&block.kind, BlockKind::Paragraph(text) if text.text.trim().is_empty())
}

/// The fold `ix` can root under `options`, if any. A heading is a heading
/// fold even when deeper blocks follow it; everything else folds by
/// indent, and only when something is nested under it.
pub fn foldable(blocks: &[SharedBlock], ix: usize, options: FoldOptions) -> Option<FoldKind> {
    let kind = fold_kind(blocks, ix, options)?;
    fold_range(blocks, ix).is_some().then_some(kind)
}

/// The kind of fold `ix` would root under `options`, without checking
/// whether anything is actually under it — the cheap half of
/// [`foldable`], for callers about to compute the range anyway.
fn fold_kind(blocks: &[SharedBlock], ix: usize, options: FoldOptions) -> Option<FoldKind> {
    let block = blocks.get(ix)?;
    let kind = match block.kind {
        BlockKind::Heading { .. } => FoldKind::Heading,
        _ => FoldKind::Indent,
    };
    let allowed = match kind {
        FoldKind::Heading => options.heading,
        FoldKind::Indent => options.indent,
    };
    allowed.then_some(kind)
}

/// Every block that can root a fold under `options`, in document order.
pub fn all_foldable(blocks: &[SharedBlock], options: FoldOptions) -> Vec<usize> {
    (0..blocks.len())
        .filter(|ix| foldable(blocks, *ix, options).is_some())
        .collect()
}

/// Which blocks the folded roots in `folded` hide. A root that is no
/// longer foldable under `options` (its section was deleted, or its kind
/// was switched off in settings) hides nothing, so stale state degrades
/// to visible text rather than to missing text. Roots themselves are
/// never hidden by their own fold, though an outer fold can hide an
/// inner root — its fold is remembered for when the outer one opens.
pub fn hidden(blocks: &[SharedBlock], folded: &BTreeSet<usize>, options: FoldOptions) -> Vec<bool> {
    let mut hidden = vec![false; blocks.len()];
    // Roots arrive in document order. A root already inside a covered
    // range adds nothing when the covering fold contains its whole
    // range — always true under a heading fold, and for an indent fold
    // inside an indent fold — so fold-all on a large note stays linear
    // instead of rescanning every nested section. The one shape that
    // can reach past its cover, a heading folded inside a list fold,
    // is computed in full.
    let mut covered_until = 0usize;
    let mut covering_is_heading = false;
    for root in folded {
        let Some(kind) = fold_kind(blocks, *root, options) else {
            continue;
        };
        if *root < covered_until && (covering_is_heading || kind == FoldKind::Indent) {
            continue;
        }
        if let Some(range) = fold_range(blocks, *root) {
            if range.end > covered_until {
                covered_until = range.end;
                covering_is_heading = kind == FoldKind::Heading;
            }
            for slot in &mut hidden[range] {
                *slot = true;
            }
        }
    }
    hidden
}

/// The foldable blocks whose range contains `ix`, plus `ix` itself when
/// it is foldable, shallowest first. The caret's outline ancestry: for a
/// paragraph under `## B` under `# A` this is `[A, B]`.
pub fn enclosing(blocks: &[SharedBlock], ix: usize, options: FoldOptions) -> Vec<usize> {
    let mut out: Vec<usize> = (0..=ix.min(blocks.len().saturating_sub(1)))
        .filter(|root| {
            foldable(blocks, *root, options).is_some()
                && (*root == ix
                    || fold_range(blocks, *root).is_some_and(|range| range.contains(&ix)))
        })
        .collect();
    // Ancestors start before what they contain, so document order is
    // shallow-to-deep; the sort only guards the self case.
    out.sort_unstable();
    out
}

/// What "toggle fold on the current line" acts on: the caret's block when
/// it can fold, else the deepest foldable block containing it — folding
/// from inside a section folds the section.
pub fn toggle_target(blocks: &[SharedBlock], ix: usize, options: FoldOptions) -> Option<usize> {
    enclosing(blocks, ix, options).pop()
}

/// What one "fold more" press folds: the deepest unfolded foldable block
/// at or containing the caret. Repeated presses walk outward — list,
/// then subheading, then heading — which is the progressive collapse
/// Obsidian's command performs under the cursor.
pub fn fold_more_target(
    blocks: &[SharedBlock],
    folded: &BTreeSet<usize>,
    ix: usize,
    options: FoldOptions,
) -> Option<usize> {
    enclosing(blocks, ix, options)
        .into_iter()
        .rev()
        .find(|root| !folded.contains(root))
}

/// What one "fold less" press unfolds. A folded block under the caret
/// opens first; otherwise the outermost visible fold inside the caret's
/// section opens, so repeated presses reveal one level at a time and an
/// inner fold survives its parent opening.
pub fn fold_less_target(
    blocks: &[SharedBlock],
    folded: &BTreeSet<usize>,
    ix: usize,
    options: FoldOptions,
) -> Option<usize> {
    if folded.contains(&ix) && foldable(blocks, ix, options).is_some() {
        return Some(ix);
    }
    let scope = enclosing(blocks, ix, options)
        .pop()
        .and_then(|root| fold_range(blocks, root))
        .unwrap_or(0..blocks.len());
    let hidden = hidden(blocks, folded, options);
    folded
        .iter()
        .copied()
        .filter(|root| {
            scope.contains(root)
                && !hidden.get(*root).copied().unwrap_or(true)
                && foldable(blocks, *root, options).is_some()
        })
        .min()
}

/// The next visible block after `ix` (exclusive), or `None` at the end.
/// Caret motion skips hidden blocks with this rather than landing in one.
pub fn next_visible(hidden: &[bool], ix: usize) -> Option<usize> {
    (ix + 1..hidden.len()).find(|next| !hidden[*next])
}

/// The previous visible block before `ix` (exclusive).
pub fn prev_visible(hidden: &[bool], ix: usize) -> Option<usize> {
    (0..ix.min(hidden.len())).rev().find(|prev| !hidden[*prev])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse;

    fn blocks(source: &str) -> Vec<SharedBlock> {
        parse(source).blocks
    }

    const NOTE: &str = "\
# Alpha

Alpha body.

## Beta

Beta body.

- one
  - one-a
    - one-a-i
  - one-b
- two

## Gamma

Gamma body.

# Delta

Delta body.
";

    #[test]
    fn heading_fold_hides_up_to_the_next_peer() {
        let blocks = blocks(NOTE);
        // 0:# Alpha 1:body 2:## Beta 3:body 4..8:list 9:## Gamma ...
        assert_eq!(fold_range(&blocks, 2), Some(3..9));
        assert_eq!(fold_range(&blocks, 0), Some(1..11));
        assert_eq!(fold_range(&blocks, 9), Some(10..11));
        // The last heading hides its body and nothing past the document.
        let last = blocks.len() - 2;
        assert_eq!(fold_range(&blocks, last), Some(last + 1..blocks.len()));
    }

    #[test]
    fn heading_with_nothing_under_it_is_not_foldable() {
        let blocks = blocks("# A\n\n# B\n\nbody\n");
        assert_eq!(fold_range(&blocks, 0), None);
        assert_eq!(foldable(&blocks, 0, FoldOptions::default()), None);
        assert_eq!(
            foldable(&blocks, 1, FoldOptions::default()),
            Some(FoldKind::Heading)
        );
    }

    #[test]
    fn list_fold_hides_only_its_children() {
        let blocks = blocks(NOTE);
        // 4:- one 5:- one-a 6:- one-a-i 7:- one-b 8:- two
        assert_eq!(fold_range(&blocks, 4), Some(5..8));
        assert_eq!(fold_range(&blocks, 5), Some(6..7));
        assert_eq!(fold_range(&blocks, 7), None);
        assert_eq!(fold_range(&blocks, 8), None);
        assert_eq!(
            foldable(&blocks, 4, FoldOptions::default()),
            Some(FoldKind::Indent)
        );
    }

    #[test]
    fn loose_list_blanks_do_not_end_a_fold() {
        // The parser keeps no blank block between loose items; the
        // child is simply the next block.
        let tight = blocks("- one\n\n  - child\n\n- two\n");
        assert_eq!(fold_range(&tight, 0), Some(1..2));
        // A blank paragraph that does survive parsing (between a list
        // item and its indented continuation) is ridden over, and a
        // trailing blank is not swallowed.
        let loose = blocks("- one\n\n  continuation\n\n- two\n");
        let range = fold_range(&loose, 0).expect("continuation folds");
        assert!(range.end < loose.len(), "{range:?}");
        assert!(range.len() >= 1);
    }

    #[test]
    fn options_gate_each_kind() {
        let blocks = blocks(NOTE);
        let no_heading = FoldOptions {
            heading: false,
            indent: true,
        };
        let no_indent = FoldOptions {
            heading: true,
            indent: false,
        };
        assert_eq!(foldable(&blocks, 0, no_heading), None);
        assert_eq!(foldable(&blocks, 4, no_heading), Some(FoldKind::Indent));
        assert_eq!(foldable(&blocks, 4, no_indent), None);
        assert_eq!(foldable(&blocks, 0, no_indent), Some(FoldKind::Heading));
    }

    #[test]
    fn hidden_unions_folds_and_ignores_stale_roots() {
        let blocks = blocks(NOTE);
        let folded: BTreeSet<usize> = [2, 4, 999].into_iter().collect();
        let hidden = hidden(&blocks, &folded, FoldOptions::default());
        // Beta's section (3..9) covers the list fold too; roots stay.
        assert!(!hidden[2]);
        assert!(hidden[3..9].iter().all(|slot| *slot));
        assert!(!hidden[9]);
        // A root whose kind is switched off hides nothing.
        let off = FoldOptions {
            heading: false,
            indent: false,
        };
        assert!(
            super::hidden(&blocks, &folded, off)
                .iter()
                .all(|slot| !*slot)
        );
    }

    #[test]
    fn enclosing_is_the_outline_ancestry() {
        let blocks = blocks(NOTE);
        assert_eq!(enclosing(&blocks, 3, FoldOptions::default()), vec![0, 2]);
        assert_eq!(
            enclosing(&blocks, 6, FoldOptions::default()),
            vec![0, 2, 4, 5]
        );
        assert_eq!(enclosing(&blocks, 0, FoldOptions::default()), vec![0]);
        assert_eq!(toggle_target(&blocks, 3, FoldOptions::default()), Some(2));
        assert_eq!(toggle_target(&blocks, 4, FoldOptions::default()), Some(4));
    }

    #[test]
    fn fold_more_walks_outward_and_fold_less_reveals() {
        let blocks = blocks(NOTE);
        let options = FoldOptions::default();
        let mut folded = BTreeSet::new();
        // Caret in Beta's body: Beta first, then Alpha.
        assert_eq!(fold_more_target(&blocks, &folded, 3, options), Some(2));
        folded.insert(2);
        assert_eq!(fold_more_target(&blocks, &folded, 2, options), Some(0));
        folded.insert(0);
        assert_eq!(fold_more_target(&blocks, &folded, 0, options), None);
        // Fold less on the folded Alpha opens Alpha, leaving Beta folded.
        assert_eq!(fold_less_target(&blocks, &folded, 0, options), Some(0));
        folded.remove(&0);
        // Caret on Alpha with Beta folded inside: reveal Beta.
        assert_eq!(fold_less_target(&blocks, &folded, 0, options), Some(2));
    }

    #[test]
    fn fold_less_opens_the_outer_list_before_the_inner() {
        let blocks = blocks(NOTE);
        let options = FoldOptions::default();
        let folded: BTreeSet<usize> = [4, 5].into_iter().collect();
        assert_eq!(fold_less_target(&blocks, &folded, 2, options), Some(4));
    }

    #[test]
    fn visible_steps_skip_hidden_blocks() {
        let hidden = vec![false, true, true, false, true];
        assert_eq!(next_visible(&hidden, 0), Some(3));
        assert_eq!(next_visible(&hidden, 3), None);
        assert_eq!(prev_visible(&hidden, 3), Some(0));
        assert_eq!(prev_visible(&hidden, 0), None);
    }

    #[test]
    fn quoted_heading_fold_ends_with_the_quote() {
        let blocks = blocks("> # Inside\n>\n> quoted body\n\noutside\n");
        let range = fold_range(&blocks, 0).expect("quoted heading folds");
        assert!(range.end < blocks.len(), "{range:?} of {}", blocks.len());
    }
}
