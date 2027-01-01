// src/icons.rs
//
// Precision CAD Vector Icon Set drawn directly with `egui::Painter`.
//   • Normalized 16×16 geometric coordinate space → infinitely crisp at any DPI
//   • 100% theme-reactive (automatically inherits active ThemeTokens foreground / accent)
//   • Zero external image assets or crate dependencies

use eframe::egui::{self, Color32, CornerRadius, Pos2, Rect, Stroke, StrokeKind};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    // Sidebar & Workspace Navigation
    Database,
    FolderClosed,
    FolderOpen,
    Wave,
    Formula,
    MatrixGrid,
    CaseCurve,
    Sliders,
    SimLoop,
    Deploy,

    // Datasets Plot Modes & Controls
    PlotDistributed,
    PlotOverlay,
    PlotCommon,
    ZoomLock,
    ZoomUnlock,
    MarkRange,
    Layers,

    // Case Sub-Tabs & Ribbon Actions
    VariablesTable,
    ConstraintLock,
    StepModels,
    PredictFit,
    Play,
    Promote,
    Plus,
    Save,
    Clone,
    ArrowUp,
    ArrowDown,
    Help,
}

#[inline]
fn p(rect: Rect, x: f32, y: f32) -> Pos2 {
    Pos2::new(
        rect.min.x + (x / 16.0) * rect.width(),
        rect.min.y + (y / 16.0) * rect.height(),
    )
}

#[inline]
fn subrect(rect: Rect, x0: f32, y0: f32, x1: f32, y1: f32) -> Rect {
    Rect::from_min_max(p(rect, x0, y0), p(rect, x1, y1))
}

fn polyline(painter: &egui::Painter, rect: Rect, pts: &[(f32, f32)], stroke: Stroke) {
    let mapped: Vec<Pos2> = pts.iter().map(|&(x, y)| p(rect, x, y)).collect();
    painter.add(egui::Shape::line(mapped, stroke));
}

fn closed_poly(painter: &egui::Painter, rect: Rect, pts: &[(f32, f32)], fill: Color32, stroke: Stroke) {
    let mapped: Vec<Pos2> = pts.iter().map(|&(x, y)| p(rect, x, y)).collect();
    painter.add(egui::Shape::convex_polygon(mapped, fill, stroke));
}

