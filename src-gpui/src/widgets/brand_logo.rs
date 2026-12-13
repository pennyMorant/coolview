use std::f32::consts::PI;

use gpui_kit::{IntoElement, ParentElement, PathBuilder, Point, Styled, canvas, div, hsla, px};

type CubicSeg = ((f32, f32), (f32, f32), (f32, f32), (f32, f32));

/// GPU-rendered vector emblem for Coolview ("Unicursal C-Pulse with Holographic Curtain"):
/// Exact 256x256 coordinate geometry matching `packaging/coolview.svg`.
pub fn brand_logo(size_px: f32) -> impl IntoElement {
    let size_px = size_px.max(12.0).round();
    let radius_px = (size_px * 0.24).round();

    div()
        .w(px(size_px))
        .h(px(size_px))
        .rounded(px(radius_px))
        .bg(hsla(222.0 / 360.0, 0.28, 0.08, 1.0))
        .border_1()
        .border_color(hsla(210.0 / 360.0, 0.30, 0.78, 0.16))
        .overflow_hidden()
        .child(
            canvas(
                move |bounds, _window, _cx| bounds,
                move |bounds, _prepaint, window, _cx| {
                    let ox: f32 = bounds.origin.x.into();
                    let oy: f32 = bounds.origin.y.into();
                    let w: f32 = bounds.size.width.into();
                    let h: f32 = bounds.size.height.into();
                    if w <= 2.0 || h <= 2.0 {
                        return;
                    }

                    let map = |vx: f32, vy: f32| -> Point<gpui_kit::Pixels> {
                        Point::new(px(ox + (vx / 256.0) * w), px(oy + (vy / 256.0) * h))
                    };

                    // Sample the pulse cubic Bezier tail (from (71.3, 172.3) through crest (132.5, 80.0) to (204.0, 108.0))
                    let beziers: [CubicSeg; 4] = [
                        ((71.3, 172.3), (79.5, 182.8), (86.0, 187.0), (94.5, 187.0)),
                        ((94.5, 187.0), (110.0, 187.0), (117.5, 80.0), (132.5, 80.0)),
                        ((132.5, 80.0), (146.5, 80.0), (152.5, 147.0), (166.5, 147.0)),
                        (
                            (166.5, 147.0),
                            (179.5, 147.0),
                            (188.0, 108.0),
                            (204.0, 108.0),
                        ),
                    ];

                    let eval_cubic = |p0: (f32, f32),
                                      p1: (f32, f32),
                                      p2: (f32, f32),
                                      p3: (f32, f32),
                                      t: f32|
                     -> (f32, f32) {
                        let u = 1.0 - t;
                        let u2 = u * u;
                        let u3 = u2 * u;
                        let t2 = t * t;
                        let t3 = t2 * t;
                        (
                            u3 * p0.0 + 3.0 * u2 * t * p1.0 + 3.0 * u * t2 * p2.0 + t3 * p3.0,
                            u3 * p0.1 + 3.0 * u2 * t * p1.1 + 3.0 * u * t2 * p2.1 + t3 * p3.1,
                        )
                    };

                    // Adaptive segment budget proportional to rendered pixel size `w`
                    let arc_steps: usize = ((w * 0.45).round() as usize).clamp(16, 28);
                    let bezier_steps: usize = ((w * 0.22).round() as usize).clamp(8, 14);

                    // 1. Sheer holographic ice-blue curtain beneath the pulse wave (segments 1..=3)
                    let mut curtain = PathBuilder::fill();
                    curtain.move_to(map(94.5, 192.0));
                    curtain.line_to(map(94.5, 187.0));
                    for &(p0, p1, p2, p3) in beziers.iter().skip(1) {
                        for step in 1..=bezier_steps {
                            let (vx, vy) =
                                eval_cubic(p0, p1, p2, p3, step as f32 / bezier_steps as f32);
                            curtain.line_to(map(vx, vy));
                        }
                    }
                    curtain.line_to(map(204.0, 192.0));
                    curtain.close();
                    if let Ok(path) = curtain.build() {
                        window.paint_path(path, hsla(199.0 / 360.0, 0.92, 0.60, 0.24));
                    }

                    // 2. Unicursal circular 'C' arc: center (128,128), R=72, from -42 deg CCW to -218 deg (+142 deg)
                    let stroke_w = ((20.0 / 256.0) * w).max(1.8);
                    let mut c_stroke = PathBuilder::stroke(px(stroke_w));
                    let start_deg = -42.0_f32;
                    let end_deg = -218.0_f32;
                    for i in 0..=arc_steps {
                        let deg = start_deg + (end_deg - start_deg) * (i as f32 / arc_steps as f32);
                        let rad = deg * (PI / 180.0);
                        let vx = 128.0 + 72.0 * rad.cos();
                        let vy = 128.0 + 72.0 * rad.sin();
                        if i == 0 {
                            c_stroke.move_to(map(vx, vy));
                        } else {
                            c_stroke.line_to(map(vx, vy));
                        }
                    }
                    // Continue seamlessly through the 4 tangent-matched pulse Bezier segments
                    for &(p0, p1, p2, p3) in &beziers {
                        for step in 1..=bezier_steps {
                            let (vx, vy) =
                                eval_cubic(p0, p1, p2, p3, step as f32 / bezier_steps as f32);
                            c_stroke.line_to(map(vx, vy));
                        }
                    }
                    if let Ok(path) = c_stroke.build() {
                        window.paint_path(path, hsla(198.0 / 360.0, 0.95, 0.78, 1.0));
                    }

                    // Crisp white crest highlight over the inner pulse peak
                    let mut crest = PathBuilder::stroke(px((stroke_w * 0.88).max(1.5)));
                    crest.move_to(map(94.5, 187.0));
                    for &(p0, p1, p2, p3) in beziers.iter().skip(1) {
                        for step in 1..=bezier_steps {
                            let (vx, vy) =
                                eval_cubic(p0, p1, p2, p3, step as f32 / bezier_steps as f32);
                            crest.line_to(map(vx, vy));
                        }
                    }
                    if let Ok(path) = crest.build() {
                        window.paint_path(path, hsla(200.0 / 360.0, 1.0, 0.96, 0.92));
                    }
                },
            )
            .size_full(),
        )
}
