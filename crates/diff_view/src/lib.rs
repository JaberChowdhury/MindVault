//! Pathfinder-inspired diff viewer, adapted to Bezel/gpui.
//!
//! Visual model extracted/adapted from Pathfinder's split diff view:
//! - Bezier S-curve connector ribbons in the center gutter (split view)
//! - Unified/split row rendering with line gutters and word highlights

mod bezier;
mod model;
mod render;

pub use model::{
    DiffLineKind, DiffRow, DiffSide, DiffViewMode, DiffDisplayRow, DiffNoticeTone,
    MAX_DIFF_LINES, MAX_SPLIT_BLOCK_ROWS, parse_unified_diff, display_rows, word_diff,
};
pub use render::{DiffViewState, render_rows};
