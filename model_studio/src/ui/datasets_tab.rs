// src/ui/datasets_tab.rs
// Clean Datasets & Vector Trends Viewport:
//   • All vectors live in the Left Project Browser (Name, Description, Units + Folder organization)
//   • Main canvas is ~80% dedicated to the Vector Trends & Slice Editor plot
//   • Single unified bottom card: "Data Modifications & Slices"
//       - Interpolations automatically filtered to currently plotted vectors (with optional "Show All")
//       - Exclude Bad / Include Good Data Slices in the same box
//   • Modal Popup Window for "+ Calculated Vector..." with clean `a + b` variable binding
//     (bind each variable to any Dataset Vector OR a numeric Constant)

use crate::icons::{self, Icon};
use crate::project::{DataSlice, SliceKind, StudioDataset, StudioProject};
use crate::sysid::{
    list_questdb_tags, load_dataset_from_file, load_dataset_from_questdb,
};
use crate::theme::ThemeTokens;
use crate::ui::{num_f64, num_u32};
use crate::vector_ops::{
    compute_stats, evaluate_formula, extract_formula_variables, substitute_formula_bindings,
    unpack_formula_to_bindings, REGISTERED_FUNCTIONS,
};
use eframe::egui::{self, Color32, RichText, Stroke};
use egui_plot::{
    GridMark, Legend, Line, LineStyle, Plot, PlotBounds, PlotPoint, PlotPoints, Polygon,
    Text as PlotText, VLine,
};
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone)]
pub enum VarBindingKind {
    Vector(String),
    Constant(f64),
}

/// Dataset trend layout modes:
///   • `Distributed` — stacked synchronized subplots (one Y-axis per vector, shared X-axis)
///   • `Overlay`     — single plot with each vector normalized 0..100% to compare phase & dead time
///   • `Common`      — single shared physical Y-axis
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlotDisplayMode {
    Distributed,
    Overlay,
    Common,
}

pub struct DatasetsTabState {
    pub selected_dataset: usize,
    /// `None` = All Vectors; `Some(idx)` = viewing `ds.vector_lists[idx]` folder
    pub selected_vector_list: Option<usize>,
    pub plotted_vectors: HashSet<String>,
    /// Clipboard for copying vector names between sidebar folders
    pub copied_vector_names: Vec<String>,

    // Calculated Vector Popup Modal (`a + b` variable binder!)
    pub show_calc_modal: bool,
    /// `None` = creating a new calculated vector; `Some(orig)` = editing existing calculated vector
    pub calc_editing_original: Option<String>,
    pub calc_name: String,
    pub calc_units: String,
    pub calc_expr: String,
    pub calc_bindings: HashMap<String, VarBindingKind>,
    pub show_func_help: bool,

    // QuestDB Historian Browser
    pub show_questdb: bool,
    pub qdb_url: String,
    pub qdb_table: String,
    pub qdb_available_tags: Vec<String>,
    pub qdb_selected_tags: HashSet<String>,
    pub qdb_tag_filter: String,
    pub qdb_minutes: i64,
    pub qdb_sample_sec: u32,
    pub qdb_dataset_name: String,

    // Trend viewport controls (Plot mode, X-zoom, Y-bounds, resizable height)
    pub plot_mode: PlotDisplayMode,
    pub plot_height: f32,
    pub unlock_x_zoom: bool,
    pub reset_x_next: bool,
    pub auto_y: bool,
    pub y_min: f64,
    pub y_max: f64,
    pub last_x_bounds: Option<(f64, f64)>,
    pub show_raw_underlay: bool,
    pub show_modifications_panel: bool,
    pub show_all_modifications: bool,

    // Mark Timeframe -> Exclude / Include / Interpolate / Remove Interpolation
    pub mark_mode: bool,
    pub mark_draft_start: Option<f64>,
    pub marked_range: Option<(f64, f64)>,
    /// `false` (default) = slice targets plotted vectors (or selected target vector); `true` = Global (All Vectors).
    pub slice_scope_global: bool,
    pub interp_target: Option<String>, // None = All Plotted Vectors, Some(name) = specific vector
    pub interp_note: String,

    pub status: String,
}

impl Default for DatasetsTabState {
    fn default() -> Self {
        Self {
            selected_dataset: 0,
            selected_vector_list: None,
            plotted_vectors: HashSet::new(),
            copied_vector_names: Vec::new(),
            show_calc_modal: false,
            calc_editing_original: None,
            calc_name: "Calc_Vec".to_string(),
            calc_units: String::new(),
            calc_expr: "a - b".to_string(),
            calc_bindings: HashMap::new(),
            show_func_help: false,
            show_questdb: false,
            qdb_url: "http://127.0.0.1:9000".to_string(),
            qdb_table: "process_history".to_string(),
            qdb_available_tags: Vec::new(),
            qdb_selected_tags: HashSet::new(),
            qdb_tag_filter: String::new(),
            qdb_minutes: 120,
            qdb_sample_sec: 10,
            qdb_dataset_name: "QuestDB_Pull".to_string(),
            plot_mode: PlotDisplayMode::Distributed,
            plot_height: 440.0,
            unlock_x_zoom: false,
            reset_x_next: false,
            auto_y: true,
            y_min: 0.0,
            y_max: 100.0,
            last_x_bounds: None,
            show_raw_underlay: true,
            show_modifications_panel: false,
            show_all_modifications: false,
            mark_mode: false,
            mark_draft_start: None,
            marked_range: None,
            slice_scope_global: false,
            interp_target: None,
            interp_note: "Spike cleanup".to_string(),
            status: "Ready — import a .clc/.csv plant file or connect QuestDB Historian.".to_string(),
        }
    }
}

impl DatasetsTabState {
    pub fn trigger_import_file(&mut self, project: &mut StudioProject) -> bool {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("Plant Step-Test Data (*.clc, *.csv, *.txt)", &["clc", "CLC", "csv", "CSV", "txt"])
            .add_filter("ASCII Step-Test Collect (*.clc)", &["clc", "CLC"])
            .add_filter("CSV Plant Data (*.csv)", &["csv", "CSV", "txt"])
            .pick_file()
        {
            match load_dataset_from_file(&path) {
                Ok(ds) => {
                    self.status = format!(
                        "Imported '{}' ({} rows, {} vectors, dt={:.1}s — raw data protected)",
                        ds.name,
                        ds.row_count(),
                        ds.vectors.len(),
                        ds.median_dt()
                    );
                    project.datasets.push(ds);
                    self.selected_dataset = project.datasets.len() - 1;
                    self.selected_vector_list = None;
                    self.plotted_vectors.clear();
                    if let Some(first) = project.datasets[self.selected_dataset].vectors.first() {
                        self.plotted_vectors.insert(first.name.clone());
                    }
                    self.marked_range = None;
                    self.mark_draft_start = None;
                    self.last_x_bounds = None;
                    self.reset_x_next = true;
                    project.sync_all();
                    return true;
                }
                Err(e) => self.status = format!("Import error: {}", e),
            }
        }
        false
    }

    pub fn open_create_calc_modal(&mut self) {
        self.calc_editing_original = None;
        self.calc_name = "Calc_Vec".to_string();
        self.calc_units.clear();
        self.calc_expr = "a - b".to_string();
        self.calc_bindings.clear();
        self.show_calc_modal = true;
    }

    pub fn open_edit_calc_modal(&mut self, ds: &StudioDataset, vec_name: &str) {
        let Some(v) = ds.find_vector(vec_name) else {
            return;
        };
        let Some(formula) = v.formula.as_deref() else {
            return;
        };
        let (expr, pairs) = unpack_formula_to_bindings(formula);
        self.calc_editing_original = Some(v.name.clone());
        self.calc_name = v.name.clone();
        self.calc_units = v.units.clone();
        self.calc_expr = expr;
        self.calc_bindings.clear();
        for (var, tag) in pairs {
            self.calc_bindings.insert(var, VarBindingKind::Vector(tag));
        }
        self.show_calc_modal = true;
    }
}

