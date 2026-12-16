// src/theme.rs
//
// SolidCraft-inspired token-driven theming system & precision CAD UI primitives for egui.
// Every panel, surface, border, radius, button, and plot color resolves through `ThemeTokens`
// so switching between Solid Dark, Solid Light, Nord Slate, and Amber Phosphor updates the entire app.

use crate::icons::{self, Icon};
use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Frame, Margin,
    RichText, Shadow, Stroke, TextStyle, Visuals,
};
use std::sync::Arc;

/// Load crisp installed system sans-serif & monospace fonts at index 0 while preserving
/// egui's built-in fonts as fallbacks so engineering & math glyphs (`±`, `Δ`, `τ`, `θ`, `λ`, `▶`, `⬆`)
/// always render cleanly on every platform.
pub fn install_crisp_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();

    let sans_candidates = [
        "/usr/share/fonts/inter/Inter-Regular.ttf",
        "/usr/share/fonts/TTF/Inter-Regular.ttf",
        "/usr/share/fonts/noto/NotoSans-Regular.ttf",
        "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
        "/usr/share/fonts/TTF/FiraSans-Regular.ttf",
        "/usr/share/fonts/liberation/LiberationSans-Regular.ttf",
        "/usr/share/fonts/TTF/DejaVuSans.ttf",
        "C:\\Windows\\Fonts\\segoeui.ttf",
    ];

    for path in sans_candidates {
        if let Ok(bytes) = std::fs::read(path) {
            fonts
                .font_data
                .insert("crisp_sans".to_owned(), Arc::new(FontData::from_owned(bytes)));
            if let Some(fam) = fonts.families.get_mut(&FontFamily::Proportional) {
                fam.insert(0, "crisp_sans".to_owned());
            }
            break;
        }
    }

    let mono_candidates = [
        "/usr/share/fonts/TTF/JetBrainsMono-Regular.ttf",
        "/usr/share/fonts/TTF/FiraCode-Regular.ttf",
        "/usr/share/fonts/TTF/DejaVuSansMono.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
        "/usr/share/fonts/liberation/LiberationMono-Regular.ttf",
        "C:\\Windows\\Fonts\\consola.ttf",
    ];

    for path in mono_candidates {
        if let Ok(bytes) = std::fs::read(path) {
            fonts
                .font_data
                .insert("crisp_mono".to_owned(), Arc::new(FontData::from_owned(bytes)));
            if let Some(fam) = fonts.families.get_mut(&FontFamily::Monospace) {
                fam.insert(0, "crisp_mono".to_owned());
            }
            break;
        }
    }

    let bold_candidates = [
        "/usr/share/fonts/inter/Inter-SemiBold.ttf",
        "/usr/share/fonts/TTF/Inter-SemiBold.ttf",
        "/usr/share/fonts/inter/Inter-Bold.ttf",
        "/usr/share/fonts/TTF/Inter-Bold.ttf",
        "/usr/share/fonts/noto/NotoSans-SemiBold.ttf",
        "/usr/share/fonts/noto/NotoSans-Bold.ttf",
        "/usr/share/fonts/truetype/noto/NotoSans-Bold.ttf",
        "/usr/share/fonts/TTF/FiraSans-SemiBold.ttf",
        "/usr/share/fonts/TTF/FiraSans-Bold.ttf",
        "/usr/share/fonts/liberation/LiberationSans-Bold.ttf",
        "/usr/share/fonts/TTF/DejaVuSans-Bold.ttf",
        "C:\\Windows\\Fonts\\segoeuib.ttf",
    ];

    let mut bold_family = fonts
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    for path in bold_candidates {
        if let Ok(bytes) = std::fs::read(path) {
            fonts
                .font_data
                .insert("crisp_bold".to_owned(), Arc::new(FontData::from_owned(bytes)));
            bold_family.insert(0, "crisp_bold".to_owned());
            break;
        }
    }
    fonts
        .families
        .insert(FontFamily::Name("bold".into()), bold_family);

    ctx.set_fonts(fonts);
}

/// Crisp bold/semibold proportional font (falls back cleanly to regular sans & glyph fallbacks).
pub fn bold_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("bold".into()))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemePreset {
    SolidDark,
    SolidLight,
    Nord,
    AmberPhosphor,
}