/// Paint a crisp pixel-aligned CAD vector icon inside `rect` with `color`.
pub fn paint(painter: &egui::Painter, rect: Rect, icon: Icon, color: Color32) {
    let sw = (rect.width() * 0.095).clamp(1.25, 1.9);
    let st = Stroke::new(sw, color);
    let st_thin = Stroke::new((sw * 0.8).max(1.0), color);
    let soft_fill = color.gamma_multiply(0.18);

    match icon {
        Icon::Database => {
            // Top cap ellipse approximation + cylinder walls + mid/bottom ribs
            polyline(
                painter,
                rect,
                &[(3.0, 4.0), (5.0, 2.3), (11.0, 2.3), (13.0, 4.0), (11.0, 5.7), (5.0, 5.7), (3.0, 4.0)],
                st,
            );
            painter.line_segment([p(rect, 3.0, 4.0), p(rect, 3.0, 12.2)], st);
            painter.line_segment([p(rect, 13.0, 4.0), p(rect, 13.0, 12.2)], st);
            polyline(painter, rect, &[(3.0, 8.2), (5.2, 9.6), (10.8, 9.6), (13.0, 8.2)], st_thin);
            polyline(painter, rect, &[(3.0, 12.2), (5.2, 13.7), (10.8, 13.7), (13.0, 12.2)], st);
        }

        Icon::FolderClosed => {
            polyline(
                painter,
                rect,
                &[
                    (2.0, 4.0),
                    (6.5, 4.0),
                    (8.0, 5.8),
                    (14.0, 5.8),
                    (14.0, 13.0),
                    (2.0, 13.0),
                    (2.0, 4.0),
                ],
                st,
            );
        }

        Icon::FolderOpen => {
            polyline(
                painter,
                rect,
                &[(2.0, 12.8), (2.0, 3.8), (6.5, 3.8), (8.0, 5.5), (13.2, 5.5), (13.2, 7.6)],
                st_thin,
            );
            polyline(
                painter,
                rect,
                &[(2.0, 12.8), (4.0, 7.6), (14.6, 7.6), (12.8, 12.8), (2.0, 12.8)],
                st,
            );
        }

        Icon::Wave => {
            polyline(
                painter,
                rect,
                &[(1.5, 9.5), (4.5, 9.5), (6.2, 4.0), (9.0, 12.2), (11.2, 7.0), (14.5, 7.0)],
                st,
            );
        }

        Icon::Formula => {
            // Crisp `f` + `x` vector glyph
            polyline(painter, rect, &[(7.5, 2.8), (5.8, 2.8), (5.0, 4.0), (4.0, 13.2)], st);
            painter.line_segment([p(rect, 2.6, 6.8), p(rect, 7.4, 6.8)], st);
            painter.line_segment([p(rect, 9.2, 7.5), p(rect, 13.8, 13.0)], st);
            painter.line_segment([p(rect, 13.8, 7.5), p(rect, 9.2, 13.0)], st);
        }

        Icon::MatrixGrid => {
            // 2x2 crisp matrix cells with diagonal fill hint
            let cells = [
                (2.0, 2.0, 7.0, 7.0, true),
                (9.0, 2.0, 14.0, 7.0, false),
                (2.0, 9.0, 7.0, 14.0, false),
                (9.0, 9.0, 14.0, 14.0, true),
            ];
            for (x0, y0, x1, y1, filled) in cells {
                let r = subrect(rect, x0, y0, x1, y1);
                if filled {
                    painter.rect_filled(r, CornerRadius::same(1), soft_fill);
                }
                painter.rect_stroke(r, CornerRadius::same(1), st, StrokeKind::Inside);
            }
        }

        Icon::CaseCurve => {
            // L-axes + smooth first-order step response curve
            polyline(painter, rect, &[(2.5, 2.5), (2.5, 13.5), (14.0, 13.5)], st_thin);
            polyline(
                painter,
                rect,
                &[(3.5, 12.2), (5.2, 12.2), (6.8, 7.2), (9.2, 4.8), (13.5, 4.2)],
                st,
            );
        }

        Icon::Sliders => {
            // 3 horizontal tracks with slider knobs
            for (y, kx) in [(3.8, 10.5), (8.0, 5.5), (12.2, 11.2)] {
                painter.line_segment([p(rect, 2.0, y), p(rect, kx - 1.8, y)], st_thin);
                painter.line_segment([p(rect, kx + 1.8, y), p(rect, 14.0, y)], st_thin);
                painter.circle_stroke(p(rect, kx, y), (rect.width() * 0.11).max(1.8), st);
            }
        }

        Icon::SimLoop => {
            // Closed-loop feedback rectangle with play/arrow direction
            let box_r = subrect(rect, 2.2, 3.0, 13.8, 13.0);
            painter.rect_stroke(box_r, CornerRadius::same(2), st_thin, StrokeKind::Inside);
            closed_poly(painter, rect, &[(6.2, 5.2), (11.5, 8.0), (6.2, 10.8)], color, Stroke::NONE);
        }

        Icon::Deploy => {
            // Upward arrow rising out of tray
            painter.line_segment([p(rect, 8.0, 10.5), p(rect, 8.0, 2.8)], st);
            polyline(painter, rect, &[(4.8, 6.0), (8.0, 2.8), (11.2, 6.0)], st);
            polyline(painter, rect, &[(2.5, 10.2), (2.5, 13.5), (13.5, 13.5), (13.5, 10.2)], st);
        }

        Icon::PlotDistributed => {
            // Two stacked synchronized panes
            let top = subrect(rect, 2.0, 1.8, 14.0, 7.2);
            let bot = subrect(rect, 2.0, 8.8, 14.0, 14.2);
            painter.rect_stroke(top, CornerRadius::same(1), st_thin, StrokeKind::Inside);
            painter.rect_stroke(bot, CornerRadius::same(1), st_thin, StrokeKind::Inside);
            polyline(painter, rect, &[(3.2, 5.5), (6.2, 3.2), (9.8, 5.8), (12.8, 3.5)], st);
            polyline(painter, rect, &[(3.2, 11.8), (6.5, 12.6), (9.5, 10.2), (12.8, 11.4)], st);
        }

        Icon::PlotOverlay => {
            // Single pane with two intersecting curves
            let r = subrect(rect, 2.0, 2.0, 14.0, 14.0);
            painter.rect_stroke(r, CornerRadius::same(1), st_thin, StrokeKind::Inside);
            polyline(painter, rect, &[(3.2, 11.5), (6.8, 5.0), (10.2, 9.5), (12.8, 4.5)], st);
            polyline(
                painter,
                rect,
                &[(3.2, 5.5), (6.8, 11.0), (10.2, 6.0), (12.8, 11.5)],
                Stroke::new(sw * 0.85, color.gamma_multiply(0.65)),
            );
        }

        Icon::PlotCommon => {
            // Axes + two parallel curves sharing one Y scale
            polyline(painter, rect, &[(2.5, 2.2), (2.5, 13.5), (14.0, 13.5)], st_thin);
            polyline(painter, rect, &[(4.0, 6.5), (7.5, 4.2), (10.8, 6.0), (13.5, 3.8)], st);
            polyline(
                painter,
                rect,
                &[(4.0, 11.0), (7.5, 9.0), (10.8, 10.5), (13.5, 8.4)],
                Stroke::new(sw * 0.85, color.gamma_multiply(0.65)),
            );
        }

        Icon::ZoomLock => {
            let body = subrect(rect, 3.8, 7.2, 12.2, 13.8);
            painter.rect_filled(body, CornerRadius::same(2), soft_fill);
            painter.rect_stroke(body, CornerRadius::same(2), st, StrokeKind::Inside);
            polyline(painter, rect, &[(5.5, 7.2), (5.5, 4.5), (7.0, 3.0), (9.0, 3.0), (10.5, 4.5), (10.5, 7.2)], st);
        }

        Icon::ZoomUnlock => {
            let body = subrect(rect, 3.8, 7.2, 12.2, 13.8);
            painter.rect_filled(body, CornerRadius::same(2), soft_fill);
            painter.rect_stroke(body, CornerRadius::same(2), st, StrokeKind::Inside);
            polyline(painter, rect, &[(5.5, 7.2), (5.5, 4.5), (7.0, 3.0), (9.5, 3.0), (11.0, 4.5)], st);
        }

        Icon::MarkRange => {
            // Shaded timeframe band between two vertical dashed/solid markers
            let band = subrect(rect, 4.5, 2.5, 11.5, 13.5);
            painter.rect_filled(band, CornerRadius::ZERO, soft_fill);
            painter.line_segment([p(rect, 4.5, 2.2), p(rect, 4.5, 13.8)], st);
            painter.line_segment([p(rect, 11.5, 2.2), p(rect, 11.5, 13.8)], st);
            painter.line_segment([p(rect, 4.5, 8.0), p(rect, 11.5, 8.0)], st_thin);
        }

        Icon::Layers => {
            polyline(painter, rect, &[(8.0, 2.4), (14.0, 5.6), (8.0, 8.8), (2.0, 5.6), (8.0, 2.4)], st);
            polyline(painter, rect, &[(2.5, 8.8), (8.0, 11.8), (13.5, 8.8)], st_thin);
            polyline(painter, rect, &[(2.5, 11.4), (8.0, 14.2), (13.5, 11.4)], st_thin);
        }

        Icon::VariablesTable => {
            let r = subrect(rect, 2.0, 2.5, 14.0, 13.5);
            painter.rect_stroke(r, CornerRadius::same(1), st, StrokeKind::Inside);
            painter.line_segment([p(rect, 2.0, 6.0), p(rect, 14.0, 6.0)], st_thin);
            painter.line_segment([p(rect, 2.0, 9.8), p(rect, 14.0, 9.8)], st_thin);
            painter.line_segment([p(rect, 6.5, 6.0), p(rect, 6.5, 13.5)], st_thin);
        }

        Icon::ConstraintLock => {
            // Crisp `=` sign inside a framed badge
            let r = subrect(rect, 2.2, 2.2, 13.8, 13.8);
            painter.rect_filled(r, CornerRadius::same(2), soft_fill);
            painter.rect_stroke(r, CornerRadius::same(2), st_thin, StrokeKind::Inside);
            painter.line_segment([p(rect, 4.8, 6.3), p(rect, 11.2, 6.3)], st);
            painter.line_segment([p(rect, 4.8, 9.7), p(rect, 11.2, 9.7)], st);
        }

        Icon::StepModels => {
            // Dual overlaid step responses
            polyline(painter, rect, &[(2.0, 2.5), (2.0, 13.5), (14.0, 13.5)], st_thin);
            polyline(painter, rect, &[(3.2, 12.2), (5.0, 12.2), (7.0, 5.5), (10.0, 4.0), (13.6, 3.8)], st);
            polyline(
                painter,
                rect,
                &[(3.2, 12.2), (6.0, 12.2), (8.2, 8.2), (11.2, 7.0), (13.6, 6.8)],
                Stroke::new(sw * 0.85, color.gamma_multiply(0.65)),
            );
        }

        Icon::PredictFit => {
            // Measured vs Predicted tracking trend
            polyline(painter, rect, &[(2.0, 10.5), (5.2, 5.2), (8.5, 9.2), (11.5, 4.0), (14.2, 6.5)], st);
            for (x0, y0, x1, y1) in [(2.2, 11.4, 4.5, 7.4), (6.0, 6.6, 8.2, 9.8), (9.8, 7.6, 11.6, 5.2)] {
                painter.line_segment(
                    [p(rect, x0, y0), p(rect, x1, y1)],
                    Stroke::new(sw * 0.85, color.gamma_multiply(0.6)),
                );
            }
        }

        Icon::Play => {
            closed_poly(painter, rect, &[(4.2, 2.8), (13.2, 8.0), (4.2, 13.2)], color, Stroke::NONE);
        }

        Icon::Promote => {
            painter.line_segment([p(rect, 3.0, 3.0), p(rect, 13.0, 3.0)], st);
            painter.line_segment([p(rect, 8.0, 13.5), p(rect, 8.0, 5.5)], st);
            polyline(painter, rect, &[(4.8, 8.6), (8.0, 5.5), (11.2, 8.6)], st);
        }

        Icon::Plus => {
            painter.line_segment([p(rect, 8.0, 3.0), p(rect, 8.0, 13.0)], st);
            painter.line_segment([p(rect, 3.0, 8.0), p(rect, 13.0, 8.0)], st);
        }

        Icon::Save => {
            polyline(
                painter,
                rect,
                &[(2.8, 2.5), (11.2, 2.5), (13.5, 4.8), (13.5, 13.5), (2.8, 13.5), (2.8, 2.5)],
                st,
            );
            let top_slot = subrect(rect, 5.2, 2.5, 10.2, 6.2);
            painter.rect_stroke(top_slot, CornerRadius::ZERO, st_thin, StrokeKind::Inside);
            let bot_lbl = subrect(rect, 4.8, 9.2, 11.2, 13.5);
            painter.rect_filled(bot_lbl, CornerRadius::ZERO, soft_fill);
            painter.rect_stroke(bot_lbl, CornerRadius::ZERO, st_thin, StrokeKind::Inside);
        }

        Icon::Clone => {
            let back = subrect(rect, 2.5, 2.5, 10.2, 10.2);
            let front = subrect(rect, 5.8, 5.8, 13.5, 13.5);
            painter.rect_stroke(back, CornerRadius::same(1), st_thin, StrokeKind::Inside);
            painter.rect_filled(front, CornerRadius::same(1), soft_fill);
            painter.rect_stroke(front, CornerRadius::same(1), st, StrokeKind::Inside);
        }

        Icon::ArrowUp => {
            painter.line_segment([p(rect, 8.0, 12.8), p(rect, 8.0, 3.4)], st);
            polyline(painter, rect, &[(4.2, 7.2), (8.0, 3.4), (11.8, 7.2)], st);
        }

        Icon::ArrowDown => {
            painter.line_segment([p(rect, 8.0, 3.2), p(rect, 8.0, 12.6)], st);
            polyline(painter, rect, &[(4.2, 8.8), (8.0, 12.6), (11.8, 8.8)], st);
        }

        Icon::Help => {
            // Crisp geometric question mark inside a subtle circle
            let center = p(rect, 8.0, 8.0);
            let radius = rect.width() * 0.42;
            painter.circle(center, radius, soft_fill, st_thin);
            // Question-mark hook
            polyline(
                painter,
                rect,
                &[
                    (6.0, 6.2),
                    (6.5, 4.9),
                    (8.0, 4.4),
                    (9.6, 5.0),
                    (9.9, 6.4),
                    (9.0, 7.6),
                    (8.0, 8.4),
                    (8.0, 9.6),
                ],
                st,
            );
            // Dot
            painter.circle_filled(p(rect, 8.0, 11.7), (sw * 0.65).max(0.95), color);
        }
    }
}

