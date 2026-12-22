use gpui::{Anchor, Pixels, Point, Size, point};

pub struct Placement {
    pub available_height: Pixels,
    at: Point<Pixels>,
    anchor: Anchor,
    above: bool,
    viewport: Size<Pixels>,
    margin: Pixels,
    gap: Pixels,
}

impl Placement {
    pub fn new(
        anchor: Anchor,
        at: Point<Pixels>,
        height: Pixels,
        viewport: Size<Pixels>,
        margin: Pixels,
        gap: Pixels,
    ) -> Self {
        let maximum = (viewport.height - margin * 2.).max(Pixels::ZERO);
        let above = (at.y - margin - gap).clamp(Pixels::ZERO, maximum);
        let below = (viewport.height - margin - at.y - gap).clamp(Pixels::ZERO, maximum);
        let prefer_above = matches!(anchor, Anchor::BottomLeft | Anchor::BottomRight);
        let (preferred, other) = if prefer_above {
            (above, below)
        } else {
            (below, above)
        };
        let flip = height > preferred && other > preferred;
        Self {
            // A menu that fits the window at all is given its full
            // height: `origin` clamps it on-screen (flipping first
            // when the other side has more room), so it never needs
            // a scroll area just for opening near an edge. Only a
            // menu taller than the window is capped to the roomier
            // side and scrolls.
            available_height: if height <= maximum {
                maximum
            } else if flip {
                other
            } else {
                preferred
            },
            at,
            anchor,
            above: prefer_above != flip,
            viewport,
            margin,
            gap,
        }
    }

    pub fn origin(&self, size: Size<Pixels>) -> Point<Pixels> {
        let x = if matches!(self.anchor, Anchor::TopRight | Anchor::BottomRight) {
            self.at.x - size.width
        } else {
            self.at.x
        };
        let y = if self.above {
            let y = self.at.y - self.gap - size.height;
            if y < self.margin {
                // Too tall for the room above the anchor but fits
                // the window: bottom-align it rather than pinning
                // it to the top margin with dead space below.
                (self.viewport.height - self.margin - size.height).max(self.margin)
            } else {
                y
            }
        } else {
            self.at.y + self.gap
        };
        point(
            x.clamp(
                self.margin,
                (self.viewport.width - self.margin - size.width).max(self.margin),
            ),
            y.clamp(
                self.margin,
                (self.viewport.height - self.margin - size.height).max(self.margin),
            ),
        )
    }
}
