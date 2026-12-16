// src/icons.rs
//
// SolidCraft-inspired CAD Vector Icon Set drawn directly with `egui::Painter`.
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
