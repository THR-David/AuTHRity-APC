pub mod calcs_tab;
pub mod cases_tab;
pub mod convoluted_tab;
pub mod datasets_tab;
pub mod deploy_tab;
pub mod help;
pub mod matrix;
pub mod opt_tab;
pub mod ribbon;
pub mod sidebar;
pub mod sim_tab;
pub mod variables;

use eframe::egui;

/// Configure `egui_plot::Plot` interaction consistently across Model Studio.
/// By default (`allow_zoom_pan == false`), plots are locked and auto-fitted so they
/// never drift when dragging or hijack mouse-wheel scrolling of the surrounding page.
pub fn configure_plot<'a>(
    plot: egui_plot::Plot<'a>,
    allow_zoom_pan: bool,
) -> egui_plot::Plot<'a> {
    if allow_zoom_pan {
        plot.allow_drag(true)
            .allow_zoom(true)
            .allow_scroll(false)
            .allow_boxed_zoom(true)
    } else {
        plot.allow_drag(false)
            .allow_zoom(false)
            .allow_scroll(false)
            .allow_boxed_zoom(false)
            .reset()
    }
}

/// Result returned by our click-to-type numeric inputs (`num_f64`, `num_u32`, `num_usize`).
/// `changed()` is true only when a new valid number is committed (Enter / focus loss).
pub struct NumResp {
    pub response: egui::Response,
    committed: bool,
}

impl NumResp {
    pub fn changed(&self) -> bool {
        self.committed
    }

    pub fn on_hover_text(mut self, text: impl Into<egui::WidgetText>) -> Self {
        self.response = self.response.on_hover_text(text);
        self
    }
}

fn format_f64_clean(v: f64, max_decimals: usize) -> String {
    if !v.is_finite() {
        return "0".to_string();
    }
    if v == 0.0 {
        return "0".to_string();
    }
    if v.abs() < 1e-4 && max_decimals <= 5 {
        return format!("{:.2e}", v);
    }
    let mut s = format!("{:.*}", max_decimals, v);
    if s.contains('.') {
        while s.ends_with('0') {
            s.pop();
        }
        if s.ends_with('.') {
            s.pop();
        }
    }
    if s == "-0" {
        "0".to_string()
    } else {
        s
    }
}

fn run_text_num_edit_styled(
    ui: &mut egui::Ui,
    display_text: String,
    hint_text: &str,
    width: Option<f32>,
    suffix: &str,
    enabled: bool,
) -> (egui::Response, Option<String>) {
    let id = ui.make_persistent_id(("num_input", ui.next_auto_id()));
    let suffix_w = if suffix.is_empty() { 0.0 } else { (suffix.len() as f32) * 7.5 + 4.0 };
    let w = width.unwrap_or_else(|| (ui.available_width() - suffix_w - 4.0).clamp(36.0, 96.0));

    let active_buf: Option<String> = ui.ctx().data_mut(|d| d.get_temp::<String>(id));
    let mut buf = active_buf.clone().unwrap_or(display_text);

    let mut committed_text: Option<String> = None;

    let resp = ui
        .horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 3.0;
            let mut te = egui::TextEdit::singleline(&mut buf)
                .id(id)
                .font(egui::TextStyle::Monospace)
                .desired_width(w)
                .margin(egui::Margin::symmetric(4, 2));
            if !hint_text.is_empty() {
                te = te.hint_text(hint_text);
            }
            let r = ui.add_enabled(enabled, te);
            if !suffix.is_empty() {
                ui.label(
                    egui::RichText::new(suffix)
                        .small()
                        .color(ui.visuals().weak_text_color()),
                );
            }
            r
        })
        .inner;

    if resp.has_focus() {
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            ui.ctx().data_mut(|d| d.remove::<String>(id));
            resp.surrender_focus();
        } else if ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            committed_text = Some(buf.trim().to_string());
            ui.ctx().data_mut(|d| d.remove::<String>(id));
            resp.surrender_focus();
        } else {
            ui.ctx().data_mut(|d| d.insert_temp(id, buf));
        }
    } else if resp.lost_focus() {
        if active_buf.is_some() {
            committed_text = Some(buf.trim().to_string());
            ui.ctx().data_mut(|d| d.remove::<String>(id));
        }
    } else if active_buf.is_some() {
        ui.ctx().data_mut(|d| d.remove::<String>(id));
    }

    (resp, committed_text)
}

fn run_text_num_edit(
    ui: &mut egui::Ui,
    display_text: String,
    width: Option<f32>,
    suffix: &str,
    enabled: bool,
) -> (egui::Response, Option<String>) {
    run_text_num_edit_styled(ui, display_text, "", width, suffix, enabled)
}

/// Click-to-type `f64` input builder (NO mouse drag-scrubbing!).
pub struct NumF64<'a> {
    ui: &'a mut egui::Ui,
    value: &'a mut f64,
    width: Option<f32>,
    min: Option<f64>,
    max: Option<f64>,
    decimals: usize,
    suffix: &'a str,
    enabled: bool,
}

