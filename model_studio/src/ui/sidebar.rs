// src/ui/sidebar.rs
// Left Project & Controller Browser Sidebar (Datasets, Vector Folders, Controllers, Cases, Configure & Verify)

use crate::icons::Icon;
use crate::project::VectorRole;
use crate::theme::ThemeTokens;
use crate::ui::opt_tab::OptTabState;
use crate::{ActiveView, ModelStudioApp, RenameTarget, SidebarClipboard, SidebarSection};
use eframe::egui::{self, Frame, Margin, RichText, Stroke};
use std::collections::HashSet;

impl ModelStudioApp {
    pub(crate) fn show_left_sidebar(&mut self, root_ui: &mut egui::Ui, tokens: &ThemeTokens) {
        if self.show_sidebar {
        egui::Panel::left("solid_project_tree")
            .resizable(true)
            .default_size(292.0)
            .min_size(210.0)
            .max_size(540.0)
            .frame(
                Frame::new()
                    .fill(tokens.sidebar_bg)
                    .inner_margin(Margin::symmetric(10, 10))
                    .stroke(Stroke::new(1.0_f32, tokens.border_subtle)),
            )
            .show(root_ui, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                    if self.sidebar_section == SidebarSection::Online {
                        let back_lbl = if self.last_project_view == ActiveView::Welcome {
                            "<- Back to Start"
                        } else {
                            "<- Back to Project"
                        };
                        ui.with_layout(egui::Layout::top_down_justified(egui::Align::LEFT), |ui| {
                            if ui
                                .button(RichText::new(back_lbl).strong().color(tokens.text_primary))
                                .on_hover_text("Return to your local project workspace")
                                .clicked()
                            {
                                self.leave_online_workspace();
                            }
                        });
                        ui.add_space(6.0);
                        ui.separator();
                        ui.add_space(6.0);
                    } else {
                        tokens.section_micro_label(ui, "Project", tokens.accent_primary);
                        ui.add_space(3.0);
                        ui.with_layout(egui::Layout::top_down_justified(egui::Align::LEFT), |ui| {
                            ui.add(
                                egui::TextEdit::singleline(&mut self.project.project_name)
                                    .desired_width(0.0),
                            );
                        });

                        ui.add_space(8.0);
                        // Crisp 2-tab Sidebar Switcher: Datasets | Controller (gives 100% height to active workflow!)
                        ui.columns(2, |cols| {
                            let is_ds = self.sidebar_section == SidebarSection::Datasets;
                            if tokens
                                .icon_tab_button(&mut cols[0], is_ds, Icon::Database, "Datasets", tokens.accent_datasets)
                                .clicked()
                            {
                                self.sidebar_section = SidebarSection::Datasets;
                                self.active_view = ActiveView::Datasets;
                            }
                            let is_ctrl = self.sidebar_section == SidebarSection::Controller;
                            if tokens
                                .icon_tab_button(&mut cols[1], is_ctrl, Icon::MatrixGrid, "Controller", tokens.accent_master)
                                .clicked()
                            {
                                self.sidebar_section = SidebarSection::Controller;
                                if matches!(self.active_view, ActiveView::Datasets | ActiveView::Welcome) {
                                    self.active_view = ActiveView::MasterMatrix;
                                }
                            }
                        });
                        ui.add_space(6.0);
                        ui.separator();
                        ui.add_space(6.0);
                    }

                    if self.sidebar_section == SidebarSection::Datasets {
                    // --- 1. DATASETS, FOLDERS & VECTORS (Name, Description, Units) ---
                    ui.horizontal(|ui| {
                        tokens.section_micro_label(
                            ui,
                            &format!("Datasets ({})", self.project.datasets.len()),
                            tokens.accent_datasets,
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.menu_button("+ Add", |ui| {
                                if ui.button("Import CLC / CSV...").clicked() {
                                    self.active_view = ActiveView::Datasets;
                                    if self.datasets_state.trigger_import_file(&mut self.project) {
                                        self.expanded_all_vectors
                                            .insert(self.datasets_state.selected_dataset);
                                    }
                                    self.project_status = self.datasets_state.status.clone();
                                    ui.close();
                                }
                                if ui.button("Connect QuestDB Historian...").clicked() {
                                    self.active_view = ActiveView::Datasets;
                                    self.datasets_state.show_questdb = true;
                                    ui.close();
                                }
                            });
                        });
                    });
                    ui.add_space(3.0);

                    enum DsTreeAction {
                        NewEmptyList(usize),
                        NewIndependentList(usize),
                        NewDependentList(usize),
                        OpenCalcModal(usize),
                        StartRename(RenameTarget, String),
                        CommitRename,
                        CancelRename,
                        CopyDataset(usize),
                        PasteIntoDatasets(usize),
                        DeleteDataset(usize),
                        CopyList(usize, usize),
                        PasteIntoList(usize, usize),
                        PlotList(usize, usize),
                        DeleteList(usize, usize),
                        TogglePlotVector(usize, String),
                        PlotOnlyVector(usize, String),
                        CopyVectorName(String),
                        AddVectorToFolder(usize, usize, String),
                        RemoveVectorFromFolder(usize, usize, String),
                        EditCalculatedVector(usize, String),
                        DeleteCalculatedVector(usize, String),
                    }
                    let mut ds_action: Option<DsTreeAction> = None;

                    if self.project.datasets.is_empty() {
                        let resp = tokens.icon_tree_item(
                            ui,
                            Icon::Database,
                            "Load / Acquire Plant Data...",
                            0.0,
                            self.active_view == ActiveView::Datasets,
                            tokens.accent_datasets,
                        );
                        if resp.clicked() {
                            self.active_view = ActiveView::Datasets;
                        }
                        if matches!(self.clipboard, Some(SidebarClipboard::Dataset(_))) {
                            resp.context_menu(|ui| {
                                if ui.button("Paste Dataset").clicked() {
                                    ds_action = Some(DsTreeAction::PasteIntoDatasets(0));
                                    ui.close();
                                }
                            });
                        }
                    } else {
                        let has_ds_clip = matches!(self.clipboard, Some(SidebarClipboard::Dataset(_)));
                        let has_list_clip = matches!(self.clipboard, Some(SidebarClipboard::VectorList(_)));
                        let has_vec_clip = !self.datasets_state.copied_vector_names.is_empty();

                        for (i, ds) in self.project.datasets.iter().enumerate() {
                            let is_collapsed = self.collapsed_datasets.contains(&i);
                            let ds_selected = self.active_view == ActiveView::Datasets
                                && self.datasets_state.selected_dataset == i
                                && self.datasets_state.selected_vector_list.is_none();

                            let modified_vecs: HashSet<&str> = ds
                                .interpolations
                                .iter()
                                .filter(|e| e.enabled)
                                .flat_map(|e| e.vector_names.iter().map(|s| s.as_str()))
                                .collect();
                            let user_folders: Vec<(usize, String)> = ds
                                .vector_lists
                                .iter()
                                .enumerate()
                                .filter(|(_, l)| !l.is_calculated_folder)
                                .map(|(idx, l)| (idx, l.name.clone()))
                                .collect();

                            // Dataset row
                            if self.rename_target == Some(RenameTarget::Dataset(i)) {
                                let edit = ui.add(
                                    egui::TextEdit::singleline(&mut self.rename_buf)
                                        .desired_width(f32::INFINITY),
                                );
                                if self.rename_focus_next {
                                    edit.request_focus();
                                    self.rename_focus_next = false;
                                }
                                if ui.input(|inp| inp.key_pressed(egui::Key::Escape)) {
                                    ds_action = Some(DsTreeAction::CancelRename);
                                } else if ui.input(|inp| inp.key_pressed(egui::Key::Enter))
                                    || edit.lost_focus()
                                {
                                    ds_action = Some(DsTreeAction::CommitRename);
                                }
                            } else {
                                let count_badge = format!("{}v", ds.vectors.len());
                                let resp = tokens.folder_tree_row(
                                    ui,
                                    Icon::Database,
                                    &ds.name,
                                    &count_badge,
                                    0,
                                    !is_collapsed,
                                    ds_selected,
                                    tokens.accent_datasets,
                                );
                                if resp.clicked() {
                                    if self.active_view == ActiveView::Datasets
                                        && self.datasets_state.selected_dataset == i
                                        && self.datasets_state.selected_vector_list.is_none()
                                    {
                                        if is_collapsed {
                                            self.collapsed_datasets.remove(&i);
                                        } else {
                                            self.collapsed_datasets.insert(i);
                                        }
                                    } else {
                                        self.datasets_state.selected_dataset = i;
                                        self.datasets_state.selected_vector_list = None;
                                        self.active_view = ActiveView::Datasets;
                                        self.collapsed_datasets.remove(&i);
                                    }
                                }
                                resp.context_menu(|ui| {
                                    if ui.button("Add Vector List (Folder)...").clicked() {
                                        ds_action = Some(DsTreeAction::NewEmptyList(i));
                                        ui.close();
                                    }
                                    ui.menu_button("Quick Folder Presets", |ui| {
                                        if ui.button("Independent (SP / Feed tags)").clicked() {
                                            ds_action = Some(DsTreeAction::NewIndependentList(i));
                                            ui.close();
                                        }
                                        if ui.button("Dependent (PV / OP tags)").clicked() {
                                            ds_action = Some(DsTreeAction::NewDependentList(i));
                                            ui.close();
                                        }
                                    });
                                    if ui.button("Create Calculated Vector...").clicked() {
                                        ds_action = Some(DsTreeAction::OpenCalcModal(i));
                                        ui.close();
                                    }
                                    ui.separator();
                                    if ui.button("Rename").clicked() {
                                        ds_action = Some(DsTreeAction::StartRename(
                                            RenameTarget::Dataset(i),
                                            ds.name.clone(),
                                        ));
                                        ui.close();
                                    }
                                    if ui.button("Copy").clicked() {
                                        ds_action = Some(DsTreeAction::CopyDataset(i));
                                        ui.close();
                                    }
                                    let paste_label = if has_list_clip {
                                        "Paste Vector List"
                                    } else {
                                        "Paste Dataset"
                                    };
                                    if ui.add_enabled(has_ds_clip || has_list_clip, egui::Button::new(paste_label)).clicked() {
                                        ds_action = Some(DsTreeAction::PasteIntoDatasets(i));
                                        ui.close();
                                    }
                                    ui.separator();
                                    if ui.button(RichText::new("Delete Dataset").color(tokens.danger)).clicked() {
                                        ds_action = Some(DsTreeAction::DeleteDataset(i));
                                        ui.close();
                                    }
                                });
                            }

                            // Child folder & vector tree under expanded dataset
                            if !is_collapsed {
                                // 1. Expandable "All Vectors" branch
                                let all_exp = self.expanded_all_vectors.contains(&i);
                                let all_cnt = format!("{}", ds.vectors.len());
                                if tokens
                                    .folder_tree_row(
                                        ui,
                                        Icon::Wave,
                                        "All Vectors",
                                        &all_cnt,
                                        1,
                                        all_exp,
                                        false,
                                        tokens.accent_datasets,
                                    )
                                    .clicked()
                                {
                                    self.datasets_state.selected_dataset = i;
                                    self.datasets_state.selected_vector_list = None;
                                    self.active_view = ActiveView::Datasets;
                                    if all_exp {
                                        self.expanded_all_vectors.remove(&i);
                                    } else {
                                        self.expanded_all_vectors.insert(i);
                                    }
                                }
                                if all_exp {
                                    for v in &ds.vectors {
                                        let is_plotted = self.datasets_state.selected_dataset == i
                                            && self.datasets_state.plotted_vectors.contains(&v.name);
                                        let is_mod = modified_vecs.contains(v.name.as_str());
                                        let v_accent = if v.formula.is_some() { tokens.teal } else { tokens.accent_datasets };
                                        let hover_txt = if v.description.is_empty() {
                                            format!("{} ({})", v.name, v.units)
                                        } else {
                                            format!("{}\n{}\nUnits: {}", v.name, v.description, v.units)
                                        };
                                        let vresp = tokens
                                            .vector_tree_row(ui, &v.name, &v.description, &v.units, is_plotted, is_mod, v_accent)
                                            .on_hover_text(hover_txt);
                                        if vresp.clicked() {
                                            ds_action = Some(DsTreeAction::TogglePlotVector(i, v.name.clone()));
                                        }
                                        let vname = v.name.clone();
                                        let is_calc = v.formula.is_some();
                                        vresp.context_menu(|ui| {
                                            if ui.button(if is_plotted { "Hide from Plot" } else { "Show on Plot" }).clicked() {
                                                ds_action = Some(DsTreeAction::TogglePlotVector(i, vname.clone()));
                                                ui.close();
                                            }
                                            if ui.button("Plot Only This").clicked() {
                                                ds_action = Some(DsTreeAction::PlotOnlyVector(i, vname.clone()));
                                                ui.close();
                                            }
                                            ui.separator();
                                            if ui.button("Copy Vector").clicked() {
                                                ds_action = Some(DsTreeAction::CopyVectorName(vname.clone()));
                                                ui.close();
                                            }
                                            if !user_folders.is_empty() {
                                                ui.menu_button("Add to Folder", |ui| {
                                                    for (l_idx, lname) in &user_folders {
                                                        if ui.button(lname).clicked() {
                                                            ds_action = Some(DsTreeAction::AddVectorToFolder(i, *l_idx, vname.clone()));
                                                            ui.close();
                                                        }
                                                    }
                                                });
                                            }
                                            if is_calc {
                                                ui.separator();
                                                if ui.button("Edit / Properties...").clicked() {
                                                    ds_action = Some(DsTreeAction::EditCalculatedVector(i, vname.clone()));
                                                    ui.close();
                                                }
                                                if ui.button(RichText::new("Delete Calculated Vector").color(tokens.danger)).clicked() {
                                                    ds_action = Some(DsTreeAction::DeleteCalculatedVector(i, vname.clone()));
                                                    ui.close();
                                                }
                                            }
                                        });
                                    }
                                }

                                // 2. Expandable User & Auto-Calculated Vector List Folders
                                for (li, list) in ds.vector_lists.iter().enumerate() {
                                    let f_exp = self.expanded_folders.contains(&(i, li));
                                    let list_sel = self.active_view == ActiveView::Datasets
                                        && self.datasets_state.selected_dataset == i
                                        && self.datasets_state.selected_vector_list == Some(li);
                                    let list_accent = if list.is_calculated_folder {
                                        tokens.teal
                                    } else {
                                        tokens.accent_datasets
                                    };

                                    if self.rename_target == Some(RenameTarget::VectorList(i, li)) {
                                        let edit = ui.add(
                                            egui::TextEdit::singleline(&mut self.rename_buf)
                                                .desired_width(f32::INFINITY),
                                        );
                                        if self.rename_focus_next {
                                            edit.request_focus();
                                            self.rename_focus_next = false;
                                        }
                                        if ui.input(|inp| inp.key_pressed(egui::Key::Escape)) {
                                            ds_action = Some(DsTreeAction::CancelRename);
                                        } else if ui.input(|inp| inp.key_pressed(egui::Key::Enter))
                                            || edit.lost_focus()
                                        {
                                            ds_action = Some(DsTreeAction::CommitRename);
                                        }
                                    } else {
                                        let ficon = if list.is_calculated_folder {
                                            Icon::Formula
                                        } else if f_exp {
                                            Icon::FolderOpen
                                        } else {
                                            Icon::FolderClosed
                                        };
                                        let fcnt = format!("{}", list.vector_names.len());
                                        let resp = tokens.folder_tree_row(
                                            ui,
                                            ficon,
                                            &list.name,
                                            &fcnt,
                                            1,
                                            f_exp,
                                            list_sel,
                                            list_accent,
                                        );
                                        if resp.clicked() {
                                            self.datasets_state.selected_dataset = i;
                                            self.datasets_state.selected_vector_list = Some(li);
                                            self.active_view = ActiveView::Datasets;
                                            if f_exp {
                                                self.expanded_folders.remove(&(i, li));
                                            } else {
                                                self.expanded_folders.insert((i, li));
                                            }
                                        }
                                        resp.context_menu(|ui| {
                                            if ui.button("Plot All in Folder").clicked() {
                                                ds_action = Some(DsTreeAction::PlotList(i, li));
                                                ui.close();
                                            }
                                            if list.is_calculated_folder && ui.button("Create Calculated Vector...").clicked() {
                                                ds_action = Some(DsTreeAction::OpenCalcModal(i));
                                                ui.close();
                                            }
                                            ui.separator();
                                            if !list.is_calculated_folder && ui.button("Rename").clicked() {
                                                ds_action = Some(DsTreeAction::StartRename(
                                                    RenameTarget::VectorList(i, li),
                                                    list.name.clone(),
                                                ));
                                                ui.close();
                                            }
                                            if ui.button("Copy").clicked() {
                                                ds_action = Some(DsTreeAction::CopyList(i, li));
                                                ui.close();
                                            }
                                            let paste_lbl = if has_vec_clip && !list.is_calculated_folder {
                                                "Paste Vector(s) Here"
                                            } else {
                                                "Paste Vector List"
                                            };
                                            if ui
                                                .add_enabled(
                                                    has_list_clip || (has_vec_clip && !list.is_calculated_folder),
                                                    egui::Button::new(paste_lbl),
                                                )
                                                .clicked()
                                            {
                                                ds_action = Some(DsTreeAction::PasteIntoList(i, li));
                                                ui.close();
                                            }
                                            if !list.is_calculated_folder {
                                                ui.separator();
                                                if ui
                                                    .button(RichText::new("Delete Folder").color(tokens.danger))
                                                    .clicked()
                                                {
                                                    ds_action = Some(DsTreeAction::DeleteList(i, li));
                                                    ui.close();
                                                }
                                            }
                                        });
                                    }

                                    // Show member vectors directly inside the expanded folder!
                                    if f_exp {
                                        for vname in &list.vector_names {
                                            let Some(v) = ds.find_vector(vname) else {
                                                continue;
                                            };
                                            let is_plotted = self.datasets_state.selected_dataset == i
                                                && self.datasets_state.plotted_vectors.contains(&v.name);
                                            let is_mod = modified_vecs.contains(v.name.as_str());
                                            let hover_txt = if v.description.is_empty() {
                                                format!("{} ({})", v.name, v.units)
                                            } else {
                                                format!("{}\n{}\nUnits: {}", v.name, v.description, v.units)
                                            };
                                            let vresp = tokens
                                                .vector_tree_row(ui, &v.name, &v.description, &v.units, is_plotted, is_mod, list_accent)
                                                .on_hover_text(hover_txt);
                                            if vresp.clicked() {
                                                ds_action = Some(DsTreeAction::TogglePlotVector(i, v.name.clone()));
                                            }
                                            let vname_c = v.name.clone();
                                            let is_calc_vec = v.formula.is_some();
                                            let is_calc_dir = list.is_calculated_folder;
                                            vresp.context_menu(|ui| {
                                                if ui.button(if is_plotted { "Hide from Plot" } else { "Show on Plot" }).clicked() {
                                                    ds_action = Some(DsTreeAction::TogglePlotVector(i, vname_c.clone()));
                                                    ui.close();
                                                }
                                                if ui.button("Plot Only This").clicked() {
                                                    ds_action = Some(DsTreeAction::PlotOnlyVector(i, vname_c.clone()));
                                                    ui.close();
                                                }
                                                ui.separator();
                                                if ui.button("Copy Vector").clicked() {
                                                    ds_action = Some(DsTreeAction::CopyVectorName(vname_c.clone()));
                                                    ui.close();
                                                }
                                                if !is_calc_dir {
                                                    if ui.button("Remove from Folder").clicked() {
                                                        ds_action = Some(DsTreeAction::RemoveVectorFromFolder(i, li, vname_c.clone()));
                                                        ui.close();
                                                    }
                                                }
                                                if is_calc_vec {
                                                    ui.separator();
                                                    if ui.button("Edit / Properties...").clicked() {
                                                        ds_action = Some(DsTreeAction::EditCalculatedVector(i, vname_c.clone()));
                                                        ui.close();
                                                    }
                                                    if ui.button(RichText::new("Delete Calculated Vector").color(tokens.danger)).clicked() {
                                                        ds_action = Some(DsTreeAction::DeleteCalculatedVector(i, vname_c.clone()));
                                                        ui.close();
                                                    }
                                                }
                                            });
                                        }
                                    }
                                }
                            }
                        }
                    }

                    // Execute deferred dataset/folder/vector tree action cleanly
                    if let Some(act) = ds_action {
                        match act {
                            DsTreeAction::NewEmptyList(di) => {
                                if let Some(ds) = self.project.datasets.get_mut(di) {
                                    let idx = ds.vector_lists.len() + 1;
                                    let li = ds.add_vector_list(format!("Vector_List_{}", idx), Vec::new());
                                    self.collapsed_datasets.remove(&di);
                                    self.expanded_folders.insert((di, li));
                                    self.datasets_state.selected_dataset = di;
                                    self.datasets_state.selected_vector_list = Some(li);
                                    self.active_view = ActiveView::Datasets;
                                    self.rename_target = Some(RenameTarget::VectorList(di, li));
                                    self.rename_buf = ds.vector_lists[li].name.clone();
                                    self.rename_focus_next = true;
                                }
                            }
                            DsTreeAction::NewIndependentList(di) => {
                                if let Some(ds) = self.project.datasets.get_mut(di) {
                                    let names: Vec<String> = ds
                                        .vectors
                                        .iter()
                                        .filter(|v| matches!(v.role, VectorRole::Mv | VectorRole::Dv))
                                        .map(|v| v.name.clone())
                                        .collect();
                                    let n = names.len();
                                    let li = ds.add_vector_list("Independent".to_string(), names);
                                    self.collapsed_datasets.remove(&di);
                                    self.expanded_folders.insert((di, li));
                                    self.datasets_state.selected_dataset = di;
                                    self.datasets_state.selected_vector_list = Some(li);
                                    self.active_view = ActiveView::Datasets;
                                    self.project_status = format!("Created 'Independent' folder ({} vectors).", n);
                                }
                            }
                            DsTreeAction::NewDependentList(di) => {
                                if let Some(ds) = self.project.datasets.get_mut(di) {
                                    let names: Vec<String> = ds
                                        .vectors
                                        .iter()
                                        .filter(|v| v.role == VectorRole::Cv)
                                        .map(|v| v.name.clone())
                                        .collect();
                                    let n = names.len();
                                    let li = ds.add_vector_list("Dependent".to_string(), names);
                                    self.collapsed_datasets.remove(&di);
                                    self.expanded_folders.insert((di, li));
                                    self.datasets_state.selected_dataset = di;
                                    self.datasets_state.selected_vector_list = Some(li);
                                    self.active_view = ActiveView::Datasets;
                                    self.project_status = format!("Created 'Dependent' folder ({} vectors).", n);
                                }
                            }
                            DsTreeAction::OpenCalcModal(di) => {
                                self.datasets_state.selected_dataset = di;
                                self.active_view = ActiveView::Datasets;
                                self.datasets_state.open_create_calc_modal();
                            }
                            DsTreeAction::StartRename(target, current) => {
                                self.rename_target = Some(target);
                                self.rename_buf = current;
                                self.rename_focus_next = true;
                            }
                            DsTreeAction::CommitRename => {
                                let new_name = self.rename_buf.trim().to_string();
                                if !new_name.is_empty() {
                                    match self.rename_target {
                                        Some(RenameTarget::Dataset(di)) => {
                                            if let Some(ds) = self.project.datasets.get_mut(di) {
                                                ds.name = new_name;
                                            }
                                        }
                                        Some(RenameTarget::VectorList(di, li)) => {
                                            if let Some(list) = self
                                                .project
                                                .datasets
                                                .get_mut(di)
                                                .and_then(|d| d.vector_lists.get_mut(li))
                                            {
                                                list.name = new_name;
                                            }
                                        }
                                        Some(RenameTarget::Controller(ci)) => {
                                            if let Some(ctrl) = self.project.controllers.get_mut(ci) {
                                                ctrl.master.name = new_name;
                                            }
                                        }
                                        Some(RenameTarget::Case(ci)) => {
                                            if let Some(c) = self.project.ctrl_mut().cases.get_mut(ci) {
                                                c.name = new_name;
                                            }
                                        }
                                        Some(RenameTarget::CaseFolder(fi)) => {
                                            let ctrl = self.project.ctrl_mut();
                                            if let Some(old_name) = ctrl.case_folders.get(fi).cloned() {
                                                ctrl.case_folders[fi] = new_name.clone();
                                                for c in &mut ctrl.cases {
                                                    if c.folder == old_name {
                                                        c.folder = new_name.clone();
                                                    }
                                                }
                                            }
                                        }
                                        None => {}
                                    }
                                }
                                self.rename_target = None;
                            }
                            DsTreeAction::CancelRename => {
                                self.rename_target = None;
                            }
                            DsTreeAction::CopyDataset(di) => {
                                if let Some(ds) = self.project.datasets.get(di).cloned() {
                                    self.project_status = format!("Copied dataset '{}'.", ds.name);
                                    self.clipboard = Some(SidebarClipboard::Dataset(ds));
                                }
                            }
                            DsTreeAction::PasteIntoDatasets(di) => {
                                match self.clipboard.clone() {
                                    Some(SidebarClipboard::Dataset(mut ds)) => {
                                        ds.name = format!("{}_copy", ds.name);
                                        self.project_status = format!("Pasted dataset '{}'.", ds.name);
                                        self.project.datasets.push(ds);
                                        let new_di = self.project.datasets.len() - 1;
                                        self.datasets_state.selected_dataset = new_di;
                                        self.datasets_state.selected_vector_list = None;
                                        self.expanded_all_vectors.insert(new_di);
                                        self.project.sync_all();
                                    }
                                    Some(SidebarClipboard::VectorList(mut list)) => {
                                        if let Some(ds) = self.project.datasets.get_mut(di) {
                                            list.is_calculated_folder = false;
                                            list.name = format!("{}_copy", list.name);
                                            let lname = list.name.clone();
                                            ds.vector_lists.push(list);
                                            let new_li = ds.vector_lists.len() - 1;
                                            self.expanded_folders.insert((di, new_li));
                                            self.datasets_state.selected_dataset = di;
                                            self.datasets_state.selected_vector_list = Some(new_li);
                                            self.project_status = format!("Pasted folder '{}'.", lname);
                                        }
                                    }
                                    _ => {}
                                }
                            }
                            DsTreeAction::DeleteDataset(di) => {
                                if di < self.project.datasets.len() {
                                    self.undo_history.record_before_dataset_delete(&self.project);
                                    let rm = self.project.datasets.remove(di);
                                    self.datasets_state.selected_dataset = di.saturating_sub(1);
                                    self.datasets_state.selected_vector_list = None;
                                    self.project_status = format!("Deleted dataset '{}'.", rm.name);
                                    self.project.sync_all();
                                }
                            }
                            DsTreeAction::CopyList(di, li) => {
                                if let Some(list) = self
                                    .project
                                    .datasets
                                    .get(di)
                                    .and_then(|d| d.vector_lists.get(li))
                                    .cloned()
                                {
                                    self.project_status = format!("Copied folder '{}'.", list.name);
                                    self.clipboard = Some(SidebarClipboard::VectorList(list));
                                }
                            }
                            DsTreeAction::PasteIntoList(di, li) => {
                                if !self.datasets_state.copied_vector_names.is_empty() {
                                    if let Some(list) = self
                                        .project
                                        .datasets
                                        .get_mut(di)
                                        .and_then(|d| d.vector_lists.get_mut(li))
                                    {
                                        if !list.is_calculated_folder {
                                            for n in &self.datasets_state.copied_vector_names {
                                                if !list.vector_names.contains(n) {
                                                    list.vector_names.push(n.clone());
                                                }
                                            }
                                            self.expanded_folders.insert((di, li));
                                            self.project_status = format!("Pasted vector(s) into '{}'.", list.name);
                                        }
                                    }
                                } else if let Some(SidebarClipboard::VectorList(mut list)) = self.clipboard.clone() {
                                    if let Some(ds) = self.project.datasets.get_mut(di) {
                                        list.is_calculated_folder = false;
                                        list.name = format!("{}_copy", list.name);
                                        ds.vector_lists.push(list);
                                        let new_li = ds.vector_lists.len() - 1;
                                        self.expanded_folders.insert((di, new_li));
                                        self.datasets_state.selected_dataset = di;
                                        self.datasets_state.selected_vector_list = Some(new_li);
                                    }
                                }
                            }
                            DsTreeAction::PlotList(di, li) => {
                                if let Some(list) = self
                                    .project
                                    .datasets
                                    .get(di)
                                    .and_then(|d| d.vector_lists.get(li))
                                {
                                    if self.datasets_state.selected_dataset != di {
                                        self.datasets_state.plotted_vectors.clear();
                                    }
                                    self.datasets_state.selected_dataset = di;
                                    self.datasets_state.selected_vector_list = Some(li);
                                    self.active_view = ActiveView::Datasets;
                                    for n in &list.vector_names {
                                        self.datasets_state.plotted_vectors.insert(n.clone());
                                    }
                                }
                            }
                            DsTreeAction::DeleteList(di, li) => {
                                if let Some(ds) = self.project.datasets.get_mut(di) {
                                    if li < ds.vector_lists.len() {
                                        let rm = ds.vector_lists.remove(li);
                                        self.datasets_state.selected_vector_list = None;
                                        self.project_status = format!("Deleted folder '{}' (raw vectors preserved).", rm.name);
                                    }
                                }
                            }
                            DsTreeAction::TogglePlotVector(di, vname) => {
                                if self.datasets_state.selected_dataset != di {
                                    self.datasets_state.selected_dataset = di;
                                    self.datasets_state.plotted_vectors.clear();
                                }
                                self.active_view = ActiveView::Datasets;
                                if self.datasets_state.plotted_vectors.contains(&vname) {
                                    self.datasets_state.plotted_vectors.remove(&vname);
                                } else {
                                    self.datasets_state.plotted_vectors.insert(vname);
                                }
                            }
                            DsTreeAction::PlotOnlyVector(di, vname) => {
                                self.datasets_state.selected_dataset = di;
                                self.active_view = ActiveView::Datasets;
                                self.datasets_state.plotted_vectors.clear();
                                self.datasets_state.plotted_vectors.insert(vname);
                            }
                            DsTreeAction::CopyVectorName(vname) => {
                                self.project_status = format!("Copied '{}' (paste into any folder).", vname);
                                self.datasets_state.copied_vector_names = vec![vname];
                            }
                            DsTreeAction::AddVectorToFolder(di, li, vname) => {
                                if let Some(list) = self
                                    .project
                                    .datasets
                                    .get_mut(di)
                                    .and_then(|d| d.vector_lists.get_mut(li))
                                {
                                    if !list.vector_names.contains(&vname) {
                                        list.vector_names.push(vname.clone());
                                        self.expanded_folders.insert((di, li));
                                        self.project_status = format!("Added '{}' to '{}'.", vname, list.name);
                                    }
                                }
                            }
                            DsTreeAction::RemoveVectorFromFolder(di, li, vname) => {
                                if let Some(list) = self
                                    .project
                                    .datasets
                                    .get_mut(di)
                                    .and_then(|d| d.vector_lists.get_mut(li))
                                {
                                    list.vector_names.retain(|n| n != &vname);
                                }
                            }
                            DsTreeAction::EditCalculatedVector(di, vname) => {
                                if let Some(ds) = self.project.datasets.get(di) {
                                    self.datasets_state.selected_dataset = di;
                                    self.active_view = ActiveView::Datasets;
                                    self.datasets_state.open_edit_calc_modal(ds, &vname);
                                }
                            }
                            DsTreeAction::DeleteCalculatedVector(di, vname) => {
                                if let Some(ds) = self.project.datasets.get_mut(di) {
                                    ds.vectors.retain(|v| !(v.name == vname && v.formula.is_some()));
                                    for list in &mut ds.vector_lists {
                                        list.vector_names.retain(|n| n != &vname);
                                    }
                                    self.datasets_state.plotted_vectors.remove(&vname);
                                    self.project_status = format!("Deleted calculated vector '{}'.", vname);
                                }
                            }
                        }
                    }
                    } else if self.sidebar_section == SidebarSection::Controller {
                    // =============================================================
                    // CONTROLLER SIDEBAR (Multi-Controller + Real APC Lifecycle):
                    //   0. Controllers List (share Datasets; New / Duplicate / Rename / Delete)
                    //   1. Active Controller's Master Model (Step-Response Matrix & RGA)
                    //   2. Active Controller's Identification Cases (with Case Folders)
                    //   3. Configuration, Simulation & Deployment
                    // =============================================================
                    let mut ctrl_to_add = false;
                    let mut ctrl_to_switch: Option<usize> = None;
                    let mut ctrl_to_duplicate: Option<usize> = None;
                    let mut ctrl_to_delete: Option<usize> = None;
                    let mut ctrl_start_rename: Option<(usize, String)> = None;
                    let mut ctrl_commit_rename = false;
                    let mut ctrl_cancel_rename = false;

                    let n_ctrls = self.project.controllers.len();
                    let active_ci = self.project.active_controller_idx();
                    ui.horizontal(|ui| {
                        tokens.section_micro_label(
                            ui,
                            &format!("Controllers ({})", n_ctrls),
                            tokens.accent_master,
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui
                                .small_button("+ New")
                                .on_hover_text("Create a new empty Controller sharing this project's Datasets")
                                .clicked()
                            {
                                ctrl_to_add = true;
                            }
                        });
                    });
                    ui.add_space(3.0);

                    for ci in 0..n_ctrls {
                        let is_active_ctrl = ci == active_ci;
                        let cname = self.project.controllers[ci].master.name.clone();
                        let dims_str = format!(
                            "{}×{}{}",
                            self.project.controllers[ci].master.cvs.len(),
                            self.project.controllers[ci].master.mvs.len(),
                            if self.project.controllers[ci].master.dvs.is_empty() {
                                String::new()
                            } else {
                                format!("+{}", self.project.controllers[ci].master.dvs.len())
                            }
                        );

                        if self.rename_target == Some(RenameTarget::Controller(ci)) {
                            let edit = ui.add(
                                egui::TextEdit::singleline(&mut self.rename_buf)
                                    .desired_width(f32::INFINITY),
                            );
                            if self.rename_focus_next {
                                edit.request_focus();
                                self.rename_focus_next = false;
                            }
                            if ui.input(|inp| inp.key_pressed(egui::Key::Escape)) {
                                ctrl_cancel_rename = true;
                            } else if ui.input(|inp| inp.key_pressed(egui::Key::Enter))
                                || edit.lost_focus()
                            {
                                ctrl_commit_rename = true;
                            }
                        } else {
                            let lbl = format!("{}  [{}]", cname, dims_str);
                            let resp = tokens.icon_tree_item(
                                ui,
                                Icon::Layers,
                                &lbl,
                                0.0,
                                is_active_ctrl,
                                tokens.accent_master,
                            );
                            if resp.clicked() {
                                ctrl_to_switch = Some(ci);
                            }
                            resp.context_menu(|ui| {
                                if ui.button("Duplicate Controller").clicked() {
                                    ctrl_to_duplicate = Some(ci);
                                    ui.close();
                                }
                                if ui.button("Rename Controller").clicked() {
                                    ctrl_start_rename = Some((ci, cname.clone()));
                                    ui.close();
                                }
                                ui.separator();
                                if ui
                                    .add_enabled(n_ctrls > 1, egui::Button::new("Delete Controller"))
                                    .on_disabled_hover_text("A project must keep at least one Controller")
                                    .clicked()
                                {
                                    ctrl_to_delete = Some(ci);
                                    ui.close();
                                }
                            });
                        }
                    }

                    if ctrl_to_add {
                        let base = format!("Controller_{}", self.project.controllers.len() + 1);
                        let new_ci = self.project.add_controller(&base);
                        let new_name = self.project.controllers[new_ci].master.name.clone();
                        self.cases_state.selected_case = 0;
                self.opt_state = OptTabState::default();
                self.sim_state.reset_for_controller_switch();
                        self.cases_state.selected_result_cv = 0;
                        self.matrix_state.selected_cell = None;
                        self.matrix_state.workbench_open = false;
                        self.sim_state.reset_for_controller_switch();
                        self.opt_state.last_sim = None;
                        self.active_view = ActiveView::MasterMatrix;
                        self.rename_target = Some(RenameTarget::Controller(new_ci));
                        self.rename_buf = new_name;
                        self.rename_focus_next = true;
                        self.project_status = "Created new controller".to_string();
                    }
                    if let Some(ci) = ctrl_to_switch {
                        self.request_switch_active_controller(ui.ctx(), ci);
                    }
                    if let Some(ci) = ctrl_to_duplicate {
                        if let Some(new_ci) = self.project.duplicate_controller(ci) {
                            let new_name = self.project.controllers[new_ci].master.name.clone();
                            self.cases_state.selected_case = 0;
                self.opt_state = OptTabState::default();
                self.sim_state.reset_for_controller_switch();
                            self.cases_state.selected_result_cv = 0;
                            self.matrix_state.selected_cell = None;
                            self.matrix_state.workbench_open = false;
                            self.sim_state.reset_for_controller_switch();
                            self.opt_state.last_sim = None;
                            self.active_view = ActiveView::MasterMatrix;
                            self.rename_target = Some(RenameTarget::Controller(new_ci));
                            self.rename_buf = new_name.clone();
                            self.rename_focus_next = true;
                            self.project_status = format!("Duplicated controller -> '{}'", new_name);
                        }
                    }
                    if let Some(ci) = ctrl_to_delete {
                        let old_name = self.project.controllers[ci].master.name.clone();
                        if self.project.delete_controller(ci) {
                            self.cases_state.selected_case = 0;
                self.opt_state = OptTabState::default();
                self.sim_state.reset_for_controller_switch();
                            self.cases_state.selected_result_cv = 0;
                            self.matrix_state.selected_cell = None;
                            self.matrix_state.workbench_open = false;
                            self.sim_state.reset_for_controller_switch();
                            self.opt_state.last_sim = None;
                            self.project_status = format!("Deleted controller '{}'", old_name);
                        }
                    }
                    if let Some((ci, cur)) = ctrl_start_rename {
                        self.rename_target = Some(RenameTarget::Controller(ci));
                        self.rename_buf = cur;
                        self.rename_focus_next = true;
                    }
                    if ctrl_commit_rename {
                        let new_name = self.rename_buf.trim().to_string();
                        if !new_name.is_empty() {
                            if let Some(RenameTarget::Controller(ci)) = self.rename_target {
                                if let Some(ctrl) = self.project.controllers.get_mut(ci) {
                                    ctrl.master.name = new_name;
                                }
                            }
                        }
                        self.rename_target = None;
                    }
                    if ctrl_cancel_rename {
                        self.rename_target = None;
                    }

                    ui.add_space(6.0);
                    ui.separator();
                    ui.add_space(6.0);

                    tokens.section_micro_label(ui, &self.project.ctrl().master.name.clone(), tokens.accent_master);
                    ui.add_space(3.0);
                    if tokens
                        .icon_tree_item(
                            ui,
                            Icon::MatrixGrid,
                            "Master Model",
                            0.0,
                            self.active_view == ActiveView::MasterMatrix,
                            tokens.accent_master,
                        )
                        .clicked()
                    {
                        self.active_view = ActiveView::MasterMatrix;
                    }

                    ui.add_space(10.0);

                    // --- IDENTIFICATION & CONVOLUTED CASES + CASE FOLDERS ---
                    let mut create_case_folder = false;
                    let mut new_case_in_folder: Option<(String, bool)> = None; // (folder, is_convoluted)
                    ui.horizontal(|ui| {
                        tokens.section_micro_label(
                            ui,
                            &format!("Cases ({})", self.project.ctrl().cases.len()),
                            tokens.accent_cases,
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.menu_button("+ New", |ui| {
                                if ui
                                    .button("Identification Case (Subspace / FIR)")
                                    .on_hover_text("Create an empty data-driven Subspace / FIR identification case")
                                    .clicked()
                                {
                                    new_case_in_folder = Some((String::new(), false));
                                    ui.close();
                                }
                                if ui
                                    .button("Convoluted Case (Cascade / Combine)")
                                    .on_hover_text("Synthesize step curves via discrete convolution (A->B * B->C) or linear combination (a*S1 + b*S2)")
                                    .clicked()
                                {
                                    new_case_in_folder = Some((String::new(), true));
                                    ui.close();
                                }
                            });
                            if ui.small_button("+ Folder").on_hover_text("Create a Case Folder (e.g. Product Qualities, Mass Balance)").clicked() {
                                create_case_folder = true;
                            }
                        });
                    });
                    ui.add_space(3.0);

                    if create_case_folder {
                        let ctrl = self.project.ctrl_mut();
                        let idx = ctrl.case_folders.len() + 1;
                        let fname = format!("Case_Folder_{}", idx);
                        ctrl.case_folders.push(fname.clone());
                        let fi = ctrl.case_folders.len() - 1;
                        self.rename_target = Some(RenameTarget::CaseFolder(fi));
                        self.rename_buf = fname;
                        self.rename_focus_next = true;
                    }

                    let mut case_to_delete: Option<usize> = None;
                    let mut case_to_clone: Option<usize> = None;
                    let mut case_to_copy: Option<usize> = None;
                    let mut case_paste_folder: Option<String> = None;
                    let mut case_move_to_folder: Option<(usize, String)> = None;
                    let mut case_start_rename: Option<(RenameTarget, String)> = None;
                    let mut case_commit_rename = false;
                    let mut case_cancel_rename = false;
                    let mut folder_to_delete: Option<usize> = None;
                    let has_case_clip = matches!(self.clipboard, Some(SidebarClipboard::Case(_)));
                    let n_cases = self.project.ctrl().cases.len();
                    let all_folders = self.project.ctrl().case_folders.clone();

                    // Helper closure pattern via index rendering:
                    // 1) Named Case Folders + their member Cases
                    for (fi, fname) in all_folders.iter().enumerate() {
                        let is_collapsed = self.collapsed_case_folders.contains(fname);
                        let member_indices: Vec<usize> = self
                            .project
                            .ctrl()
                            .cases
                            .iter()
                            .enumerate()
                            .filter(|(_, c)| &c.folder == fname)
                            .map(|(idx, _)| idx)
                            .collect();

                        if self.rename_target == Some(RenameTarget::CaseFolder(fi)) {
                            let edit = ui.add(
                                egui::TextEdit::singleline(&mut self.rename_buf)
                                    .desired_width(f32::INFINITY),
                            );
                            if self.rename_focus_next {
                                edit.request_focus();
                                self.rename_focus_next = false;
                            }
                            if ui.input(|inp| inp.key_pressed(egui::Key::Escape)) {
                                case_cancel_rename = true;
                            } else if ui.input(|inp| inp.key_pressed(egui::Key::Enter))
                                || edit.lost_focus()
                            {
                                case_commit_rename = true;
                            }
                        } else {
                            let ficon = if is_collapsed { Icon::FolderClosed } else { Icon::FolderOpen };
                            let fcnt = format!("{}", member_indices.len());
                            let resp = tokens.folder_tree_row(
                                ui,
                                ficon,
                                fname,
                                &fcnt,
                                0,
                                !is_collapsed,
                                false,
                                tokens.accent_cases,
                            );
                            if resp.clicked() {
                                if is_collapsed {
                                    self.collapsed_case_folders.remove(fname);
                                } else {
                                    self.collapsed_case_folders.insert(fname.clone());
                                }
                            }
                            resp.context_menu(|ui| {
                                if ui.button("New Identification Case in Folder").clicked() {
                                    new_case_in_folder = Some((fname.clone(), false));
                                    ui.close();
                                }
                                if ui.button("New Convoluted Case in Folder").clicked() {
                                    new_case_in_folder = Some((fname.clone(), true));
                                    ui.close();
                                }
                                if ui.add_enabled(has_case_clip, egui::Button::new("Paste Case Here")).clicked() {
                                    case_paste_folder = Some(fname.clone());
                                    ui.close();
                                }
                                ui.separator();
                                if ui.button("Rename Folder").clicked() {
                                    case_start_rename = Some((RenameTarget::CaseFolder(fi), fname.clone()));
                                    ui.close();
                                }
                                if ui.button(RichText::new("Delete Folder").color(tokens.danger)).clicked() {
                                    folder_to_delete = Some(fi);
                                    ui.close();
                                }
                            });
                        }

                        if !is_collapsed {
                            for i in member_indices {
                                let case = &self.project.ctrl().cases[i];
                                let selected = self.active_view == ActiveView::CaseWorkbench
                                    && self.cases_state.selected_case == i;
                                if self.rename_target == Some(RenameTarget::Case(i)) {
                                    let edit = ui.add(
                                        egui::TextEdit::singleline(&mut self.rename_buf)
                                            .desired_width(f32::INFINITY),
                                    );
                                    if self.rename_focus_next {
                                        edit.request_focus();
                                        self.rename_focus_next = false;
                                    }
                                    if ui.input(|inp| inp.key_pressed(egui::Key::Escape)) {
                                        case_cancel_rename = true;
                                    } else if ui.input(|inp| inp.key_pressed(egui::Key::Enter))
                                        || edit.lost_focus()
                                    {
                                        case_commit_rename = true;
                                    }
                                } else {
                                    ui.horizontal(|ui| {
                                        ui.set_height(24.0);
                                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                            ui.spacing_mut().item_spacing.x = 3.0;
                                            if n_cases > 1
                                                && ui.small_button("×").on_hover_text("Delete Case").clicked()
                                            {
                                                case_to_delete = Some(i);
                                            }
                                            if tokens
                                                .icon_small_button(ui, Icon::Clone, tokens.text_secondary)
                                                .on_hover_text("Clone Case")
                                                .clicked()
                                            {
                                                case_to_clone = Some(i);
                                            }
                                            let (c_icon, c_accent) = if case.is_convoluted() {
                                                (Icon::Formula, tokens.teal)
                                            } else {
                                                (Icon::CaseCurve, tokens.accent_cases)
                                            };
                                            let resp = tokens.icon_tree_item(ui, c_icon, &case.name, 14.0, selected, c_accent);
                                            if resp.clicked() {
                                                self.cases_state.selected_case = i;
                                                if case.is_convoluted()
                                                    && !matches!(
                                                        self.cases_state.sub_tab,
                                                        crate::ui::cases_tab::CaseSubTab::Models
                                                            | crate::ui::cases_tab::CaseSubTab::Predict
                                                    )
                                                {
                                                    self.cases_state.sub_tab = crate::ui::cases_tab::CaseSubTab::Models;
                                                }
                                                self.active_view = ActiveView::CaseWorkbench;
                                            }
                                            resp.context_menu(|ui| {
                                                if ui.button("Rename").clicked() {
                                                    case_start_rename = Some((RenameTarget::Case(i), case.name.clone()));
                                                    ui.close();
                                                }
                                                if ui.button("Copy").clicked() {
                                                    case_to_copy = Some(i);
                                                    ui.close();
                                                }
                                                if ui.add_enabled(has_case_clip, egui::Button::new("Paste Case")).clicked() {
                                                    case_paste_folder = Some(case.folder.clone());
                                                    ui.close();
                                                }
                                                ui.menu_button("Move to Folder", |ui| {
                                                    if ui.button("(Root)").clicked() {
                                                        case_move_to_folder = Some((i, String::new()));
                                                        ui.close();
                                                    }
                                                    for target_f in &all_folders {
                                                        if ui.button(target_f).clicked() {
                                                            case_move_to_folder = Some((i, target_f.clone()));
                                                            ui.close();
                                                        }
                                                    }
                                                });
                                                if n_cases > 1 {
                                                    ui.separator();
                                                    if ui.button(RichText::new("Delete Case").color(tokens.danger)).clicked() {
                                                        case_to_delete = Some(i);
                                                        ui.close();
                                                    }
                                                }
                                            });
                                        });
                                    });
                                }
                            }
                        }
                    }

                    // 2) Ungrouped (root) Cases
                    for (i, case) in self.project.ctrl().cases.iter().enumerate() {
                        if !case.folder.is_empty() && all_folders.contains(&case.folder) {
                            continue;
                        }
                        let selected = self.active_view == ActiveView::CaseWorkbench
                            && self.cases_state.selected_case == i;
                        if self.rename_target == Some(RenameTarget::Case(i)) {
                            let edit = ui.add(
                                egui::TextEdit::singleline(&mut self.rename_buf)
                                    .desired_width(f32::INFINITY),
                            );
                            if self.rename_focus_next {
                                edit.request_focus();
                                self.rename_focus_next = false;
                            }
                            if ui.input(|inp| inp.key_pressed(egui::Key::Escape)) {
                                case_cancel_rename = true;
                            } else if ui.input(|inp| inp.key_pressed(egui::Key::Enter))
                                || edit.lost_focus()
                            {
                                case_commit_rename = true;
                            }
                        } else {
                            ui.horizontal(|ui| {
                                ui.set_height(24.0);
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    ui.spacing_mut().item_spacing.x = 3.0;
                                    if n_cases > 1
                                        && ui.small_button("×").on_hover_text("Delete Case").clicked()
                                    {
                                        case_to_delete = Some(i);
                                    }
                                    if tokens
                                        .icon_small_button(ui, Icon::Clone, tokens.text_secondary)
                                        .on_hover_text("Clone Case")
                                        .clicked()
                                    {
                                        case_to_clone = Some(i);
                                    }
                                    let (c_icon, c_accent) = if case.is_convoluted() {
                                        (Icon::Formula, tokens.teal)
                                    } else {
                                        (Icon::CaseCurve, tokens.accent_cases)
                                    };
                                    let resp = tokens.icon_tree_item(ui, c_icon, &case.name, 0.0, selected, c_accent);
                                    if resp.clicked() {
                                        self.cases_state.selected_case = i;
                                        if case.is_convoluted()
                                            && !matches!(
                                                self.cases_state.sub_tab,
                                                crate::ui::cases_tab::CaseSubTab::Models
                                                    | crate::ui::cases_tab::CaseSubTab::Predict
                                            )
                                        {
                                            self.cases_state.sub_tab = crate::ui::cases_tab::CaseSubTab::Models;
                                        }
                                        self.active_view = ActiveView::CaseWorkbench;
                                    }
                                    resp.context_menu(|ui| {
                                        if ui.button("Rename").clicked() {
                                            case_start_rename = Some((RenameTarget::Case(i), case.name.clone()));
                                            ui.close();
                                        }
                                        if ui.button("Copy").clicked() {
                                            case_to_copy = Some(i);
                                            ui.close();
                                        }
                                        if ui.add_enabled(has_case_clip, egui::Button::new("Paste Case")).clicked() {
                                            case_paste_folder = Some(String::new());
                                            ui.close();
                                        }
                                        if !all_folders.is_empty() {
                                            ui.menu_button("Move to Folder", |ui| {
                                                for target_f in &all_folders {
                                                    if ui.button(target_f).clicked() {
                                                        case_move_to_folder = Some((i, target_f.clone()));
                                                        ui.close();
                                                    }
                                                }
                                            });
                                        }
                                        if n_cases > 1 {
                                            ui.separator();
                                            if ui.button(RichText::new("Delete Case").color(tokens.danger)).clicked() {
                                                case_to_delete = Some(i);
                                                ui.close();
                                            }
                                        }
                                    });
                                });
                            });
                        }
                    }

                    // Deferred Case / Folder actions
                    if let Some((folder, is_conv)) = new_case_in_folder {
                        self.collapsed_case_folders.remove(&folder);
                        if is_conv {
                            self.create_new_convoluted_case_in_folder(folder);
                        } else {
                            self.create_new_case_in_folder(folder);
                        }
                    }
                    if let Some((target, cur)) = case_start_rename {
                        self.rename_target = Some(target);
                        self.rename_buf = cur;
                        self.rename_focus_next = true;
                    }
                    if case_commit_rename {
                        let new_name = self.rename_buf.trim().to_string();
                        if !new_name.is_empty() {
                            match self.rename_target {
                                Some(RenameTarget::Controller(ci)) => {
                                    if let Some(ctrl) = self.project.controllers.get_mut(ci) {
                                        ctrl.master.name = new_name;
                                    }
                                }
                                Some(RenameTarget::Case(ci)) => {
                                    if let Some(c) = self.project.ctrl_mut().cases.get_mut(ci) {
                                        c.name = new_name;
                                    }
                                }
                                Some(RenameTarget::CaseFolder(fi)) => {
                                    let ctrl = self.project.ctrl_mut();
                                    if let Some(old_name) = ctrl.case_folders.get(fi).cloned() {
                                        ctrl.case_folders[fi] = new_name.clone();
                                        for c in &mut ctrl.cases {
                                            if c.folder == old_name {
                                                c.folder = new_name.clone();
                                            }
                                        }
                                    }
                                }
                                _ => {}
                            }
                        }
                        self.rename_target = None;
                    }
                    if case_cancel_rename {
                        self.rename_target = None;
                    }
                    if let Some(fi) = folder_to_delete {
                        let ctrl = self.project.ctrl_mut();
                        if fi < ctrl.case_folders.len() {
                            let removed = ctrl.case_folders.remove(fi);
                            for c in &mut ctrl.cases {
                                if c.folder == removed {
                                    c.folder.clear();
                                }
                            }
                            self.project_status = format!("Deleted folder '{}' (cases moved to root).", removed);
                        }
                    }
                    if let Some((ci, folder)) = case_move_to_folder {
                        if let Some(c) = self.project.ctrl_mut().cases.get_mut(ci) {
                            c.folder = folder;
                        }
                    }
                    if let Some(ci) = case_to_copy {
                        if let Some(c) = self.project.ctrl().cases.get(ci).cloned() {
                            self.project_status = format!("Copied case '{}'.", c.name);
                            self.clipboard = Some(SidebarClipboard::Case(c));
                        }
                    }
                    if let Some(folder) = case_paste_folder {
                        if let Some(SidebarClipboard::Case(mut c)) = self.clipboard.clone() {
                            c.name = format!("{}_copy", c.name);
                            c.folder = folder;
                            c.results.clear();
                            let ctrl = self.project.ctrl_mut();
                            ctrl.cases.push(c);
                            self.cases_state.selected_case = ctrl.cases.len() - 1;
                            self.active_view = ActiveView::CaseWorkbench;
                        }
                    }
                    if let Some(ci) = case_to_clone {
                        let ctrl = self.project.ctrl_mut();
                        let mut cloned = ctrl.cases[ci].clone();
                        cloned.name = format!("{}_copy", cloned.name);
                        cloned.results.clear();
                        ctrl.cases.push(cloned);
                        self.cases_state.selected_case = ctrl.cases.len() - 1;
                        self.active_view = ActiveView::CaseWorkbench;
                    }
                    if let Some(di) = case_to_delete {
                        self.project.ctrl_mut().cases.remove(di);
                        self.cases_state.selected_case = di.saturating_sub(1);
                    }

                    ui.add_space(12.0);
                    ui.separator();
                    ui.add_space(6.0);

                    // --- CONFIGURATION, SIMULATION & DEPLOYMENT (After Identification!) ---
                    tokens.section_micro_label(ui, "Configure & Verify", tokens.accent_sim);
                    ui.add_space(3.0);
                    if tokens
                        .icon_tree_item(
                            ui,
                            Icon::Sliders,
                            "Configuration",
                            0.0,
                            self.active_view == ActiveView::MasterVariables,
                            tokens.accent_master,
                        )
                        .clicked()
                    {
                        self.active_view = ActiveView::MasterVariables;
                    }
                    if tokens
                        .icon_tree_item(
                            ui,
                            Icon::ConstraintLock,
                            "Optimization",
                            0.0,
                            self.active_view == ActiveView::Optimization,
                            tokens.warn,
                        )
                        .clicked()
                    {
                        self.active_view = ActiveView::Optimization;
                    }
                    if tokens
                        .icon_tree_item(
                            ui,
                            Icon::SimLoop,
                            "Simulation",
                            0.0,
                            self.active_view == ActiveView::Simulator,
                            tokens.accent_sim,
                        )
                        .clicked()
                    {
                        self.active_view = ActiveView::Simulator;
                    }
                    if tokens
                        .icon_tree_item(
                            ui,
                            Icon::Formula,
                            "Calculations",
                            0.0,
                            self.active_view == ActiveView::Calculations,
                            tokens.info,
                        )
                        .clicked()
                    {
                        self.active_view = ActiveView::Calculations;
                    }
                    if tokens
                        .icon_tree_item(
                            ui,
                            Icon::Deploy,
                            "Deployment",
                            0.0,
                            self.active_view == ActiveView::Deploy,
                            tokens.accent_deploy,
                        )
                        .clicked()
                    {
                        self.active_view = ActiveView::Deploy;
                    }
                    } else if self.sidebar_section == SidebarSection::Online {
                        // --- 3. ONLINE HOSTS & LIVE CONTROLLERS ---
                        self.prefs.ensure_default_host();
                        ui.horizontal(|ui| {
                            tokens.section_micro_label(
                                ui,
                                &format!("Saved Hosts ({})", self.prefs.saved_hosts.len()),
                                tokens.teal,
                            );
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui
                                    .small_button("+ New")
                                    .on_hover_text("Clear host fields in Online workspace to add a new Controller Host")
                                    .clicked()
                                {
                                    self.deploy_state.host_profile_name = String::new();
                                    self.deploy_state.supervisor_url = "http://".to_string();
                                    self.active_view = ActiveView::Online;
                                }
                            });
                        });
                        ui.add_space(3.0);

                        let mut select_host: Option<usize> = None;
                        for (idx, host) in self.prefs.saved_hosts.iter().enumerate() {
                            let is_sel = self.prefs.selected_host_idx == idx
                                && self.active_view == ActiveView::Online;
                            let resp = tokens
                                .icon_tree_item(
                                    ui,
                                    Icon::Deploy,
                                    &host.name,
                                    0.0,
                                    is_sel,
                                    tokens.teal,
                                )
                                .on_hover_text(&host.url);
                            if resp.clicked() {
                                select_host = Some(idx);
                            }
                        }
                        if let Some(idx) = select_host {
                            self.prefs.selected_host_idx = idx;
                            self.prefs.save();
                            let active = self.prefs.active_host();
                            self.deploy_state.sync_from_host_profile(&active);
                            self.deploy_state.log_tail_viewer = None;
                            self.active_view = ActiveView::Online;
                            self.deploy_state.trigger_connect_refresh();
                        }

                        ui.add_space(10.0);
                        ui.separator();
                        ui.add_space(6.0);

                        ui.horizontal(|ui| {
                            tokens.section_micro_label(
                                ui,
                                &format!(
                                    "Live Controllers ({})",
                                    self.deploy_state.remote_controllers.len()
                                ),
                                tokens.accent_master,
                            );
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui
                                    .add_enabled(
                                        !self.deploy_state.is_busy(),
                                        egui::Button::new("Refresh").small(),
                                    )
                                    .clicked()
                                {
                                    self.active_view = ActiveView::Online;
                                    self.deploy_state.trigger_connect_refresh();
                                }
                            });
                        });
                        ui.add_space(3.0);

                        if self.deploy_state.remote_controllers.is_empty() {
                            ui.label(
                                RichText::new("Not connected yet. Click a host above or Refresh.")
                                    .small()
                                    .color(tokens.text_muted),
                            );
                        } else {
                            let remotes: Vec<(String, String, bool, usize)> = self
                                .deploy_state
                                .remote_controllers
                                .iter()
                                .map(|rc| {
                                    let (st, running) = rc.state_label();
                                    (rc.id.clone(), st, running, rc.models.len())
                                })
                                .collect();
                            for (cid, st_lbl, running, vcnt) in remotes {
                                let col = if running {
                                    tokens.ok
                                } else if st_lbl == "Failed" {
                                    tokens.danger
                                } else {
                                    tokens.text_muted
                                };
                                let label = format!("{}  [{}v]", cid, vcnt);
                                if tokens
                                    .icon_tree_item(ui, Icon::MatrixGrid, &label, 0.0, false, col)
                                    .on_hover_text(format!("{} — {}", cid, st_lbl))
                                    .clicked()
                                {
                                    self.active_view = ActiveView::Online;
                                }
                            }
                        }
                    }
                });
            });

        } // end if self.show_sidebar
    }
}