pub fn show(
    ui: &mut egui::Ui,
    project: &mut StudioProject,
    state: &mut DatasetsTabState,
    tokens: &ThemeTokens,
) {
    // --- Optional QuestDB Historian Tag Browser Drawer ---
    if state.show_questdb {
        tokens.card_block(ui, |ui| {
            ui.horizontal(|ui| {
                tokens.section_micro_label(
                    ui,
                    "QuestDB Historian Import (Recommended Plant Data Source)",
                    tokens.accent_datasets,
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button("Close").clicked() {
                        state.show_questdb = false;
                    }
                });
            });
            ui.add_space(5.0);
            ui.horizontal_wrapped(|ui| {
                ui.label("QuestDB URL:");
                ui.add(egui::TextEdit::singleline(&mut state.qdb_url).desired_width(180.0));
                ui.label("Table:");
                ui.add(egui::TextEdit::singleline(&mut state.qdb_table).desired_width(125.0));
                if tokens.accent_button(ui, "Discover Tags", tokens.accent_datasets).clicked() {
                    match list_questdb_tags(&state.qdb_url, &state.qdb_table) {
                        Ok(tags) => {
                            state.status = format!("Found {} tags in QuestDB '{}'", tags.len(), state.qdb_table);
                            state.qdb_available_tags = tags;
                        }
                        Err(e) => state.status = format!("QuestDB discovery error: {}", e),
                    }
                }
                ui.separator();
                ui.label("Dataset Name:");
                ui.add(egui::TextEdit::singleline(&mut state.qdb_dataset_name).desired_width(125.0));
                ui.label("Last (min):");
                let mut mins = state.qdb_minutes.max(1) as u32;
                if num_u32(ui, &mut mins).width(58.0).range(1..=43200).show().changed() {
                    state.qdb_minutes = mins as i64;
                }
                ui.label("Sample (s):");
                num_u32(ui, &mut state.qdb_sample_sec).width(48.0).range(1..=300).show();
            });

            if !state.qdb_available_tags.is_empty() {
                ui.add_space(5.0);
                ui.horizontal(|ui| {
                    ui.label("Filter:");
                    ui.add(egui::TextEdit::singleline(&mut state.qdb_tag_filter).desired_width(180.0));
                    if ui.small_button("Select Filtered").clicked() {
                        let q = state.qdb_tag_filter.to_ascii_lowercase();
                        for t in &state.qdb_available_tags {
                            if q.is_empty() || t.to_ascii_lowercase().contains(&q) {
                                state.qdb_selected_tags.insert(t.clone());
                            }
                        }
                    }
                    if ui.small_button("Clear Selection").clicked() {
                        state.qdb_selected_tags.clear();
                    }
                    ui.label(
                        RichText::new(format!("({} selected)", state.qdb_selected_tags.len()))
                            .small()
                            .color(tokens.text_muted),
                    );
                    if tokens.accent_button(ui, "Fetch Dataset", tokens.ok).clicked() {
                        let mut tags: Vec<String> = state.qdb_selected_tags.iter().cloned().collect();
                        tags.sort();
                        match load_dataset_from_questdb(
                            &state.qdb_dataset_name,
                            &state.qdb_url,
                            &state.qdb_table,
                            &tags,
                            state.qdb_minutes,
                            state.qdb_sample_sec,
                        ) {
                            Ok(ds) => {
                                state.status = format!(
                                    "Fetched '{}' ({} rows, {} vectors)",
                                    ds.name,
                                    ds.row_count(),
                                    ds.vectors.len()
                                );
                                project.datasets.push(ds);
                                state.selected_dataset = project.datasets.len() - 1;
                                state.selected_vector_list = None;
                                state.show_questdb = false;
                                state.reset_x_next = true;
                                project.sync_all();
                            }
                            Err(e) => state.status = format!("QuestDB fetch error: {}", e),
                        }
                    }
                });

                let q = state.qdb_tag_filter.to_ascii_lowercase();
                egui::ScrollArea::vertical().max_height(110.0).show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        for tag in &state.qdb_available_tags {
                            if !q.is_empty() && !tag.to_ascii_lowercase().contains(&q) {
                                continue;
                            }
                            let mut checked = state.qdb_selected_tags.contains(tag);
                            if ui.checkbox(&mut checked, tag).changed() {
                                if checked {
                                    state.qdb_selected_tags.insert(tag.clone());
                                } else {
                                    state.qdb_selected_tags.remove(tag);
                                }
                            }
                        }
                    });
                });
            }
        });
        ui.add_space(8.0);
    }

    // --- 2-Card Quick-Start Launchpad when no datasets exist yet ---
    if project.datasets.is_empty() {
        let avail_h = ui.available_height();
        ui.add_space((avail_h * 0.16).clamp(16.0, 110.0));

        ui.vertical_centered(|ui| {
            ui.label(
                RichText::new("Plant Data & Vector Workspace")
                    .size(18.0)
                    .strong()
                    .color(tokens.text_primary),
            );
            ui.add_space(4.0);
            ui.label(
                RichText::new("Import .clc / CSV step-test files or connect to QuestDB Historian.")
                    .color(tokens.text_secondary),
            );
            ui.add_space(18.0);

            let card_w = ((ui.available_width() - 60.0) / 2.0).clamp(240.0, 340.0);
            let total_w = card_w * 2.0 + 18.0;
            ui.allocate_ui(egui::vec2(total_w, 165.0), |ui| {
                ui.columns(2, |cols| {
                    tokens.card_frame().show(&mut cols[0], |ui| {
                        ui.set_min_size(egui::vec2(card_w - 28.0, 145.0));
                        ui.vertical(|ui| {
                            tokens.section_micro_label(ui, "Step-Test .CLC / CSV", tokens.accent_master);
                            ui.add_space(6.0);
                            ui.label(RichText::new("Import CLC / CSV File").size(14.5).strong().color(tokens.text_primary));
                            ui.add_space(4.0);
                            ui.label(
                                RichText::new("Load ASCII step-test (.clc) response files or timestamped CSV/TXT historian exports.")
                                    .small()
                                    .color(tokens.text_secondary),
                            );
                            ui.add_space(14.0);
                            if tokens.accent_button(ui, "Import CLC / CSV...", tokens.accent_master).clicked() {
                                state.trigger_import_file(project);
                            }
                        });
                    });

                    tokens.card_frame().show(&mut cols[1], |ui| {
                        ui.set_min_size(egui::vec2(card_w - 28.0, 145.0));
                        ui.vertical(|ui| {
                            tokens.section_micro_label(ui, "Historian", tokens.accent_datasets);
                            ui.add_space(6.0);
                            ui.label(RichText::new("Connect QuestDB").size(14.5).strong().color(tokens.text_primary));
                            ui.add_space(4.0);
                            ui.label(
                                RichText::new("Browse live plant tags and pull uniform time-series windows directly from QuestDB.")
                                    .small()
                                    .color(tokens.text_secondary),
                            );
                            ui.add_space(14.0);
                            if tokens.accent_button(ui, "Open QuestDB Browser", tokens.accent_datasets).clicked() {
                                state.show_questdb = true;
                            }
                        });
                    });
                });
            });
        });
        return;
    }

    state.selected_dataset = state.selected_dataset.min(project.datasets.len() - 1);
    let ds_idx = state.selected_dataset;
    if let Some(li) = state.selected_vector_list {
        if li >= project.datasets[ds_idx].vector_lists.len() {
            state.selected_vector_list = None;
        }
    }

    // --- Active Dataset Header Strip (Full Width) ---
    tokens.subcard_block(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            let ds = &mut project.datasets[ds_idx];
            ui.label(RichText::new("DATASET").size(10.5).strong().color(tokens.text_muted));
            ui.add(egui::TextEdit::singleline(&mut ds.name).desired_width(185.0));
            tokens.kpi_pill(ui, "ROWS", &ds.row_count().to_string(), tokens.text_primary);
            let dur_min = ds.duration_sec() / 60.0;
            let span_str = if dur_min >= 120.0 {
                format!("{:.1} hr", dur_min / 60.0)
            } else {
                format!("{:.1} min", dur_min)
            };
            tokens.kpi_pill(ui, "SPAN", &span_str, tokens.info);
            tokens.kpi_pill(ui, "DT", &format!("{:.1}s", ds.median_dt()), tokens.teal);
            if ds.start_epoch_sec.is_some() {
                tokens.kpi_pill(ui, "START", &ds.format_time(0.0, true), tokens.text_secondary);
            }
            tokens.kpi_pill(ui, "PLOTTED", &state.plotted_vectors.len().to_string(), tokens.accent_datasets);
            ui.label(RichText::new("RAW PROTECTED").size(10.0).strong().color(tokens.ok));
            if !state.plotted_vectors.is_empty() && ui.small_button("Clear Plotted").clicked() {
                state.plotted_vectors.clear();
            }
        });
    });

    ui.add_space(8.0);

    egui::ScrollArea::vertical().show(ui, |ui| {
        let ds = &mut project.datasets[ds_idx];
        ds.ensure_raw_values();

        // Compute natural Y bounds across plotted vectors
        let mut data_y_min = f64::INFINITY;
        let mut data_y_max = f64::NEG_INFINITY;
        for v in &ds.vectors {
            if state.plotted_vectors.contains(&v.name) {
                let st = compute_stats(&v.values);
                data_y_min = data_y_min.min(st.min);
                data_y_max = data_y_max.max(st.max);
            }
        }
        if !data_y_min.is_finite() || !data_y_max.is_finite() || (data_y_max - data_y_min).abs() < 1e-6 {
            data_y_min = 0.0;
            data_y_max = 100.0;
        }
        let y_pad = ((data_y_max - data_y_min) * 0.05).max(1e-3);
        if state.auto_y {
            state.y_min = data_y_min - y_pad;
            state.y_max = data_y_max + y_pad;
        } else if state.y_max <= state.y_min + 1e-6 {
            state.y_max = state.y_min + 1.0;
        }

        // --- 1. HERO PLOT: Vector Trends & Slice Editor ---
        tokens.card_block(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                tokens.section_micro_label(ui, "Vector Trends & Slice Editor", tokens.accent_datasets);

                // Plot Display Mode selector: Distributed | Overlay | Common
                for (mode, icon, lbl, tip) in [
                    (
                        PlotDisplayMode::Distributed,
                        Icon::PlotDistributed,
                        "Distributed",
                        "Stacked subplots — one Y-axis per vector sharing a synchronized Time (X) axis",
                    ),
                    (
                        PlotDisplayMode::Overlay,
                        Icon::PlotOverlay,
                        "Overlay",
                        "Single plot with each vector normalized 0–100% to visually compare dead time & correlation",
                    ),
                    (
                        PlotDisplayMode::Common,
                        Icon::PlotCommon,
                        "Common",
                        "Single plot with one shared physical Y-axis",
                    ),
                ] {
                    let active = state.plot_mode == mode;
                    let mut tmp = active;
                    if tokens
                        .icon_toggle_button(ui, &mut tmp, icon, lbl, tokens.accent_datasets)
                        .on_hover_text(tip)
                        .clicked()
                    {
                        state.plot_mode = mode;
                    }
                }

                ui.separator();

                let zoom_icon = if state.unlock_x_zoom {
                    Icon::ZoomUnlock
                } else {
                    Icon::ZoomLock
                };
                tokens
                    .icon_toggle_button(ui, &mut state.unlock_x_zoom, zoom_icon, "Unlock X-Zoom", tokens.info)
                    .on_hover_text("Drag or Ctrl+scroll to zoom/pan the Time (X) axis while keeping Y locked");
                if state.unlock_x_zoom && ui.small_button("Reset X").clicked() {
                    state.reset_x_next = true;
                    state.last_x_bounds = None;
                }

                if state.plot_mode == PlotDisplayMode::Common
                    || (state.plot_mode == PlotDisplayMode::Distributed && state.plotted_vectors.len() <= 1)
                {
                    ui.separator();
                    ui.checkbox(&mut state.auto_y, "Auto Y")
                        .on_hover_text("Uncheck to lock or manually edit Y-axis Min / Max while zooming X");
                    if !state.auto_y {
                        ui.label(RichText::new("Y Min:").small().color(tokens.text_secondary));
                        num_f64(ui, &mut state.y_min).width(64.0).decimals(3).show();
                        ui.label(RichText::new("Y Max:").small().color(tokens.text_secondary));
                        num_f64(ui, &mut state.y_max).width(64.0).decimals(3).show();
                    }
                }

                ui.separator();

                tokens
                    .icon_toggle_button(ui, &mut state.mark_mode, Icon::MarkRange, "Mark Timeframe", tokens.warn)
                    .on_hover_text("Click twice on the plot to select a timeframe to Mark Bad, Interpolate, or Remove Interpolation");

                if !ds.interpolations.is_empty() {
                    ui.checkbox(&mut state.show_raw_underlay, "Raw Underlay")
                        .on_hover_text("Show faint dotted raw values underneath interpolated windows");
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let mut ph = state.plot_height as f64;
                    if num_f64(ui, &mut ph).width(48.0).range(200.0..=920.0).decimals(0).suffix("px").show().changed() {
                        state.plot_height = ph as f32;
                    }
                    ui.label(RichText::new("Height:").small().color(tokens.text_muted));
                });
            });

            // Active Mark Prompt or Marked Timeframe Action Bar
            if let Some(s) = state.mark_draft_start {
                ui.add_space(4.0);
                tokens.subcard_block(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new(format!(
                                "Marking start at {} — click end time on plot...",
                                ds.format_time(s, true)
                            ))
                            .strong()
                            .color(tokens.warn),
                        );
                        if ui.small_button("Cancel").clicked() {
                            state.mark_draft_start = None;
                        }
                    });
                });
            } else if let Some((a, b)) = state.marked_range {
                ui.add_space(4.0);
                let n_in_range = ds
                    .timestamps_sec
                    .iter()
                    .filter(|&&t| t >= a && t <= b)
                    .count();
                let overlapping_interps = ds
                    .interpolations
                    .iter()
                    .filter(|ed| ed.end_sec >= a && ed.start_sec <= b)
                    .count();

                tokens.subcard_block(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        tokens.section_micro_label(ui, "Marked Timeframe", tokens.warn);
                        tokens.kpi_pill(
                            ui,
                            "WINDOW",
                            &format!("{} → {}", ds.format_time(a, true), ds.format_time(b, true)),
                            tokens.text_primary,
                        );
                        tokens.kpi_pill(ui, "SAMPLES", &n_in_range.to_string(), tokens.info);

                        ui.separator();

                        // Scope selector: Plotted Vectors (default for localized upsets like valve saturation!) vs Global (All Vectors)
                        let plotted_list: Vec<String> = ds
                            .vectors
                            .iter()
                            .filter(|v| state.plotted_vectors.contains(&v.name))
                            .map(|v| v.name.clone())
                            .collect();
                        let scope_vecs: Vec<String> = if state.slice_scope_global {
                            Vec::new()
                        } else if let Some(ref single) = state.interp_target {
                            vec![single.clone()]
                        } else {
                            plotted_list.clone()
                        };
                        let scope_desc = if scope_vecs.is_empty() {
                            "Global (All)".to_string()
                        } else if scope_vecs.len() == 1 {
                            scope_vecs[0].clone()
                        } else {
                            format!("Plotted ({})", scope_vecs.len())
                        };

                        ui.checkbox(&mut state.slice_scope_global, "Global Slice")
                            .on_hover_text(
                                "Unchecked: slice applies ONLY to plotted/selected vector(s) (e.g. saturated PC_TOP_OP).\nChecked: Global slice applies to ALL vectors in dataset (e.g. trim start/end or cut Day 2).",
                            );

                        let overlapping_bad_slices = ds
                            .slices
                            .iter()
                            .filter(|s| {
                                s.enabled
                                    && s.kind == SliceKind::ExcludeBad
                                    && s.end_sec > a
                                    && s.start_sec < b
                            })
                            .count();

                        if tokens
                            .accent_button(
                                ui,
                                &format!("Mark Bad [{}]", scope_desc),
                                tokens.danger,
                            )
                            .clicked()
                        {
                            let idx = ds.slices.len() + 1;
                            let name = if scope_vecs.is_empty() {
                                format!("Bad_Global_{}", idx)
                            } else {
                                format!("Bad_{}_{}", scope_vecs[0], idx)
                            };
                            ds.slices.push(DataSlice {
                                name,
                                start_sec: a,
                                end_sec: b,
                                kind: SliceKind::ExcludeBad,
                                enabled: true,
                                vector_names: scope_vecs.clone(),
                            });
                            state.status = format!(
                                "Added {} Exclude slice ({} -> {})",
                                scope_desc,
                                ds.format_time(a, true),
                                ds.format_time(b, true)
                            );
                            state.marked_range = None;
                        }

                        if overlapping_bad_slices > 0 {
                            if tokens
                                .accent_button(
                                    ui,
                                    &format!("Clear Bad ({})", overlapping_bad_slices),
                                    tokens.ok,
                                )
                                .on_hover_text("Un-mark / restore Good data by carving this timeframe out of overlapping Bad slice(s)")
                                .clicked()
                            {
                                let cleared = ds.clear_bad_slices_in_range(a, b);
                                state.status = format!(
                                    "Restored Good data across {} overlapping Bad slice(s) ({} -> {})",
                                    cleared,
                                    ds.format_time(a, true),
                                    ds.format_time(b, true)
                                );
                                state.marked_range = None;
                            }
                        }

                        ui.separator();

                        let target_label = state
                            .interp_target
                            .clone()
                            .unwrap_or_else(|| "All Plotted".to_string());
                        egui::ComboBox::from_id_salt(("interp_target_combo", ds_idx))
                            .width(120.0)
                            .selected_text(target_label)
                            .show_ui(ui, |ui| {
                                ui.selectable_value(&mut state.interp_target, None, "All Plotted");
                                for v in &ds.vectors {
                                    ui.selectable_value(
                                        &mut state.interp_target,
                                        Some(v.name.clone()),
                                        &v.name,
                                    );
                                }
                            });

                        ui.add(
                            egui::TextEdit::singleline(&mut state.interp_note)
                                .hint_text("Reason / Note...")
                                .desired_width(115.0),
                        );

                        if tokens.accent_button(ui, "Interpolate", tokens.teal).clicked() {
                            let target_names: Vec<String> = match &state.interp_target {
                                Some(name) => vec![name.clone()],
                                None => ds
                                    .vectors
                                    .iter()
                                    .filter(|v| state.plotted_vectors.contains(&v.name))
                                    .map(|v| v.name.clone())
                                    .collect(),
                            };

                            if target_names.is_empty() {
                                state.status = "Select at least one vector in the sidebar to interpolate.".to_string();
                            } else {
                                let count = target_names.len();
                                let replaced = ds.add_interpolation(
                                    target_names,
                                    a,
                                    b,
                                    state.interp_note.trim().to_string(),
                                );
                                state.status = format!(
                                    "Logged non-destructive interpolation on {} vector(s) across {} samples ({} → {})",
                                    count,
                                    replaced,
                                    ds.format_time(a, true),
                                    ds.format_time(b, true)
                                );
                                state.marked_range = None;
                            }
                        }

                        if overlapping_interps > 0 {
                            if tokens
                                .accent_button(
                                    ui,
                                    &format!("Remove Interp ({})", overlapping_interps),
                                    tokens.warn,
                                )
                                .on_hover_text("Remove recorded interpolation(s) overlapping this area and restore sacred raw data")
                                .clicked()
                            {
                                let removed = ds.remove_interpolations_overlapping(a, b);
                                state.status = format!(
                                    "Removed {} interpolation(s) — sacred raw data restored.",
                                    removed
                                );
                                state.marked_range = None;
                            }
                        }

                        if ui.small_button("Clear").clicked() {
                            state.marked_range = None;
                        }
                    });
                });
            }

            ui.add_space(4.0);

            let palette = tokens.plot_palette();
            let epoch0 = ds.start_epoch_sec;
            let dur_sec = ds.duration_sec().max(1.0);
            // Tight vector timeframe with a small 1.5% clickable gutter before Start (0) and after End (dur_sec)
            let edge_pad = (dur_sec * 0.015).max(1.0);
            let max_pan_pad = edge_pad * 4.0;
            let did_reset_x = state.reset_x_next;
            if !state.unlock_x_zoom || did_reset_x {
                state.reset_x_next = false;
                state.last_x_bounds = None;
            }
            let vis_x = if state.unlock_x_zoom {
                state.last_x_bounds
            } else {
                None
            };

            // Collect plotted vector indices in dataset order
            let plotted_indices: Vec<usize> = ds
                .vectors
                .iter()
                .enumerate()
                .filter(|(_, v)| state.plotted_vectors.contains(&v.name))
                .map(|(idx, _)| idx)
                .collect();

            if state.plot_mode == PlotDisplayMode::Distributed && plotted_indices.len() > 1 {
                // --- DISTRIBUTED MODE: Stacked synchronized subplots (one Y-axis per vector) ---
                let n_sub = plotted_indices.len();
                let sub_h = (state.plot_height / (n_sub as f32)).clamp(140.0, 440.0);
                let link_id = egui::Id::unique(("ds_dist_x", ds_idx));
                let sub_x_mem_id = egui::Id::unique(("ds_dist_sub_prev_x", ds_idx));
                let mut sub_prev_map: HashMap<usize, (f64, f64)> = ui
                    .ctx()
                    .data_mut(|d| d.get_temp::<HashMap<usize, (f64, f64)>>(sub_x_mem_id).unwrap_or_default());
                let prev_shared_x = if state.unlock_x_zoom && !did_reset_x {
                    state.last_x_bounds.unwrap_or((-edge_pad, dur_sec + edge_pad))
                } else {
                    sub_prev_map.clear();
                    (-edge_pad, dur_sec + edge_pad)
                };
                let mut updated_x: Option<(f64, f64)> = None;
                let mut clicked_x: Option<f64> = None;

                for (sub_i, &v_idx) in plotted_indices.iter().enumerate() {
                    let v = &ds.vectors[v_idx];
                    let col = palette[sub_i % palette.len()];
                    let st = compute_stats(&v.values);
                    let (vy_min, vy_max) = if st.min.is_finite() && st.max.is_finite() && (st.max - st.min).abs() > 1e-6 {
                        let pad = (st.max - st.min) * 0.07;
                        (st.min - pad, st.max + pad)
                    } else {
                        let c = if st.mean.is_finite() { st.mean } else { 0.0 };
                        (c - 1.0, c + 1.0)
                    };
                    let is_last = sub_i + 1 == n_sub;

                    // Compact header strip directly over each distributed subplot
                    ui.horizontal(|ui| {
                        let (dot_r, _) = ui.allocate_exact_size(egui::vec2(8.0, 8.0), egui::Sense::hover());
                        ui.painter().rect_filled(dot_r, 2.0, col);
                        ui.label(RichText::new(&v.name).small().strong().color(tokens.text_primary));
                        if !v.description.is_empty() {
                            ui.label(RichText::new(&v.description).small().color(tokens.text_secondary));
                        }
                        if !v.units.is_empty() {
                            ui.label(RichText::new(format!("[{}]", v.units)).small().color(tokens.text_muted));
                        }
                    });

                    let mut plot = Plot::new(("dataset_dist_plot", ds_idx, v_idx))
                        .height(sub_h)
                        .set_margin_fraction(egui::vec2(0.0, 0.0))
                        .y_axis_min_width(58.0)
                        .link_cursor(link_id, [true, false])
                        .show_axes([is_last, true])
                        .x_axis_formatter(move |mark: GridMark, range: &std::ops::RangeInclusive<f64>| {
                            let span = (range.end() - range.start()).abs();
                            format_axis_time(epoch0, mark.value, span < 1800.0)
                        })
                        .label_formatter({
                            let vname = v.name.clone();
                            let units = v.units.clone();
                            move |hover: &egui_plot::HoverPosition<'_>| {
                                let pt = match hover {
                                    egui_plot::HoverPosition::NearDataPoint { position, .. } => position,
                                    egui_plot::HoverPosition::Elsewhere { position } => position,
                                };
                                let t_str = format_axis_time(epoch0, pt.x, true);
                                Some(if units.is_empty() {
                                    format!("{}\n{}\ny = {:.4}", vname, t_str, pt.y)
                                } else {
                                    format!("{}\n{}\ny = {:.4} {}", vname, t_str, pt.y, units)
                                })
                            }
                        });
                    if is_last {
                        plot = plot.x_axis_label(if epoch0.is_some() {
                            "Date / Time"
                        } else {
                            "Elapsed Time (HH:MM:SS)"
                        });
                    }
                    if state.unlock_x_zoom && !did_reset_x {
                        plot = plot
                            .allow_drag([true, false])
                            .allow_zoom([true, false])
                            .allow_scroll(false)
                            .allow_boxed_zoom(true);
                    } else {
                        plot = plot
                            .allow_drag(false)
                            .allow_zoom(false)
                            .allow_scroll(false)
                            .allow_boxed_zoom(false)
                            .reset();
                    }

                    plot.show(ui, |plot_ui| {
                        draw_timeframe_overlays(
                            plot_ui,
                            ds,
                            state,
                            tokens,
                            dur_sec,
                            max_pan_pad,
                            vy_min,
                            vy_max,
                            Some(&v.name),
                        );

                        let has_active_interp = ds
                            .interpolations
                            .iter()
                            .any(|e| e.enabled && e.vector_names.iter().any(|n| n == &v.name));
                        if state.show_raw_underlay && has_active_interp && v.raw_values.len() == ds.timestamps_sec.len() {
                            let raw_pts: PlotPoints =
                                decimate_window_min_max(&ds.timestamps_sec, &v.raw_values, vis_x, 2200).into();
                            plot_ui.line(
                                Line::new("", raw_pts)
                                    .color(col.gamma_multiply(0.45))
                                    .style(LineStyle::dotted_dense())
                                    .width(1.4_f32),
                            );
                        }

                        let pts: PlotPoints =
                            decimate_window_min_max(&ds.timestamps_sec, &v.values, vis_x, 2600).into();
                        plot_ui.line(Line::new("", pts).color(col).width(2.0_f32));

                        let cur_bounds = plot_ui.plot_bounds();
                        if state.unlock_x_zoom && !did_reset_x {
                            let min_x = cur_bounds.min()[0].max(-max_pan_pad);
                            let max_x = cur_bounds.max()[0].min(dur_sec + max_pan_pad);
                            // Compare against THIS subplot's own last-applied X bounds so zooming/dragging
                            // ANY subplot (1st, 2nd, 3rd...) cleanly drives the shared X window without fighting!
                            if let Some(my_prev) = sub_prev_map.get(&v_idx).copied() {
                                let i_moved = (min_x - my_prev.0).abs() > 1e-2
                                    || (max_x - my_prev.1).abs() > 1e-2;
                                if i_moved && max_x > min_x + 1.0 && updated_x.is_none() {
                                    updated_x = Some((min_x, max_x));
                                }
                            }
                            let apply_x = updated_x.unwrap_or(prev_shared_x);
                            plot_ui.set_plot_bounds(PlotBounds::from_min_max(
                                [apply_x.0, vy_min],
                                [apply_x.1, vy_max],
                            ));
                            sub_prev_map.insert(v_idx, apply_x);
                        } else {
                            let full_x = (-edge_pad, dur_sec + edge_pad);
                            plot_ui.set_plot_bounds(PlotBounds::from_min_max(
                                [full_x.0, vy_min],
                                [full_x.1, vy_max],
                            ));
                            sub_prev_map.insert(v_idx, full_x);
                        }

                        // Allow Mark Timeframe clicks BOTH when zoomed AND when unzoomed!
                        let primary_click = plot_ui.response().clicked()
                            || (plot_ui.response().hovered()
                                && plot_ui.ctx().input(|i| i.pointer.primary_clicked()));
                        if state.mark_mode && primary_click {
                            if let Some(pos) = plot_ui.pointer_coordinate() {
                                clicked_x = Some(pos.x.clamp(0.0, dur_sec));
                            }
                        }
                    });

                    if !is_last {
                        ui.add_space(3.0);
                    }
                }

                ui.ctx().data_mut(|d| d.insert_temp(sub_x_mem_id, sub_prev_map));

                if state.unlock_x_zoom && !did_reset_x {
                    if let Some(nx) = updated_x {
                        state.last_x_bounds = Some(nx);
                        ui.ctx().request_repaint();
                    } else if state.last_x_bounds.is_none() {
                        state.last_x_bounds = Some(prev_shared_x);
                    }
                } else {
                    state.last_x_bounds = None;
                }
                if let Some(t_click) = clicked_x {
                    handle_mark_click(state, t_click);
                }
            } else {
                // --- OVERLAY (0..100% normalized) or COMMON (shared physical Y) ---
                let is_overlay = state.plot_mode == PlotDisplayMode::Overlay;
                let (shade_y_min, shade_y_max) = if is_overlay {
                    (-4.0, 104.0)
                } else {
                    (state.y_min, state.y_max)
                };

                let mut plot = Plot::new(("dataset_vector_plot", ds_idx, is_overlay))
                    .height(state.plot_height)
                    .set_margin_fraction(egui::vec2(0.0, 0.0))
                    .legend(Legend::default())
                    .x_axis_label(if epoch0.is_some() { "Date / Time" } else { "Elapsed Time (HH:MM:SS)" })
                    .x_axis_formatter(move |mark: GridMark, range: &std::ops::RangeInclusive<f64>| {
                        let span = (range.end() - range.start()).abs();
                        format_axis_time(epoch0, mark.value, span < 1800.0)
                    })
                    .label_formatter(move |hover: &egui_plot::HoverPosition<'_>| {
                        let (name, pt) = match hover {
                            egui_plot::HoverPosition::NearDataPoint { plot_name, position, .. } => (*plot_name, position),
                            egui_plot::HoverPosition::Elsewhere { position } => ("", position),
                        };
                        let t_str = format_axis_time(epoch0, pt.x, true);
                        let y_lbl = if is_overlay {
                            format!("{:.1}%", pt.y)
                        } else {
                            format!("{:.4}", pt.y)
                        };
                        Some(if name.is_empty() {
                            format!("{}\ny = {}", t_str, y_lbl)
                        } else {
                            format!("{}\n{}\ny = {}", name, t_str, y_lbl)
                        })
                    });
                if is_overlay {
                    plot = plot.y_axis_label("Normalized Range (%)");
                }

                if state.unlock_x_zoom && !did_reset_x {
                    plot = plot
                        .allow_drag([true, false])
                        .allow_zoom([true, false])
                        .allow_scroll(false)
                        .allow_boxed_zoom(true);
                } else {
                    plot = plot
                        .allow_drag(false)
                        .allow_zoom(false)
                        .allow_scroll(false)
                        .allow_boxed_zoom(false)
                        .reset();
                }

                plot.show(ui, |plot_ui| {
                    draw_timeframe_overlays(
                        plot_ui,
                        ds,
                        state,
                        tokens,
                        dur_sec,
                        max_pan_pad,
                        shade_y_min,
                        shade_y_max,
                        None,
                    );

                    // Plotted vectors (+ optional dotted Raw Underlay when interpolated)
                    for (color_i, &v_idx) in plotted_indices.iter().enumerate() {
                        let v = &ds.vectors[v_idx];
                        let col = palette[color_i % palette.len()];

                        let has_active_interp = ds
                            .interpolations
                            .iter()
                            .any(|e| e.enabled && e.vector_names.iter().any(|n| n == &v.name));

                        if is_overlay {
                            let st = compute_stats(&v.values);
                            let span = (st.max - st.min).abs();
                            let norm_vals: Vec<f64> = if span > 1e-12 {
                                v.values.iter().map(|&y| ((y - st.min) / span) * 100.0).collect()
                            } else {
                                vec![50.0; v.values.len()]
                            };
                            if state.show_raw_underlay
                                && has_active_interp
                                && v.raw_values.len() == ds.timestamps_sec.len()
                            {
                                let norm_raw: Vec<f64> = if span > 1e-12 {
                                    v.raw_values.iter().map(|&y| ((y - st.min) / span) * 100.0).collect()
                                } else {
                                    vec![50.0; v.raw_values.len()]
                                };
                                let raw_pts: PlotPoints =
                                    decimate_window_min_max(&ds.timestamps_sec, &norm_raw, vis_x, 2200).into();
                                plot_ui.line(
                                    Line::new(format!("{} (raw)", v.name), raw_pts)
                                        .color(col.gamma_multiply(0.45))
                                        .style(LineStyle::dotted_dense())
                                        .width(1.4_f32),
                                );
                            }
                            let pts: PlotPoints =
                                decimate_window_min_max(&ds.timestamps_sec, &norm_vals, vis_x, 2600).into();
                            let legend_lbl = if v.units.is_empty() {
                                format!("{} [{:.2}..{:.2}]", v.name, st.min, st.max)
                            } else {
                                format!("{} [{:.2}..{:.2} {}]", v.name, st.min, st.max, v.units)
                            };
                            plot_ui.line(Line::new(legend_lbl, pts).color(col).width(2.0_f32));
                        } else {
                            if state.show_raw_underlay
                                && has_active_interp
                                && v.raw_values.len() == ds.timestamps_sec.len()
                            {
                                let raw_pts: PlotPoints =
                                    decimate_window_min_max(&ds.timestamps_sec, &v.raw_values, vis_x, 2200).into();
                                plot_ui.line(
                                    Line::new(format!("{} (raw)", v.name), raw_pts)
                                        .color(col.gamma_multiply(0.45))
                                        .style(LineStyle::dotted_dense())
                                        .width(1.4_f32),
                                );
                            }

                            let pts: PlotPoints =
                                decimate_window_min_max(&ds.timestamps_sec, &v.values, vis_x, 2600).into();
                            plot_ui.line(Line::new(&v.name, pts).color(col).width(2.0_f32));
                        }
                    }

                    // Frame X tightly to [-edge_pad, dur_sec + edge_pad] (or clamp active X-zoom)
                    let cur_bounds = plot_ui.plot_bounds();
                    let (x0, x1) = if state.unlock_x_zoom && !did_reset_x {
                        let min_x = cur_bounds.min()[0].max(-max_pan_pad);
                        let max_x = cur_bounds.max()[0].min(dur_sec + max_pan_pad);
                        if max_x > min_x + 1.0 {
                            state.last_x_bounds = Some((min_x, max_x));
                            (min_x, max_x)
                        } else {
                            state.last_x_bounds = Some((-edge_pad, dur_sec + edge_pad));
                            (-edge_pad, dur_sec + edge_pad)
                        }
                    } else {
                        state.last_x_bounds = None;
                        (-edge_pad, dur_sec + edge_pad)
                    };
                    plot_ui.set_plot_bounds(PlotBounds::from_min_max(
                        [x0, shade_y_min],
                        [x1, shade_y_max],
                    ));

                    // Click-to-mark timeframe endpoints BOTH when zoomed AND when unzoomed!
                    let primary_click = plot_ui.response().clicked()
                        || (plot_ui.response().hovered()
                            && plot_ui.ctx().input(|i| i.pointer.primary_clicked()));
                    if state.mark_mode && primary_click {
                        if let Some(pos) = plot_ui.pointer_coordinate() {
                            handle_mark_click(state, pos.x.clamp(0.0, dur_sec));
                        }
                    }
                });
            }

            // Draggable vertical resize splitter handle right underneath the plot
            let handle_w = ui.available_width();
            let (handle_rect, handle_resp) =
                ui.allocate_exact_size(egui::vec2(handle_w, 8.0), egui::Sense::drag());
            if handle_resp.hovered() || handle_resp.dragged() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
            }
            if handle_resp.dragged() {
                state.plot_height = (state.plot_height + handle_resp.drag_delta().y).clamp(200.0, 920.0);
            }
            let grip_col = if handle_resp.hovered() || handle_resp.dragged() {
                tokens.accent_datasets
            } else {
                tokens.border_strong
            };
            let cx = handle_rect.center().x;
            let cy = handle_rect.center().y;
            ui.painter().line_segment(
                [egui::pos2(cx - 28.0, cy), egui::pos2(cx + 28.0, cy)],
                Stroke::new(2.0_f32, grip_col),
            );
        });

        ui.add_space(8.0);

        // --- 2. COLLAPSIBLE BOTTOM BOX: Data Modifications (Plotted) & Slices ---
        tokens.card_block(ui, |ui| {
            let valid_intervals = ds.valid_time_intervals();
            let valid_sec: f64 = valid_intervals.iter().map(|(a, b)| b - a).sum();
            let clean_str = if valid_sec >= 7200.0 {
                format!("{:.1} hr ({} seg)", valid_sec / 3600.0, valid_intervals.len())
            } else {
                format!("{:.1} min ({} seg)", valid_sec / 60.0, valid_intervals.len())
            };

            let plotted_interp_count = ds
                .interpolations
                .iter()
                .filter(|e| e.vector_names.iter().any(|n| state.plotted_vectors.contains(n)))
                .count();

            ui.horizontal_wrapped(|ui| {
                let (icon_r, _) = ui.allocate_exact_size(egui::vec2(14.0, 14.0), egui::Sense::hover());
                icons::paint(ui.painter(), icon_r, Icon::Layers, tokens.teal);
                let arrow = if state.show_modifications_panel { "▾" } else { "▸" };
                if ui
                    .button(
                        RichText::new(format!("{} Data Modifications & Slices", arrow))
                            .strong()
                            .color(tokens.teal),
                    )
                    .clicked()
                {
                    state.show_modifications_panel = !state.show_modifications_panel;
                }
                tokens.kpi_pill(
                    ui,
                    "INTERP (PLOTTED)",
                    &format!("{}/{}", plotted_interp_count, ds.interpolations.len()),
                    tokens.teal,
                );
                tokens.kpi_pill(ui, "SLICES", &ds.slices.len().to_string(), tokens.warn);
                tokens.kpi_pill(ui, "CLEAN DATA", &clean_str, tokens.ok);

                if state.show_modifications_panel {
                    ui.separator();
                    if ui.small_button("+ Global Bad Slice").clicked() {
                        let dur = ds.duration_sec().max(10.0);
                        let n = ds.slices.len() + 1;
                        ds.slices.push(DataSlice {
                            name: format!("Bad_Global_{}", n),
                            start_sec: dur * 0.2,
                            end_sec: dur * 0.3,
                            kind: SliceKind::ExcludeBad,
                            enabled: true,
                            vector_names: Vec::new(),
                        });
                    }
                    if ds.interpolations.len() > plotted_interp_count || ds.slices.iter().any(|s| !s.is_global()) {
                        ui.checkbox(&mut state.show_all_modifications, "Show All Vectors");
                    }
                }
            });

            if !state.show_modifications_panel {
                return;
            }

            let epoch0 = ds.start_epoch_sec;
            let dur = ds.duration_sec().max(1.0);
            let mut need_recompute = false;
            let mut remove_interp_idx: Option<usize> = None;
            let mut slice_rm: Option<usize> = None;

            // Interpolations (filtered to plotted vectors by default!)
            let visible_interps: Vec<usize> = ds
                .interpolations
                .iter()
                .enumerate()
                .filter(|(_, ed)| {
                    state.show_all_modifications
                        || ed.vector_names.iter().any(|n| state.plotted_vectors.contains(n))
                })
                .map(|(i, _)| i)
                .collect();

            if !visible_interps.is_empty() {
                ui.add_space(6.0);
                ui.label(RichText::new("INTERPOLATIONS (NON-DESTRUCTIVE)").size(10.0).strong().color(tokens.teal));
                for i in visible_interps {
                    let ed = &mut ds.interpolations[i];
                    ui.horizontal_wrapped(|ui| {
                        if ui.checkbox(&mut ed.enabled, "").on_hover_text("Toggle interpolation on/off").changed() {
                            need_recompute = true;
                        }
                        ui.add(egui::TextEdit::singleline(&mut ed.name).desired_width(140.0));
                        ui.label(
                            RichText::new(format!("[{}]", ed.vector_names.join(", ")))
                                .small()
                                .strong()
                                .color(tokens.teal),
                        );
                        ui.label(
                            RichText::new(format!(
                                "{} → {} ({} pts)",
                                format_axis_time(epoch0, ed.start_sec, true),
                                format_axis_time(epoch0, ed.end_sec, true),
                                ed.sample_count
                            ))
                            .small()
                            .monospace()
                            .color(tokens.text_secondary),
                        );
                        ui.add(
                            egui::TextEdit::singleline(&mut ed.note)
                                .hint_text("Reason / note...")
                                .desired_width(135.0),
                        );
                        if ui
                            .small_button("× Remove")
                            .on_hover_text("Delete this interpolation and restore sacred raw data")
                            .clicked()
                        {
                            remove_interp_idx = Some(i);
                        }
                    });
                }
            }

            if let Some(rm) = remove_interp_idx {
                let removed = ds.interpolations.remove(rm);
                need_recompute = true;
                state.status = format!("Removed '{}' — sacred raw data restored.", removed.name);
            }
            if need_recompute {
                ds.recompute_effective_vectors();
            }

            // Plotted Calculated vector formulas (documented inline!)
            let plotted_calcs: Vec<(String, String)> = ds
                .vectors
                .iter()
                .filter(|v| {
                    v.formula.is_some()
                        && (state.show_all_modifications || state.plotted_vectors.contains(&v.name))
                })
                .filter_map(|v| v.formula.as_ref().map(|f| (v.name.clone(), f.clone())))
                .collect();
            if !plotted_calcs.is_empty() {
                ui.add_space(5.0);
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("CALCULATED:").size(10.0).strong().color(tokens.accent_master));
                    for (name, f) in &plotted_calcs {
                        tokens.kpi_pill(ui, name, f, tokens.accent_master);
                    }
                });
            }

            // Data Slices (Global + Vector-Scoped Exclude Bad / Include Good)
            let plotted_vec_names: Vec<String> = ds
                .vectors
                .iter()
                .filter(|v| state.plotted_vectors.contains(&v.name))
                .map(|v| v.name.clone())
                .collect();
            let all_vec_names: Vec<String> = ds.vectors.iter().map(|v| v.name.clone()).collect();
            let visible_slices: Vec<usize> = ds
                .slices
                .iter()
                .enumerate()
                .filter(|(_, sl)| {
                    state.show_all_modifications
                        || sl.is_global()
                        || sl.vector_names.iter().any(|n| state.plotted_vectors.contains(n))
                })
                .map(|(i, _)| i)
                .collect();

            if !visible_slices.is_empty() {
                ui.add_space(6.0);
                ui.label(
                    RichText::new("DATA SLICES (GLOBAL & VECTOR-SCOPED)")
                        .size(10.0)
                        .strong()
                        .color(tokens.warn),
                );
                for i in visible_slices {
                    let sl = &mut ds.slices[i];
                    ui.horizontal_wrapped(|ui| {
                        ui.checkbox(&mut sl.enabled, "");
                        ui.add(egui::TextEdit::singleline(&mut sl.name).desired_width(120.0));
                        egui::ComboBox::from_id_salt(("slice_kind", ds_idx, i))
                            .width(105.0)
                            .selected_text(sl.kind.label())
                            .show_ui(ui, |ui| {
                                ui.selectable_value(&mut sl.kind, SliceKind::ExcludeBad, SliceKind::ExcludeBad.label());
                                ui.selectable_value(&mut sl.kind, SliceKind::IncludeOnly, SliceKind::IncludeOnly.label());
                            });

                        // Interactive Scope selector: Global (All) vs specific vector checkboxes!
                        let scope_col = if sl.is_global() { tokens.warn } else { tokens.info };
                        let scope_lbl = format!("[{}]", sl.scope_label());
                        ui.menu_button(RichText::new(scope_lbl).small().strong().color(scope_col), |ui| {
                            let is_g = sl.is_global();
                            if ui.selectable_label(is_g, "Global (All Vectors)").clicked() {
                                sl.vector_names.clear();
                                ui.close();
                            }
                            if !plotted_vec_names.is_empty()
                                && ui
                                    .button(format!("Set to Plotted ({})", plotted_vec_names.len()))
                                    .clicked()
                            {
                                sl.vector_names = plotted_vec_names.clone();
                                ui.close();
                            }
                            ui.separator();
                            egui::ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
                                for vn in &all_vec_names {
                                    let mut has = sl.vector_names.contains(vn);
                                    if ui.checkbox(&mut has, vn).changed() {
                                        if has {
                                            sl.vector_names.push(vn.clone());
                                        } else {
                                            sl.vector_names.retain(|x| x != vn);
                                        }
                                    }
                                }
                            });
                        })
                        .response
                        .on_hover_text("Click to change which vector(s) this slice applies to (or make it Global)");

                        ui.label(
                            RichText::new(format!(
                                "{} -> {}",
                                format_axis_time(epoch0, sl.start_sec, true),
                                format_axis_time(epoch0, sl.end_sec, true)
                            ))
                            .small()
                            .monospace()
                            .color(tokens.text_secondary),
                        );
                        ui.label(RichText::new("Start (s):").small().color(tokens.text_muted));
                        num_f64(ui, &mut sl.start_sec).width(68.0).range(0.0..=dur).decimals(1).show();
                        ui.label(RichText::new("End (s):").small().color(tokens.text_muted));
                        num_f64(ui, &mut sl.end_sec).width(68.0).range(0.0..=dur).decimals(1).show();
                        if ui.small_button("×").clicked() {
                            slice_rm = Some(i);
                        }
                    });
                }
            }
            if let Some(rm) = slice_rm {
                ds.slices.remove(rm);
            }

            if ds.interpolations.is_empty() && ds.slices.is_empty() && plotted_calcs.is_empty() {
                ui.add_space(4.0);
                ui.label(
                    RichText::new("No interpolations or slices yet — toggle 'Mark Timeframe' above to mark bad periods or interpolate spikes.")
                        .small()
                        .color(tokens.text_muted),
                );
            }
        });
    });

    // --- 3. MODAL POPUP: Create Calculated Vector (`a + b` variable binder!) ---
    if state.show_calc_modal {
        show_calculated_vector_modal(ui.ctx(), &mut project.datasets[ds_idx], state, tokens);
    }
}