pub fn num_f64<'a>(ui: &'a mut egui::Ui, value: &'a mut f64) -> NumF64<'a> {
    NumF64 {
        ui,
        value,
        width: None,
        min: None,
        max: None,
        decimals: 4,
        suffix: "",
        enabled: true,
    }
}

impl<'a> NumF64<'a> {
    pub fn width(mut self, w: f32) -> Self {
        self.width = Some(w);
        self
    }
    pub fn range(mut self, r: std::ops::RangeInclusive<f64>) -> Self {
        self.min = Some(*r.start());
        self.max = Some(*r.end());
        self
    }
    pub fn decimals(mut self, d: usize) -> Self {
        self.decimals = d;
        self
    }
    pub fn suffix(mut self, s: &'a str) -> Self {
        self.suffix = s;
        self
    }
    pub fn enabled(mut self, e: bool) -> Self {
        self.enabled = e;
        self
    }
    pub fn show(self) -> NumResp {
        let disp = format_f64_clean(*self.value, self.decimals);
        let (response, committed_str) =
            run_text_num_edit(self.ui, disp, self.width, self.suffix, self.enabled);
        let mut committed = false;
        if let Some(raw) = committed_str {
            let trimmed = if !self.suffix.is_empty() {
                raw.trim_end_matches(self.suffix).trim()
            } else {
                raw.as_str()
            };
            if let Ok(mut parsed) = trimmed.replace(',', ".").parse::<f64>() {
                if parsed.is_finite() {
                    if let Some(lo) = self.min {
                        parsed = parsed.max(lo);
                    }
                    if let Some(hi) = self.max {
                        parsed = parsed.min(hi);
                    }
                    if (parsed - *self.value).abs() > 1e-15 {
                        *self.value = parsed;
                        committed = true;
                    }
                }
            }
        }
        NumResp { response, committed }
    }
}

/// Click-to-type `u32` input builder (NO mouse drag-scrubbing!).
pub struct NumU32<'a> {
    ui: &'a mut egui::Ui,
    value: &'a mut u32,
    width: Option<f32>,
    min: Option<u32>,
    max: Option<u32>,
    suffix: &'a str,
    enabled: bool,
}

pub fn num_u32<'a>(ui: &'a mut egui::Ui, value: &'a mut u32) -> NumU32<'a> {
    NumU32 {
        ui,
        value,
        width: None,
        min: None,
        max: None,
        suffix: "",
        enabled: true,
    }
}

impl<'a> NumU32<'a> {
    pub fn width(mut self, w: f32) -> Self {
        self.width = Some(w);
        self
    }
    pub fn range(mut self, r: std::ops::RangeInclusive<u32>) -> Self {
        self.min = Some(*r.start());
        self.max = Some(*r.end());
        self
    }
    #[allow(dead_code)]
    pub fn suffix(mut self, s: &'a str) -> Self {
        self.suffix = s;
        self
    }
    #[allow(dead_code)]
    pub fn enabled(mut self, e: bool) -> Self {
        self.enabled = e;
        self
    }
    pub fn show(self) -> NumResp {
        let disp = self.value.to_string();
        let (response, committed_str) =
            run_text_num_edit(self.ui, disp, self.width, self.suffix, self.enabled);
        let mut committed = false;
        if let Some(raw) = committed_str {
            let trimmed = if !self.suffix.is_empty() {
                raw.trim_end_matches(self.suffix).trim()
            } else {
                raw.as_str()
            };
            if let Ok(mut parsed) = trimmed.parse::<u32>() {
                if let Some(lo) = self.min {
                    parsed = parsed.max(lo);
                }
                if let Some(hi) = self.max {
                    parsed = parsed.min(hi);
                }
                if parsed != *self.value {
                    *self.value = parsed;
                    committed = true;
                }
            }
        }
        NumResp { response, committed }
    }
}

/// Click-to-type `usize` input builder (NO mouse drag-scrubbing!).
pub struct NumUsize<'a> {
    ui: &'a mut egui::Ui,
    value: &'a mut usize,
    width: Option<f32>,
    min: Option<usize>,
    max: Option<usize>,
    suffix: &'a str,
    enabled: bool,
}

pub fn num_usize<'a>(ui: &'a mut egui::Ui, value: &'a mut usize) -> NumUsize<'a> {
    NumUsize {
        ui,
        value,
        width: None,
        min: None,
        max: None,
        suffix: "",
        enabled: true,
    }
}