impl ThemePreset {
    pub const ALL: &'static [ThemePreset] = &[
        ThemePreset::SolidDark,
        ThemePreset::SolidLight,
        ThemePreset::Nord,
        ThemePreset::AmberPhosphor,
    ];

    pub fn label(&self) -> &'static str {
        match self {
            ThemePreset::SolidDark => "Solid Dark",
            ThemePreset::SolidLight => "Solid Light",
            ThemePreset::Nord => "Nord Slate",
            ThemePreset::AmberPhosphor => "Amber Phosphor",
        }
    }

    pub fn from_label(s: &str) -> Self {
        Self::ALL
            .iter()
            .copied()
            .find(|p| p.label().eq_ignore_ascii_case(s))
            .unwrap_or(ThemePreset::SolidDark)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ThemeTokens {
    pub is_dark: bool,

    // Layered opaque surfaces (CAD workstation hierarchy)
    pub app_bar_bg: Color32,
    pub ribbon_bg: Color32,
    pub sidebar_bg: Color32,
    pub canvas_bg: Color32,
    pub card_bg: Color32,
    pub card_header_bg: Color32,
    pub input_bg: Color32,
    pub status_bar_bg: Color32,
    pub hover_bg: Color32,
    pub active_bg: Color32,

    // Borders & dividers
    pub border_subtle: Color32,
    pub border_strong: Color32,

    // Text hierarchy
    pub text_primary: Color32,
    pub text_secondary: Color32,
    pub text_muted: Color32,
    pub text_on_accent: Color32,

    // Brand & workspace tab accents (SolidCraft-style per-workspace color coding)
    pub accent_primary: Color32,
    pub accent_datasets: Color32,
    pub accent_master: Color32,
    pub accent_cases: Color32,
    pub accent_sim: Color32,
    pub accent_deploy: Color32,

    // Semantic engineering roles
    pub ok: Color32,
    pub warn: Color32,
    pub danger: Color32,
    pub info: Color32,
    pub purple: Color32,
    pub pink: Color32,
    pub teal: Color32,

    // Geometry
    pub radius_sm: u8,
    pub radius_md: u8,
}

impl ThemeTokens {
    pub fn for_preset(preset: ThemePreset) -> Self {
        match preset {
            // Precision matte graphite/obsidian CAD workstation (SolidCraft dark feel)
            ThemePreset::SolidDark => Self {
                is_dark: true,
                app_bar_bg: Color32::from_rgb(17, 19, 23),
                ribbon_bg: Color32::from_rgb(23, 26, 31),
                sidebar_bg: Color32::from_rgb(20, 23, 28),
                canvas_bg: Color32::from_rgb(14, 16, 20),
                card_bg: Color32::from_rgb(24, 27, 33),
                card_header_bg: Color32::from_rgb(29, 33, 40),
                input_bg: Color32::from_rgb(16, 18, 23),
                status_bar_bg: Color32::from_rgb(17, 19, 23),
                hover_bg: Color32::from_rgb(35, 40, 49),
                active_bg: Color32::from_rgb(42, 49, 61),
                border_subtle: Color32::from_rgb(40, 45, 55),
                border_strong: Color32::from_rgb(58, 66, 80),
                text_primary: Color32::from_rgb(232, 236, 242),
                text_secondary: Color32::from_rgb(168, 177, 191),
                text_muted: Color32::from_rgb(112, 122, 138),
                text_on_accent: Color32::from_rgb(255, 255, 255),
                accent_primary: Color32::from_rgb(76, 141, 246),
                accent_datasets: Color32::from_rgb(56, 178, 240),
                accent_master: Color32::from_rgb(114, 137, 250),
                accent_cases: Color32::from_rgb(240, 176, 56),
                accent_sim: Color32::from_rgb(46, 204, 146),
                accent_deploy: Color32::from_rgb(167, 139, 250),
                ok: Color32::from_rgb(46, 204, 146),
                warn: Color32::from_rgb(240, 176, 56),
                danger: Color32::from_rgb(239, 98, 98),
                info: Color32::from_rgb(56, 178, 240),
                purple: Color32::from_rgb(178, 142, 250),
                pink: Color32::from_rgb(238, 118, 174),
                teal: Color32::from_rgb(45, 204, 190),
                radius_sm: 3,
                radius_md: 5,
            },

            // Clean drafting light workstation (SolidCraft light feel — crisp in bright control rooms)
            ThemePreset::SolidLight => Self {
                is_dark: false,
                app_bar_bg: Color32::from_rgb(235, 238, 243),
                ribbon_bg: Color32::from_rgb(244, 246, 249),
                sidebar_bg: Color32::from_rgb(240, 243, 247),
                canvas_bg: Color32::from_rgb(229, 233, 239),
                card_bg: Color32::from_rgb(252, 253, 254),
                card_header_bg: Color32::from_rgb(243, 245, 248),
                input_bg: Color32::from_rgb(255, 255, 255),
                status_bar_bg: Color32::from_rgb(235, 238, 243),
                hover_bg: Color32::from_rgb(225, 231, 240),
                active_bg: Color32::from_rgb(212, 222, 238),
                border_subtle: Color32::from_rgb(208, 214, 224),
                border_strong: Color32::from_rgb(176, 185, 199),
                text_primary: Color32::from_rgb(24, 30, 41),
                text_secondary: Color32::from_rgb(71, 83, 102),
                text_muted: Color32::from_rgb(115, 127, 145),
                text_on_accent: Color32::from_rgb(255, 255, 255),
                accent_primary: Color32::from_rgb(37, 99, 235),
                accent_datasets: Color32::from_rgb(2, 132, 199),
                accent_master: Color32::from_rgb(79, 70, 229),
                accent_cases: Color32::from_rgb(217, 119, 6),
                accent_sim: Color32::from_rgb(5, 150, 105),
                accent_deploy: Color32::from_rgb(124, 58, 237),
                ok: Color32::from_rgb(5, 150, 105),
                warn: Color32::from_rgb(202, 112, 6),
                danger: Color32::from_rgb(210, 47, 47),
                info: Color32::from_rgb(2, 132, 199),
                purple: Color32::from_rgb(124, 58, 237),
                pink: Color32::from_rgb(219, 39, 119),
                teal: Color32::from_rgb(13, 148, 136),
                radius_sm: 3,
                radius_md: 5,
            },

            // Cool arctic Nord palette
            ThemePreset::Nord => Self {
                is_dark: true,
                app_bar_bg: Color32::from_rgb(36, 41, 51),
                ribbon_bg: Color32::from_rgb(46, 52, 64),
                sidebar_bg: Color32::from_rgb(41, 46, 57),
                canvas_bg: Color32::from_rgb(31, 36, 45),
                card_bg: Color32::from_rgb(46, 52, 64),
                card_header_bg: Color32::from_rgb(53, 60, 74),
                input_bg: Color32::from_rgb(36, 41, 51),
                status_bar_bg: Color32::from_rgb(36, 41, 51),
                hover_bg: Color32::from_rgb(59, 66, 82),
                active_bg: Color32::from_rgb(67, 76, 94),
                border_subtle: Color32::from_rgb(67, 76, 94),
                border_strong: Color32::from_rgb(86, 98, 120),
                text_primary: Color32::from_rgb(236, 239, 244),
                text_secondary: Color32::from_rgb(216, 222, 233),
                text_muted: Color32::from_rgb(136, 150, 171),
                text_on_accent: Color32::from_rgb(36, 41, 51),
                accent_primary: Color32::from_rgb(136, 192, 208),
                accent_datasets: Color32::from_rgb(136, 192, 208),
                accent_master: Color32::from_rgb(129, 161, 193),
                accent_cases: Color32::from_rgb(235, 203, 139),
                accent_sim: Color32::from_rgb(163, 190, 140),
                accent_deploy: Color32::from_rgb(180, 142, 173),
                ok: Color32::from_rgb(163, 190, 140),
                warn: Color32::from_rgb(235, 203, 139),
                danger: Color32::from_rgb(191, 97, 106),
                info: Color32::from_rgb(136, 192, 208),
                purple: Color32::from_rgb(180, 142, 173),
                pink: Color32::from_rgb(208, 135, 112),
                teal: Color32::from_rgb(143, 188, 187),
                radius_sm: 3,
                radius_md: 5,
            },

            // Classic SolidCraft / industrial amber phosphor instrument feel
            ThemePreset::AmberPhosphor => Self {
                is_dark: true,
                app_bar_bg: Color32::from_rgb(14, 11, 7),
                ribbon_bg: Color32::from_rgb(22, 17, 10),
                sidebar_bg: Color32::from_rgb(18, 14, 8),
                canvas_bg: Color32::from_rgb(11, 9, 5),
                card_bg: Color32::from_rgb(24, 18, 10),
                card_header_bg: Color32::from_rgb(32, 24, 13),
                input_bg: Color32::from_rgb(14, 11, 6),
                status_bar_bg: Color32::from_rgb(14, 11, 7),
                hover_bg: Color32::from_rgb(44, 33, 17),
                active_bg: Color32::from_rgb(58, 42, 20),
                border_subtle: Color32::from_rgb(72, 52, 22),
                border_strong: Color32::from_rgb(122, 86, 30),
                text_primary: Color32::from_rgb(255, 208, 112),
                text_secondary: Color32::from_rgb(218, 165, 74),
                text_muted: Color32::from_rgb(148, 112, 52),
                text_on_accent: Color32::from_rgb(16, 12, 6),
                accent_primary: Color32::from_rgb(255, 176, 32),
                accent_datasets: Color32::from_rgb(255, 190, 64),
                accent_master: Color32::from_rgb(255, 160, 32),
                accent_cases: Color32::from_rgb(255, 214, 96),
                accent_sim: Color32::from_rgb(196, 224, 92),
                accent_deploy: Color32::from_rgb(255, 144, 64),
                ok: Color32::from_rgb(196, 224, 92),
                warn: Color32::from_rgb(255, 184, 36),
                danger: Color32::from_rgb(255, 96, 64),
                info: Color32::from_rgb(255, 204, 96),
                purple: Color32::from_rgb(236, 160, 96),
                pink: Color32::from_rgb(255, 132, 88),
                teal: Color32::from_rgb(220, 198, 96),
                radius_sm: 2,
                radius_md: 3,
            },
        }
    }

    /// Apply this token set globally to `egui::Context` visuals, typography & spacing.
    pub fn apply(&self, ctx: &egui::Context) {
        let mut visuals = if self.is_dark {
            Visuals::dark()
        } else {
            Visuals::light()
        };

        let r_sm = CornerRadius::same(self.radius_sm);
        let r_md = CornerRadius::same(self.radius_md);

        visuals.panel_fill = self.canvas_bg;
        visuals.window_fill = self.card_bg;
        visuals.extreme_bg_color = self.input_bg;
        visuals.faint_bg_color = self.card_header_bg;
        visuals.code_bg_color = self.input_bg;
        visuals.override_text_color = Some(self.text_primary);
        visuals.hyperlink_color = self.accent_primary;
        visuals.warn_fg_color = self.warn;
        visuals.error_fg_color = self.danger;

        visuals.window_corner_radius = r_md;
        visuals.window_stroke = Stroke::new(1.0, self.border_strong);
        visuals.window_shadow = Shadow::NONE;
        visuals.popup_shadow = Shadow::NONE;
        visuals.menu_corner_radius = r_sm;

        visuals.selection.bg_fill = self
            .accent_primary
            .gamma_multiply(if self.is_dark { 0.30 } else { 0.20 });
        visuals.selection.stroke = Stroke::new(1.0, self.accent_primary);

        // Non-interactive surfaces (labels, separators, frames)
        visuals.widgets.noninteractive.bg_fill = self.card_bg;
        visuals.widgets.noninteractive.weak_bg_fill = self.card_bg;
        visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, self.border_subtle);
        visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, self.text_secondary);
        visuals.widgets.noninteractive.corner_radius = r_sm;

        // Inactive controls (buttons, inputs, drag values)
        visuals.widgets.inactive.bg_fill = self.card_header_bg;
        visuals.widgets.inactive.weak_bg_fill = self.card_header_bg;
        visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, self.border_subtle);
        visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, self.text_primary);
        visuals.widgets.inactive.corner_radius = r_sm;

        // Hovered controls
        visuals.widgets.hovered.bg_fill = self.hover_bg;
        visuals.widgets.hovered.weak_bg_fill = self.hover_bg;
        visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, self.border_strong);
        visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, self.text_primary);
        visuals.widgets.hovered.corner_radius = r_sm;
        visuals.widgets.hovered.expansion = 0.0;

        // Active / pressed controls
        visuals.widgets.active.bg_fill = self.active_bg;
        visuals.widgets.active.weak_bg_fill = self.active_bg;
        visuals.widgets.active.bg_stroke = Stroke::new(1.0, self.accent_primary);
        visuals.widgets.active.fg_stroke = Stroke::new(1.0, self.text_primary);
        visuals.widgets.active.corner_radius = r_sm;
        visuals.widgets.active.expansion = 0.0;

        // Open ComboBox / Menu
        visuals.widgets.open.bg_fill = self.active_bg;
        visuals.widgets.open.weak_bg_fill = self.active_bg;
        visuals.widgets.open.bg_stroke = Stroke::new(1.0, self.accent_primary);
        visuals.widgets.open.fg_stroke = Stroke::new(1.0, self.text_primary);
        visuals.widgets.open.corner_radius = r_sm;

        let mut style = (*ctx.style()).clone();
        style.visuals = visuals;
        style.text_styles.insert(TextStyle::Body, FontId::proportional(13.0));
        style.text_styles.insert(TextStyle::Button, FontId::proportional(12.5));
        style.text_styles.insert(TextStyle::Small, FontId::proportional(11.0));
        style.text_styles.insert(TextStyle::Monospace, FontId::monospace(12.0));
        style.text_styles.insert(TextStyle::Heading, FontId::proportional(16.0));
        style.spacing.item_spacing = egui::vec2(7.0, 5.0);
        style.spacing.button_padding = egui::vec2(9.0, 4.0);
        style.spacing.window_margin = Margin::same(10);
        style.spacing.indent = 14.0;
        style.spacing.interact_size.y = 22.0;
        style.spacing.combo_height = 240.0;
        ctx.set_style(style);
    }

    /// Standard SolidCraft-style opaque surface card with 1px hairline border.
    pub fn card_frame(&self) -> Frame {
        Frame::new()
            .fill(self.card_bg)
            .stroke(Stroke::new(1.0, self.border_subtle))
            .corner_radius(CornerRadius::same(self.radius_md))
            .inner_margin(Margin::symmetric(12, 9))
    }

    /// Full-width SolidCraft card aligned cleanly to 100% of the canvas width.
    pub fn card_block<R>(
        &self,
        ui: &mut egui::Ui,
        add_contents: impl FnOnce(&mut egui::Ui) -> R,
    ) -> R {
        // Subtract horizontal inner_margin (12*2=24) + 1px stroke on each side (2) = 26
        let full_w = (ui.available_width() - 26.0).max(120.0);
        self.card_frame()
            .show(ui, |ui| {
                ui.set_min_width(full_w);
                add_contents(ui)
            })
            .inner
    }

    /// Compact nested card (e.g., matrix cells, curve previews, telemetry strips).
    pub fn subcard_frame(&self) -> Frame {
        Frame::new()
            .fill(self.card_header_bg)
            .stroke(Stroke::new(1.0, self.border_subtle))
            .corner_radius(CornerRadius::same(self.radius_sm))
            .inner_margin(Margin::symmetric(9, 6))
    }

    /// Full-width nested strip card (e.g. active dataset header or telemetry strip).
    pub fn subcard_block<R>(
        &self,
        ui: &mut egui::Ui,
        add_contents: impl FnOnce(&mut egui::Ui) -> R,
    ) -> R {
        // Subtract horizontal inner_margin (9*2=18) + 1px stroke on each side (2) = 20
        let full_w = (ui.available_width() - 20.0).max(120.0);
        self.subcard_frame()
            .show(ui, |ui| {
                ui.set_min_width(full_w);
                add_contents(ui)
            })
            .inner
    }

    /// Crisp CAD-style primary action button filled with the active accent color.
    pub fn accent_button(&self, ui: &mut egui::Ui, label: &str, accent: Color32) -> egui::Response {
        let btn = egui::Button::new(
            RichText::new(label)
                .size(12.5)
                .strong()
                .color(self.text_on_accent),
        )
        .fill(accent)
        .stroke(Stroke::new(1.0, accent))
        .corner_radius(CornerRadius::same(self.radius_sm));
        ui.add(btn)
    }

    /// Crisp CAD-style primary action button with a leading vector icon.
    pub fn icon_accent_button(
        &self,
        ui: &mut egui::Ui,
        icon: Icon,
        label: &str,
        accent: Color32,
    ) -> egui::Response {
        let galley = ui.painter().layout_no_wrap(
            label.to_string(),
            FontId::proportional(12.5),
            self.text_on_accent,
        );
        let icon_sz = 13.0;
        let gap = 5.0;
        let pad_x = 9.0;
        let h = 23.0;
        let w = pad_x * 2.0 + icon_sz + gap + galley.size().x;
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, h), egui::Sense::click());
        if ui.is_rect_visible(rect) {
            let fill = if resp.hovered() {
                accent.gamma_multiply(1.08)
            } else {
                accent
            };
            ui.painter()
                .rect_filled(rect, CornerRadius::same(self.radius_sm), fill);
            ui.painter().rect_stroke(
                rect,
                CornerRadius::same(self.radius_sm),
                Stroke::new(1.0, accent),
                egui::StrokeKind::Inside,
            );
            let icon_r = egui::Rect::from_center_size(
                egui::pos2(rect.left() + pad_x + icon_sz * 0.5, rect.center().y),
                egui::vec2(icon_sz, icon_sz),
            );
            icons::paint(ui.painter(), icon_r, icon, self.text_on_accent);
            let text_pos = egui::pos2(
                icon_r.right() + gap,
                rect.center().y - galley.size().y * 0.5,
            );
            ui.painter().galley(text_pos, galley, self.text_on_accent);
        }
        resp
    }

    /// Bordered CAD toolbar toggle button (avoids borderless floating text toggles).
    pub fn toggle_button(
        &self,
        ui: &mut egui::Ui,
        selected: &mut bool,
        label: &str,
        accent: Color32,
    ) -> egui::Response {
        let (fill, border, text_col) = if *selected {
            (
                accent.gamma_multiply(if self.is_dark { 0.24 } else { 0.16 }),
                accent,
                if self.is_dark { self.text_primary } else { accent },
            )
        } else {
            (self.card_header_bg, self.border_subtle, self.text_primary)
        };
        let btn = egui::Button::new(RichText::new(label).size(12.5).color(text_col))
            .fill(fill)
            .stroke(Stroke::new(1.0, border))
            .corner_radius(CornerRadius::same(self.radius_sm));
        let resp = ui.add(btn);
        if resp.clicked() {
            *selected = !*selected;
        }
        resp
    }

    /// Bordered CAD toolbar toggle button with a crisp leading vector icon.
    pub fn icon_toggle_button(
        &self,
        ui: &mut egui::Ui,
        selected: &mut bool,
        icon: Icon,
        label: &str,
        accent: Color32,
    ) -> egui::Response {
        let (fill, border, text_col, icon_col) = if *selected {
            (
                accent.gamma_multiply(if self.is_dark { 0.24 } else { 0.16 }),
                accent,
                if self.is_dark { self.text_primary } else { accent },
                accent,
            )
        } else {
            (self.card_header_bg, self.border_subtle, self.text_primary, self.text_secondary)
        };
        let galley = ui
            .painter()
            .layout_no_wrap(label.to_string(), FontId::proportional(12.5), text_col);
        let icon_sz = 13.5;
        let gap = 5.0;
        let pad_x = 8.0;
        let h = 23.0;
        let w = pad_x * 2.0 + icon_sz + gap + galley.size().x;
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, h), egui::Sense::click());
        if resp.clicked() {
            *selected = !*selected;
        }
        if ui.is_rect_visible(rect) {
            let draw_fill = if resp.hovered() && !*selected {
                self.hover_bg
            } else {
                fill
            };
            ui.painter()
                .rect_filled(rect, CornerRadius::same(self.radius_sm), draw_fill);
            ui.painter().rect_stroke(
                rect,
                CornerRadius::same(self.radius_sm),
                Stroke::new(1.0, if resp.hovered() && !*selected { self.border_strong } else { border }),
                egui::StrokeKind::Inside,
            );
            let icon_r = egui::Rect::from_center_size(
                egui::pos2(rect.left() + pad_x + icon_sz * 0.5, rect.center().y),
                egui::vec2(icon_sz, icon_sz),
            );
            icons::paint(ui.painter(), icon_r, icon, icon_col);
            let text_pos = egui::pos2(
                icon_r.right() + gap,
                rect.center().y - galley.size().y * 0.5,
            );
            ui.painter().galley(text_pos, galley, text_col);
        }
        resp
    }

    /// Full-column centered CAD segmented tab button with leading vector icon (for sidebar switcher).
    pub fn icon_tab_button(
        &self,
        ui: &mut egui::Ui,
        selected: bool,
        icon: Icon,
        label: &str,
        accent: Color32,
    ) -> egui::Response {
        let avail_w = ui.available_width().max(70.0);
        let h = 26.0;
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(avail_w, h), egui::Sense::click());
        if ui.is_rect_visible(rect) {
            let (fill, border, text_col, icon_col) = if selected {
                (
                    accent.gamma_multiply(if self.is_dark { 0.24 } else { 0.16 }),
                    accent,
                    if self.is_dark { self.text_primary } else { accent },
                    accent,
                )
            } else {
                (
                    if resp.hovered() { self.hover_bg } else { self.card_header_bg },
                    if resp.hovered() { self.border_strong } else { self.border_subtle },
                    self.text_secondary,
                    self.text_muted,
                )
            };
            ui.painter()
                .rect_filled(rect, CornerRadius::same(self.radius_sm), fill);
            ui.painter().rect_stroke(
                rect,
                CornerRadius::same(self.radius_sm),
                Stroke::new(1.0, border),
                egui::StrokeKind::Inside,
            );
            let galley = ui
                .painter()
                .layout_no_wrap(label.to_string(), FontId::proportional(12.0), text_col);
            let icon_sz = 13.0;
            let gap = 5.0;
            let content_w = icon_sz + gap + galley.size().x;
            let start_x = rect.center().x - content_w * 0.5;
            let icon_r = egui::Rect::from_center_size(
                egui::pos2(start_x + icon_sz * 0.5, rect.center().y),
                egui::vec2(icon_sz, icon_sz),
            );
            icons::paint(ui.painter(), icon_r, icon, icon_col);
            let text_pos = egui::pos2(
                icon_r.right() + gap,
                rect.center().y - galley.size().y * 0.5,
            );
            ui.painter().galley(text_pos, galley, text_col);
        }
        resp
    }

    /// Compact 20×20 icon-only CAD button (e.g., Clone Case or quick Save).
    pub fn icon_small_button(&self, ui: &mut egui::Ui, icon: Icon, color: Color32) -> egui::Response {
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(20.0, 20.0), egui::Sense::click());
        if ui.is_rect_visible(rect) {
            let fill = if resp.hovered() { self.hover_bg } else { self.card_header_bg };
            let border = if resp.hovered() { self.border_strong } else { self.border_subtle };
            ui.painter()
                .rect_filled(rect, CornerRadius::same(self.radius_sm), fill);
            ui.painter().rect_stroke(
                rect,
                CornerRadius::same(self.radius_sm),
                Stroke::new(1.0, border),
                egui::StrokeKind::Inside,
            );
            let icon_r = egui::Rect::from_center_size(rect.center(), egui::vec2(12.5, 12.5));
            icons::paint(ui.painter(), icon_r, icon, color);
        }
        resp
    }

    /// Subtle circular `?` contextual help button pinned to the top-right corner of card headers.
    pub fn help_icon_button(
        &self,
        ui: &mut egui::Ui,
        active: bool,
        accent: Color32,
        tooltip: &str,
    ) -> egui::Response {
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(20.0, 20.0), egui::Sense::click());
        if ui.is_rect_visible(rect) {
            let icon_col = if active {
                accent
            } else if resp.hovered() {
                accent
            } else {
                self.text_muted
            };
            if active || resp.hovered() {
                let bg = Color32::from_rgba_unmultiplied(
                    accent.r(),
                    accent.g(),
                    accent.b(),
                    if active { 42 } else { 24 },
                );
                ui.painter().circle_filled(rect.center(), 9.5, bg);
            }
            let icon_r = egui::Rect::from_center_size(rect.center(), egui::vec2(15.0, 15.0));
            icons::paint(ui.painter(), icon_r, Icon::Help, icon_col);
        }
        resp.on_hover_text(tooltip)
    }

    /// Top workspace ribbon tab with a crisp 2px bottom accent underline when active (SolidCraft signature).
    #[allow(dead_code)]
    pub fn workspace_tab(
        &self,
        ui: &mut egui::Ui,
        label: &str,
        selected: bool,
        accent: Color32,
    ) -> egui::Response {
        let fill = if selected {
            self.ribbon_bg
        } else {
            Color32::TRANSPARENT
        };
        let text_col = if selected {
            self.text_primary
        } else {
            self.text_secondary
        };
        let btn = egui::Button::new(RichText::new(label).size(12.5).strong().color(text_col))
            .fill(fill)
            .stroke(Stroke::NONE)
            .corner_radius(CornerRadius {
                nw: self.radius_sm,
                ne: self.radius_sm,
                sw: 0,
                se: 0,
            })
            .min_size(egui::vec2(0.0, 28.0));

        let resp = ui.add(btn);
        if selected {
            let rect = resp.rect;
            let bar = egui::Rect::from_min_max(
                egui::pos2(rect.left() + 4.0, rect.bottom() - 2.0),
                egui::pos2(rect.right() - 4.0, rect.bottom()),
            );
            ui.painter().rect_filled(bar, 1.0, accent);
        }
        resp
    }

    /// Left-sidebar Project Tree row with a crisp vector icon and 2.5px left accent rail when selected.
    /// Allocates a fixed 25px height and compact min-width so it never inflates a SidePanel.
    pub fn icon_tree_item(
        &self,
        ui: &mut egui::Ui,
        icon: Icon,
        label: &str,
        indent_px: f32,
        selected: bool,
        accent: Color32,
    ) -> egui::Response {
        let avail = ui.available_rect_before_wrap();
        let row_h = 25.0;
        let full_w = avail.width().max(40.0);
        let full_rect = egui::Rect::from_min_size(avail.min, egui::vec2(full_w, row_h));

        let min_w = full_w.min(60.0);
        let (id, _) = ui.allocate_space(egui::vec2(min_w, row_h));
        let resp = ui.interact(full_rect, id, egui::Sense::click());

        if ui.is_rect_visible(full_rect) {
            let fill = if selected {
                self.active_bg
            } else if resp.hovered() {
                self.hover_bg
            } else {
                Color32::TRANSPARENT
            };
            if fill != Color32::TRANSPARENT {
                ui.painter()
                    .rect_filled(full_rect, CornerRadius::same(self.radius_sm), fill);
            }

            if selected {
                let rail = egui::Rect::from_min_max(
                    egui::pos2(full_rect.left(), full_rect.top() + 3.0),
                    egui::pos2(full_rect.left() + 2.5, full_rect.bottom() - 3.0),
                );
                ui.painter().rect_filled(rail, 1.0, accent);
            }

            if indent_px >= 12.0 {
                let guide_col = Color32::from_rgba_unmultiplied(
                    self.border_strong.r(),
                    self.border_strong.g(),
                    self.border_strong.b(),
                    75,
                );
                let gx = full_rect.left() + 10.0;
                ui.painter().line_segment(
                    [
                        egui::pos2(gx, full_rect.top()),
                        egui::pos2(gx, full_rect.bottom()),
                    ],
                    Stroke::new(1.0, guide_col),
                );
            }

            let icon_sz = 13.5;
            let icon_left = full_rect.left() + 9.0 + indent_px;
            let icon_rect = egui::Rect::from_center_size(
                egui::pos2(icon_left + icon_sz * 0.5, full_rect.center().y),
                egui::vec2(icon_sz, icon_sz),
            );
            let icon_col = if selected { accent } else { accent.gamma_multiply(0.82) };
            icons::paint(ui.painter(), icon_rect, icon, icon_col);

            let text_col = if selected {
                self.text_primary
            } else {
                self.text_secondary
            };
            let text_left = icon_rect.right() + 6.0;
            let text_rect = egui::Rect::from_min_max(
                egui::pos2(text_left, full_rect.top()),
                egui::pos2(
                    (full_rect.right() - 6.0).max(text_left),
                    full_rect.bottom(),
                ),
            );
            let galley = ui.painter().layout_no_wrap(
                label.to_string(),
                FontId::proportional(12.5),
                text_col,
            );
            let painter = ui.painter().with_clip_rect(text_rect);
            let text_pos = egui::pos2(
                text_rect.left(),
                full_rect.center().y - galley.size().y * 0.5,
            );
            painter.galley(text_pos, galley, text_col);
        }

        resp
    }

    /// Left-sidebar Project Tree row with a crisp 2.5px left accent rail when selected.
    /// Allocates a fixed 24px height and compact min-width so it never inflates a SidePanel
    /// horizontally or vertically, while painting and interacting across the full available width.
    #[allow(dead_code)]
    pub fn tree_item(
        &self,
        ui: &mut egui::Ui,
        label: &str,
        selected: bool,
        accent: Color32,
    ) -> egui::Response {
        let avail = ui.available_rect_before_wrap();
        let row_h = 25.0;
        let full_w = avail.width().max(40.0);
        let full_rect = egui::Rect::from_min_size(avail.min, egui::vec2(full_w, row_h));

        let min_w = full_w.min(60.0);
        let (id, _) = ui.allocate_space(egui::vec2(min_w, row_h));
        let resp = ui.interact(full_rect, id, egui::Sense::click());

        if ui.is_rect_visible(full_rect) {
            let fill = if selected {
                self.active_bg
            } else if resp.hovered() {
                self.hover_bg
            } else {
                Color32::TRANSPARENT
            };
            if fill != Color32::TRANSPARENT {
                ui.painter()
                    .rect_filled(full_rect, CornerRadius::same(self.radius_sm), fill);
            }

            if selected {
                let rail = egui::Rect::from_min_max(
                    egui::pos2(full_rect.left(), full_rect.top() + 3.0),
                    egui::pos2(full_rect.left() + 2.5, full_rect.bottom() - 3.0),
                );
                ui.painter().rect_filled(rail, 1.0, accent);
            }

            let text_col = if selected {
                self.text_primary
            } else {
                self.text_secondary
            };
            let text_rect = egui::Rect::from_min_max(
                egui::pos2(full_rect.left() + 10.0, full_rect.top()),
                egui::pos2(
                    (full_rect.right() - 6.0).max(full_rect.left() + 10.0),
                    full_rect.bottom(),
                ),
            );
            let galley = ui.painter().layout_no_wrap(
                label.to_string(),
                FontId::proportional(12.5),
                text_col,
            );
            let painter = ui.painter().with_clip_rect(text_rect);
            let text_pos = egui::pos2(
                text_rect.left(),
                full_rect.center().y - galley.size().y * 0.5,
            );
            painter.galley(text_pos, galley, text_col);
        }

        resp
    }

    /// Left-sidebar collapsible folder / dataset tree row with crisp vector disclosure chevron,
    /// subtle vertical tree guide rails, bold folder label, and right-aligned muted item count.
    #[allow(clippy::too_many_arguments)]
    pub fn folder_tree_row(
        &self,
        ui: &mut egui::Ui,
        icon: Icon,
        name: &str,
        count_badge: &str,
        depth: usize,
        expanded: bool,
        selected: bool,
        accent: Color32,
    ) -> egui::Response {
        let avail = ui.available_rect_before_wrap();
        let row_h = 25.0;
        let full_w = avail.width().max(40.0);
        let full_rect = egui::Rect::from_min_size(avail.min, egui::vec2(full_w, row_h));

        let min_w = full_w.min(60.0);
        let (id, _) = ui.allocate_space(egui::vec2(min_w, row_h));
        let resp = ui.interact(full_rect, id, egui::Sense::click());

        if ui.is_rect_visible(full_rect) {
            let fill = if selected {
                self.active_bg
            } else if resp.hovered() {
                self.hover_bg
            } else {
                Color32::TRANSPARENT
            };
            if fill != Color32::TRANSPARENT {
                ui.painter()
                    .rect_filled(full_rect, CornerRadius::same(self.radius_sm), fill);
            }

            if selected {
                let rail = egui::Rect::from_min_max(
                    egui::pos2(full_rect.left(), full_rect.top() + 3.0),
                    egui::pos2(full_rect.left() + 2.5, full_rect.bottom() - 3.0),
                );
                ui.painter().rect_filled(rail, 1.0, accent);
            }

            // Subtle vertical tree guide lines for ancestor levels
            let guide_col = Color32::from_rgba_unmultiplied(
                self.border_strong.r(),
                self.border_strong.g(),
                self.border_strong.b(),
                75,
            );
            for lvl in 0..depth {
                let gx = full_rect.left() + 10.0 + (lvl as f32) * 14.0;
                ui.painter().line_segment(
                    [
                        egui::pos2(gx, full_rect.top()),
                        egui::pos2(gx, full_rect.bottom()),
                    ],
                    Stroke::new(1.0, guide_col),
                );
            }

            // Crisp vector disclosure chevron (BEFORE folder icon — standard CAD / IDE tree)
            let chev_cx = full_rect.left() + 10.0 + (depth as f32) * 14.0;
            let chev_cy = full_rect.center().y;
            let chev_col = if selected || resp.hovered() {
                self.text_primary
            } else {
                self.text_muted
            };
            let chev_stroke = Stroke::new(1.35, chev_col);
            if expanded {
                ui.painter().line_segment(
                    [egui::pos2(chev_cx - 3.0, chev_cy - 1.5), egui::pos2(chev_cx, chev_cy + 2.0)],
                    chev_stroke,
                );
                ui.painter().line_segment(
                    [egui::pos2(chev_cx, chev_cy + 2.0), egui::pos2(chev_cx + 3.0, chev_cy - 1.5)],
                    chev_stroke,
                );
            } else {
                ui.painter().line_segment(
                    [egui::pos2(chev_cx - 1.5, chev_cy - 3.0), egui::pos2(chev_cx + 2.0, chev_cy)],
                    chev_stroke,
                );
                ui.painter().line_segment(
                    [egui::pos2(chev_cx + 2.0, chev_cy), egui::pos2(chev_cx - 1.5, chev_cy + 3.0)],
                    chev_stroke,
                );
            }

            // Vector folder / database icon
            let icon_sz = 13.5;
            let icon_left = chev_cx + 7.0;
            let icon_rect = egui::Rect::from_center_size(
                egui::pos2(icon_left + icon_sz * 0.5, chev_cy),
                egui::vec2(icon_sz, icon_sz),
            );
            let icon_col = if selected || expanded {
                accent
            } else {
                accent.gamma_multiply(0.84)
            };
            icons::paint(ui.painter(), icon_rect, icon, icon_col);

            // Right-aligned muted count badge
            let mut right_edge = full_rect.right() - 7.0;
            if !count_badge.is_empty() {
                let c_galley = ui.painter().layout_no_wrap(
                    count_badge.to_string(),
                    FontId::proportional(10.5),
                    self.text_muted,
                );
                let cw = c_galley.size().x;
                let c_pos = egui::pos2(right_edge - cw, chev_cy - c_galley.size().y * 0.5);
                ui.painter().galley(c_pos, c_galley, self.text_muted);
                right_edge -= cw + 6.0;
            }

            // Bold folder / dataset name clipped cleanly before count badge
            let text_left = icon_rect.right() + 6.0;
            if right_edge > text_left + 8.0 {
                let text_col = if depth == 0 || selected || expanded {
                    self.text_primary
                } else {
                    self.text_primary.gamma_multiply(0.92)
                };
                let text_rect = egui::Rect::from_min_max(
                    egui::pos2(text_left, full_rect.top()),
                    egui::pos2(right_edge, full_rect.bottom()),
                );
                let galley = ui.painter().layout_no_wrap(
                    name.to_string(),
                    bold_font(if depth == 0 { 12.4 } else { 12.0 }),
                    text_col,
                );
                let painter = ui.painter().with_clip_rect(text_rect);
                let text_pos = egui::pos2(text_rect.left(), chev_cy - galley.size().y * 0.5);
                painter.galley(text_pos, galley, text_col);
            }
        }

        resp
    }

    /// Compact sidebar vector row showing vertical tree guides + properly indented plot checkbox + Name + Description + Units
    /// without ever inflating the SidePanel width or height.
    pub fn vector_tree_row(
        &self,
        ui: &mut egui::Ui,
        name: &str,
        description: &str,
        units: &str,
        plotted: bool,
        is_modified: bool,
        accent: Color32,
    ) -> egui::Response {
        let avail = ui.available_rect_before_wrap();
        let row_h = 23.0;
        let full_w = avail.width().max(60.0);
        let full_rect = egui::Rect::from_min_size(avail.min, egui::vec2(full_w, row_h));

        let min_w = full_w.min(60.0);
        let (id, _) = ui.allocate_space(egui::vec2(min_w, row_h));
        let resp = ui.interact(full_rect, id, egui::Sense::click());

        if ui.is_rect_visible(full_rect) {
            let fill = if plotted {
                self.active_bg
            } else if resp.hovered() {
                self.hover_bg
            } else {
                Color32::TRANSPARENT
            };
            if fill != Color32::TRANSPARENT {
                ui.painter()
                    .rect_filled(full_rect, CornerRadius::same(self.radius_sm), fill);
            }

            // Vertical tree guide rails aligned under Dataset (lvl 0) & Folder (lvl 1) chevrons
            let guide_col = Color32::from_rgba_unmultiplied(
                self.border_strong.r(),
                self.border_strong.g(),
                self.border_strong.b(),
                75,
            );
            for lvl in 0..2 {
                let gx = full_rect.left() + 10.0 + (lvl as f32) * 14.0;
                ui.painter().line_segment(
                    [
                        egui::pos2(gx, full_rect.top()),
                        egui::pos2(gx, full_rect.bottom()),
                    ],
                    Stroke::new(1.0, guide_col),
                );
            }

            // Properly nested level-2 plot checkbox (clearly indented inside parent folder)
            let cb_x = full_rect.left() + 40.0;
            let cb_rect = egui::Rect::from_center_size(
                egui::pos2(cb_x, full_rect.center().y),
                egui::vec2(12.0, 12.0),
            );
            if plotted {
                ui.painter()
                    .rect_filled(cb_rect, CornerRadius::same(2), accent);
                ui.painter().line_segment(
                    [
                        egui::pos2(cb_rect.left() + 2.5, cb_rect.center().y),
                        egui::pos2(cb_rect.center().x - 0.5, cb_rect.bottom() - 2.5),
                    ],
                    Stroke::new(1.6, self.text_on_accent),
                );
                ui.painter().line_segment(
                    [
                        egui::pos2(cb_rect.center().x - 0.5, cb_rect.bottom() - 2.5),
                        egui::pos2(cb_rect.right() - 2.0, cb_rect.top() + 2.5),
                    ],
                    Stroke::new(1.6, self.text_on_accent),
                );
            } else {
                ui.painter().rect_stroke(
                    cb_rect,
                    CornerRadius::same(2),
                    Stroke::new(1.0, self.border_strong),
                    egui::StrokeKind::Inside,
                );
            }

            // Right-aligned units badge
            let mut right_edge = full_rect.right() - 7.0;
            if !units.is_empty() {
                let u_galley = ui.painter().layout_no_wrap(
                    units.to_string(),
                    FontId::proportional(10.5),
                    self.text_muted,
                );
                let uw = u_galley.size().x;
                let u_pos = egui::pos2(right_edge - uw, full_rect.center().y - u_galley.size().y * 0.5);
                ui.painter().galley(u_pos, u_galley, self.text_muted);
                right_edge -= uw + 6.0;
            }
            if is_modified {
                let dot_rect = egui::Rect::from_center_size(
                    egui::pos2(right_edge - 3.0, full_rect.center().y),
                    egui::vec2(5.0, 5.0),
                );
                ui.painter().rect_filled(dot_rect, 2.5, self.teal);
                right_edge -= 10.0;
            }

            // Name + subtle inline description clipped cleanly before units
            let text_left = cb_rect.right() + 7.0;
            if right_edge > text_left + 12.0 {
                let text_clip = egui::Rect::from_min_max(
                    egui::pos2(text_left, full_rect.top()),
                    egui::pos2(right_edge, full_rect.bottom()),
                );
                let painter = ui.painter().with_clip_rect(text_clip);

                let name_col = if plotted {
                    self.text_primary
                } else {
                    self.text_secondary
                };
                let name_galley = painter.layout_no_wrap(
                    name.to_string(),
                    FontId::proportional(11.8),
                    name_col,
                );
                let name_w = name_galley.size().x;
                let name_pos = egui::pos2(text_left, full_rect.center().y - name_galley.size().y * 0.5);
                painter.galley(name_pos, name_galley, name_col);

                if !description.is_empty() && text_left + name_w + 14.0 < right_edge {
                    let desc_galley = painter.layout_no_wrap(
                        format!("· {}", description),
                        FontId::proportional(10.8),
                        self.text_muted,
                    );
                    let desc_pos = egui::pos2(
                        text_left + name_w + 6.0,
                        full_rect.center().y - desc_galley.size().y * 0.5,
                    );
                    painter.galley(desc_pos, desc_galley, self.text_muted);
                }
            }
        }

        resp
    }

    /// Uppercase tracked micro-heading used for sidebar sections and card headers.
    pub fn section_micro_label(&self, ui: &mut egui::Ui, title: &str, accent: Color32) {
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(egui::vec2(3.0, 12.0), egui::Sense::hover());
            ui.painter().rect_filled(rect, 1.0, accent);
            ui.label(
                RichText::new(title.to_uppercase())
                    .size(10.5)
                    .strong()
                    .color(self.text_muted),
            );
        });
    }

    /// Compact CAD-style KPI pill rendered via a single `LayoutJob` so it ALWAYS renders
    /// `KEY  VALUE` left-to-right AND sizes tightly to its exact text width inside `right_to_left` bars
    /// (avoiding greedy `with_layout` expansion that causes overlapping pills!).
    pub fn kpi_pill(&self, ui: &mut egui::Ui, key: &str, value: &str, value_color: Color32) {
        let mut job = egui::text::LayoutJob::default();
        job.append(
            key,
            0.0,
            egui::TextFormat {
                font_id: egui::FontId::proportional(10.5),
                color: self.text_muted,
                ..Default::default()
            },
        );
        job.append(
            "  ",
            0.0,
            egui::TextFormat {
                font_id: egui::FontId::proportional(10.5),
                color: self.text_muted,
                ..Default::default()
            },
        );
        job.append(
            value,
            0.0,
            egui::TextFormat {
                font_id: egui::FontId::proportional(11.5),
                color: value_color,
                ..Default::default()
            },
        );
        Frame::new()
            .fill(self.card_header_bg)
            .stroke(Stroke::new(1.0, self.border_subtle))
            .corner_radius(CornerRadius::same(self.radius_sm))
            .inner_margin(Margin::symmetric(7, 2))
            .show(ui, |ui| {
                ui.add(egui::Label::new(job).extend());
            });
    }

    /// Plot palette ordered for maximum readability across dark and light backgrounds.
    pub fn plot_palette(&self) -> [Color32; 6] {
        [
            self.info,
            self.ok,
            self.pink,
            self.warn,
            self.purple,
            self.danger,
        ]
    }
}