/// Paint the signature AuTHRity Model Studio emblem (CV zone + MV step + smooth closed-loop response)
/// directly in vector coordinates.
#[allow(dead_code)]
pub fn paint_brand_mark(painter: &egui::Painter, rect: Rect) {
    let r = (rect.width() * 0.22).max(3.0);
    // Deep midnight-slate badge + indigo-cyan accent border
    painter.rect_filled(rect, CornerRadius::same(r.round() as u8), Color32::from_rgb(15, 25, 45));
    painter.rect_stroke(
        rect,
        CornerRadius::same(r.round() as u8),
        Stroke::new(1.1, Color32::from_rgb(79, 134, 247)),
        StrokeKind::Inside,
    );

    let pt = |u: f32, v: f32| {
        Pos2::new(rect.min.x + u * rect.width(), rect.min.y + v * rect.height())
    };

    // Subtle CV operating zone band
    let zone = Rect::from_min_max(pt(0.14, 0.23), pt(0.86, 0.41));
    painter.rect_filled(
        zone,
        CornerRadius::ZERO,
        Color32::from_rgba_unmultiplied(56, 189, 248, 34),
    );
    let zone_st = Stroke::new(0.8, Color32::from_rgba_unmultiplied(56, 189, 248, 105));
    painter.line_segment([pt(0.14, 0.23), pt(0.86, 0.23)], zone_st);
    painter.line_segment([pt(0.14, 0.41), pt(0.86, 0.41)], zone_st);

    // MV staircase move in indigo
    let mv_sw = (rect.width() * 0.065).clamp(1.0, 2.2);
    let mv_pts = vec![
        pt(0.15, 0.78),
        pt(0.32, 0.78),
        pt(0.32, 0.59),
        pt(0.52, 0.59),
        pt(0.52, 0.65),
        pt(0.83, 0.65),
    ];
    painter.add(egui::Shape::line(
        mv_pts,
        Stroke::new(mv_sw, Color32::from_rgb(129, 140, 248)),
    ));

    // Smooth closed-loop CV step-response trajectory settling cleanly inside zone
    let cv_sw = (rect.width() * 0.095).clamp(1.4, 3.0);
    let mut cv_pts = Vec::with_capacity(20);
    for i in 0..=19 {
        let frac = i as f32 / 19.0;
        let u = 0.15 + frac * 0.68;
        let v = if u <= 0.25 {
            0.72
        } else {
            let t = (u - 0.25) / 0.58;
            let y = 1.0 - (-4.2 * t).exp() * (1.0 + 1.6 * t);
            0.72 - 0.40 * y.clamp(0.0, 1.0)
        };
        cv_pts.push(pt(u, v));
    }
    painter.add(egui::Shape::line(
        cv_pts,
        Stroke::new(cv_sw, Color32::from_rgb(52, 211, 153)),
    ));

    // Steady-state target node dot
    let tip = pt(0.83, 0.32);
    painter.circle_filled(tip, (rect.width() * 0.095).max(1.8), Color32::from_rgb(52, 211, 153));
    painter.circle_filled(tip, (rect.width() * 0.045).max(0.9), Color32::from_rgb(236, 253, 245));
}

