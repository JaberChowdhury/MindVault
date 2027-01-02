use gpui::{Bounds, Hsla, IntoElement, PathBuilder, Pixels, Window, canvas, fill, point, px, size};

#[derive(Clone, Copy)]
pub struct Connector {
    pub left_top: f32,
    pub left_bottom: f32,
    pub right_top: f32,
    pub right_bottom: f32,
    pub fill_color: Hsla,
    pub stroke_color: Hsla,
}

/// Paints smooth cubic Bezier S-curve ribbons connecting left/right changed
/// blocks in the center gutter (adapted from Pathfinder split diff).
pub fn connector_gutter(
    connectors: Vec<Connector>,
    background: Hsla,
    border: Hsla,
) -> impl IntoElement {
    canvas(
        |_bounds, _window, _cx| {},
        move |bounds: Bounds<Pixels>, _, window: &mut Window, _cx| {
            let x0 = f32::from(bounds.origin.x);
            let y0 = f32::from(bounds.origin.y);
            let w = f32::from(bounds.size.width);
            let h = f32::from(bounds.size.height);
            let x1 = x0 + w;
            let mid_x = x0 + w * 0.5;

            window.paint_quad(fill(bounds, background));
            window.paint_quad(fill(
                Bounds {
                    origin: point(px(x0), px(y0)),
                    size: size(px(theme::layout::LENGTH_1), px(h)),
                },
                border,
            ));
            window.paint_quad(fill(
                Bounds {
                    origin: point(px(x1 - 1.0), px(y0)),
                    size: size(px(theme::layout::LENGTH_1), px(h)),
                },
                border,
            ));

            for conn in &connectors {
                let ly0 = y0 + conn.left_top;
                let ly1 = y0 + conn.left_bottom;
                let ry0 = y0 + conn.right_top;
                let ry1 = y0 + conn.right_bottom;

                let mut ribbon = PathBuilder::fill();
                ribbon.move_to(point(px(x0), px(ly0)));
                ribbon.cubic_bezier_to(
                    point(px(x1), px(ry0)),
                    point(px(mid_x), px(ly0)),
                    point(px(mid_x), px(ry0)),
                );
                ribbon.line_to(point(px(x1), px(ry1)));
                ribbon.cubic_bezier_to(
                    point(px(x0), px(ly1)),
                    point(px(mid_x), px(ry1)),
                    point(px(mid_x), px(ly1)),
                );
                ribbon.close();
                if let Ok(path) = ribbon.build() {
                    window.paint_path(path, conn.fill_color);
                }

                for (ay, by) in [(ly0, ry0), (ly1, ry1)] {
                    let mut edge = PathBuilder::stroke(px(theme::layout::LENGTH_1));
                    edge.move_to(point(px(x0), px(ay)));
                    edge.cubic_bezier_to(
                        point(px(x1), px(by)),
                        point(px(mid_x), px(ay)),
                        point(px(mid_x), px(by)),
                    );
                    if let Ok(path) = edge.build() {
                        window.paint_path(path, conn.stroke_color);
                    }
                }
            }
        },
    )
}