fn show_calculated_vector_modal(
    ctx: &egui::Context,
    ds: &mut StudioDataset,
    state: &mut DatasetsTabState,
    tokens: &ThemeTokens,
) {
    let mut open = state.show_calc_modal;
    let mut done = false;
    let editing_orig = state.calc_editing_original.clone();
    let title = if editing_orig.is_some() {
        "Edit Calculated Vector"
    } else {
        "Create Calculated Vector"
    };

    egui::Window::new(title)
        .id(egui::Id::unique("calculated_vector_modal"))
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .min_width(540.0)
        .max_width(540.0)
        .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
        .show(ctx, |ui| {
            ui.set_width(520.0);
            tokens.section_micro_label(ui, "Output Vector", tokens.teal);
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label("Name:");
                ui.add(egui::TextEdit::singleline(&mut state.calc_name).desired_width(180.0));
                ui.label("Units:");
                ui.add(egui::TextEdit::singleline(&mut state.calc_units).desired_width(80.0));
            });

            ui.add_space(8.0);
            ui.horizontal(|ui| {
                tokens.section_micro_label(ui, "Formula (use simple variables like a, b, c)", tokens.accent_master);
                tokens.toggle_button(ui, &mut state.show_func_help, "Functions", tokens.info);
            });
            ui.add_space(4.0);
            ui.add(
                egui::TextEdit::singleline(&mut state.calc_expr)
                    .font(egui::TextStyle::Monospace)
                    .hint_text("e.g. a - b,  (a + b) / c,  ema(a, b)")
                    .desired_width(510.0),
            );

            if state.show_func_help {
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    for f in REGISTERED_FUNCTIONS {
                        if ui.small_button(f.signature).on_hover_text(f.description).clicked() {
                            // Insert clean a/b template
                            let tmpl = f
                                .template
                                .replace("[Tag]", "a")
                                .replace("[A]", "a")
                                .replace("[B]", "b");
                            state.calc_expr = tmpl;
                        }
                    }
                });
            }

            // Auto-detect variables (`a`, `b`, ...) from formula and show Vector/Constant bindings!
            let vars = extract_formula_variables(&state.calc_expr);
            let default_vec = ds
                .vectors
                .iter()
                .find(|v| editing_orig.as_deref() != Some(v.name.as_str()))
                .map(|v| v.name.clone())
                .unwrap_or_default();

            if !vars.is_empty() {
                ui.add_space(10.0);
                tokens.section_micro_label(ui, "Variable Bindings (Bind to Vector or Constant)", tokens.accent_datasets);
                ui.add_space(4.0);

                egui::Grid::new("calc_var_bindings_grid")
                    .num_columns(4)
                    .spacing([10.0, 5.0])
                    .show(ui, |ui| {
                        for (idx, var_name) in vars.iter().enumerate() {
                            let entry = state.calc_bindings.entry(var_name.clone()).or_insert_with(|| {
                                let pick = ds
                                    .vectors
                                    .iter()
                                    .filter(|v| editing_orig.as_deref() != Some(v.name.as_str()))
                                    .nth(idx)
                                    .map(|v| v.name.clone())
                                    .unwrap_or_else(|| default_vec.clone());
                                VarBindingKind::Vector(pick)
                            });

                            ui.label(
                                RichText::new(format!("{} =", var_name))
                                    .monospace()
                                    .strong()
                                    .color(tokens.warn),
                            );

                            let is_vec = matches!(entry, VarBindingKind::Vector(_));
                            ui.horizontal(|ui| {
                                if ui.selectable_label(is_vec, "Vector").clicked() && !is_vec {
                                    *entry = VarBindingKind::Vector(default_vec.clone());
                                }
                                if ui.selectable_label(!is_vec, "Constant").clicked() && is_vec {
                                    *entry = VarBindingKind::Constant(1.0);
                                }
                            });

                            match entry {
                                VarBindingKind::Vector(ref mut chosen) => {
                                    egui::ComboBox::from_id_salt(("calc_bind_vec", var_name))
                                        .width(240.0)
                                        .selected_text(chosen.as_str())
                                        .show_ui(ui, |ui| {
                                            for v in &ds.vectors {
                                                if editing_orig.as_deref() == Some(v.name.as_str()) {
                                                    continue;
                                                }
                                                let lbl = if v.description.is_empty() {
                                                    v.name.clone()
                                                } else {
                                                    format!("{} — {}", v.name, v.description)
                                                };
                                                ui.selectable_value(chosen, v.name.clone(), lbl);
                                            }
                                        });
                                }
                                VarBindingKind::Constant(ref mut val) => {
                                    num_f64(ui, val).width(96.0).decimals(6).show();
                                }
                            }
                            ui.end_row();
                        }
                    });
            }

            // Build resolved expression and show live preview!
            let pairs: Vec<(String, String)> = vars
                .iter()
                .filter_map(|v| {
                    state.calc_bindings.get(v).map(|b| match b {
                        VarBindingKind::Vector(name) => (v.clone(), format!("[{}]", name)),
                        VarBindingKind::Constant(c) => (v.clone(), format!("{}", c)),
                    })
                })
                .collect();
            let resolved = substitute_formula_bindings(&state.calc_expr, &pairs);

            ui.add_space(10.0);
            tokens.subcard_frame().show(ui, |ui| {
                ui.set_width(500.0);
                ui.label(RichText::new("RESOLVED FORMULA").size(10.0).strong().color(tokens.text_muted));
                ui.label(RichText::new(&resolved).monospace().color(tokens.teal));

                let mut map = HashMap::with_capacity(ds.vectors.len());
                for v in &ds.vectors {
                    if editing_orig.as_deref() == Some(v.name.as_str()) {
                        continue;
                    }
                    map.insert(v.name.clone(), v.values.clone());
                }
                match evaluate_formula(&resolved, &map, ds.row_count()) {
                    Ok(vals) => {
                        let st = compute_stats(&vals);
                        ui.label(
                            RichText::new(format!(
                                "Preview OK · Min={:.3}  Max={:.3}  Mean={:.3}",
                                st.min, st.max, st.mean
                            ))
                            .small()
                            .color(tokens.ok),
                        );
                    }
                    Err(e) => {
                        ui.label(RichText::new(format!("Formula check: {}", e)).small().color(tokens.danger));
                    }
                }
            });

            ui.add_space(10.0);
            ui.horizontal(|ui| {
                let action_lbl = if editing_orig.is_some() {
                    "Save Changes"
                } else {
                    "Create Calculated Vector"
                };
                if tokens.accent_button(ui, action_lbl, tokens.teal).clicked() {
                    if let Some(orig) = editing_orig.as_deref() {
                        match ds.update_formula_vector(orig, &state.calc_name, &state.calc_units, &resolved) {
                            Ok(st) => {
                                let clean = state.calc_name.trim().to_string();
                                if clean != orig && state.plotted_vectors.remove(orig) {
                                    state.plotted_vectors.insert(clean.clone());
                                }
                                state.status = format!(
                                    "Updated '{}' (mean={:.3}, std={:.3})",
                                    clean, st.mean, st.std
                                );
                                done = true;
                            }
                            Err(e) => {
                                state.status = format!("Formula error: {}", e);
                            }
                        }
                    } else {
                        match ds.add_formula_vector(&state.calc_name, &state.calc_units, &resolved) {
                            Ok(st) => {
                                let clean = state.calc_name.trim().to_string();
                                state.plotted_vectors.insert(clean.clone());
                                state.status = format!(
                                    "Created '{}' in 'Calculated' folder (mean={:.3}, std={:.3})",
                                    clean, st.mean, st.std
                                );
                                done = true;
                            }
                            Err(e) => {
                                state.status = format!("Formula error: {}", e);
                            }
                        }
                    }
                }
                if ui.button("Cancel").clicked() {
                    done = true;
                }
            });
        });

    state.show_calc_modal = open && !done;
    if !state.show_calc_modal {
        state.calc_editing_original = None;
    }
}