impl<'a> NumUsize<'a> {
    pub fn width(mut self, w: f32) -> Self {
        self.width = Some(w);
        self
    }
    pub fn range(mut self, r: std::ops::RangeInclusive<usize>) -> Self {
        self.min = Some(*r.start());
        self.max = Some(*r.end());
        self
    }
    pub fn suffix(mut self, s: &'a str) -> Self {
        self.suffix = s;
        self
    }
    #[allow(dead_code)]
    pub fn enabled(mut self, e: bool) -> Self {
        self.enabled = e;
        self
    }
    pub fn show(self) -> NumResp {
        let disp = self.value.to_string();
        let (response, committed_str) =
            run_text_num_edit(self.ui, disp, self.width, self.suffix, self.enabled);
        let mut committed = false;
        if let Some(raw) = committed_str {
            let trimmed = if !self.suffix.is_empty() {
                raw.trim_end_matches(self.suffix).trim()
            } else {
                raw.as_str()
            };
            if let Ok(mut parsed) = trimmed.parse::<usize>() {
                if let Some(lo) = self.min {
                    parsed = parsed.max(lo);
                }
                if let Some(hi) = self.max {
                    parsed = parsed.min(hi);
                }
                if parsed != *self.value {
                    *self.value = parsed;
                    committed = true;
                }
            }
        }
        NumResp { response, committed }
    }
}

/// Click-to-type CV Priority Rank input (`1..=9998` active; blank / `off` / `0` / `>= 9999` = Off).
pub struct NumRank<'a> {
    ui: &'a mut egui::Ui,
    value: &'a mut u32,
    width: Option<f32>,
}

pub fn num_rank<'a>(ui: &'a mut egui::Ui, value: &'a mut u32) -> NumRank<'a> {
    NumRank { ui, value, width: None }
}

impl<'a> NumRank<'a> {
    pub fn width(mut self, w: f32) -> Self {
        self.width = Some(w);
        self
    }

    pub fn show(self) -> NumResp {
        use authrity_apc_engine::steady_state::{is_rank_active, RANK_DISABLED};
        let disp = if is_rank_active(*self.value) {
            self.value.to_string()
        } else {
            String::new()
        };
        let (response, committed_str) =
            run_text_num_edit_styled(self.ui, disp, "off", self.width, "", true);
        let response = response.on_hover_text(
            "Priority rank (1 = highest, 1..9998). Clear, type 'off', 0, or 9999 to disable this limit side.",
        );
        let mut committed = false;
        if let Some(raw) = committed_str {
            let low = raw.to_ascii_lowercase();
            let new_val = if low.is_empty() || low == "off" || low == "-" || low == "none" {
                Some(RANK_DISABLED)
            } else if let Ok(parsed) = low.parse::<u32>() {
                if parsed == 0 || parsed >= RANK_DISABLED {
                    Some(RANK_DISABLED)
                } else {
                    Some(parsed)
                }
            } else {
                None
            };
            if let Some(v) = new_val {
                if v != *self.value {
                    *self.value = v;
                    committed = true;
                }
            }
        }
        NumResp { response, committed }
    }
}

/// Click-to-type Equal Concern Error (ECE) input.
/// Smaller positive numbers = tighter concern (clamped to min `0.0001` — `0` NEVER disables!).
/// Clear box, type `off`, or enter `>= 1e6` to disable this limit side.
pub struct NumEce<'a> {
    ui: &'a mut egui::Ui,
    value: &'a mut f64,
    width: Option<f32>,
    decimals: usize,
}

pub fn num_ece<'a>(ui: &'a mut egui::Ui, value: &'a mut f64) -> NumEce<'a> {
    NumEce {
        ui,
        value,
        width: None,
        decimals: 4,
    }
}

impl<'a> NumEce<'a> {
    pub fn width(mut self, w: f32) -> Self {
        self.width = Some(w);
        self
    }

    pub fn decimals(mut self, d: usize) -> Self {
        self.decimals = d;
        self
    }

    pub fn show(self) -> NumResp {
        use authrity_apc_engine::steady_state::{is_ece_active, ECE_DISABLED};
        let disp = if is_ece_active(*self.value) {
            format_f64_clean(*self.value, self.decimals)
        } else {
            String::new()
        };
        let (response, committed_str) =
            run_text_num_edit_styled(self.ui, disp, "off", self.width, "", true);
        let response = response.on_hover_text(
            "Equal Concern Error in EU (smaller = tighter, min 0.0001; 0 clamps to 0.0001). Clear, type 'off', or enter >= 1e6 to disable.",
        );
        let mut committed = false;
        if let Some(raw) = committed_str {
            let low = raw.to_ascii_lowercase();
            let new_val = if low.is_empty() || low == "off" || low == "-" || low == "none" {
                Some(ECE_DISABLED)
            } else if let Ok(parsed) = low.replace(',', ".").parse::<f64>() {
                if parsed.is_finite() {
                    if parsed >= ECE_DISABLED {
                        Some(ECE_DISABLED)
                    } else {
                        Some(parsed.max(1e-4))
                    }
                } else {
                    None
                }
            } else {
                None
            };
            if let Some(v) = new_val {
                if (v - *self.value).abs() > 1e-15 {
                    *self.value = v;
                    committed = true;
                }
            }
        }
        NumResp { response, committed }
    }
}