/// Generate a crisp 128×128 4×4 supersampled RGBA window/taskbar icon for Model Studio
/// (zero external image crate dependencies).
pub fn app_window_icon() -> egui::IconData {
    const SIZE: usize = 128;
    const SS: usize = 4; // 4×4 supersampling for smooth anti-aliasing

    // Precompute smooth CV step-response polyline in normalized [0, 1] space
    let mut cv_poly = Vec::with_capacity(25);
    for i in 0..=24 {
        let frac = i as f32 / 24.0;
        let u = 0.15 + frac * 0.68;
        let v = if u <= 0.25 {
            0.72
        } else {
            let t = (u - 0.25) / 0.58;
            let y = 1.0 - (-4.2 * t).exp() * (1.0 + 1.6 * t);
            0.72 - 0.40 * y.clamp(0.0, 1.0)
        };
        cv_poly.push((u, v));
    }

    let mv_poly: [(f32, f32); 6] = [
        (0.15, 0.78),
        (0.32, 0.78),
        (0.32, 0.59),
        (0.52, 0.59),
        (0.52, 0.65),
        (0.83, 0.65),
    ];

    #[inline]
    fn dist_seg(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
        let vx = bx - ax;
        let vy = by - ay;
        let wx = px - ax;
        let wy = py - ay;
        let len2 = vx * vx + vy * vy;
        let t = if len2 > 1e-9 {
            ((wx * vx + wy * vy) / len2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let dx = px - (ax + t * vx);
        let dy = py - (ay + t * vy);
        (dx * dx + dy * dy).sqrt()
    }

    #[inline]
    fn dist_polyline(px: f32, py: f32, pts: &[(f32, f32)]) -> f32 {
        let mut best = f32::INFINITY;
        for w in pts.windows(2) {
            let d = dist_seg(px, py, w[0].0, w[0].1, w[1].0, w[1].1);
            if d < best {
                best = d;
            }
        }
        best
    }

    #[inline]
    fn sdf_rounded_box(px: f32, py: f32, hx: f32, hy: f32, r: f32) -> f32 {
        let qx = (px - 0.5).abs() - (hx - r);
        let qy = (py - 0.5).abs() - (hy - r);
        let out_d = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
        let in_d = qx.max(qy).min(0.0);
        out_d + in_d - r
    }

    #[inline]
    fn blend_over(dst: &mut [f32; 4], src: [f32; 3], a: f32) {
        let a = a.clamp(0.0, 1.0);
        if a <= 0.0 {
            return;
        }
        dst[0] = src[0] * a + dst[0] * (1.0 - a);
        dst[1] = src[1] * a + dst[1] * (1.0 - a);
        dst[2] = src[2] * a + dst[2] * (1.0 - a);
        dst[3] = a + dst[3] * (1.0 - a);
    }

    let mut rgba = vec![0u8; SIZE * SIZE * 4];

    for py_i in 0..SIZE {
        for px_i in 0..SIZE {
            let mut acc = [0.0f32; 4];

            for sy in 0..SS {
                for sx in 0..SS {
                    let u = (px_i as f32 + (sx as f32 + 0.5) / SS as f32) / SIZE as f32;
                    let v = (py_i as f32 + (sy as f32 + 0.5) / SS as f32) / SIZE as f32;

                    let box_d = sdf_rounded_box(u, v, 0.465, 0.465, 0.19);
                    if box_d > 0.015 {
                        continue;
                    }

                    // Base rounded-square alpha & midnight-slate gradient background
                    let mask = ((-box_d) / 0.012 + 0.5).clamp(0.0, 1.0);
                    let bg_r = 18.0 + (1.0 - v) * 10.0;
                    let bg_g = 28.0 + (1.0 - v) * 14.0;
                    let bg_b = 48.0 + (1.0 - v) * 20.0;
                    let mut col = [bg_r / 255.0, bg_g / 255.0, bg_b / 255.0, mask];

                    // Subtle top-right radial glow
                    let gd = ((u - 0.78).powi(2) + (v - 0.30).powi(2)).sqrt();
                    let glow_a = (1.0 - gd / 0.52).clamp(0.0, 1.0).powi(2) * 0.22 * mask;
                    blend_over(&mut col, [56.0 / 255.0, 189.0 / 255.0, 248.0 / 255.0], glow_a);

                    // CV operating zone band [0.23, 0.41]
                    if u >= 0.13 && u <= 0.87 {
                        if v >= 0.23 && v <= 0.41 {
                            blend_over(
                                &mut col,
                                [56.0 / 255.0, 189.0 / 255.0, 248.0 / 255.0],
                                0.13 * mask,
                            );
                        }
                        let d_hi = (v - 0.23).abs();
                        let d_lo = (v - 0.41).abs();
                        let d_lim = d_hi.min(d_lo);
                        if d_lim < 0.012 {
                            let a = ((0.009 - d_lim) / 0.006 + 0.5).clamp(0.0, 1.0) * 0.45 * mask;
                            blend_over(&mut col, [56.0 / 255.0, 189.0 / 255.0, 248.0 / 255.0], a);
                        }
                    }

                    // MV staircase trajectory (indigo)
                    let d_mv = dist_polyline(u, v, &mv_poly);
                    if d_mv < 0.032 {
                        let a = ((0.021 - d_mv) / 0.008 + 0.5).clamp(0.0, 1.0) * 0.92 * mask;
                        blend_over(&mut col, [129.0 / 255.0, 140.0 / 255.0, 248.0 / 255.0], a);
                    }

                    // CV smooth closed-loop trajectory (cyan -> emerald gradient + soft bloom)
                    let d_cv = dist_polyline(u, v, &cv_poly);
                    let grad_t = ((u - 0.15) / 0.68).clamp(0.0, 1.0);
                    let cv_rgb = [
                        (56.0 * (1.0 - grad_t) + 52.0 * grad_t) / 255.0,
                        (189.0 * (1.0 - grad_t) + 211.0 * grad_t) / 255.0,
                        (248.0 * (1.0 - grad_t) + 153.0 * grad_t) / 255.0,
                    ];
                    if d_cv < 0.085 {
                        let halo = (1.0 - d_cv / 0.085).powi(2) * 0.28 * mask;
                        blend_over(&mut col, cv_rgb, halo);
                    }
                    if d_cv < 0.042 {
                        let a = ((0.030 - d_cv) / 0.009 + 0.5).clamp(0.0, 1.0) * mask;
                        blend_over(&mut col, cv_rgb, a);
                    }

                    // Steady-state target dot at (0.83, 0.32)
                    let d_tip = ((u - 0.83).powi(2) + (v - 0.32).powi(2)).sqrt();
                    if d_tip < 0.11 {
                        let halo = (1.0 - d_tip / 0.11).powi(2) * 0.42 * mask;
                        blend_over(&mut col, [52.0 / 255.0, 211.0 / 255.0, 153.0 / 255.0], halo);
                    }
                    if d_tip < 0.062 {
                        let a = ((0.052 - d_tip) / 0.008 + 0.5).clamp(0.0, 1.0) * mask;
                        blend_over(&mut col, [52.0 / 255.0, 211.0 / 255.0, 153.0 / 255.0], a);
                    }
                    if d_tip < 0.032 {
                        let a = ((0.025 - d_tip) / 0.007 + 0.5).clamp(0.0, 1.0) * mask;
                        blend_over(&mut col, [236.0 / 255.0, 253.0 / 255.0, 245.0 / 255.0], a);
                    }

                    // Outer metallic indigo-cyan border ring
                    if box_d > -0.034 && box_d < 0.008 {
                        let ring_a = ((0.028 - (-box_d - 0.012).abs()) / 0.012).clamp(0.0, 1.0)
                            * mask
                            * 0.88;
                        let bt = ((u + (1.0 - v)) * 0.5).clamp(0.0, 1.0);
                        let brgb = [
                            (99.0 * (1.0 - bt) + 56.0 * bt) / 255.0,
                            (102.0 * (1.0 - bt) + 189.0 * bt) / 255.0,
                            (241.0 * (1.0 - bt) + 248.0 * bt) / 255.0,
                        ];
                        blend_over(&mut col, brgb, ring_a);
                    }

                    // Accumulate premultiplied RGB + A
                    acc[0] += col[0] * col[3];
                    acc[1] += col[1] * col[3];
                    acc[2] += col[2] * col[3];
                    acc[3] += col[3];
                }
            }

            let samples = (SS * SS) as f32;
            let a = (acc[3] / samples).clamp(0.0, 1.0);
            let idx = (py_i * SIZE + px_i) * 4;
            if a > 1e-4 {
                rgba[idx] = ((acc[0] / acc[3]).clamp(0.0, 1.0) * 255.0).round() as u8;
                rgba[idx + 1] = ((acc[1] / acc[3]).clamp(0.0, 1.0) * 255.0).round() as u8;
                rgba[idx + 2] = ((acc[2] / acc[3]).clamp(0.0, 1.0) * 255.0).round() as u8;
                rgba[idx + 3] = (a * 255.0).round() as u8;
            }
        }
    }

    egui::IconData {
        rgba,
        width: SIZE as u32,
        height: SIZE as u32,
    }
}