fn handle_mark_click(state: &mut DatasetsTabState, t_click: f64) {
    if let Some(start) = state.mark_draft_start.take() {
        let (a, b) = if start <= t_click {
            (start, t_click)
        } else {
            (t_click, start)
        };
        if b > a + 0.1 {
            state.marked_range = Some((a, b));
        }
    } else {
        state.marked_range = None;
        state.mark_draft_start = Some(t_click);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_timeframe_overlays(
    plot_ui: &mut egui_plot::PlotUi,
    ds: &StudioDataset,
    state: &DatasetsTabState,
    tokens: &ThemeTokens,
    dur_sec: f64,
    max_pan_pad: f64,
    shade_y_min: f64,
    shade_y_max: f64,
    only_vector: Option<&str>,
) {
    // 0. Dataset Start / End timeframe boundaries & subtle out-of-range gutters
    let gutter_fill = if tokens.is_dark {
        Color32::from_rgba_unmultiplied(0, 0, 0, 52)
    } else {
        Color32::from_rgba_unmultiplied(0, 0, 0, 22)
    };
    for (g0, g1) in [(-max_pan_pad, 0.0), (dur_sec, dur_sec + max_pan_pad)] {
        let poly = PlotPoints::from(vec![
            [g0, shade_y_min],
            [g1, shade_y_min],
            [g1, shade_y_max],
            [g0, shade_y_max],
        ]);
        plot_ui.polygon(Polygon::new("", poly).fill_color(gutter_fill).stroke(Stroke::NONE));
    }
    plot_ui.vline(
        VLine::new("", 0.0)
            .color(tokens.border_strong)
            .style(LineStyle::dashed_dense())
            .width(1.4_f32),
    );
    plot_ui.vline(
        VLine::new("", dur_sec)
            .color(tokens.border_strong)
            .style(LineStyle::dashed_dense())
            .width(1.4_f32),
    );
    // Bottom-aligned START / END labels so they never collide with the top-right legend
    let label_y = shade_y_min + (shade_y_max - shade_y_min) * 0.04;
    plot_ui.text(
        PlotText::new(
            "",
            PlotPoint::new(0.0, label_y),
            RichText::new(" START").size(10.0).strong().color(tokens.text_muted),
        )
        .anchor(egui::Align2::LEFT_BOTTOM),
    );
    plot_ui.text(
        PlotText::new(
            "",
            PlotPoint::new(dur_sec, label_y),
            RichText::new("END ").size(10.0).strong().color(tokens.text_muted),
        )
        .anchor(egui::Align2::RIGHT_BOTTOM),
    );

    // 1. Exclude / Include slice regions (Global shows everywhere; Vector-Scoped shows ONLY on matching vectors!)
    for sl in ds.slices.iter().filter(|s| {
        s.enabled
            && s.end_sec > s.start_sec
            && match only_vector {
                Some(vn) => s.applies_to_vector(vn),
                None => {
                    s.is_global()
                        || state.show_all_modifications
                        || s.vector_names.iter().any(|n| state.plotted_vectors.contains(n))
                }
            }
    }) {
        let is_global = sl.is_global();
        let (fill, border) = match (sl.kind, is_global) {
            (SliceKind::ExcludeBad, true) => (
                Color32::from_rgba_unmultiplied(tokens.danger.r(), tokens.danger.g(), tokens.danger.b(), 44),
                tokens.danger,
            ),
            (SliceKind::ExcludeBad, false) => (
                Color32::from_rgba_unmultiplied(tokens.warn.r(), tokens.warn.g(), tokens.warn.b(), 42),
                tokens.warn,
            ),
            (SliceKind::IncludeOnly, _) => (
                Color32::from_rgba_unmultiplied(tokens.ok.r(), tokens.ok.g(), tokens.ok.b(), 38),
                tokens.ok,
            ),
        };
        let poly = PlotPoints::from(vec![
            [sl.start_sec, shade_y_min],
            [sl.end_sec, shade_y_min],
            [sl.end_sec, shade_y_max],
            [sl.start_sec, shade_y_max],
        ]);
        let mut p = Polygon::new("", poly).fill_color(fill).stroke(Stroke::new(1.1_f32, border));
        if !is_global {
            p = p.style(LineStyle::dashed_dense());
        }
        plot_ui.polygon(p);
    }

    // 2. Documented Interpolation highlight bands (filtered to this subplot or plotted vectors)
    for ed in ds.interpolations.iter().filter(|e| {
        e.enabled
            && e.end_sec > e.start_sec
            && match only_vector {
                Some(vn) => e.vector_names.iter().any(|n| n == vn),
                None => {
                    state.show_all_modifications
                        || e.vector_names.iter().any(|n| state.plotted_vectors.contains(n))
                }
            }
    }) {
        let poly = PlotPoints::from(vec![
            [ed.start_sec, shade_y_min],
            [ed.end_sec, shade_y_min],
            [ed.end_sec, shade_y_max],
            [ed.start_sec, shade_y_max],
        ]);
        plot_ui.polygon(
            Polygon::new("", poly)
                .fill_color(Color32::from_rgba_unmultiplied(
                    tokens.teal.r(),
                    tokens.teal.g(),
                    tokens.teal.b(),
                    48,
                ))
                .stroke(Stroke::new(1.4_f32, tokens.teal))
                .style(LineStyle::dashed_dense()),
        );
    }

    // 3. Active Marked Timeframe band (omitted from legend — vectors only!)
    if let Some((a, b)) = state.marked_range {
        let poly = PlotPoints::from(vec![
            [a, shade_y_min],
            [b, shade_y_min],
            [b, shade_y_max],
            [a, shade_y_max],
        ]);
        plot_ui.polygon(
            Polygon::new("", poly)
                .fill_color(Color32::from_rgba_unmultiplied(
                    tokens.warn.r(),
                    tokens.warn.g(),
                    tokens.warn.b(),
                    56,
                ))
                .stroke(Stroke::new(1.5_f32, tokens.warn)),
        );
    }

    if let Some(s) = state.mark_draft_start {
        plot_ui.vline(
            VLine::new("", s)
                .color(tokens.warn)
                .style(LineStyle::dashed_dense()),
        );
    }
}

fn format_axis_time(epoch0: Option<f64>, t_sec: f64, include_seconds: bool) -> String {
    let dummy = StudioDataset {
        name: String::new(),
        source: String::new(),
        start_epoch_sec: epoch0,
        timestamps_sec: Vec::new(),
        vectors: Vec::new(),
        slices: Vec::new(),
        interpolations: Vec::new(),
        vector_lists: Vec::new(),
        next_edit_id: 0,
    };
    dummy.format_time(t_sec, include_seconds)
}

/// Viewport-aware min/max bucket decimation:
///   • When zoomed out on 20k–500k rows: keeps 60 FPS without hiding spikes.
///   • When zoomed in on X: decimates ONLY `[x0, x1]`, automatically revealing every single raw sample!
fn decimate_window_min_max(
    ts: &[f64],
    ys: &[f64],
    vis_x: Option<(f64, f64)>,
    max_points: usize,
) -> Vec<[f64; 2]> {
    let n = ts.len().min(ys.len());
    if n == 0 {
        return Vec::new();
    }

    let (idx_start, idx_end) = if let Some((x0, x1)) = vis_x {
        if x1 > x0 {
            let s = ts.partition_point(|&t| t < x0).saturating_sub(1);
            let e = (ts.partition_point(|&t| t <= x1) + 1).min(n);
            (s, e.max(s))
        } else {
            (0, n)
        }
    } else {
        (0, n)
    };

    let slice_len = idx_end - idx_start;
    if slice_len <= max_points || max_points < 4 {
        return (idx_start..idx_end).map(|i| [ts[i], ys[i]]).collect();
    }

    let buckets = (max_points / 2).max(2);
    let mut out = Vec::with_capacity(buckets * 2);
    for b in 0..buckets {
        let start = idx_start + (b * slice_len) / buckets;
        let end = (idx_start + ((b + 1) * slice_len) / buckets).min(idx_end);
        if start >= end {
            continue;
        }
        let mut min_i = start;
        let mut max_i = start;
        for i in (start + 1)..end {
            if ys[i] < ys[min_i] {
                min_i = i;
            }
            if ys[i] > ys[max_i] {
                max_i = i;
            }
        }
        if min_i <= max_i {
            out.push([ts[min_i], ys[min_i]]);
            if max_i != min_i {
                out.push([ts[max_i], ys[max_i]]);
            }
        } else {
            out.push([ts[max_i], ys[max_i]]);
            out.push([ts[min_i], ys[min_i]]);
        }
    }
    out
}
